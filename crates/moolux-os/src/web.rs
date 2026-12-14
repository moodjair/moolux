//! Lightweight pure-Rust HTTP admin dashboard (`moolux web [--port 8080]`).

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

pub fn run(args: &[String]) -> Result<(), String> {
    let mut port: u16 = 8080;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" | "-p" => {
                i += 1;
                port = args
                    .get(i)
                    .ok_or("--port requires a port")?
                    .parse()
                    .map_err(|_| "invalid port")?;
            }
            a => return Err(format!("unknown option '{}' (usage: moolux web [--port 8080])", a)),
        }
        i += 1;
    }

    let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| e.to_string())?;
    println!("MooLux Web Admin listening on http://0.0.0.0:{}/", port);
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let _ = handle_client(stream);
        });
    }
    Ok(())
}

fn handle_client(mut stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut req = String::new();
    if reader.read_line(&mut req)? == 0 {
        return Ok(());
    }
    let path = req.split_whitespace().nth(1).unwrap_or("/");
    let (ctype, body) = match path {
        "/metrics" => ("text/plain; version=0.0.4; charset=utf-8", crate::metrics::collect_metrics()),
        "/api/status" => ("application/json", render_json()),
        _ => ("text/html; charset=utf-8", render_html()),
    };
    let hdr = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        ctype,
        body.len()
    );
    stream.write_all(hdr.as_bytes())?;
    stream.write_all(body.as_bytes())
}

pub fn render_json() -> String {
    let up = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().map(String::from))
        .unwrap_or_else(|| "0".into());
    let mem = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let (total, avail) = crate::metrics::parse_meminfo(&mem);
    let sensors = crate::sensors::collect_sensors().len();
    format!(
        "{{\"uptime_s\":{},\"mem_total\":{},\"mem_avail\":{},\"sensors\":{}}}",
        up, total, avail, sensors
    )
}

pub fn render_html() -> String {
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_else(|_| "unknown".into());
    let up = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().map(String::from))
        .unwrap_or_else(|| "0".into());
    let load = fs::read_to_string("/proc/loadavg").unwrap_or_else(|_| "0 0 0".into());
    let mem = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let (total, avail) = crate::metrics::parse_meminfo(&mem);
    let sensors = crate::sensors::collect_sensors();
    let mut s_rows = String::new();
    for s in sensors {
        s_rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{:.1} {}</td></tr>",
            s.chip, s.label, s.value, s.unit
        ));
    }
    if s_rows.is_empty() {
        s_rows.push_str("<tr><td colspan=\"3\">No hardware sensors</td></tr>");
    }
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
        <title>MooLux OS Admin</title><style>body{{font-family:system-ui,sans-serif;max-width:760px;margin:2rem auto;padding:0 1rem;background:#111;color:#eee}}\
        table{{width:100%;border-collapse:collapse;margin:1rem 0}}td,th{{border-bottom:1px solid #333;padding:.5rem;text-align:left}}\
        a{{color:#7cc4ff}}</style></head><body><h1>MooLux OS Admin</h1>\
        <table><tr><th>Kernel</th><td>{}</td></tr>\
        <tr><th>Uptime</th><td>{} s</td></tr>\
        <tr><th>Load</th><td>{}</td></tr>\
        <tr><th>Memory</th><td>{} MiB free / {} MiB total</td></tr></table>\
        <h3>Hardware Sensors</h3><table>{}</table>\
        <p><a href=\"/api/status\">/api/status</a> | <a href=\"/metrics\">/metrics</a></p></body></html>",
        kernel.trim(),
        up,
        load.split_whitespace().take(3).collect::<Vec<_>>().join(" "),
        avail / (1024 * 1024),
        total / (1024 * 1024),
        s_rows
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_html_and_json_status() {
        assert!(render_html().contains("MooLux OS Admin"));
        assert!(render_json().contains("uptime_s"));
    }
}
