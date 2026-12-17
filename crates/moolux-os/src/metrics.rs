//! Pure-Rust Prometheus-compatible `/metrics` HTTP endpoint (`moolux metrics`).

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

pub fn run(args: &[String]) -> Result<(), String> {
    let mut port: u16 = 9100;
    let mut listen = String::from("127.0.0.1");
    let mut once = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--once" => once = true,
            "--listen" => {
                i += 1;
                listen = args.get(i).ok_or("--listen requires an address")?.clone();
            }
            "--port" | "-p" => {
                i += 1;
                port = args
                    .get(i)
                    .ok_or("--port requires a number")?
                    .parse()
                    .map_err(|_| "invalid port")?;
            }
            a => return Err(format!("unknown option '{}' (usage: moolux metrics [--listen 127.0.0.1] [--port 9100] | --once)", a)),
        }
        i += 1;
    }

    if once {
        print!("{}", collect_metrics());
        return Ok(());
    }

    let listener = TcpListener::bind((listen.as_str(), port)).map_err(|e| e.to_string())?;
    println!("moolux metrics listening on http://{}:{}/metrics", listen, port);
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let _ = handle_conn(stream);
        });
    }
    Ok(())
}

fn handle_conn(mut stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut req = String::new();
    let _ = reader.read_line(&mut req);
    let path = req.split_whitespace().nth(1).unwrap_or("/");
    if path == "/metrics" || path == "/" {
        let body = collect_metrics();
        let hdr = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; version=0.0.4; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(hdr.as_bytes())?;
        stream.write_all(body.as_bytes())
    } else {
        stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found")
    }
}

pub fn collect_metrics() -> String {
    let mut out = String::new();
    if let Ok(up) = fs::read_to_string("/proc/uptime") {
        if let Some(secs) = up.split_whitespace().next() {
            out.push_str("# TYPE moolux_uptime_seconds gauge\n");
            out.push_str(&format!("moolux_uptime_seconds {}\n", secs));
        }
    }
    if let Ok(load) = fs::read_to_string("/proc/loadavg") {
        let parts: Vec<&str> = load.split_whitespace().collect();
        if parts.len() >= 3 {
            out.push_str("# TYPE moolux_load1 gauge\n");
            out.push_str(&format!("moolux_load1 {}\n", parts[0]));
            out.push_str("# TYPE moolux_load5 gauge\n");
            out.push_str(&format!("moolux_load5 {}\n", parts[1]));
            out.push_str("# TYPE moolux_load15 gauge\n");
            out.push_str(&format!("moolux_load15 {}\n", parts[2]));
        }
    }
    if let Ok(mem) = fs::read_to_string("/proc/meminfo") {
        let (total, avail) = parse_meminfo(&mem);
        out.push_str("# TYPE moolux_memory_total_bytes gauge\n");
        out.push_str(&format!("moolux_memory_total_bytes {}\n", total));
        out.push_str("# TYPE moolux_memory_available_bytes gauge\n");
        out.push_str(&format!("moolux_memory_available_bytes {}\n", avail));
    }
    if let Ok(net) = fs::read_to_string("/proc/net/dev") {
        let stats = parse_net_dev(&net);
        if !stats.is_empty() {
            out.push_str("# TYPE moolux_net_receive_bytes_total counter\n");
            for (iface, rx, _) in &stats {
                out.push_str(&format!("moolux_net_receive_bytes_total{{iface=\"{}\"}} {}\n", iface, rx));
            }
            out.push_str("# TYPE moolux_net_transmit_bytes_total counter\n");
            for (iface, _, tx) in &stats {
                out.push_str(&format!("moolux_net_transmit_bytes_total{{iface=\"{}\"}} {}\n", iface, tx));
            }
        }
    }
    out
}

pub fn parse_meminfo(mem: &str) -> (u64, u64) {
    let mut total = 0u64;
    let mut avail = 0u64;
    for line in mem.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            if let Some(kb) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                total = kb * 1024;
            }
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            if let Some(kb) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                avail = kb * 1024;
            }
        }
    }
    (total, avail)
}

pub fn parse_net_dev(text: &str) -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim().to_string();
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() >= 9 {
            let rx = cols[0].parse().unwrap_or(0);
            let tx = cols[8].parse().unwrap_or(0);
            out.push((iface, rx, tx));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_meminfo_and_net_dev() {
        let mem = "MemTotal:       12143104 kB\nMemFree:        10679340 kB\nMemAvailable:   11285676 kB\n";
        assert_eq!(parse_meminfo(mem), (12143104 * 1024, 11285676 * 1024));

        let net = "Inter-|\n face | bytes\n  eth0: 12345 0 0 0 0 0 0 0 67890 0 0 0 0 0 0 0\n";
        assert_eq!(parse_net_dev(net), vec![("eth0".to_string(), 12345, 67890)]);
    }
}
