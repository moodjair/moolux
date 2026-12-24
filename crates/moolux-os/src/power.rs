//! Laptop suspend (`moolux suspend`) and ACPI/CPU power profiles (`moolux power`).

use std::fs;
use std::path::Path;

const PLATFORM_PROFILE: &str = "/sys/firmware/acpi/platform_profile";
const PLATFORM_CHOICES: &str = "/sys/firmware/acpi/platform_profile_choices";

pub fn suspend() -> Result<(), String> {
    if Path::new("/run/moolux.nosuspend").exists() {
        return Err("suspend inhibited by /run/moolux.nosuspend".into());
    }
    let avail = fs::read_to_string("/sys/power/state")
        .map_err(|e| format!("/sys/power/state: {}", e))?;
    let target = pick_sleep_state(&avail)
        .ok_or_else(|| format!("no supported sleep state in '{}'", avail.trim()))?;
    // SAFETY: sync takes no arguments and flushes dirty buffers before sleep.
    unsafe { libc::sync() };
    fs::write("/sys/power/state", format!("{}\n", target))
        .map_err(|e| format!("suspend ({}): {}", target, e))?;
    Ok(())
}

pub fn pick_sleep_state(avail: &str) -> Option<&'static str> {
    let tokens: Vec<&str> = avail.split_whitespace().collect();
    if tokens.contains(&"mem") {
        Some("mem")
    } else if tokens.contains(&"freeze") {
        Some("freeze")
    } else {
        None
    }
}

pub fn power_cli(args: &[String]) -> Result<(), String> {
    let Some(mode) = args.first().map(String::as_str) else {
        let profile = fs::read_to_string(PLATFORM_PROFILE)
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unavailable".into());
        let epp = fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unavailable".into());
        let gov = fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unavailable".into());
        println!("platform_profile : {}", profile);
        println!("cpu_epp          : {}", epp);
        let driver = fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unavailable".into());
        println!("cpu_governor     : {} ({})", gov, driver);
        if let Ok(choices) = fs::read_to_string(PLATFORM_CHOICES) {
            println!("choices          : {}", choices.trim());
        }
        return Ok(());
    };

    let (acpi_target, epp_target, gov_target) = map_power_profile(mode)?;
    let mut applied = false;

    if Path::new(PLATFORM_PROFILE).exists() {
        let choices = fs::read_to_string(PLATFORM_CHOICES).unwrap_or_default();
        let chosen = if choices.split_whitespace().any(|c| c == acpi_target) {
            acpi_target
        } else if acpi_target == "power-saver" && choices.split_whitespace().any(|c| c == "low-power") {
            "low-power"
        } else {
            acpi_target
        };
        if fs::write(PLATFORM_PROFILE, format!("{}\n", chosen)).is_ok() {
            applied = true;
        }
    }

    if let Ok(rd) = fs::read_dir("/sys/devices/system/cpu") {
        for entry in rd.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if !s.starts_with("cpu") || !s[3..].chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let epp_path = entry.path().join("cpufreq/energy_performance_preference");
            if epp_path.exists() && fs::write(&epp_path, format!("{}\n", epp_target)).is_ok() {
                applied = true;
            }
            let cpufreq = entry.path().join("cpufreq");
            let read = |name: &str| fs::read_to_string(cpufreq.join(name)).unwrap_or_default();
            let governor = pick_governor(gov_target, &read("scaling_available_governors"), read("scaling_driver").trim());
            if let Some(g) = governor {
                if fs::write(cpufreq.join("scaling_governor"), format!("{}\n", g)).is_ok() {
                    applied = true;
                }
            }
        }
    }

    if !applied {
        return Err("no ACPI platform_profile or cpufreq controls found on this hardware".into());
    }
    println!("power profile set to {}", mode);
    Ok(())
}

