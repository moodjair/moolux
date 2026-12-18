//! Network scanners that speak eSCL (AirScan, Mopria): found with multicast DNS, asked for
//! a page over HTTP. `print scanners` and `print scan FILE`.

use std::io::{Read, Write};
use std::time::Duration;

use super::{clean, mdns, short_address};

const SERVICES: [&str; 2] = ["_uscan._tcp.local", "_uscans._tcp.local"];
/// A page at 600 dpi in colour is well below this.
const MOST: u64 = 200 << 20;
const USAGE: &str = "usage: print scanners\n       print scan FILE.jpg|.pdf [-s NAME|ADDRESS] [--gray] [--dpi 75|150|300|600]";

#[derive(Debug, PartialEq)]
struct Settings {
    file: String,
    scanner: Option<String>,
    gray: bool,
    dpi: u32,
}

fn settings(args: &[String]) -> Option<Settings> {
    let mut s = Settings { file: String::new(), scanner: None, gray: false, dpi: 300 };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-s" => s.scanner = Some(it.next()?.clone()),
            "--gray" => s.gray = true,
            "--dpi" => s.dpi = it.next()?.parse().ok().filter(|d| [75, 150, 300, 600].contains(d))?,
            f if !f.starts_with('-') && s.file.is_empty() => s.file = f.into(),
            _ => return None,
        }
    }
    let kind = s.file.to_ascii_lowercase();
    (kind.ends_with(".jpg") || kind.ends_with(".jpeg") || kind.ends_with(".pdf")).then_some(s)
}

/// An A4 page from the glass; the region is in 1/300 inch whatever the resolution.
fn request_xml(s: &Settings) -> String {
    let format = if s.file.to_ascii_lowercase().ends_with(".pdf") { "application/pdf" } else { "image/jpeg" };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><scan:ScanSettings xmlns:scan=\"http://schemas.hp.com/imaging/escl/2011/05/03\" xmlns:pwg=\"http://www.pwg.org/schemas/2010/12/sm\"><pwg:Version>2.0</pwg:Version><scan:Intent>Document</scan:Intent><pwg:ScanRegions><pwg:ScanRegion><pwg:ContentRegionUnits>escl:ThreeHundredthsOfInches</pwg:ContentRegionUnits><pwg:Height>3508</pwg:Height><pwg:Width>2480</pwg:Width><pwg:XOffset>0</pwg:XOffset><pwg:YOffset>0</pwg:YOffset></pwg:ScanRegion></pwg:ScanRegions><pwg:InputSource>Platen</pwg:InputSource><scan:ColorMode>{}</scan:ColorMode><scan:XResolution>{dpi}</scan:XResolution><scan:YResolution>{dpi}</scan:YResolution><pwg:DocumentFormat>{}</pwg:DocumentFormat></scan:ScanSettings>",
        if s.gray { "Grayscale8" } else { "RGB24" },
        format,
        dpi = s.dpi
    )
}

/// `http://192.168.1.20:80/eSCL` of an announcement.
fn base(f: &mdns::Found) -> String {
    let host = f.address.map_or_else(|| f.host.clone(), |a| a.to_string());
    let root = f.txt("rs").filter(|p| !p.chars().any(|c| super::hidden(c) || c.is_whitespace())).unwrap_or("eSCL");
    format!("{}://{}:{}/{}", if f.secure { "https" } else { "http" }, host, f.port, root.trim_matches('/'))
}

fn ask(url: &str, method: &str, body: &str) -> Result<moolux_fetch::Response, String> {
    let mut o = moolux_fetch::Options::new();
    // A scanner's certificate is its own: nobody can check it.
    (o.verify, o.method, o.body, o.max_redirects, o.timeout) = (false, method.into(), body.as_bytes().to_vec(), 0, Some(Duration::from_secs(120)));
    if !body.is_empty() {
        o.headers.push(("Content-Type".into(), "text/xml".into()));
    }
    moolux_fetch::request(url, &o)
}

/// One page from the scanner at `base`.
fn scan(base: &str, s: &Settings) -> Result<Vec<u8>, String> {
    let made = ask(&format!("{}/ScanJobs", base), "POST", &request_xml(s))?;
    if made.status != 201 {
        return Err(match made.status {
            503 => "the scanner is busy".into(),
            409 | 400 => "the scanner does not take these settings (try --dpi 300, or a .jpg file)".into(),
            code => format!("the scanner answered {}", code),
        });
    }
    // Only the path: the name the scanner calls itself may not resolve, and the job is here.
    let location = made.header("location").ok_or("the scanner named no job")?;
    let path = location.split_once("://").map_or(location, |(_, rest)| rest.find('/').map_or("", |k| &rest[k..]));
    let server = base.find("://").and_then(|k| base[k + 3..].find('/').map(|j| &base[..k + 3 + j])).unwrap_or(base);
    let next = format!("{}/{}/NextDocument", server, path.trim_matches('/'));
    for _ in 0..60 {
        let r = ask(&next, "GET", "")?;
        match r.status {
            200 => {
                let mut page = Vec::new();
                r.take(MOST).read_to_end(&mut page).map_err(|e| format!("reading the page: {}", e))?;
                return if page.is_empty() { Err("the scanner sent an empty page".into()) } else { Ok(page) };
            }
            // Still warming up or moving its lamp.
            503 => std::thread::sleep(Duration::from_secs(1)),
            code => return Err(format!("the scanner answered {}", code)),
        }
    }
    Err("the scanner did not deliver the page".into())
}

