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
        println!("cpu_governor     : {}", gov);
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
            let gov_path = entry.path().join("cpufreq/scaling_governor");
            if gov_path.exists() && fs::write(&gov_path, format!("{}\n", gov_target)).is_ok() {
                applied = true;
            }
        }
    }

    if !applied {
        return Err("no ACPI platform_profile or cpufreq controls found on this hardware".into());
    }
    println!("power profile set to {}", mode);
    Ok(())
}

pub fn map_power_profile(mode: &str) -> Result<(&'static str, &'static str, &'static str), String> {
    match mode {
        "performance" | "perf" => Ok(("performance", "performance", "performance")),
        "balanced" | "balance" => Ok(("balanced", "balance_performance", "powersave")),
        "power-saver" | "powersave" | "low-power" => Ok(("low-power", "power", "powersave")),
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
}
