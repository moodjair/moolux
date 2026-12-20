//! An S3-compatible bucket (Amazon S3, MinIO, Backblaze B2, Cloudflare R2, Wasabi...) as a place
//! for the deduplicating backup store: `moolux backup --store s3://BUCKET/FOLDER`.
//!
//! Requests are signed with AWS Signature Version 4 (the only thing the servers ask for); the
//! signing is checked against the examples in Amazon's own documentation (see the tests).
//! Settings come from the environment, so the secret is never on a command line:
//!   MOOLUX_S3_KEY / MOOLUX_S3_SECRET   the access key id and its secret
//!   MOOLUX_S3_REGION                   default `us-east-1`
//!   MOOLUX_S3_ENDPOINT                 default `https://s3.REGION.amazonaws.com` (a MinIO or R2 address otherwise)
//! A scheduled backup has no environment of its own, so the same four settings may be written as
//! `key=value` lines in `/etc/backup.d/s3.conf` (`key`, `secret`, `region`, `endpoint`); the file
//! is refused unless only its owner can read it, and the environment wins when both are there.
//! The bucket is addressed in the path (`ENDPOINT/BUCKET/FOLDER/NAME`), which every server takes.
//! Everything in the store is already sealed (ChaCha20-Poly1305) before it reaches this file.

