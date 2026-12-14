//! Pure-Rust IPP Everywhere / AirPrint client (`moolux print`) without CUPS.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::time::Duration;

pub fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("discover") => {
            let printers = discover_ipp_printers(Duration::from_secs(2))?;
            if printers.is_empty() {
                println!("No IPP printers found on LAN (_ipp._tcp.local).");
            } else {
                for p in printers {
                    println!("{}", p);
                }
            }
            Ok(())
        }
        Some(file) if !file.starts_with('-') => {
            let mut printer_addr = None;
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--printer" || args[i] == "-P" {
                    i += 1;
                    printer_addr = args.get(i).cloned();
                } else {
                    return Err(format!("unknown option '{}'", args[i]));
                }
                i += 1;
            }
            let target = match printer_addr {
                Some(a) => a,
                None => discover_ipp_printers(Duration::from_secs(2))?
                    .into_iter()
                    .next()
                    .ok_or("no IPP printer specified (--printer IP) and none discovered")?,
            };
            let data = fs::read(file).map_err(|e| format!("{}: {}", file, e))?;
            let mime = if file.to_ascii_lowercase().ends_with(".pdf") {
                "application/pdf"
            } else {
                "application/octet-stream"
            };
            send_ipp_print_job(&target, mime, &data)
        }
        _ => Err("usage: moolux print <discover | FILE.pdf [--printer IP[:631]] >".into()),
    }
}

pub fn build_mdns_ptr_query(service: &str) -> Vec<u8> {
    let mut pkt = vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    for label in service.trim_end_matches('.').split('.') {
        let b = label.as_bytes();
        pkt.push(b.len().min(63) as u8);
        pkt.extend_from_slice(&b[..b.len().min(63)]);
    }
    pkt.push(0);
    pkt.extend_from_slice(&12u16.to_be_bytes()); // PTR
    pkt.extend_from_slice(&1u16.to_be_bytes());  // IN
    pkt
}

pub fn discover_ipp_printers(timeout: Duration) -> Result<Vec<String>, String> {
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    let q = build_mdns_ptr_query("_ipp._tcp.local");
    let _ = sock.send_to(&q, "224.0.0.251:5353");
    let mut found = Vec::new();
    let mut buf = [0u8; 2048];
    while let Ok((_, src)) = sock.recv_from(&mut buf) {
        let ip = src.ip().to_string();
        if !found.contains(&ip) {
            found.push(ip);
        }
    }
    Ok(found)
}

/// Build an IPP/2.0 `Print-Job` (0x0002) binary payload followed by document bytes.
pub fn build_ipp_print_job(printer_uri: &str, mime: &str, doc: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(128 + doc.len());
    out.extend_from_slice(&[0x02, 0x00]); // IPP version 2.0
    out.extend_from_slice(&0x0002u16.to_be_bytes()); // Print-Job
    out.extend_from_slice(&1u32.to_be_bytes()); // request-id = 1
    out.push(0x01); // operation-attributes-tag
    push_ipp_attr(&mut out, 0x47, "attributes-charset", "utf-8");
    push_ipp_attr(&mut out, 0x48, "attributes-natural-language", "en");
    push_ipp_attr(&mut out, 0x45, "printer-uri", printer_uri);
    push_ipp_attr(&mut out, 0x49, "document-format", mime);
    out.push(0x03); // end-of-attributes-tag
    out.extend_from_slice(doc);
    out
}

fn push_ipp_attr(out: &mut Vec<u8>, tag: u8, name: &str, val: &str) {
    out.push(tag);
    out.extend_from_slice(&(name.len() as u16).to_be_bytes());
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(&(val.len() as u16).to_be_bytes());
    out.extend_from_slice(val.as_bytes());
}

fn send_ipp_print_job(target: &str, mime: &str, doc: &[u8]) -> Result<(), String> {
    let host_port = if target.contains(':') {
        target.to_string()
    } else {
        format!("{}:631", target)
    };
    let uri = format!("ipp://{}/ipp/print", host_port);
    let body = build_ipp_print_job(&uri, mime, doc);
    let req = format!(
        "POST /ipp/print HTTP/1.1\r\nHost: {}\r\nContent-Type: application/ipp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        host_port,
        body.len()
    );
    let mut stream = TcpStream::connect(&host_port).map_err(|e| format!("{}: {}", host_port, e))?;
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    stream.write_all(&body).map_err(|e| e.to_string())?;
    let mut resp = Vec::new();
    let _ = stream.read_to_end(&mut resp);
    let status_line = String::from_utf8_lossy(&resp)
        .lines()
        .next()
        .unwrap_or("")
        .to_string();
    if status_line.contains("200") {
        println!("sent {} bytes to {} ({})", doc.len(), uri, status_line.trim());
        Ok(())
    } else {
        Err(format!("IPP print failed ({}): {}", uri, status_line.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_ipp_print_job_header() {
        let pkt = build_ipp_print_job("ipp://192.168.1.50:631/ipp/print", "application/pdf", b"%PDF-1.4");
        assert_eq!(&pkt[0..4], &[0x02, 0x00, 0x00, 0x02]);
        assert!(pkt.ends_with(b"%PDF-1.4"));
        let q = build_mdns_ptr_query("_ipp._tcp.local");
        assert!(q.windows(4).any(|w| w == b"_ipp"));
    }
}
