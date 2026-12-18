//! `sound`: the volume, and playing WAV files.

use moolux_sound::{choice, controls, daemon, enable_mic, keep_awake, mute_mic, play, record, set, volume, wav, RATE};

const USAGE: &str = "usage:
  sound volume            show it
  sound volume N|+N|-N    set it, in percent
  sound mute | unmute
  sound controls          every switch and level of the sound card
  sound mic               turn the microphone input on
  sound mic mute|unmute|toggle   shut or open the microphone (the key with the light)
  sound output [N|auto]   list where sound can go, or choose
  sound input [N|auto]    the same for the microphone
  sound play FILE.wav
  sound record FILE.wav [SECONDS]
                          from the headset's microphone, else the card's (5 s)
  sound daemon [SOCKET]   run the pure-Rust PCM mixer daemon (soundd)
  sound streams           list active streams on soundd
  sound app-volume ID N [mute|unmute]
                          set per-app stream volume on soundd
  sound test              a short tone";

/// The devices, numbered, the chosen one marked.
fn list(ports: &[choice::Port], chosen: Option<(u32, u32)>) {
    println!("{} auto", if chosen.is_none() { "*" } else { " " });
    for (i, p) in ports.iter().enumerate() {
        println!("{} {} {}", if chosen == Some((p.card, p.device)) { "*" } else { " " }, i + 1, p.name);
    }
}

fn number(which: &str) -> Result<Option<usize>, String> {
    if which == "auto" {
        return Ok(None);
    }
    which.parse().map(Some).map_err(|_| USAGE.into())
}

/// A soft half second at 440 Hz.
fn tone() -> Vec<i16> {
    (0..RATE / 2)
        .flat_map(|i| {
            let s = ((i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin() * 8000.0) as i16;
            [s, s]
        })
        .collect()
}

fn run(args: &[&str]) -> Result<(), String> {
    match args {
        ["volume"] => {
            let (level, muted) = volume()?;
            println!("{}%{}", level, if muted { " muted" } else { "" });
            Ok(())
        }
        ["volume", value] => {
            let number: i64 = value.parse().map_err(|_| USAGE)?;
            let level = if value.starts_with(['+', '-']) { volume()?.0.saturating_add(number) } else { number };
            set(Some(level.clamp(0, 100)), Some(true))
        }
        ["mute"] => set(None, Some(false)),
        ["unmute"] => set(None, Some(true)),
        ["controls"] => {
            controls().iter().for_each(|line| println!("{}", line));
            Ok(())
        }
        ["mic"] => {
            keep_awake();
            enable_mic()
        }
        ["mic", "mute"] | ["mic", "unmute"] | ["mic", "toggle"] => {
            let to = match args[1] {
                "mute" => Some(true),
                "unmute" => Some(false),
                _ => None,
            };
            println!("{}", if mute_mic(to)? { "muted" } else { "on" });
            Ok(())
        }
        ["output"] => Ok(list(&choice::outputs(), choice::output())),
        ["input"] => Ok(list(&choice::inputs(), choice::input())),
        ["output", which] => choice::set_output(number(which)?),
        ["input", which] => choice::set_input(number(which)?),
        ["play", file] => play(&wav::load(file)?),
        ["record", file, rest @ ..] if rest.len() <= 1 => {
            let seconds: u32 = rest.first().map_or(Ok(5), |s| s.parse()).map_err(|_| USAGE)?;
            // The card's input may be shut; without the right to change it, as it is.
            let _ = enable_mic();
            wav::save(file, &record(seconds.clamp(1, 600))?)
        }
        ["daemon", rest @ ..] if rest.len() <= 1 => daemon::run(rest.first().copied().unwrap_or(daemon::SOCKET)),
        ["streams"] => {
            print!("{}", daemon::ask(daemon::SOCKET, "list")?);
            Ok(())
        }
        ["app-volume", id, vol, rest @ ..] if rest.len() <= 1 => {
            let cmd = match rest.first().copied() {
                Some(m) => format!("set {} {} {}", id, vol, m),
                None => format!("set {} {}", id, vol),
            };
            print!("{}", daemon::ask(daemon::SOCKET, &cmd)?);
            Ok(())
        }
        ["test"] => play(&tone()),
        _ => Err(USAGE.into()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Err(e) = run(&args) {
        eprintln!("sound: {}", e);
        std::process::exit(1);
    }
}
