//! `box pull IMAGE`: an image from a registry (Docker Hub and others that speak the same
//! API), unpacked into one root filesystem. Everything downloaded is checked against the
//! SHA-256 that names it, and the manifest comes over verified TLS.

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path};

use sha2::{Digest, Sha256};

use crate::image;
use crate::json::Json;

const TEMP: &str = "/data/box/.layer.tmp";
const ACCEPT: &str = "application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json";
/// Manifests and configurations are small; more than this is refused.
const DOCUMENT: u64 = 4 << 20;

#[derive(Debug, PartialEq)]
pub struct Reference {
    pub registry: String,
    pub repository: String,
    /// A tag, or a `sha256:...` digest.
    pub version: String,
}

/// `nginx`, `nginx:1.27`, `grafana/grafana`, `ghcr.io/owner/name@sha256:...`
pub fn reference(text: &str) -> Option<Reference> {
    let (name, digest) = match text.split_once('@') {
        Some((n, d)) => (n, Some(d)),
        None => (text, None),
    };
    let slash = name.rfind('/').map_or(0, |k| k + 1);
    let (name, tag) = match name[slash..].find(':') {
        Some(k) => (&name[..slash + k], &name[slash + k + 1..]),
        None => (name, "latest"),
    };
    let (registry, repository) = match name.split_once('/') {
        Some((host, rest)) if host.contains(['.', ':']) || host == "localhost" => (host.to_string(), rest.to_string()),
        Some(_) => ("registry-1.docker.io".into(), name.to_string()),
        None => ("registry-1.docker.io".into(), format!("library/{}", name)),
    };
    let plain = |s: &str, more: &str| !s.is_empty() && !s.contains("..") && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c) || more.contains(c));
    let version = digest.unwrap_or(tag).to_string();
    (plain(&registry, ":") && plain(&repository, "/") && repository.split('/').all(|p| !p.is_empty()) && plain(&version, ":")).then_some(Reference { registry, repository, version })
}

/// The name a container gets when none is given: the last part of the repository.
pub fn default_name(r: &Reference) -> &str {
    r.repository.rsplit('/').next().unwrap_or("image")
}

struct Registry {
    base: String,
    token: Option<String>,
}

impl Registry {
    fn open(&mut self, path: &str, accept: &str) -> Result<moolux_fetch::Response, String> {
        let url = format!("{}/{}", self.base, path);
        for _ in 0..2 {
            let mut o = moolux_fetch::Options::new();
            o.headers.push(("Accept".into(), accept.into()));
            if let Some(t) = &self.token {
                o.headers.push(("Authorization".into(), format!("Bearer {}", t)));
            }
            let r = moolux_fetch::request(&url, &o)?;
            match r.status {
                200 => return Ok(r),
                // Ask for an anonymous token, as the answer says.
                401 if self.token.is_none() => {
                    let challenge = r.header("www-authenticate").ok_or("the registry wants a login")?;
                    self.token = Some(token(challenge)?);
                }
                401 | 403 => return Err("no such image, or it needs a login".into()),
                404 => return Err("no such image or tag".into()),
                429 => return Err("the registry says: too many requests, try again later".into()),
                s => return Err(format!("the registry answered {}", s)),
            }
        }
        Err("the registry refused the token".into())
    }

    fn document(&mut self, path: &str, accept: &str, digest: Option<&str>) -> Result<Json, String> {
        let mut body = Vec::new();
        self.open(path, accept)?.take(DOCUMENT + 1).read_to_end(&mut body).map_err(|e| e.to_string())?;
        if body.len() as u64 > DOCUMENT {
            return Err("the registry's answer is too large".into());
        }
        if digest.is_some_and(|d| d != format!("sha256:{}", hex(&Sha256::digest(&body)))) {
            return Err("what arrived does not match its checksum".into());
        }
        Json::parse(&String::from_utf8_lossy(&body))
    }

    /// Download the blob `digest` into `TEMP`.
    fn blob(&mut self, digest: &str) -> Result<(), String> {
        let mut r = self.open(&format!("blobs/{}", digest), "*/*")?;
        let mut file = fs::File::create(TEMP).map_err(|e| format!("{}: {}", TEMP, e))?;
        let (mut hash, mut total, mut buf) = (Sha256::new(), 0usize, vec![0u8; 65536]);
        loop {
            let n = r.read(&mut buf).map_err(|e| format!("download: {}", e))?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(|e| format!("{}: {}", TEMP, e))?;
            total += n;
            eprint!("\rbox: {} {} MB", &digest[..digest.len().min(19)], total >> 20);
        }
        eprintln!();
        if digest != format!("sha256:{}", hex(&hash.finalize())) {
            return Err("a layer does not match its checksum: not imported".into());
        }
        Ok(())
    }
}

