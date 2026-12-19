//! `ssh-agent` and `ssh-add`: holds private keys in memory for the session, so that `ssh`
//! (and anything else that speaks the agent protocol) signs with them without the key file
//! being read again, and a key stays usable after its file is taken away.
//!
//! The protocol itself is russh's; this is the program around it: the socket (private to its
//! owner, 0600), the environment variable, and the command to put keys in.
//!
//!   ssh-agent [-a SOCKET]      listens; prints `SSH_AUTH_SOCK=...; export SSH_AUTH_SOCK;`
//!   ssh-add [FILE...]          adds the keys (default ~/.ssh/id_ed25519 and id_rsa)
//!   ssh-add -l | -D            lists the keys' fingerprints | removes them all
//!   ssh-add -K                 adds the keys kept in the session keyring (`ssh-key:NAME`,
//!                              see `moolux keyring set`); the desktop does it at login
//!
//! Keys protected by a passphrase are refused: nothing here asks for one.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use russh::keys::agent::client::AgentClient;
use russh::keys::agent::AgentIdentity;
use russh::keys::ssh_key::{HashAlg, PrivateKey};
use tokio::net::UnixListener;
use tokio_stream::wrappers::UnixListenerStream;

/// Where an agent started without `-a` listens: the runtime directory of the account if it
/// has one (the desktop makes it), else a private directory in /tmp.
pub fn default_socket(runtime_dir: Option<&str>, uid: u32) -> PathBuf {
    match runtime_dir.filter(|d| !d.is_empty()) {
        Some(d) => Path::new(d).join("ssh-agent.sock"),
        None => PathBuf::from(format!("/tmp/ssh-agent-{}.sock", uid)),
    }
}

pub async fn run_agent(args: &[String]) -> i32 {
    let mut socket = None;
    let mut foreground = false;
    let mut reuse = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-a" => socket = it.next().map(PathBuf::from),
            // Stay in the foreground (as for a service that is supervised).
            "-D" => foreground = true,
            // One agent for all of an account's logins: use the one that answers, else start it.
            "-R" => reuse = true,
            "-h" | "--help" => {
                println!("usage: ssh-agent [-D] [-R] [-a SOCKET]");
                return 0;
            }
            other => {
                eprintln!("ssh-agent: unknown option {}", other);
                return 2;
            }
        }
    }
    let socket = socket.unwrap_or_else(|| default_socket(std::env::var("XDG_RUNTIME_DIR").ok().as_deref(), rustix::process::getuid().as_raw()));
    if reuse && !foreground {
        // Only an agent of this account: /tmp is shared, and a socket made there by somebody
        // else would be handed our signing requests.
        let mine = fs::metadata(&socket).is_ok_and(|m| std::os::unix::fs::MetadataExt::uid(&m) == rustix::process::getuid().as_raw());
        if mine && std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            println!("SSH_AUTH_SOCK={}; export SSH_AUTH_SOCK;", socket.display());
            return 0;
        }
    }
    if !foreground {
        return detach(&socket);
    }
    // A socket left by an agent that died; a live one is not ours to remove.
    if socket.exists() {
        if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            eprintln!("ssh-agent: {} is in use", socket.display());
            return 1;
        }
        let _ = fs::remove_file(&socket);
    }
    let listener = match UnixListener::bind(&socket) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("ssh-agent: {}: {}", socket.display(), e);
            return 1;
        }
    };
    let _ = fs::set_permissions(&socket, fs::Permissions::from_mode(0o600));
    match russh::keys::agent::server::serve(UnixListenerStream::new(listener), ()).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ssh-agent: {}", e);
            1
        }
    }
}