use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::chunkstore::Backend;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let (mut inner, mut outer) = (Sha256::new(), Sha256::new());
    inner.update(block.map(|b| b ^ 0x36));
    inner.update(data);
    outer.update(block.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

/// Percent-encoding as Signature V4 wants it: everything but letters, digits and `-_.~`
/// (and `/` when `keep_slash`, for a path).
fn encode(text: &str, keep_slash: bool) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || (keep_slash && b == b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// `20130524T000000Z` for a time in seconds since 1970 (UTC).
pub fn amz_date(secs: u64) -> String {
    let (days, rest) = ((secs / 86400) as i64, secs % 86400);
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{:04}{:02}{:02}T{:02}{:02}{:02}Z", year, month, day, rest / 3600, rest % 3600 / 60, rest % 60)
}

/// What a request is signed with.
pub struct Scope<'a> {
    pub key: &'a str,
    pub secret: &'a str,
    pub region: &'a str,
    pub service: &'a str,
    /// `YYYYMMDDTHHMMSSZ`.
    pub date: &'a str,
}

/// The `Authorization` header for a request. `path` is already percent-encoded, `query` is
/// the (name, value) pairs unencoded, `headers` are the ones to sign (lower-case names, trimmed
/// values; `host`, `x-amz-date` and `x-amz-content-sha256` among them).
pub fn authorization(method: &str, path: &str, query: &[(&str, &str)], headers: &[(&str, &str)], payload_hash: &str, scope: &Scope) -> String {
    let mut q: Vec<(String, String)> = query.iter().map(|(k, v)| (encode(k, false), encode(v, false))).collect();
    q.sort();
    let query = q.iter().map(|(k, v)| format!("{}={}", k, v)).collect::<Vec<_>>().join("&");
    let mut h: Vec<(&str, &str)> = headers.to_vec();
    h.sort();
    let canonical_headers: String = h.iter().map(|(k, v)| format!("{}:{}\n", k, v.trim())).collect();
    let signed = h.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(";");
    let canonical = format!("{}\n{}\n{}\n{}\n{}\n{}", method, path, query, canonical_headers, signed, payload_hash);
    let day = &scope.date[..8];
    let credential = format!("{}/{}/{}/aws4_request", day, scope.region, scope.service);
    let to_sign = format!("AWS4-HMAC-SHA256\n{}\n{}\n{}", scope.date, credential, hex(&Sha256::digest(canonical.as_bytes())));
    let k_date = hmac(format!("AWS4{}", scope.secret).as_bytes(), day.as_bytes());
    let k_region = hmac(&k_date, scope.region.as_bytes());
    let k_service = hmac(&k_region, scope.service.as_bytes());
    let k_signing = hmac(&k_service, b"aws4_request");
    let signature = hex(&hmac(&k_signing, to_sign.as_bytes()));
    format!("AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}", scope.key, credential, signed, signature)
}

const CONF: &str = "/etc/backup.d/s3.conf";

/// The `key=value` lines of the settings file; nothing if it is missing, or if anybody but
/// its owner can read it (the secret would not be one).
fn settings(path: &Path) -> Vec<(String, String)> {
    let Ok(meta) = std::fs::metadata(path) else { return Vec::new() };
    if meta.mode() & 0o077 != 0 {
        eprintln!("moolux: {} is readable by others; not used (chmod 600 it)", path.display());
        return Vec::new();
    }
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect()
}

pub struct S3 {
    endpoint: String,
    bucket: String,
    /// The folder in the bucket, without slashes at the ends (may be empty).
    prefix: String,
    region: String,
    key: String,
    secret: String,
}

impl S3 {
    /// `s3://BUCKET/FOLDER`, with the settings of the environment.
    pub fn open(place: &str) -> S3 {
        S3::open_with(place, Path::new(CONF))
    }

    fn open_with(place: &str, conf: &Path) -> S3 {
        let rest = place.strip_prefix("s3://").unwrap_or(place);
        let (bucket, prefix) = rest.split_once('/').unwrap_or((rest, ""));
        let file = settings(conf);
        let env = |name: &str| {
            let value = std::env::var(name).unwrap_or_default();
            if !value.is_empty() {
                return value;
            }
            let field = name.strip_prefix("MOOLUX_S3_").unwrap_or("").to_ascii_lowercase();
            file.iter().find(|(k, _)| *k == field).map(|(_, v)| v.clone()).unwrap_or_default()
        };
        let region = Some(env("MOOLUX_S3_REGION")).filter(|r| !r.is_empty()).unwrap_or_else(|| "us-east-1".into());
        let endpoint = Some(env("MOOLUX_S3_ENDPOINT")).filter(|e| !e.is_empty()).unwrap_or_else(|| format!("https://s3.{}.amazonaws.com", region));
        S3 { endpoint: endpoint.trim_end_matches('/').into(), bucket: bucket.into(), prefix: prefix.trim_matches('/').into(), region, key: env("MOOLUX_S3_KEY"), secret: env("MOOLUX_S3_SECRET") }
    }

    /// The path of an object in the bucket: `/BUCKET/FOLDER/NAME`, percent-encoded.
    fn path(&self, name: &str) -> String {
        let mut p = format!("/{}", encode(&self.bucket, false));
        for part in [self.prefix.as_str(), name] {
            if !part.is_empty() {
                p.push('/');
                p.push_str(&encode(part.trim_matches('/'), true));
            }
        }
        p
    }

    fn call(&self, method: &str, path: &str, query: &[(&str, &str)], body: Vec<u8>) -> io::Result<moolux_fetch::Response> {
        if self.bucket.is_empty() {
            return Err(io::Error::other("no bucket in the address (s3://BUCKET/FOLDER)"));
        }
        if self.key.is_empty() || self.secret.is_empty() {
            return Err(io::Error::other("set MOOLUX_S3_KEY and MOOLUX_S3_SECRET (and MOOLUX_S3_ENDPOINT unless this is Amazon S3)"));
        }
        let url = moolux_fetch::parse_url(&self.endpoint).map_err(io::Error::other)?;
        let host = if (url.https && url.port == 443) || (!url.https && url.port == 80) { url.host.clone() } else { format!("{}:{}", url.host, url.port) };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let date = amz_date(now);
        let payload = hex(&Sha256::digest(&body));
        let base = url.path.trim_end_matches('/');
        let full = format!("{}{}", base, path);
        let auth = authorization(
            method,
            &full,
            query,
            &[("host", &host), ("x-amz-content-sha256", &payload), ("x-amz-date", &date)],
            &payload,
            &Scope { key: &self.key, secret: &self.secret, region: &self.region, service: "s3", date: &date },
        );
        let mut address = format!("{}{}", self.endpoint, path);
        if !query.is_empty() {
            let mut q: Vec<(String, String)> = query.iter().map(|(k, v)| (encode(k, false), encode(v, false))).collect();
            q.sort();
            address.push('?');
            address.push_str(&q.iter().map(|(k, v)| format!("{}={}", k, v)).collect::<Vec<_>>().join("&"));
        }
        let mut o = moolux_fetch::Options::default();
        o.method = method.into();
        o.body = body;
        o.headers.push(("x-amz-content-sha256".into(), payload));
        o.headers.push(("x-amz-date".into(), date));
        o.headers.push(("Authorization".into(), auth));
        moolux_fetch::request(&address, &o).map_err(io::Error::other)
    }

    fn fail(what: &str, status: u16) -> io::Error {
        io::Error::other(match status {
            401 | 403 => format!("{}: the server refused the key or the secret (HTTP {})", what, status),
            s => format!("{}: HTTP {}", what, s),
        })
    }
}

impl Backend for S3 {
    fn get(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let mut r = self.call("GET", &self.path(name), &[], Vec::new())?;
        match r.status {
            404 => Ok(None),
            200..=299 => {
                let mut body = Vec::new();
                r.read_to_end(&mut body)?;
                Ok(Some(body))
            }
            s => Err(Self::fail(name, s)),
        }
    }

    fn put(&self, name: &str, data: &[u8]) -> io::Result<()> {
        let r = self.call("PUT", &self.path(name), &[], data.to_vec())?;
        if (200..300).contains(&r.status) { Ok(()) } else { Err(Self::fail(name, r.status)) }
    }

    fn has(&self, name: &str) -> io::Result<bool> {
        let r = self.call("HEAD", &self.path(name), &[], Vec::new())?;
        match r.status {
            200..=299 => Ok(true),
            404 => Ok(false),
            s => Err(Self::fail(name, s)),
        }
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        let mut folder = [self.prefix.as_str(), dir.trim_matches('/')].iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join("/");
        folder.push('/');
        let bucket = format!("/{}", encode(&self.bucket, false));
        let (mut out, mut token) = (Vec::new(), String::new());
        loop {
            let mut query = vec![("list-type", "2"), ("prefix", folder.as_str()), ("delimiter", "/")];
            if !token.is_empty() {
                query.push(("continuation-token", token.as_str()));
            }
            let r = self.call("GET", &bucket, &query, Vec::new())?;
            if !(200..300).contains(&r.status) {
                return Err(Self::fail(dir, r.status));
            }
            let mut xml = String::new();
            r.take(16 << 20).read_to_string(&mut xml)?;
            out.extend(keys(&xml, &folder));
            match (xml.contains("<IsTruncated>true</IsTruncated>"), between(&xml, "NextContinuationToken")) {
                (true, Some(next)) if next != token => token = next.to_string(),
                _ => return Ok(out),
            }
        }
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        let r = self.call("DELETE", &self.path(name), &[], Vec::new())?;
        if (200..300).contains(&r.status) || r.status == 404 { Ok(()) } else { Err(Self::fail(name, r.status)) }
    }
}

fn between<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{}>", tag);
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{}>", tag))?;
    Some(&xml[start..start + end])
}

