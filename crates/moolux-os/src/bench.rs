//! Pure-Rust system micro-benchmark suite (`moolux bench`).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Instant;

use sha2::{Digest, Sha256};

pub fn run(args: &[String]) -> Result<(), String> {
    let quick = args.iter().any(|a| a == "--quick");
    let buf_mb = if quick { 4 } else { 16 };
    let buf_bytes = buf_mb * 1024 * 1024;
    let src = vec![0xA5u8; buf_bytes];

    // 1. Syscall latency (getpid)
    let syscalls = if quick { 20_000 } else { 100_000 };
    let t0 = Instant::now();
    for _ in 0..syscalls {
        // SAFETY: getpid is always safe.
        unsafe { libc::getpid() };
    }
    let dt_sys = t0.elapsed();
    let ns_per_call = dt_sys.as_nanos() as f64 / syscalls as f64;
    println!("syscall getpid  : {:>7.1} ns/call ({} iters)", ns_per_call, syscalls);

    // 2. Memory copy bandwidth
    let mut dst = vec![0u8; buf_bytes];
    let rounds = 8;
    let t1 = Instant::now();
    for _ in 0..rounds {
        dst.copy_from_slice(&src);
        std::hint::black_box(dst[0]);
    }
    let dt_mem = t1.elapsed().as_secs_f64().max(1e-9);
    let mem_gbps = ((buf_bytes * rounds) as f64 / 1e9) / dt_mem;
    println!("memory memcpy   : {:>7.2} GB/s ({} x {} MiB)", mem_gbps, rounds, buf_mb);

    // 3. SHA-256 throughput
    let t2 = Instant::now();
    let mut h = Sha256::new();
    h.update(&src);
    let digest = h.finalize();
    std::hint::black_box(digest[0]);
    let dt_sha = t2.elapsed().as_secs_f64().max(1e-9);
    let sha_mbps = (buf_bytes as f64 / (1024.0 * 1024.0)) / dt_sha;
    println!("cpu sha256      : {:>7.1} MiB/s ({} MiB)", sha_mbps, buf_mb);

    // 4. Sequential disk write + fsync + read
    let tmp = bench_temp_path();
    let disk_mb = if quick { 2 } else { 8 };
    let disk_bytes = disk_mb * 1024 * 1024;
    let t3 = Instant::now();
    {
        let mut f = File::create(&tmp).map_err(|e| format!("{}: {}", tmp.display(), e))?;
        f.write_all(&src[..disk_bytes]).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    let dt_write = t3.elapsed().as_secs_f64().max(1e-9);
    let t4 = Instant::now();
    {
        let mut f = File::open(&tmp).map_err(|e| e.to_string())?;
        let mut read_buf = vec![0u8; disk_bytes];
        f.read_exact(&mut read_buf).map_err(|e| e.to_string())?;
        std::hint::black_box(read_buf[0]);
    }
    let dt_read = t4.elapsed().as_secs_f64().max(1e-9);
    let _ = fs::remove_file(&tmp);

    let w_mbps = (disk_bytes as f64 / (1024.0 * 1024.0)) / dt_write;
    let r_mbps = (disk_bytes as f64 / (1024.0 * 1024.0)) / dt_read;
    println!("disk seq write  : {:>7.1} MiB/s ({} MiB + fsync)", w_mbps, disk_mb);
    println!("disk seq read   : {:>7.1} MiB/s ({} MiB)", r_mbps, disk_mb);
    Ok(())
}

fn bench_temp_path() -> PathBuf {
    let dir = if std::path::Path::new("/data").is_dir() {
        PathBuf::from("/data")
    } else {
        std::env::temp_dir()
    };
    dir.join(format!(".moolux-bench-{}.tmp", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_bench_runs_and_cleans_up() {
        run(&["--quick".to_string()]).unwrap();
        assert!(!bench_temp_path().exists());
    }
}