/// `Bearer realm="https://...",service="...",scope="..."` → the token the realm gives.
fn token(challenge: &str) -> Result<String, String> {
    let fields = challenge.strip_prefix("Bearer ").ok_or("the registry wants a login")?;
    let value = |key: &str| fields.split(&format!("{}=\"", key)).nth(1).and_then(|r| r.split('"').next());
    let realm = value("realm").filter(|r| r.starts_with("https://")).ok_or("the registry wants a login")?;
    let mut url = format!("{}?", realm);
    for key in ["service", "scope"] {
        if let Some(v) = value(key) {
            url.push_str(&format!("{}={}&", key, v.replace(' ', "%20")));
        }
    }
    let mut body = Vec::new();
    moolux_fetch::get(&url)?.take(DOCUMENT).read_to_end(&mut body).map_err(|e| e.to_string())?;
    let j = Json::parse(&String::from_utf8_lossy(&body))?;
    j.get("token").text().or_else(|| j.get("access_token").text()).map(String::from).ok_or_else(|| "the registry gave no token".into())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// The digests of the layers, lowest first; only gzip and plain tar are read.
fn layers(manifest: &Json) -> Result<Vec<String>, String> {
    let found: Vec<String> = manifest
        .get("layers")
        .list()
        .iter()
        .map(|l| {
            if l.get("mediaType").text().is_some_and(|t| t.ends_with("zstd")) {
                return Err("this image is compressed with zstd, which box cannot read".to_string());
            }
            l.get("digest").text().filter(|d| is_digest(d)).map(String::from).ok_or_else(|| "bad manifest".into())
        })
        .collect::<Result<_, _>>()?;
    if found.is_empty() {
        return Err("the image has no layers".into());
    }
    Ok(found)
}

fn is_digest(d: &str) -> bool {
    d.strip_prefix("sha256:").is_some_and(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()))
}

/// The entry of an index for this machine.
fn for_this_machine(index: &Json) -> Option<&str> {
    index.get("manifests").list().iter().find(|m| m.get("platform").get("os").text() == Some("linux") && m.get("platform").get("architecture").text() == Some("amd64")).and_then(|m| m.get("digest").text()).filter(|d| is_digest(d))
}

/// Take away what a layer says is deleted (`.wh.NAME`, and `.wh..wh..opq` for all that a
/// folder held before). Links are never followed: a layer cannot name a file outside.
pub fn whiteout(root: &Path, entry: &Path) {
    let Some(name) = entry.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix(".wh.")) else { return };
    let mut folder = root.to_path_buf();
    for part in entry.parent().into_iter().flat_map(Path::components) {
        match part {
            Component::Normal(p) => folder.push(p),
            Component::CurDir | Component::RootDir => continue,
            _ => return,
        }
        if !fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir()) {
            return;
        }
    }
    let remove = |p: &Path| match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => drop(fs::remove_dir_all(p)),
        Ok(_) => drop(fs::remove_file(p)),
        Err(_) => {}
    };
    if name == ".wh..opq" {
        for child in fs::read_dir(&folder).into_iter().flatten().flatten() {
            remove(&child.path());
        }
    } else if !matches!(name, "" | "." | "..") {
        remove(&folder.join(name));
    }
}

/// What the image says to run, kept beside the root: `key=value` lines, parts apart by NUL.
fn settings(config: &Json) -> String {
    let c = config.get("config");
    let words = |key: &str| c.get(key).list().iter().filter_map(Json::text).collect::<Vec<_>>();
    let mut out = String::new();
    for (key, values) in [("entrypoint", words("Entrypoint")), ("cmd", words("Cmd")), ("env", words("Env")), ("dir", c.get("WorkingDir").text().filter(|d| !d.is_empty()).into_iter().collect())] {
        for v in values.iter().filter(|v| !v.contains(['\n', '\0'])) {
            out.push_str(&format!("{}={}\n", key, v));
        }
    }
    out
}