/// The names of the objects directly in `folder` (the `<Key>` of each `<Contents>`), only the
/// plain names a store makes (letters, digits, `-_.`).
fn keys(xml: &str, folder: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<Key>") {
        let after = &rest[i + 5..];
        let Some(j) = after.find("</Key>") else { break };
        if let Some(name) = after[..j].strip_prefix(folder) {
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
                out.push(name.to_string());
            }
        }
        rest = &after[j..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AKIAIOSFODNN7EXAMPLE";
    const SECRET: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    fn scope() -> Scope<'static> {
        Scope { key: KEY, secret: SECRET, region: "us-east-1", service: "s3", date: "20130524T000000Z" }
    }

    /// Amazon's documented example "GET Object" (Signature Calculations for the Authorization
    /// Header, a single chunk): the signature must come out exactly as published.
    #[test]
    fn signature_of_the_documented_get_object_example() {
        let headers = [("host", "examplebucket.s3.amazonaws.com"), ("range", "bytes=0-9"), ("x-amz-content-sha256", EMPTY), ("x-amz-date", "20130524T000000Z")];
        let auth = authorization("GET", "/test.txt", &[], &headers, EMPTY, &scope());
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[test]
    fn hmac_matches_rfc_4231() {
        // Test case 2 of RFC 4231.
        assert_eq!(hex(&hmac(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        // A key longer than the block is hashed first (test case 6).
        assert_eq!(hex(&hmac(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn dates_and_encoding() {
        assert_eq!(amz_date(1369353600), "20130524T000000Z");
        assert_eq!(amz_date(0), "19700101T000000Z");
        assert_eq!(amz_date(951782400 + 86399), "20000229T235959Z", "a leap day");
        assert_eq!(encode("a b/c+d~e", false), "a%20b%2Fc%2Bd~e");
        assert_eq!(encode("a b/c", true), "a%20b/c");
    }

    #[test]
    fn query_is_sorted_and_encoded_in_the_signature() {
        // The same request with the pairs in another order signs the same.
        let h = [("host", "h"), ("x-amz-content-sha256", EMPTY), ("x-amz-date", "20130524T000000Z")];
        let a = authorization("GET", "/b", &[("prefix", "J"), ("max-keys", "2")], &h, EMPTY, &scope());
        let b = authorization("GET", "/b", &[("max-keys", "2"), ("prefix", "J")], &h, EMPTY, &scope());
        assert_eq!(a, b);
        assert_ne!(a, authorization("GET", "/b", &[("max-keys", "3"), ("prefix", "J")], &h, EMPTY, &scope()));
    }

    #[test]
    fn paths_and_names() {
        let s = S3::open("s3://my-bucket/backups/laptop/");
        assert_eq!((s.bucket.as_str(), s.prefix.as_str()), ("my-bucket", "backups/laptop"));
        assert_eq!(s.path("snapshots/a-b.1"), "/my-bucket/backups/laptop/snapshots/a-b.1");
        assert_eq!(S3::open("s3://b").path("salt"), "/b/salt");
        assert_eq!(S3::open("s3://b/a b").path("x"), "/b/a%20b/x");
    }

    #[test]
    fn a_listing_gives_the_plain_names_directly_in_the_folder() {
        let xml = "<ListBucketResult><Prefix>p/chunks/</Prefix><Contents><Key>p/chunks/abc123</Key></Contents><Contents><Key>p/chunks/sub/deep</Key></Contents>\
                   <Contents><Key>p/chunks/we ird</Key></Contents><Contents><Key>p/chunks/</Key></Contents><Contents><Key>p/other/zzz</Key></Contents>\
                   <IsTruncated>true</IsTruncated><NextContinuationToken>tok/en=</NextContinuationToken></ListBucketResult>";
        assert_eq!(keys(xml, "p/chunks/"), ["abc123"]);
        assert_eq!(between(xml, "NextContinuationToken"), Some("tok/en="));
        assert_eq!(between("<a></a>", "NextContinuationToken"), None);
    }

    #[test]
    fn the_settings_file_is_used_only_when_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("moolux-s3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conf = dir.join("s3.conf");
        std::fs::write(&conf, "# comment\nkey = AKIATEST\nsecret=shh\nregion=eu-west-2\nendpoint=https://minio.lan:9000/\n").unwrap();
        std::fs::set_permissions(&conf, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(S3::open_with("s3://b/p", &conf).key.is_empty(), "a file others can read is not used");
        std::fs::set_permissions(&conf, std::fs::Permissions::from_mode(0o600)).unwrap();
        let s = S3::open_with("s3://b/p", &conf);
        assert_eq!((s.key.as_str(), s.secret.as_str(), s.region.as_str(), s.endpoint.as_str()), ("AKIATEST", "shh", "eu-west-2", "https://minio.lan:9000"));
        assert!(S3::open_with("s3://b/p", &dir.join("missing")).key.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_a_key_or_a_bucket_it_says_what_to_set() {
        let s = S3 { endpoint: "https://x".into(), bucket: "b".into(), prefix: String::new(), region: "r".into(), key: String::new(), secret: String::new() };
        assert!(s.get("salt").unwrap_err().to_string().contains("MOOLUX_S3_KEY"));
        let none = S3 { bucket: String::new(), ..s };
        assert!(none.has("salt").unwrap_err().to_string().contains("no bucket"));
    }
}