/// The usual `eval $(ssh-agent)`: start the agent again in its own session with no terminal,
/// wait until it answers, print what the shell needs and leave it running.
fn detach(socket: &Path) -> i32 {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new("/proc/self/exe");
    c.arg0("ssh-agent").arg("-D").arg("-a").arg(socket).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => {
            eprintln!("ssh-agent: {}", e);
            return 1;
        }
    };
    for _ in 0..60 {
        if std::os::unix::net::UnixStream::connect(socket).is_ok() {
            println!("SSH_AUTH_SOCK={}; export SSH_AUTH_SOCK;", socket.display());
            println!("SSH_AGENT_PID={}; export SSH_AGENT_PID;", child.id());
            return 0;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    eprintln!("ssh-agent: did not start (is {} usable?)", socket.display());
    1
}

/// The private keys kept in the keyring under `ssh-key:NAME`, with their names. A name whose
/// value is not a key without passphrase is left out (and said in the second part).
pub fn keyring_keys(paths: &moolux_vault::keyring::Paths) -> Result<(Vec<(String, PrivateKey)>, Vec<String>), String> {
    use moolux_vault::keyring as ring;
    if !ring::exists(paths) {
        return Err("there is no keyring yet".into());
    }
    if !ring::is_unlocked(paths) {
        return Err("the keyring is locked (it opens at the login with a password)".into());
    }
    let (mut keys, mut skipped) = (Vec::new(), Vec::new());
    for name in ring::names(paths)?.into_iter().filter(|n| n.starts_with("ssh-key:")) {
        match ring::get(paths, &name)?.map(|t| parse(&t)) {
            Some(Ok(key)) => keys.push((name, key)),
            _ => skipped.push(name),
        }
    }
    Ok((keys, skipped))
}

async fn add_from_keyring(agent: &mut AgentClient<tokio::net::UnixStream>) -> i32 {
    // SAFETY: plain getter.
    let uid = unsafe { libc::getuid() };
    let Some(home) = std::env::var("HOME").ok().filter(|h| h.starts_with('/')) else {
        eprintln!("ssh-add: no HOME");
        return 1;
    };
    let (keys, skipped) = match keyring_keys(&moolux_vault::keyring::Paths::of(&home, uid)) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("ssh-add: {}", e);
            return 1;
        }
    };
    let mut status = 0;
    for name in skipped {
        eprintln!("ssh-add: {}: not a key without passphrase", name);
        status = 1;
    }
    for (name, key) in keys {
        match agent.add_identity(&key, &[]).await {
            Ok(()) => println!("Identity added from the keyring: {} ({})", name, key.comment()),
            Err(e) => {
                eprintln!("ssh-add: {}: {}", name, e);
                status = 1;
            }
        }
    }
    status
}

pub async fn run_add(args: &[String]) -> i32 {
    // At login the agent is only just starting: for `-K` the socket is waited for.
    let tries = if args.first().map(String::as_str) == Some("-K") { 40 } else { 1 };
    let mut connected = AgentClient::connect_env().await;
    for _ in 1..tries {
        if connected.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        connected = AgentClient::connect_env().await;
    }
    let mut agent = match connected {
        Ok(a) => a,
        Err(_) => {
            eprintln!("ssh-add: could not open a connection to your authentication agent (is SSH_AUTH_SOCK set?)");
            return 2;
        }
    };
    match args.first().map(String::as_str) {
        Some("-l") => {
            return match agent.request_identities().await {
                Ok(ids) if ids.is_empty() => {
                    println!("The agent has no identities.");
                    1
                }
                Ok(ids) => {
                    for id in ids {
                        if let AgentIdentity::PublicKey { key, comment } = id {
                            println!("{} {} {} ({})", key.to_bytes().map_or(0, |_| key_bits(&key)), key.fingerprint(HashAlg::Sha256), comment, key.algorithm().as_str());
                        }
                    }
                    0
                }
                Err(e) => {
                    eprintln!("ssh-add: {}", e);
                    2
                }
            };
        }
        Some("-K") => return add_from_keyring(&mut agent).await,
        Some("-D") => {
            drop(agent);
            return match remove_all().await {
                Ok(()) => {
                    println!("All identities removed.");
                    0
                }
                Err(e) => {
                    eprintln!("ssh-add: {}", e);
                    1
                }
            };
        }
        _ => {}
    }
    let files: Vec<String> = if args.is_empty() { default_keys() } else { args.to_vec() };
    if files.is_empty() {
        eprintln!("ssh-add: no key to add (give a file)");
        return 1;
    }
    let mut status = 0;
    for f in files {
        let key = match load(&f) {
            Ok(k) => k,
            Err(e) => {
                eprintln!("ssh-add: {}: {}", f, e);
                status = 1;
                continue;
            }
        };
        match agent.add_identity(&key, &[]).await {
            Ok(()) => println!("Identity added: {} ({})", f, key.comment()),
            Err(e) => {
                eprintln!("ssh-add: {}: {}", f, e);
                status = 1;
            }
        }
    }
    status
}

/// SSH2_AGENTC_REMOVE_ALL_IDENTITIES, sent by hand: russh's client call for it sends a frame
/// with the wrong length, which an agent answers with a failure.
async fn remove_all() -> Result<(), String> {
    let path = std::env::var("SSH_AUTH_SOCK").map_err(|_| "SSH_AUTH_SOCK is not set".to_string())?;
    remove_all_at(Path::new(&path)).await
}

