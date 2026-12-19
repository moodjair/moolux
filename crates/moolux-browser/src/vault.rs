//! The browser's password vault: one file in the profile, sealed with a master password
//! (`moolux-vault`: Argon2 and an authenticated cipher). The master password is asked for
//! once per run and kept in memory only while the vault is unlocked.

use std::cell::RefCell;
use std::fs;
use std::path::Path;

use crate::privacy::{self, Credential};

const FILE: &str = "/profile/passwords.vault";
const MAX: usize = 2000;
pub const MIN_MASTER: usize = 8;

struct Open {
    master: String,
    entries: Vec<Credential>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// A private window has no profile and so no vault.
pub fn available() -> bool {
    Path::new("/profile").is_dir() && !crate::library::is_private()
}

pub fn exists() -> bool {
    Path::new(FILE).is_file()
}

pub fn is_unlocked() -> bool {
    OPEN.with(|o| o.borrow().is_some())
}

pub fn lock() {
    OPEN.with(|o| *o.borrow_mut() = None);
}

fn save(open: &Open) -> Result<(), String> {
    privacy::save_vault_file(Path::new(FILE), &open.entries, &open.master)
}

/// A new vault with this master password (never over an existing one).
pub fn create(master: &str) -> Result<(), String> {
    if !available() {
        return Err("no vault in a private window".into());
    }
    if exists() {
        return Err("there is a vault already".into());
    }
    if master.chars().count() < MIN_MASTER {
        return Err(format!("the master password needs {} characters at least", MIN_MASTER));
    }
    let open = Open { master: master.to_string(), entries: Vec::new() };
    save(&open)?;
    OPEN.with(|o| *o.borrow_mut() = Some(open));
    Ok(())
}

pub fn unlock(master: &str) -> Result<(), String> {
    let sealed = fs::read(FILE).map_err(|e| e.to_string())?;
    let entries = privacy::open_vault(&sealed, master)?;
    OPEN.with(|o| *o.borrow_mut() = Some(Open { master: master.to_string(), entries }));
    Ok(())
}

pub fn entries() -> Vec<Credential> {
    OPEN.with(|o| o.borrow().as_ref().map(|v| v.entries.clone()).unwrap_or_default())
}

/// Whether a field can be kept in the vault's file (one line, tab separated).
fn plain(text: &str) -> bool {
    !text.contains(['\t', '\n', '\r'])
}

/// Add (or replace the password of) one login; the file is written at once.
pub fn add(origin: &str, username: &str, password: &str) -> Result<(), String> {
    let origin = origin_of(origin).ok_or("the site must be an http or https address")?;
    if !plain(username) || !plain(password) || password.is_empty() {
        return Err("the user name or password cannot be kept (empty, or with a tab or a new line)".into());
    }
    OPEN.with(|o| {
        let mut o = o.borrow_mut();
        let v = o.as_mut().ok_or("the vault is locked")?;
        let full = v.entries.len() >= MAX;
        match v.entries.iter_mut().find(|c| c.origin == origin && c.username == username) {
            Some(c) => c.password = password.to_string(),
            None if full => return Err("the vault is full".to_string()),
            None => v.entries.push(Credential { origin, username: username.to_string(), password: password.to_string() }),
        }
        save(v)
    })
}

pub fn remove(origin: &str, username: &str) -> Result<(), String> {
    OPEN.with(|o| {
        let mut o = o.borrow_mut();
        let v = o.as_mut().ok_or("the vault is locked")?;
        v.entries.retain(|c| !(c.origin == origin && c.username == username));
        save(v)
    })
}

/// Take in a passwords CSV as Chrome and Firefox export it; how many were new.
pub fn import_csv(text: &str) -> Result<usize, String> {
    let found = privacy::import_passwords_csv(text);
    OPEN.with(|o| {
        let mut o = o.borrow_mut();
        let v = o.as_mut().ok_or("the vault is locked")?;
        let before = v.entries.len();
        for c in found {
            let (Some(origin), true, true) = (origin_of(&c.origin), plain(&c.username) && plain(&c.password), !c.password.is_empty()) else { continue };
            if v.entries.len() < MAX && !v.entries.iter().any(|e| e.origin == origin && e.username == c.username) {
                v.entries.push(Credential { origin, ..c });
            }
        }
        let added = v.entries.len() - before;
        if added > 0 {
            save(v)?;
        }
        Ok(added)
    })
}

/// Take in the passwords files (`*passwords*.csv`, as the other browsers export them) lying
/// in Downloads; the answer is for the passwords page. The files stay: they hold plain text
/// passwords, and the page says to delete them.
pub fn import_downloads() -> String {
    let (mut files, mut added) = (0, 0);
    for (name, size) in crate::library::downloaded() {
        let lower = name.to_ascii_lowercase();
        if !(lower.contains("password") && lower.ends_with(".csv")) || size > 8 << 20 {
            continue;
        }
        if let Ok(text) = fs::read_to_string(format!("/downloads/{}", name)) {
            files += 1;
            match import_csv(&text) {
                Ok(n) => added += n,
                Err(e) => return e,
            }
        }
    }
    if files == 0 {
        "No passwords file (a .csv with \"password\" in its name) in Downloads.".into()
    } else {
        format!("{} password(s) added from {} file(s). Delete the file{}: it holds the passwords as plain text.", added, files, if files == 1 { "" } else { "s" })
    }
}

const BUNDLE: &str = "/downloads/moolux-sync.moosync";

/// Bookmarks (and the logins, when the vault is unlocked) into one sealed file in Downloads,
/// to carry to another machine (a USB stick, the LAN, SFTP). `pass` seals it.
pub fn export_sync(pass: &str) -> Result<String, String> {
    if pass.chars().count() < MIN_MASTER {
        return Err(format!("the passphrase needs {} characters at least", MIN_MASTER));
    }
    let creds = entries();
    let bytes = privacy::export_sync_bundle(&crate::library::bookmarks(), &creds, pass)?;
    // Beside and renamed, like the vault: an old bundle is replaced whole or not at all.
    let new = format!("{}.new", BUNDLE);
    fs::write(&new, &bytes).and_then(|()| fs::rename(&new, BUNDLE)).map_err(|e| e.to_string())?;
    Ok(format!("Saved {} as {} bookmark(s) and {} login(s). Move it to the other machine and import it there with the same passphrase.", BUNDLE, crate::library::bookmarks().len(), creds.len()))
}

/// The newest `*.moosync` in Downloads, opened with `pass`: new bookmarks are added, and new
/// logins too when the vault is unlocked.
pub fn import_sync(pass: &str) -> Result<String, String> {
    let name = crate::library::downloaded().into_iter().find(|(n, size)| n.to_ascii_lowercase().ends_with(".moosync") && *size < 16 << 20).ok_or("no .moosync file in Downloads")?.0;
    let blob = fs::read(format!("/downloads/{}", name)).map_err(|e| e.to_string())?;
    let (marks, creds) = privacy::import_sync_bundle(&blob, pass)?;
    let marks = crate::library::merge_bookmarks(marks);
    let mut text = format!("{}: {} new bookmark(s)", name, marks);
    if is_unlocked() {
        let mut added = 0;
        for c in creds {
            let known = entries().iter().any(|e| e.origin == c.origin && e.username == c.username);
            if !known && add(&c.origin, &c.username, &c.password).is_ok() {
                added += 1;
            }
        }
        text += &format!(", {} new login(s).", added);
    } else {
        text += ". The vault is locked, so its logins were not taken in: unlock it and import again.";
    }
    Ok(text)
}

/// `scheme://host[:port]` of an http(s) address, lower case; the vault keys logins by it.
pub fn origin_of(address: &str) -> Option<String> {
    let url = url::Url::parse(address).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    Some(match url.port() {
        Some(p) => format!("{}://{}:{}", url.scheme(), host, p),
        None => format!("{}://{}", url.scheme(), host),
    })
}

/// The saved logins for a page: the same origin.
pub fn matching(address: &str) -> Vec<Credential> {
    let Some(origin) = origin_of(address) else { return Vec::new() };
    entries().into_iter().filter(|c| origin_of(&c.origin).as_deref() == Some(origin.as_str())).collect()
}

/// A string for use inside JavaScript source (double quoted).
pub fn js_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' || c == '<' || c == '>' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The script that puts a login into the page's form: the first password field, and the
/// text field before it. The page's own scripts hear about it (input and change events).
pub fn fill_script(username: &str, password: &str) -> String {
    format!(
        "(function(u,p){{var pw=document.querySelector('input[type=password]');if(!pw)return false;\
var set=function(e,v){{e.focus();var d=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value');if(d&&d.set)d.set.call(e,v);else e.value=v;\
e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));}};\
var root=pw.form||document;var all=root.querySelectorAll('input');var user=null;\
for(var i=0;i<all.length;i++){{var t=(all[i].type||'text').toLowerCase();\
if(all[i]!==pw&&(t==='text'||t==='email'||t==='tel')&&(all[i].compareDocumentPosition(pw)&4))user=all[i];}}\
if(user&&u)set(user,u);set(pw,p);return true;}})({},{})",
        js_string(username),
        js_string(password)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_are_keyed_by_origin() {
        assert_eq!(origin_of("https://Example.com/login?x=1").as_deref(), Some("https://example.com"));
        assert_eq!(origin_of("http://localhost:8080/a").as_deref(), Some("http://localhost:8080"));
        assert_eq!(origin_of("https://example.com:443/").as_deref(), Some("https://example.com"));
        assert_eq!(origin_of("data:text/html,x"), None);
        assert_eq!(origin_of("about:blank"), None);
    }

    #[test]
    fn script_text_cannot_leave_its_string() {
        assert_eq!(js_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
        let s = js_string("</script><img onerror=1>\u{2028}");
        assert!(!s.contains('<') && !s.contains('>') && !s.contains('\u{2028}'));
        let script = fill_script("me@x.org", "p\"w'd");
        assert!(script.contains("\"me@x.org\"") && script.contains("\"p\\\"w'd\""));
    }

    #[test]
    fn fields_with_tabs_are_not_kept() {
        assert!(plain("abc") && !plain("a\tb") && !plain("a\nb"));
    }
}
