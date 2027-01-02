//! `moolux share`: hand a file or folder to a phone on the same network, or take files from
//! it, through an address with a secret in it (see the `moolux-share` crate).

use std::path::PathBuf;
use std::time::Duration;

use moolux_share::{qr, Mode, Progress, Share};

const USAGE: &str = "usage: moolux share [--port PORT] FILE_OR_DIR | --receive [DIR]";

pub fn run(args: &[String]) -> Result<(), String> {
    let (mut port, mut receive, mut target) = (0u16, false, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--receive" | "-r" => receive = true,
            "--port" | "-p" => port = it.next().ok_or("--port requires a number")?.parse().map_err(|_| "invalid port")?,
            a if a.starts_with('-') => return Err(format!("unknown option '{}'\n{}", a, USAGE)),
            a => target = Some(PathBuf::from(a)),
        }
    }
    let mode = if receive {
        Mode::Receive(target.unwrap_or_else(|| ".".into()))
    } else {
        Mode::Send(target.ok_or(USAGE)?)
    };
    let share = Share::start(mode.clone(), port, None)?;
    match &mode {
        Mode::Send(p) => println!("Sharing: {}", p.display()),
        Mode::Receive(p) => println!("Receiving files into: {}", p.display()),
    }
    println!("URL    : {}", share.url());
    if let Some(code) = qr::encode(share.url()) {
        println!("{}", qr::render_qr(&code));
    }
    println!("Only who has this address can use it. The transfer is not encrypted.");
    println!("Press Ctrl+C to stop.");
    let mut told = 0;
    while share.running() {
        std::thread::sleep(Duration::from_millis(300));
        let all = share.transfers();
        while let Some(t) = all.get(told).filter(|t| t.progress != Progress::Running) {
            let how = if t.progress == Progress::Done { "done" } else { "FAILED" };
            println!("{}: {} ({} bytes, {})", how, t.name.escape_debug(), t.bytes, t.peer);
            told += 1;
        }
    }
    Ok(())
}
