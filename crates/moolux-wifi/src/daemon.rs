//! `wifi daemon`: connects to a saved network, renews keys and reconnects. Run by init
//! while /etc/wifi.conf exists.

use std::fs;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::nl80211::{self, Wireless};
use crate::patience::Past;
use crate::station;

pub const STATUS: &str = "/run/wifi.status";
pub const SIGNAL: &str = "/run/wifi.signal";
pub const RELOAD: &str = "/run/wifi.reload";
/// While this names a living process (the interactive tool trying a login), stay away.
pub const HOLD: &str = "/run/wifi.hold";

static LAST_STATUS: Mutex<(String, usize)> = Mutex::new((String::new(), 0));

fn write_signal(iface: &str, dbm: i32) {
    let temporary = format!("{}.new", SIGNAL);
    if fs::write(&temporary, format!("{} {}\n", iface, dbm)).is_ok() {
        let _ = fs::rename(temporary, SIGNAL);
    }
}

/// Written atomically so that a reader never sees half a line, with repeated-message rate limiting.
fn status(text: &str) {
    let temporary = format!("{}.new", STATUS);
    if fs::write(&temporary, format!("{}\n", text)).is_ok() {
        let _ = fs::rename(temporary, STATUS);
    }
    let up = fs::read_to_string("/proc/uptime").ok().and_then(|u| u.split('.').next()?.parse::<u64>().ok()).unwrap_or(0);
    if let Ok(mut guard) = LAST_STATUS.lock() {
        if guard.0 == text {
            guard.1 += 1;
            if guard.1 % 50 == 0 {
                println!("[wifi +{}s] (previous message repeated {} times)", up, guard.1);
                guard.1 = 0;
            }
            return;
        }
        if guard.1 > 0 {
            println!("[wifi +{}s] (previous message repeated {} times)", up, guard.1);
        }
        guard.0 = text.to_string();
        guard.1 = 0;
    }
    println!("[wifi +{}s] {}", up, text);
}

/// How often the router is asked; more often until it has answered, and when it does not.
const CHECK_EVERY: Duration = Duration::from_secs(15);
const CHECK_SOON: Duration = Duration::from_secs(5);

fn held() -> bool {
    fs::read_to_string(HOLD)
        .is_ok_and(|pid| fs::metadata(format!("/proc/{}", pid.trim())).is_ok())
}

/// Set by SIGTERM, which init sends everyone before a reboot.
static STOPPING: AtomicBool = AtomicBool::new(false);

extern "C" fn stop(_: libc::c_int) {
    STOPPING.store(true, Ordering::Relaxed);
}

fn reload_requested() -> bool {
    STOPPING.load(Ordering::Relaxed) || fs::metadata(RELOAD).is_ok() || held()
}

fn pause(time: Duration) {
    let end = Instant::now() + time;
    while Instant::now() < end && !reload_requested() {
        thread::sleep(Duration::from_millis(200));
    }
}

/// DHCP runs beside us, so that key renewals are still answered meanwhile.
fn dhcp(interface: &str) -> Option<Child> {
    Command::new("/bin/netctl")
        .args(["dhclient", interface])
        .spawn()
        .map_err(|e| println!("[wifi] cannot run dhclient: {}", e))
        .ok()
}

