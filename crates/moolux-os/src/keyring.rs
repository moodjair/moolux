//! `moolux keyring`: the secrets of the logged-in user (Wi-Fi, SFTP and SMB passwords, tokens).
//! They are sealed with the login password; logging in at the desktop opens the keyring for the
//! session and logging out closes it (see `moolux-vault`'s `keyring` module).

use std::io::Read;

use moolux_vault::keyring as ring;

const USAGE: &str = "usage: moolux keyring status\n       moolux keyring list\n       moolux keyring get NAME\n       moolux keyring set NAME   (the secret is read from standard input)\n       moolux keyring rm NAME\n       moolux keyring init       (the login password is read from standard input)\n       moolux keyring unlock     (the same; for a text console login)\n       moolux keyring lock";

fn stdin_text() -> Result<String, String> {
    let mut text = String::new();
    std::io::stdin().take(1 << 20).read_to_string(&mut text).map_err(|e| e.to_string())?;
    Ok(text.trim_end_matches(['\n', '\r']).to_string())
}

pub fn run(args: &[String]) -> Result<(), String> {
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let home = moolux_users::all().into_iter().find(|u| u.uid == uid).map(|u| u.home).ok_or("this user has no account")?;
    let paths = ring::Paths::of(&home, uid);
    match args.first().map(String::as_str) {
        Some("status") => {
            println!("keyring : {}", if !ring::exists(&paths) { "none yet (it is made at the first login with a password)" } else if ring::is_unlocked(&paths) { "unlocked" } else { "locked" });
            Ok(())
        }
        Some("list") => {
            for name in ring::names(&paths)? {
                println!("{}", name);
            }
            Ok(())
        }
        Some("get") => {
            let name = args.get(1).ok_or(USAGE)?;
            println!("{}", ring::get(&paths, name)?.ok_or_else(|| format!("{}: not in the keyring", name))?);
            Ok(())
        }
        Some("set") => ring::set(&paths, args.get(1).ok_or(USAGE)?, &stdin_text()?, None),
        Some("rm") => {
            let name = args.get(1).ok_or(USAGE)?;
            ring::remove(&paths, name, None)?.then_some(()).ok_or_else(|| format!("{}: not in the keyring", name))
        }
        Some("init") => ring::create(&paths, &stdin_text()?, None),
        Some("unlock") => ring::unlock(&paths, &stdin_text()?, None),
        Some("lock") => {
            ring::lock(&paths);
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}