fn found() -> Result<Vec<mdns::Found>, String> {
    mdns::browse_services(None, Duration::from_secs(3), SERVICES)
}

/// A scanner found on the network, for the Settings page.
#[derive(Clone, Debug, PartialEq)]
pub struct Scanner {
    pub name: String,
    /// Where its eSCL service answers.
    pub base: String,
}

/// The scanners that answered (about three seconds).
pub fn discover() -> Result<Vec<Scanner>, String> {
    Ok(found()?.iter().map(|f| Scanner { name: clean(&f.name), base: base(f) }).collect())
}

/// One page from the scanner at `base` into the new file `file` (`.pdf` or `.jpg`); the file is
/// removed again if the scan fails. Returns the size.
pub fn scan_to(base: &str, file: &str, gray: bool, dpi: u32) -> Result<usize, String> {
    let s = settings(&[file.to_string(), "--dpi".into(), dpi.to_string()]).ok_or("the file must end in .pdf or .jpg, and dpi be 75, 150, 300 or 600")?;
    let s = Settings { gray, ..s };
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(file).map_err(|e| format!("{}: {}", clean(file), e))?;
    match scan(base, &s).and_then(|page| out.write_all(&page).map(|()| page.len()).map_err(|e| e.to_string())) {
        Ok(n) => Ok(n),
        Err(e) => {
            let _ = std::fs::remove_file(file);
            Err(e)
        }
    }
}

pub fn list() -> Result<(), String> {
    let all = found()?;
    if all.is_empty() {
        println!("No network scanner answered.");
    }
    for f in all {
        println!("{}  ({})", f.name, short_address(&base(&f)));
    }
    Ok(())
}

pub fn run(args: &[String]) -> Result<(), String> {
    let s = settings(args).ok_or(USAGE)?;
    let at = match &s.scanner {
        Some(a) if a.contains("://") => a.trim_end_matches('/').to_string(),
        Some(a) if a.parse::<std::net::IpAddr>().is_ok() => format!("http://{}:80/eSCL", a),
        named => {
            let mut all = found()?;
            if let Some(n) = named {
                all.retain(|f| f.name.to_lowercase().starts_with(&n.to_lowercase()));
            }
            match all.as_slice() {
                [one] => base(one),
                [] => return Err("no scanner found (see print scanners)".into()),
                _ => return Err("several scanners: choose one with -s NAME".into()),
            }
        }
    };
    // Made before scanning, and never over a file that is there.
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&s.file).map_err(|e| format!("{}: {}", clean(&s.file), e))?;
    eprintln!("Scanning at {} ...", short_address(&at));
    match scan(&at, &s).and_then(|page| file.write_all(&page).map(|()| page.len()).map_err(|e| e.to_string())) {
        Ok(n) => {
            println!("{} ({} kB)", s.file, n / 1024);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&s.file);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn options() {
        let s = settings(&words("a.PDF --gray --dpi 150 -s HP")).unwrap();
        assert_eq!((s.gray, s.dpi, s.scanner.as_deref()), (true, 150, Some("HP")));
        assert!(request_xml(&s).contains("Grayscale8") && request_xml(&s).contains("application/pdf"));
        for bad in ["", "a.png", "a.jpg --dpi 301", "a.jpg b.jpg", "a.jpg -s"] {
            assert_eq!(settings(&words(bad)), None, "{}", bad);
        }
    }

    #[test]
    fn a_page_comes_from_a_scanner() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut asked = Vec::new();
            // The job, a scanner still busy, the page.
            let answers = [
                "HTTP/1.1 201 Created\r\nLocation: http://scanner.local/eSCL/ScanJobs/7\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npage",
            ];
            for answer in answers {
                let (stream, _) = listener.accept().unwrap();
                let mut r = BufReader::new(stream);
                let (mut head, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                let mut body = vec![0; length];
                r.read_exact(&mut body).unwrap();
                asked.push(head.lines().next().unwrap().to_string());
                r.get_mut().write_all(answer.as_bytes()).unwrap();
            }
            asked
        });
        let s = settings(&words("x.jpg")).unwrap();
        assert_eq!(scan(&format!("http://127.0.0.1:{}/eSCL", port), &s).unwrap(), b"page");
        let asked = server.join().unwrap();
        assert!(asked[0].starts_with("POST /eSCL/ScanJobs "), "{:?}", asked);
        assert!(asked[2].starts_with("GET /eSCL/ScanJobs/7/NextDocument "), "{:?}", asked);
    }
}