/// One attempt: connect to the best access point of the saved networks and stay until it
/// drops. Returns how long to wait before the next attempt. `past` knows which access points
/// failed lately: others come first.
fn session(config: &Config, wifi: &mut Wireless, past: &mut Past) -> Result<Duration, String> {
    let found = wifi.scan_all(config.profiles.first().map(|p| p.ssid.as_str()))?;
    let in_range: Vec<_> = found
        .iter()
        .filter_map(|n| {
            let place = config.profiles.iter().position(|p| n.ssid == p.ssid && station::suits(p, n.security))?;
            Some((place, n))
        })
        .collect();
    let offers: Vec<_> = in_range.iter().map(|(place, n)| (*place, n.signal, n.bssid)).collect();
    let Some((place, network)) = past.choose(&offers).map(|i| in_range[i]) else {
        status("no saved network in range");
        return Ok(Duration::from_secs(5));
    };
    let profile = &config.profiles[place];
    status(&format!("connecting to {}", network.ssid));
    // For finding out later which of several was the trouble.
    let same = in_range.iter().filter(|(_, n)| n.ssid == network.ssid).count();
    println!("[wifi] access point {} ({} dBm, {} MHz), {} of this network in range", ap_name(&network.bssid), network.signal, network.frequency, same);
    let mut link = station::connect(wifi, network, profile).map_err(|f| {
        // Another access point will not know a wrong password better.
        if !is_rejected(&f.message) && !station::stale(&f.message) {
            past.failed(network.bssid);
        }
        format!("{}: {}", network.ssid, f.message)
    })?;
    let connected = format!("connected to {} on {}", network.ssid, wifi.name);
    write_signal(&wifi.name, network.signal);
    let mut client = dhcp(&wifi.name);
    let mut started = Instant::now();
    let mut addressed = false;
    let mut reported = false;
    let mut next = Duration::from_secs(5);
    let linked = Instant::now();
    let mut heard = Instant::now();
    let mut checked = Instant::now();
    let mut silent = false;
    let mut proven = false;
    let mut asked = Vec::new();
    while !reload_requested() {
        // Connected is not enough: the router must answer (it may have dropped us silently,
        // or the network may give no address).
        if checked.elapsed() >= if silent || !proven { CHECK_SOON } else { CHECK_EVERY } {
            checked = Instant::now();
            if let Some(dbm) = wifi.station_signal() {
                write_signal(&wifi.name, dbm);
            }
            // Asked at the last check: answered by now, or the router is gone.
            // An address may also be set by hand (netctl set-ip): a route through us shows it.
            let routes = fs::read_to_string("/proc/net/route").unwrap_or_default();
            let has_address = addressed || routes.lines().skip(1).any(|l| l.split_whitespace().next() == Some(wifi.name.as_str()));
            let answered = asked.is_empty() || asked.iter().any(|g| crate::gateway::known(*g));
            asked = if has_address { crate::gateway::poke(Some(&wifi.name)) } else { Vec::new() };
            if has_address && answered {
                if silent {
                    status(&connected);
                    silent = false;
                }
                heard = Instant::now();
                // Nobody to ask (no default route) is no proof, but no silence either.
                proven |= !asked.is_empty();
                past.works(linked.elapsed());
            } else if has_address && !silent {
                status(&format!("{}, but the router does not answer", connected));
                silent = true;
            }
            let limit = past.limit(has_address);
            if heard.elapsed() >= limit {
                let why = if has_address { "the router does not answer" } else { "no IP address" };
                status(&format!("{} on {} for {} s; connecting again", why, network.ssid, limit.as_secs()));
                past.gave_up(link.bssid);
                next = Duration::from_secs(1);
                break;
            }
        }
        // Thrown off (or out of range): say so, and try again soon.
        if let Err(e) = link.poll(wifi, Duration::from_millis(300)) {
            status(&format!("lost {}: {}", network.ssid, e));
            next = Duration::from_secs(1);
            break;
        }
        if let Some(result) = client.as_mut().and_then(|c| c.try_wait().transpose()) {
            client = None;
            addressed = result.is_ok_and(|s| s.success());
            if addressed {
                status(&connected);
                thread::spawn(crate::portal::update_portal_state);
            } else if !reported {
                status(&format!("{}, no IP address yet", connected));
                reported = true;
            }
        }
        if !addressed && client.is_none() && started.elapsed() > Duration::from_secs(30) {
            client = dhcp(&wifi.name);
            started = Instant::now();
        }
    }
    if let Some(mut c) = client {
        let _ = c.kill();
        let _ = c.wait();
    }
    wifi.disconnect();
    let _ = fs::remove_file(SIGNAL);
    crate::portal::clear();
    Ok(next)
}

