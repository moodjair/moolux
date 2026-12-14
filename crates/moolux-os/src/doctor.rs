//! System & hardware self-diagnostic command (`moolux doctor`).

use std::fs;
use std::path::Path;

pub fn run(_args: &[String]) -> Result<(), String> {
    let mut warns = 0usize;
    let mut fails = 0usize;

    let mut report = |level: &str, name: &str, detail: &str| {
        match level {
            "WARN" => warns += 1,
            "FAIL" => fails += 1,
            _ => {}
        }
        println!("[{:4}] {:<16} {}", level, name, detail);
    };

    // 1. Kernel & Architecture
    let rel = fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".into());
    report("OK", "kernel", &format!("{} ({})", rel, std::env::consts::ARCH));

    // 2. A/B Boot Slot
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let slot = parse_boot_slot(&cmdline).unwrap_or("live/unknown");
    report("OK", "boot-slot", slot);

    // 3. Persistent /data mount
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    if mounts.lines().any(|l| l.split_whitespace().nth(1) == Some("/data")) {
        report("OK", "storage /data", "mounted");
    } else {
        report("WARN", "storage /data", "not mounted (running ephemeral/live?)");
    }

    // 4. Memory & zram swap
    let mem = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let (total_b, avail_b) = crate::metrics::parse_meminfo(&mem);
    if total_b > 0 {
        let mib = |b: u64| b / (1024 * 1024);
        report(
            if avail_b < total_b / 10 { "WARN" } else { "OK" },
            "memory",
            &format!("{} MiB available / {} MiB total", mib(avail_b), mib(total_b)),
        );
    }
    let swaps = fs::read_to_string("/proc/swaps").unwrap_or_default();
    if swaps.lines().count() > 1 {
        report("OK", "swap", "active");
    } else {
        report("WARN", "swap", "no swap active");
    }

    // 5. Network & DNS
    let mut up_ifaces = Vec::new();
    if let Ok(rd) = fs::read_dir("/sys/class/net") {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "lo" {
                continue;
            }
            let state = fs::read_to_string(entry.path().join("operstate")).unwrap_or_default();
            if state.trim() == "up" {
                up_ifaces.push(name);
            }
        }
    }
    if up_ifaces.is_empty() {
        report("WARN", "network", "no link up");
    } else {
        report("OK", "network", &format!("up: {}", up_ifaces.join(", ")));
    }
    let resolv = fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    let dns: Vec<&str> = resolv
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver")?.split_whitespace().next())
        .collect();
    if dns.is_empty() {
        report("WARN", "dns", "no nameserver in /etc/resolv.conf");
    } else {
        report("OK", "dns", &dns.join(", "));
    }

    // 6. Core daemons
    let procs = running_comms();
    for svc in ["sshd", "svcd", "netctl"] {
        if procs.iter().any(|c| c == svc) {
            report("OK", svc, "running");
        } else {
            report("WARN", svc, "not running");
        }
    }
    if Path::new("/etc/wifi.conf").exists() && !procs.iter().any(|c| c == "wifi") {
        report("FAIL", "wifi", "/etc/wifi.conf exists but wifi daemon is down");
    }

    println!("\nSummary: {} warning(s), {} failure(s)", warns, fails);
    if fails > 0 {
        Err(format!("{} health check(s) failed", fails))
    } else {
        Ok(())
    }
}

pub fn parse_boot_slot(cmdline: &str) -> Option<&str> {
    cmdline
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("moolux.slot="))
}

fn running_comms() -> Vec<String> {
    let Ok(rd) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if let Ok(comm) = fs::read_to_string(entry.path().join("comm")) {
            out.push(comm.trim().to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_slot_from_cmdline() {
        assert_eq!(parse_boot_slot("quiet moolux.slot=a loglevel=3"), Some("a"));
        assert_eq!(parse_boot_slot("quiet loglevel=3"), None);
    }
}