async fn remove_all_at(path: &Path) -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::UnixStream::connect(path).await.map_err(|e| e.to_string())?;
    s.write_all(&[0, 0, 0, 1, 19]).await.map_err(|e| e.to_string())?;
    let mut reply = [0u8; 5];
    s.read_exact(&mut reply).await.map_err(|e| e.to_string())?;
    // length 1, then SSH_AGENT_SUCCESS (6)
    if reply == [0, 0, 0, 1, 6] {
        Ok(())
    } else {
        Err("the agent refused".into())
    }
}

fn key_bits(key: &russh::keys::ssh_key::PublicKey) -> usize {
    match key.algorithm().as_str() {
        "ssh-ed25519" => 256,
        _ => 0,
    }
}

fn default_keys() -> Vec<String> {
    let Ok(home) = std::env::var("HOME") else { return Vec::new() };
    ["id_ed25519", "id_rsa"].iter().map(|n| format!("{}/.ssh/{}", home, n)).filter(|p| Path::new(p).exists()).collect()
}

/// A private key from `path`, if it can be used without a passphrase.
fn load(path: &str) -> Result<PrivateKey, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    parse(&text)
}

fn parse(text: &str) -> Result<PrivateKey, String> {
    let key = PrivateKey::from_openssh(text).map_err(|_| "not an OpenSSH private key".to_string())?;
    if key.is_encrypted() {
        return Err("protected by a passphrase (not supported)".into());
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::ssh_key::{Algorithm, LineEnding};

    #[test]
    fn the_socket_is_in_the_runtime_directory_when_there_is_one() {
        assert_eq!(default_socket(Some("/run/user/1000"), 1000), PathBuf::from("/run/user/1000/ssh-agent.sock"));
        assert_eq!(default_socket(None, 7), PathBuf::from("/tmp/ssh-agent-7.sock"));
        assert_eq!(default_socket(Some(""), 7), PathBuf::from("/tmp/ssh-agent-7.sock"));
    }

    #[test]
    fn a_key_without_passphrase_loads_and_garbage_does_not() {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let pem = key.to_openssh(LineEnding::LF).unwrap();
        assert!(parse(&pem).is_ok());
        assert!(parse("not a key").is_err());
    }

    #[test]
    fn keys_come_out_of_the_keyring_only_when_it_is_open() {
        use moolux_vault::keyring as ring;
        let dir = std::env::temp_dir().join(format!("moolux-ring-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let paths = ring::Paths { key: dir.join("key"), store: dir.join("store"), runtime: dir.join("run") };
        assert!(keyring_keys(&paths).unwrap_err().contains("no keyring"));
        ring::create(&paths, "login-password", None).unwrap();
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        ring::set(&paths, "ssh-key:work", &key.to_openssh(LineEnding::LF).unwrap(), None).unwrap();
        ring::set(&paths, "ssh-key:bad", "not a key", None).unwrap();
        ring::set(&paths, "wifi:home", "secret", None).unwrap();
        let (keys, skipped) = keyring_keys(&paths).unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].0, "ssh-key:work");
        assert_eq!(keys[0].1.public_key().key_data(), key.public_key().key_data());
        assert_eq!(skipped, ["ssh-key:bad"]);
        ring::lock(&paths);
        assert!(keyring_keys(&paths).unwrap_err().contains("locked"));
        let _ = fs::remove_dir_all(&dir);
    }

    /// An agent on a socket: a key added is listed and signs; removed, it is gone.
    #[tokio::test]
    async fn the_agent_keeps_a_key_and_signs_with_it() {
        let dir = std::env::temp_dir().join(format!("moolux-agent-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let sock = dir.join("a.sock");
        let _ = fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();
        tokio::spawn(russh::keys::agent::server::serve(UnixListenerStream::new(listener), ()));
        let mut c = AgentClient::connect_uds(&sock).await.unwrap();
        assert!(c.request_identities().await.unwrap().is_empty());
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        c.add_identity(&key, &[]).await.unwrap();
        let ids = c.request_identities().await.unwrap();
        assert_eq!(ids.len(), 1);
        let AgentIdentity::PublicKey { key: public, .. } = &ids[0] else { panic!("a plain key") };
        assert_eq!(public.key_data(), key.public_key().key_data());
        remove_all_at(&sock).await.unwrap();
        assert!(c.request_identities().await.unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
