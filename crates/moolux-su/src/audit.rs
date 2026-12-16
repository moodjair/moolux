//! `/var/log/sudo.log`: who tried to become whom, with what, and how it went. One line per
//! try, written by the setuid program itself, so that the caller cannot leave it out.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

pub const LOG: &str = "/var/log/sudo.log";
/// A command line can hold a secret (a password given as an argument); only this much is kept.
const MAX_COMMAND: usize = 160;

/// "2026-12-16 07:08:09 UTC".
fn stamp(seconds: i64) -> String {
    let (days, rest) = (seconds.div_euclid(86400), seconds.rem_euclid(86400));
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{}-{:02}-{:02} {:02}:{:02}:{:02} UTC", y, m, d, rest / 3600, rest / 60 % 60, rest % 60)
}

/// One line of the log. Control characters become spaces, so that a command cannot add
/// lines of its own.
pub fn line(seconds: i64, user: &str, uid: u32, what: &str, outcome: &str) -> String {
    let mut text: String = what.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if text.chars().count() > MAX_COMMAND {
        text = text.chars().take(MAX_COMMAND).collect::<String>() + "...";
    }
    format!("{} {}({}) {}: {}\n", stamp(seconds), user, uid, outcome, text)
}

/// Add a line; a log that cannot be written is not a reason to refuse the command.
pub fn record(user: &str, uid: u32, what: &str, outcome: &str) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let text = line(now, user, uid, what, outcome);
    // No following of a link, and only root may read it: commands can name private things.
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(LOG) {
        let _ = f.write_all(text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_when_who_how_and_what() {
        // 2026-12-16 07:08:09 UTC
        assert_eq!(line(1_797_404_889, "budi", 1000, "apk add nginx", "ok"), "2026-12-16 07:08:09 UTC budi(1000) ok: apk add nginx\n");
        assert_eq!(stamp(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(stamp(951_782_400), "2000-02-29 00:00:00 UTC");
    }

    #[test]
    fn a_command_cannot_forge_lines_and_is_cut_short() {
        let l = line(0, "x", 1, "echo a\n2026-01-01 00:00:00 UTC root(0) ok: fake", "ok");
        assert_eq!(l.matches('\n').count(), 1);
        let long = line(0, "x", 1, &"a".repeat(1000), "ok");
        assert!(long.len() < 260 && long.contains("..."));
    }
}