pub fn battery_cli(args: &[String]) -> Result<(), String> {
    if args.first().map(String::as_str) == Some("limit") {
        let pct_s = args.get(1).ok_or("usage: moolux battery limit <20..100>")?;
        let pct: u8 = pct_s
            .parse()
            .ok()
            .filter(|&v| (20..=100).contains(&v))
            .ok_or_else(|| format!("invalid battery limit '{}' (expected 20..100)", pct_s))?;
        let mut applied = false;
        if let Ok(rd) = fs::read_dir("/sys/class/power_supply") {
            for entry in rd.flatten() {
                if !entry.file_name().to_string_lossy().starts_with("BAT") {
                    continue;
                }
                let thresh = entry.path().join("charge_control_end_threshold");
                if thresh.exists() && fs::write(&thresh, format!("{}\n", pct)).is_ok() {
                    applied = true;
                }
            }
        }
        // IdeaPad conservation_mode fallback (1 = ~60-80%, 0 = 100%)
        if !applied {
            if let Ok(rd) = fs::read_dir("/sys/bus/platform/drivers/ideapad_acpi") {
                for entry in rd.flatten() {
                    let cm = entry.path().join("conservation_mode");
                    if cm.exists() {
                        let val = if pct <= 85 { "1\n" } else { "0\n" };
                        if fs::write(&cm, val).is_ok() {
                            applied = true;
                        }
                    }
                }
            }
        }
        if !applied {
            return Err("battery charge threshold is not supported on this hardware".into());
        }
        println!("battery charge limit set to {}%", pct);
        return Ok(());
    }

    let mut found = false;
    if let Ok(rd) = fs::read_dir("/sys/class/power_supply") {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("BAT") {
                continue;
            }
            found = true;
            let cap = fs::read_to_string(entry.path().join("capacity")).unwrap_or_else(|_| "?".into());
            let st = fs::read_to_string(entry.path().join("status")).unwrap_or_else(|_| "?".into());
            let lim = fs::read_to_string(entry.path().join("charge_control_end_threshold"))
                .unwrap_or_else(|_| "100".into());
            println!("{}: {}% ({}, limit {}%)", name, cap.trim(), st.trim(), lim.trim());
        }
    }
    if !found {
        println!("no battery detected");
    }
    Ok(())
}

