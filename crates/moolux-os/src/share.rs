//! Ephemeral LAN HTTP file-share server with pure-Rust QR code output (`moolux share`).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Component, Path, PathBuf};

pub fn run(args: &[String]) -> Result<(), String> {
    let mut port: u16 = 0;
    let mut receive = false;
    let mut target: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--receive" | "-r" => receive = true,
            "--port" | "-p" => {
                i += 1;
                port = args
                    .get(i)
                    .ok_or("--port requires a number")?
                    .parse()
                    .map_err(|_| "invalid port")?;
            }
            a if a.starts_with('-') => return Err(format!("unknown option '{}'", a)),
            a => target = Some(a.to_string()),
        }
        i += 1;
    }
    if receive {
        let dest_dir = target.unwrap_or_else(|| ".".to_string());
        return run_receive(port, &dest_dir);
    }
    let target = target.ok_or("usage: moolux share [--port PORT] [--receive] FILE_OR_DIR")?;
    let path = fs::canonicalize(&target).map_err(|e| format!("{}: {}", target, e))?;

    let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| e.to_string())?;
    let bound_port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let ip = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let url = if path.is_dir() {
        format!("http://{}:{}/", ip, bound_port)
    } else {
        format!("http://{}:{}/{}", ip, bound_port, file_name)
    };

    println!("Sharing: {}", path.display());
    println!("URL    : {}", url);
    if let Some(qr) = encode_qr_l(&url) {
        println!("{}", render_terminal_qr(&qr));
    }
    println!("Press Ctrl+C to stop sharing.");

    for stream in listener.incoming().flatten() {
        let p = path.clone();
        std::thread::spawn(move || {
            let _ = handle_client(stream, &p);
        });
    }
    Ok(())
}

fn detect_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:53").ok()?;
    Some(sock.local_addr().ok()?.ip().to_string())
}

fn safe_child(base: &Path, req_path: &str) -> Option<PathBuf> {
    let clean = req_path.split('?').next().unwrap_or("").trim_start_matches('/');
    let mut out = base.to_path_buf();
    for comp in Path::new(clean).components() {
        match comp {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

fn handle_client(mut stream: TcpStream, base: &Path) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line)? == 0 {
        return Ok(());
    }
    let req_path = req_line.split_whitespace().nth(1).unwrap_or("/");
    if base.is_file() {
        return send_file(&mut stream, base);
    }
    let Some(target) = safe_child(base, req_path) else {
        return stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nForbidden");
    };
    if target.is_dir() {
        let mut html = String::from("<html><body><h3>MooLux Wi-Fi Share</h3><ul>");
        if let Ok(rd) = fs::read_dir(&target) {
            let mut names: Vec<_> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            for n in names {
                let prefix = req_path.trim_end_matches('/');
                html.push_str(&format!("<li><a href=\"{}/{}\">{}</a></li>", prefix, n, n));
            }
        }
        html.push_str("</ul></body></html>");
        let hdr = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            html.len()
        );
        stream.write_all(hdr.as_bytes())?;
        stream.write_all(html.as_bytes())
    } else if target.is_file() {
        send_file(&mut stream, &target)
    } else {
        stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found")
    }
}

fn send_file(stream: &mut TcpStream, file: &Path) -> std::io::Result<()> {
    let data = fs::read(file)?;
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".to_string());
    let hdr = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"{}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        name,
        data.len()
    );
    stream.write_all(hdr.as_bytes())?;
    stream.write_all(&data)
}

fn run_receive(port: u16, dest_dir: &str) -> Result<(), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("{}: {}", dest_dir, e))?;
    let dest = fs::canonicalize(dest_dir).map_err(|e| format!("{}: {}", dest_dir, e))?;
    let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| e.to_string())?;
    let bound_port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let ip = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
    let url = format!("http://{}:{}/", ip, bound_port);

    println!("Receiving files into: {}", dest.display());
    println!("URL: {}", url);
    if let Some(qr) = encode_qr_l(&url) {
        println!("{}", render_terminal_qr(&qr));
    }
    println!("Press Ctrl+C to stop.");

    for stream in listener.incoming().flatten() {
        let d = dest.clone();
        std::thread::spawn(move || {
            let _ = handle_receive(stream, &d);
        });
    }
    Ok(())
}