pub fn pull(r: &Reference, name: &str) -> Result<(), String> {
    if !image::valid_name(name) {
        return Err(format!("invalid container name '{}'", name));
    }
    let root = image::rootfs(name)?;
    let home = root.parent().expect("rootfs has a parent");
    if home.exists() {
        return Err(format!("'{}' already exists (box remove {})", name, name));
    }
    let mut registry = Registry { base: format!("https://{}/v2/{}", r.registry, r.repository), token: None };
    let pinned = r.version.starts_with("sha256:").then_some(r.version.as_str());
    let mut manifest = registry.document(&format!("manifests/{}", r.version), ACCEPT, pinned)?;
    if !manifest.get("manifests").list().is_empty() {
        let digest = for_this_machine(&manifest).ok_or("the image has nothing for this machine (linux/amd64)")?.to_string();
        manifest = registry.document(&format!("manifests/{}", digest), ACCEPT, Some(&digest))?;
    }
    let layers = layers(&manifest)?;
    let config = manifest.get("config").get("digest").text().filter(|d| is_digest(d)).ok_or("bad manifest")?.to_string();
    let config = registry.document(&format!("blobs/{}", config), "*/*", Some(&config))?;
    fs::create_dir_all(&root).map_err(|e| format!("{}: {} (is the data disk mounted?)", root.display(), e))?;
    let result = layers.iter().try_for_each(|digest| {
        registry.blob(digest)?;
        image::layer(TEMP, &root).map_err(|e| format!("unpacking: {}", e))
    });
    let _ = fs::remove_file(TEMP);
    let result = result.and_then(|()| fs::write(home.join("config"), settings(&config)).map_err(|e| e.to_string()));
    if let Err(e) = result {
        let _ = fs::remove_dir_all(home);
        return Err(e);
    }
    println!("box: imported {}; run it with: box run {}", name, name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_images() {
        let r = |t: &str| reference(t).map(|r| (r.registry, r.repository, r.version));
        let hub = |repo: &str, v: &str| Some(("registry-1.docker.io".to_string(), repo.to_string(), v.to_string()));
        assert_eq!(r("nginx"), hub("library/nginx", "latest"));
        assert_eq!(r("nginx:1.27-alpine"), hub("library/nginx", "1.27-alpine"));
        assert_eq!(r("grafana/grafana:11"), hub("grafana/grafana", "11"));
        assert_eq!(r("ghcr.io/a/b@sha256:00ff"), Some(("ghcr.io".into(), "a/b".into(), "sha256:00ff".into())));
        assert_eq!(r("localhost:5000/x"), Some(("localhost:5000".into(), "x".into(), "latest".into())));
        for bad in ["", "a/../b", "x y", "nginx:", "http://x/y"] {
            assert_eq!(r(bad), None, "{:?}", bad);
        }
    }

    #[test]
    fn manifests_and_settings() {
        let d = format!("sha256:{}", "a".repeat(64));
        let index = Json::parse(&format!(r#"{{"manifests":[{{"digest":"sha256:{}","platform":{{"os":"linux","architecture":"arm64"}}}},{{"digest":"{}","platform":{{"os":"linux","architecture":"amd64"}}}}]}}"#, "b".repeat(64), d)).unwrap();
        assert_eq!(for_this_machine(&index), Some(d.as_str()));
        let m = Json::parse(&format!(r#"{{"layers":[{{"digest":"{}","mediaType":"x.tar+gzip"}}]}}"#, d)).unwrap();
        assert_eq!(layers(&m), Ok(vec![d.clone()]));
        assert!(layers(&Json::parse(r#"{"layers":[{"digest":"sha256:../x"}]}"#).unwrap()).is_err());
        let c = Json::parse(r#"{"config":{"Entrypoint":["/e"],"Cmd":["-g","daemon off;"],"Env":["A=1"],"WorkingDir":""}}"#).unwrap();
        assert_eq!(settings(&c), "entrypoint=/e\ncmd=-g\ncmd=daemon off;\nenv=A=1\n");
    }

    #[test]
    fn whiteouts_stay_inside() {
        let dir = std::env::temp_dir().join(format!("box-wh-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("rootfs");
        fs::create_dir_all(root.join("etc/sub")).unwrap();
        fs::create_dir_all(dir.join("outside")).unwrap();
        for f in ["etc/a", "etc/b", "etc/sub/c"] {
            fs::write(root.join(f), "x").unwrap();
        }
        fs::write(dir.join("outside/keep"), "x").unwrap();
        std::os::unix::fs::symlink(dir.join("outside"), root.join("link")).unwrap();
        whiteout(&root, Path::new("etc/.wh.a"));
        assert!(!root.join("etc/a").exists() && root.join("etc/b").exists());
        for hostile in ["link/.wh.keep", "../outside/.wh.keep", "etc/.wh...", "link/.wh..wh..opq"] {
            whiteout(&root, Path::new(hostile));
        }
        assert!(dir.join("outside/keep").exists() && root.join("etc/b").exists());
        whiteout(&root, Path::new("etc/.wh..wh..opq"));
        assert!(root.join("etc").is_dir() && fs::read_dir(root.join("etc")).unwrap().next().is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