pub fn kbd_backlight_cli(args: &[String]) -> Result<(), String> {
    let mut led_dir = None;
    if let Ok(rd) = fs::read_dir("/sys/class/leds") {
        for entry in rd.flatten() {
            if entry.file_name().to_string_lossy().contains("kbd_backlight") {
                led_dir = Some(entry.path());
                break;
            }
        }
    }
    let dir = led_dir.ok_or("no keyboard backlight found in /sys/class/leds")?;
    let max_b: u32 = fs::read_to_string(dir.join("max_brightness"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(2)
        .max(1);
    let Some(arg) = args.first().map(String::as_str) else {
        let cur: u32 = fs::read_to_string(dir.join("brightness"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        println!("keyboard backlight: {}% ({}/{})", cur * 100 / max_b, cur, max_b);
        return Ok(());
    };
    let pct: u32 = if arg == "off" {
        0
    } else {
        arg.parse::<u32>()
            .ok()
            .filter(|&v| v <= 100)
            .ok_or_else(|| format!("invalid level '{}' (expected 0..100 or off)", arg))?
    };
    let target = (pct * max_b + 50) / 100;
    fs::write(dir.join("brightness"), format!("{}\n", target))
        .map_err(|e| format!("kbd_backlight: {}", e))?;
    println!("keyboard backlight set to {}% ({}/{})", pct, target, max_b);
    Ok(())
}

pub fn privacy_cli(args: &[String]) -> Result<(), String> {
    let json = args.iter().any(|a| a == "--json");
    let mut mic_active = false;
    if let Ok(cards) = fs::read_dir("/proc/asound") {
        for card in cards.flatten() {
            if !card.file_name().to_string_lossy().starts_with("card") {
                continue;
            }
            if let Ok(subs) = fs::read_dir(card.path()) {
                for pcm in subs.flatten() {
                    let pname = pcm.file_name().to_string_lossy().into_owned();
                    if !(pname.starts_with("pcm") && pname.ends_with('c')) {
                        continue;
                    }
                    if let Ok(sub_dirs) = fs::read_dir(pcm.path()) {
                        for sub in sub_dirs.flatten() {
                            if let Ok(st) = fs::read_to_string(sub.path().join("status")) {
                                if st.contains("RUNNING") {
                                    mic_active = true;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut cameras = 0usize;
    if let Ok(rd) = fs::read_dir("/dev") {
        cameras = rd
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("video"))
            .count();
    }

    let mut rfkill = Vec::new();
    if let Ok(rd) = fs::read_dir("/sys/class/rfkill") {
        for entry in rd.flatten() {
            let p = entry.path();
            let kind = fs::read_to_string(p.join("type")).unwrap_or_default();
            let soft = fs::read_to_string(p.join("soft")).unwrap_or_default();
            let hard = fs::read_to_string(p.join("hard")).unwrap_or_default();
            rfkill.push((
                kind.trim().to_string(),
                soft.trim() == "1",
                hard.trim() == "1",
            ));
        }
    }

    if json {
        println!(
            "{{\"mic_active\":{},\"cameras\":{},\"rfkill_blocked\":{}}}",
            mic_active,
            cameras,
            rfkill.iter().any(|r| r.1 || r.2)
        );
    } else {
        println!("mic capture : {}", if mic_active { "ACTIVE" } else { "idle" });
        println!("cameras     : {} (/dev/video*)", cameras);
        for (kind, soft, hard) in &rfkill {
            println!("rfkill {:<9}: soft={} hard={}", kind, soft, hard);
        }
    }
    Ok(())
}

/// The governor for a profile among those this processor offers. `powersave` means "let the
/// hardware decide" only with intel_pstate in active mode; with any other driver it pins the
/// lowest frequency, so balanced and power-saver use a governor that scales there.
/// `wanted` is the third value of `map_power_profile`: "performance", "powersave" or "powersave-low".
pub fn pick_governor(wanted: &str, available: &str, driver: &str) -> Option<&'static str> {
    let offered: Vec<&str> = available.split_whitespace().collect();
    let first = |list: &[&'static str]| list.iter().copied().find(|g| offered.contains(g));
    match (wanted, driver) {
        ("performance", _) => first(&["performance"]),
        (_, "intel_pstate") => first(&["powersave"]),
        ("powersave-low", _) => first(&["conservative", "schedutil", "ondemand"]),
        _ => first(&["schedutil", "ondemand", "conservative"]),
    }
}

pub fn map_power_profile(mode: &str) -> Result<(&'static str, &'static str, &'static str), String> {
    match mode {
        "performance" | "perf" => Ok(("performance", "performance", "performance")),
        "balanced" | "balance" => Ok(("balanced", "balance_performance", "powersave")),
        "power-saver" | "powersave" | "low-power" => Ok(("low-power", "power", "powersave-low")),
        _ => Err(format!(
            "unknown power profile '{}' (expected: performance | balanced | power-saver)",
            mode
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_preferred_sleep_state() {
        assert_eq!(pick_sleep_state("freeze mem disk"), Some("mem"));
        assert_eq!(pick_sleep_state("freeze disk"), Some("freeze"));
        assert_eq!(pick_sleep_state("disk"), None);
    }

    #[test]
    fn maps_power_profiles() {
        assert_eq!(map_power_profile("performance").unwrap().1, "performance");
        assert_eq!(map_power_profile("balanced").unwrap().1, "balance_performance");
        assert_eq!(map_power_profile("power-saver").unwrap().1, "power");
        assert!(map_power_profile("turbo").is_err());
    }

    #[test]
    fn the_governor_scales_on_every_driver() {
        let gov = |mode: &str, available: &str, driver: &str| pick_governor(map_power_profile(mode).unwrap().2, available, driver);
        // intel_pstate, active: powersave is its dynamic governor.
        assert_eq!(gov("balanced", "performance powersave", "intel_pstate"), Some("powersave"));
        assert_eq!(gov("power-saver", "performance powersave", "intel_pstate"), Some("powersave"));
        assert_eq!(gov("performance", "performance powersave", "intel_pstate"), Some("performance"));
        // 7978: intel_cpufreq (passive) offers no powersave at all.
        let offered = "ondemand performance schedutil";
        assert_eq!(gov("balanced", offered, "intel_cpufreq"), Some("schedutil"));
        assert_eq!(gov("power-saver", offered, "intel_cpufreq"), Some("schedutil"));
        // acpi-cpufreq: never the governor that pins the lowest frequency.
        let all = "conservative ondemand userspace powersave performance schedutil";
        assert_eq!(gov("balanced", all, "acpi-cpufreq"), Some("schedutil"));
        assert_eq!(gov("power-saver", all, "acpi-cpufreq"), Some("conservative"));
        assert_eq!(gov("balanced", "powersave performance", "acpi-cpufreq"), None);
    }
}