fn handle_receive(mut stream: TcpStream, dest: &Path) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line)? == 0 {
        return Ok(());
    }
    let mut content_len = 0usize;
    let mut boundary = String::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
            break;
        }
        let lower = h.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            content_len = v.trim().parse().unwrap_or(0);
        } else if let Some(idx) = lower.find("boundary=") {
            boundary = h[idx + 9..].trim().trim_matches('"').to_string();
        }
    }

    if req_line.starts_with("POST ") && !boundary.is_empty() && content_len > 0 && content_len <= 512 * 1024 * 1024 {
        let mut body = vec![0u8; content_len];
        reader.read_exact(&mut body)?;
        let msg = match save_multipart(&body, &boundary, dest) {
            Ok(name) => format!("Uploaded: {}", name),
            Err(e) => format!("Upload failed: {}", e),
        };
        let html = format!("<html><body><h3>{}</h3><a href=\"/\">Send another</a></body></html>", msg);
        let hdr = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            html.len()
        );
        stream.write_all(hdr.as_bytes())?;
        return stream.write_all(html.as_bytes());
    }

    let page = "<html><body style=\"font-family:sans-serif;max-width:480px;margin:2rem auto\">\
        <h3>MooLux Wi-Fi Drop</h3>\
        <form method=\"POST\" action=\"/upload\" enctype=\"multipart/form-data\">\
        <input type=\"file\" name=\"file\" required><br><br>\
        <button type=\"submit\">Send to PC</button></form></body></html>";
    let hdr = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        page.len()
    );
    stream.write_all(hdr.as_bytes())?;
    stream.write_all(page.as_bytes())
}