pub fn run() -> Result<(), String> {
    let mut last_error = String::new();
    let mut repeats = 0u32;
    let mut past = Past::default();
    // Leave the network before going down: an access point that still thinks we are there
    // can turn the next boot away for minutes.
    // SAFETY: the handler only stores to an atomic.
    unsafe { libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t) };
    loop {
        if STOPPING.load(Ordering::Relaxed) {
            return Ok(());
        }
        while held() {
            thread::sleep(Duration::from_millis(300));
        }
        // A reload is someone's choice (`wifi prefer`, a new login): the first network
        // must then be tried even if it was silent before.
        if fs::remove_file(RELOAD).is_ok() {
            past = Past::default();
        }
        // A broken file is reported, not fatal: init would only start us again.
        let config = match Config::load() {
            Ok(c) => c,
            Err(e) => {
                status(&format!("failed: {}", e));
                pause(Duration::from_secs(10));
                continue;
            }
        };
        if config.profiles.is_empty() {
            status("no saved network (run: wifi)");
            pause(Duration::from_secs(3600));
            continue;
        }
        if crate::usbmode::eject(crate::usbmode::DRIVER_CD) {
            pause(Duration::from_secs(8));
        }
        let name = config.interface.clone().or_else(|| nl80211::interfaces().into_iter().next());
        let Some(name) = name else {
            status("no wireless adapter");
            pause(Duration::from_secs(3));
            continue;
        };
        let result = Wireless::open(&name).and_then(|mut wifi| {
            if let Some(c) = &config.country {
                wifi.set_country(c);
            }
            session(&config, &mut wifi, &mut past)
        });
        match result {
            Ok(wait) => {
                last_error.clear();
                pause(wait);
            }
            Err(e) => {
                status(&format!("failed: {}", e));
                // Never hammer a server with a rejected password: accounts get locked.
                let rejected = is_rejected(&e);
                repeats = if e == last_error { repeats + 1 } else { 0 };
                let wait = retry_wait(rejected, &e, repeats);
                last_error = e;
                pause(Duration::from_secs(wait));
            }
        }
    }
}

fn ap_name(bssid: &[u8; 6]) -> String {
    bssid.map(|b| format!("{:02x}", b)).join(":")
}

/// True only for genuine authentication rejections — not AP timeouts whose hint mentions password.
fn is_rejected(error: &str) -> bool {
    !error.contains("no answer from the access point")
        && (error.contains("wrong password") || error.contains("wrong user name"))
}

/// Seconds to wait after a failure that has now come `repeats` times in a row after the first.
fn retry_wait(rejected: bool, error: &str, repeats: u32) -> u64 {
    match repeats {
        _ if rejected => 3600,
        0 => 5,
        // Just after boot the card may not yet allow sending on the access point's channel,
        // and says so as ENOENT or EINVAL: that passes within seconds, not a minute.
        1..=8 if crate::station::stale(error) => 5,
        _ => 60,
    }
}


#[cfg(test)]
mod retry_tests {
    use super::{is_rejected, retry_wait};

    #[test]
    fn a_channel_not_yet_allowed_is_retried_soon() {
        let e = "net: authenticate: Invalid argument (os error 22)";
        assert_eq!((retry_wait(false, e, 0), retry_wait(false, e, 3), retry_wait(false, e, 9)), (5, 5, 60));
        assert_eq!(retry_wait(false, "net: no answer", 1), 60);
        assert_eq!(retry_wait(true, e, 0), 3600);
    }

    #[test]
    fn timeout_is_not_treated_as_wrong_password_rejection() {
        let timeout = "terbatas: no answer from the access point (weak signal, or wrong password)";
        assert!(!is_rejected(timeout));
        assert_eq!(retry_wait(is_rejected(timeout), timeout, 0), 5);
        assert!(is_rejected("terbatas: wrong password (the access point ended the handshake)"));
        assert!(is_rejected("corp: wrong user name or password"));
    }
}
