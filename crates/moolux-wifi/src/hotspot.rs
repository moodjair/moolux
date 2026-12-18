//! Wi-Fi Hotspot (AP) configuration and helper utilities.
//!
//! Stores hotspot settings in `/etc/wifi-hotspot.conf` (root-only when written) and
//! renders a minimal `hostapd`-compatible configuration for bringing up an access point.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

pub const PATH: &str = "/etc/wifi-hotspot.conf";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotspotConfig {
    pub enabled: bool,
    pub ssid: String,
    pub passphrase: String,
    pub channel: u8,
    pub interface: Option<String>,
    pub country: Option<String>,
}

impl Default for HotspotConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            ssid: "MooLux-Hotspot".to_string(),
            passphrase: String::new(),
            channel: 6,
            interface: None,
            country: None,
        }
    }
}

impl HotspotConfig {
    /// Validate SSID, passphrase (open or WPA2 8..=63 ASCII bytes), and 2.4/5 GHz channel.
    pub fn validate(&self) -> Result<(), String> {
        if self.ssid.is_empty() || self.ssid.len() > 32 {
            return Err("SSID must be between 1 and 32 bytes".into());
        }
        if !self.passphrase.is_empty() {
            let len = self.passphrase.len();
            if !(8..=63).contains(&len) || !self.passphrase.is_ascii() {
                return Err("passphrase must be empty (open) or 8..=63 ASCII characters".into());
            }
        }
        let valid_2g = (1..=13).contains(&self.channel);
        let valid_5g = [36, 40, 44, 48, 149, 153, 157, 161, 165].contains(&self.channel);
        if !valid_2g && !valid_5g {
            return Err(format!("unsupported channel {}", self.channel));
        }
        Ok(())
    }

    /// Serialize to key=value format for `/etc/wifi-hotspot.conf`.
    pub fn to_conf(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("enabled={}\n", if self.enabled { "yes" } else { "no" }));
        out.push_str(&format!("ssid={}\n", self.ssid));
        if !self.passphrase.is_empty() {
            out.push_str(&format!("passphrase={}\n", self.passphrase));
        }
        out.push_str(&format!("channel={}\n", self.channel));
        if let Some(ref iface) = self.interface {
            out.push_str(&format!("interface={}\n", iface));
        }
        if let Some(ref cc) = self.country {
            out.push_str(&format!("country={}\n", cc));
        }
        out
    }

    /// Parse key=value format from `/etc/wifi-hotspot.conf`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut cfg = Self::default();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, val)) = line.split_once('=') else {
                return Err(format!("invalid line in hotspot config: {}", line));
            };
            let (key, val) = (key.trim(), val.trim());
            match key {
                "enabled" => cfg.enabled = matches!(val, "1" | "yes" | "true" | "on"),
                "ssid" => cfg.ssid = val.to_string(),
                "passphrase" => cfg.passphrase = val.to_string(),
                "channel" => {
                    cfg.channel = val
                        .parse()
                        .map_err(|_| format!("invalid channel value: {}", val))?;
                }
                "interface" => {
                    cfg.interface = if val.is_empty() { None } else { Some(val.to_string()) };
                }
                "country" => {
                    cfg.country = if val.is_empty() { None } else { Some(val.to_string()) };
                }
                _ => {}
            }
        }
        cfg.validate()?;
        Ok(cfg)
    }

    /// Load hotspot config from [`PATH`], returning defaults if the file does not exist.
    pub fn load() -> Result<Self, String> {
        match fs::read_to_string(PATH) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {}", PATH, e)),
        }
    }

    /// Save hotspot config to [`PATH`] with mode `0600`.
    pub fn save(&self) -> Result<(), String> {
        self.validate()?;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(PATH)
            .map_err(|e| format!("{}: {}", PATH, e))?;
        file.write_all(self.to_conf().as_bytes())
            .map_err(|e| format!("{}: {}", PATH, e))
    }

    /// Render a minimal `hostapd.conf` snippet for the configured AP interface.
    pub fn to_hostapd_conf(&self, iface: &str) -> Result<String, String> {
        self.validate()?;
        let hw_mode = if self.channel > 14 { "a" } else { "g" };
        let mut out = String::new();
        out.push_str(&format!("interface={}\n", iface));
        out.push_str("driver=nl80211\n");
        out.push_str(&format!("ssid={}\n", self.ssid));
        out.push_str(&format!("hw_mode={}\n", hw_mode));
        out.push_str(&format!("channel={}\n", self.channel));
        if let Some(ref cc) = self.country {
            out.push_str(&format!("country_code={}\n", cc));
            out.push_str("ieee80211d=1\n");
        }
        out.push_str("ignore_broadcast_ssid=0\n");
        if self.passphrase.is_empty() {
            out.push_str("auth_algs=1\n");
        } else {
            out.push_str("wpa=2\n");
            out.push_str(&format!("wpa_passphrase={}\n", self.passphrase));
            out.push_str("wpa_key_mgmt=WPA-PSK\n");
            out.push_str("rsn_pairwise=CCMP\n");
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_hostapd_wpa2() {
        let cfg = HotspotConfig {
            enabled: true,
            ssid: "MooLux-AP".into(),
            passphrase: "supersecretpassword".into(),
            channel: 36,
            interface: Some("wlan0".into()),
            country: Some("ID".into()),
        };
        let conf = cfg.to_conf();
        let parsed = HotspotConfig::parse(&conf).unwrap();
        assert_eq!(parsed, cfg);

        let hostapd = parsed.to_hostapd_conf("wlan0").unwrap();
        assert!(hostapd.contains("hw_mode=a\n"));
        assert!(hostapd.contains("wpa=2\n"));
        assert!(hostapd.contains("country_code=ID\n"));
    }

    #[test]
    fn validates_ssid_passphrase_and_channel() {
        let mut cfg = HotspotConfig::default();
        cfg.ssid = String::new();
        assert!(cfg.validate().is_err());

        cfg.ssid = "TestAP".into();
        cfg.passphrase = "short".into();
        assert!(cfg.validate().is_err());

        cfg.passphrase = String::new();
        cfg.channel = 14;
        assert!(cfg.validate().is_err());

        cfg.channel = 11;
        assert!(cfg.validate().is_ok());
    }
}