pub fn save_multipart(body: &[u8], boundary: &str, dest: &Path) -> Result<String, String> {
    let marker = format!("--{}", boundary).into_bytes();
    let start = find_bytes(body, &marker).ok_or("missing multipart boundary")? + marker.len();
    let rest = &body[start..];
    let hdr_end = find_bytes(rest, b"\r\n\r\n").ok_or("missing part headers")?;
    let hdr_str = String::from_utf8_lossy(&rest[..hdr_end]);
    let raw_name = hdr_str
        .split("filename=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap_or("upload.bin");
    let safe_name = Path::new(raw_name)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "upload.bin".to_string());

    let data_start = hdr_end + 4;
    let end_marker = format!("\r\n--{}", boundary).into_bytes();
    let data_end = find_bytes(&rest[data_start..], &end_marker)
        .map(|off| data_start + off)
        .unwrap_or(rest.len());
    fs::write(dest.join(&safe_name), &rest[data_start..data_end]).map_err(|e| e.to_string())?;
    println!("Received: {}", safe_name);
    Ok(safe_name)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

// --- Pure-Rust QR Code Encoder (Versions 1..4, Byte mode, ECC Level L) ------------------

/// Encode `text` into a QR matrix (`true` = dark module) using ECC Level L.
pub fn encode_qr_l(text: &str) -> Option<Vec<Vec<bool>>> {
    let bytes = text.as_bytes();
    // (version, data_codewords, ec_codewords) for ECC Level L
    const PARAMS: &[(usize, usize, usize)] = &[
        (1, 19, 7),
        (2, 34, 10),
        (3, 55, 15),
        (4, 80, 20),
    ];
    let &(ver, data_cw, ec_cw) = PARAMS.iter().find(|&&(_, d, _)| bytes.len() + 2 <= d)?;
    let size = 17 + ver * 4;

    let mut bits = Vec::new();
    push_bits(&mut bits, 0b0100, 4); // Byte mode
    push_bits(&mut bits, bytes.len() as u32, 8);
    for &b in bytes {
        push_bits(&mut bits, b as u32, 8);
    }
    let max_bits = data_cw * 8;
    for _ in 0..4.min(max_bits - bits.len()) {
        bits.push(false);
    }
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut codewords = Vec::with_capacity(data_cw + ec_cw);
    for chunk in bits.chunks(8) {
        let mut v = 0u8;
        for &b in chunk {
            v = (v << 1) | (b as u8);
        }
        codewords.push(v);
    }
    let mut pad_toggle = true;
    while codewords.len() < data_cw {
        codewords.push(if pad_toggle { 0xEC } else { 0x11 });
        pad_toggle = !pad_toggle;
    }
    let ec = rs_encode(&codewords, ec_cw);
    codewords.extend(ec);

    let mut grid = vec![vec![false; size]; size];
    let mut fixed = vec![vec![false; size]; size];
    place_finder(&mut grid, &mut fixed, 0, 0);
    place_finder(&mut grid, &mut fixed, size - 7, 0);
    place_finder(&mut grid, &mut fixed, 0, size - 7);
    if ver >= 2 {
        let p = size - 9;
        for dr in 0..5 {
            for dc in 0..5 {
                let dark = dr == 0 || dr == 4 || dc == 0 || dc == 4 || (dr == 2 && dc == 2);
                grid[p + dr][p + dc] = dark;
                fixed[p + dr][p + dc] = true;
            }
        }
    }
    for i in 8..size - 8 {
        grid[6][i] = i % 2 == 0;
        fixed[6][i] = true;
        grid[i][6] = i % 2 == 0;
        fixed[i][6] = true;
    }
    grid[size - 8][8] = true;
    fixed[size - 8][8] = true;
    for i in 0..9 {
        if i != 6 {
            fixed[8][i] = true;
            fixed[i][8] = true;
        }
    }
    for i in (size - 8)..size {
        fixed[8][i] = true;
    }
    for i in (size - 7)..size {
        fixed[i][8] = true;
    }

    // Place data bits (zigzag right-to-left, skipping column 6)
    let mut bit_idx = 0usize;
    let total_bits = codewords.len() * 8;
    let mut col = size as isize - 1;
    let mut up = true;
    while col > 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..size {
            let r = if up { size - 1 - step } else { step };
            for dx in [0isize, -1] {
                let c = (col + dx) as usize;
                if !fixed[r][c] {
                    let bit = if bit_idx < total_bits {
                        (codewords[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1 == 1
                    } else {
                        false
                    };
                    bit_idx += 1;
                    // Mask pattern 0: (r + c) % 2 == 0
                    grid[r][c] = bit ^ ((r + c) % 2 == 0);
                }
            }
        }
        col -= 2;
        up = !up;
    }

    // Format info for ECC L (01) + Mask 0 (000) => 0x77C4
    let fmt: u16 = 0x77C4;
    let fbits = |i: usize| ((fmt >> i) & 1) == 1;
    let coords1 = [
        (8, 0), (8, 1), (8, 2), (8, 3), (8, 4), (8, 5), (8, 7), (8, 8),
        (7, 8), (5, 8), (4, 8), (3, 8), (2, 8), (1, 8), (0, 8),
    ];
    for (idx, &(r, c)) in coords1.iter().enumerate() {
        grid[r][c] = fbits(14 - idx);
    }
    for idx in 0..7 {
        grid[size - 1 - idx][8] = fbits(idx);
    }
    for idx in 0..8 {
        grid[8][size - 8 + idx] = fbits(7 + idx);
    }
    Some(grid)
}

pub fn render_terminal_qr(grid: &[Vec<bool>]) -> String {
    let n = grid.len();
    let pad = 2;
    let total = n + pad * 2;
    let get = |r: usize, c: usize| -> bool {
        if r < pad || c < pad || r >= pad + n || c >= pad + n {
            false
        } else {
            grid[r - pad][c - pad]
        }
    };
    let mut out = String::new();
    let mut r = 0;
    while r < total {
        for c in 0..total {
            let top = get(r, c);
            let bot = if r + 1 < total { get(r + 1, c) } else { false };
            out.push(match (top, bot) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push('\n');
        r += 2;
    }
    out
}

fn push_bits(out: &mut Vec<bool>, val: u32, len: usize) {
    for i in (0..len).rev() {
        out.push(((val >> i) & 1) == 1);
    }
}

fn place_finder(grid: &mut [Vec<bool>], fixed: &mut [Vec<bool>], r0: usize, c0: usize) {
    let size = grid.len();
    for dr in -1isize..=7 {
        for dc in -1isize..=7 {
            let r = r0 as isize + dr;
            let c = c0 as isize + dc;
            if r < 0 || c < 0 || r >= size as isize || c >= size as isize {
                continue;
            }
            let dark = dr >= 0
                && dr <= 6
                && dc >= 0
                && dc <= 6
                && (dr == 0 || dr == 6 || dc == 0 || dc == 6 || ((2..=4).contains(&dr) && (2..=4).contains(&dc)));
            grid[r as usize][c as usize] = dark;
            fixed[r as usize][c as usize] = true;
        }
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if b & 1 != 0 {
            p ^= a;
        }
        let hi = a & 0x80 != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    p
}

fn rs_encode(data: &[u8], ec_len: usize) -> Vec<u8> {
    let mut gen = vec![1u8];
    let mut alpha = 1u8;
    for _ in 0..ec_len {
        let mut next = vec![0u8; gen.len() + 1];
        for (i, &g) in gen.iter().enumerate() {
            next[i] ^= g;
            next[i + 1] ^= gf_mul(g, alpha);
        }
        gen = next;
        alpha = gf_mul(alpha, 2);
    }
    let mut rem = vec![0u8; ec_len];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[ec_len - 1] = 0;
        for i in 0..ec_len {
            rem[i] ^= gf_mul(gen[i + 1], factor);
        }
    }
    rem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_encodes_url_versions() {
        let m1 = encode_qr_l("http://10.0.0.1:8080/a").unwrap();
        assert_eq!(m1.len(), 25); // Version 2 (25x25)
        let rendered = render_terminal_qr(&m1);
        assert!(rendered.contains('█'));
    }

    #[test]
    fn safe_child_blocks_traversal() {
        let base = Path::new("/tmp/share");
        assert_eq!(safe_child(base, "/hello.txt"), Some(PathBuf::from("/tmp/share/hello.txt")));
        assert_eq!(safe_child(base, "/../../etc/passwd"), None);
    }

    #[test]
    fn multipart_upload_extracts_file() {
        let dir = std::env::temp_dir().join("moolux-test-upload");
        let _ = fs::create_dir_all(&dir);
        let body = b"--B123\r\nContent-Disposition: form-data; name=\"file\"; filename=\"../hi.txt\"\r\n\r\nhello!\r\n--B123--\r\n";
        let name = save_multipart(body, "B123", &dir).unwrap();
        assert_eq!(name, "hi.txt");
        assert_eq!(fs::read(dir.join("hi.txt")).unwrap(), b"hello!");
        let _ = fs::remove_dir_all(&dir);
    }
}
