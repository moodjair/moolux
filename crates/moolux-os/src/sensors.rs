//! Hardware temperature & fan RPM monitor (`moolux sensors`).

use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct SensorReading {
    pub chip: String,
    pub label: String,
    pub value: f64,
    pub unit: &'static str,
}

pub fn collect_sensors() -> Vec<SensorReading> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir("/sys/class/hwmon") {
        let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            let chip = fs::read_to_string(dir.join("name"))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| "hwmon".to_string());
            for idx in 1..=16 {
                let tpath = dir.join(format!("temp{}_input", idx));
                if let Ok(raw) = fs::read_to_string(&tpath) {
                    if let Ok(mc) = raw.trim().parse::<f64>() {
                        let label = fs::read_to_string(dir.join(format!("temp{}_label", idx)))
                            .map(|s| s.trim().to_string())
                            .unwrap_or_else(|_| format!("temp{}", idx));
                        out.push(SensorReading {
                            chip: chip.clone(),
                            label,
                            value: mc / 1000.0,
                            unit: "°C",
                        });
                    }
                }
                let fpath = dir.join(format!("fan{}_input", idx));
                if let Ok(raw) = fs::read_to_string(&fpath) {
                    if let Ok(rpm) = raw.trim().parse::<f64>() {
                        out.push(SensorReading {
                            chip: chip.clone(),
                            label: format!("fan{}", idx),
                            value: rpm,
                            unit: "RPM",
                        });
                    }
                }
            }
        }
    }
    if out.is_empty() {
        if let Ok(rd) = fs::read_dir("/sys/class/thermal") {
            let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            dirs.sort();
            for dir in dirs {
                if !Path::new(&dir)
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with("thermal_zone"))
                    .unwrap_or(false)
                {
                    continue;
                }
                if let Ok(raw) = fs::read_to_string(dir.join("temp")) {
                    if let Ok(mc) = raw.trim().parse::<f64>() {
                        let kind = fs::read_to_string(dir.join("type"))
                            .map(|s| s.trim().to_string())
                            .unwrap_or_else(|_| "thermal".into());
                        out.push(SensorReading {
                            chip: "acpi".into(),
                            label: kind,
                            value: mc / 1000.0,
                            unit: "°C",
                        });
                    }
                }
            }
        }
    }
    out
}

pub fn run(args: &[String]) -> Result<(), String> {
    let json = args.iter().any(|a| a == "--json");
    let readings = collect_sensors();
    if json {
        let items: Vec<String> = readings
            .iter()
            .map(|r| {
                format!(
                    "{{\"chip\":\"{}\",\"label\":\"{}\",\"value\":{:.1},\"unit\":\"{}\"}}",
                    r.chip, r.label, r.value, r.unit
                )
            })
            .collect();
        println!("[{}]", items.join(","));
        return Ok(());
    }
    if readings.is_empty() {
        println!("No hardware sensors found in /sys/class/hwmon or /sys/class/thermal.");
    } else {
        for r in readings {
            println!("{:<14} {:<16} {:>6.1} {}", r.chip, r.label, r.value, r.unit);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_sensors_does_not_panic() {
        let _ = collect_sensors();
    }
}
