use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use russh::client::{AuthResult, ChannelOpenHandle, DisconnectReason};
use russh::keys::key::PrivateKeyWithHashAlg;
use russh::keys::ssh_encoding::bytes::Bytes;
use russh::keys::ssh_key::{Algorithm, LineEnding, PrivateKey};
use russh::keys::PublicKeyOrCertificate;
use russh::{Channel, ChannelMsg, ChannelOpenFailure};
use rustix::stdio::{stdin, stdout};
use rustix::termios::{
    isatty, tcgetattr, tcgetwinsize, tcsetattr, LocalModes, OptionalActions, Termios,
};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, Notify};

/// A TCP port forwarding specification: `[bind_address:]port:host:hostport`.
#[derive(Clone, Debug, PartialEq)]
pub struct ForwardSpec {
    pub bind_addr: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
}

impl ForwardSpec {
    pub fn parse(spec: &str, is_remote: bool) -> Result<Self, String> {
        let parts = split_forward_parts(spec)?;
        let (bind_raw, bind_port_str, target_host, target_port_str) = match parts.as_slice() {
            [bp, th, tp] => (None, bp.as_str(), th.as_str(), tp.as_str()),
            [ba, bp, th, tp] => (Some(ba.as_str()), bp.as_str(), th.as_str(), tp.as_str()),
            _ => {
                return Err(format!(
                    "invalid forward specification '{}' (expected [bind:]port:host:hostport)",
                    spec
                ));
            }
        };
        let bind_port: u16 = bind_port_str
            .parse()
            .map_err(|_| format!("invalid bind port '{}' in '{}'", bind_port_str, spec))?;
        let target_port: u16 = target_port_str
            .parse()
            .map_err(|_| format!("invalid target port '{}' in '{}'", target_port_str, spec))?;
        if target_host.is_empty() {
            return Err(format!("empty target host in '{}'", spec));
        }
        let bind_addr = match bind_raw {
            None => "127.0.0.1".to_string(),
            Some("" | "*") => {
                if is_remote {
                    String::new()
                } else {
                    "0.0.0.0".to_string()
                }
            }
            Some(addr) => addr.to_string(),
        };
        Ok(Self {
            bind_addr,
            bind_port,
            target_host: target_host.to_string(),
            target_port,
        })
    }
}

/// Split a forward spec on `:` while keeping `[ipv6]` literals intact.
fn split_forward_parts(spec: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_brackets = false;
    for ch in spec.chars() {
        match ch {
            '[' if cur.is_empty() && !in_brackets => in_brackets = true,
            ']' if in_brackets => in_brackets = false,
            ':' if !in_brackets => {
                parts.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    if in_brackets {
        return Err(format!("unclosed '[' in '{}'", spec));
    }
    parts.push(cur);
    Ok(parts)
}

/// A dynamic SOCKS5 port forwarding specification: `[bind_address:]port`.
#[derive(Clone, Debug, PartialEq)]
pub struct DynamicForwardSpec {
    pub bind_addr: String,
    pub bind_port: u16,
}

impl DynamicForwardSpec {
    pub fn parse(spec: &str) -> Result<Self, String> {
        let parts = split_forward_parts(spec)?;
        let (bind_raw, port_str) = match parts.as_slice() {
            [bp] => (None, bp.as_str()),
            [ba, bp] => (Some(ba.as_str()), bp.as_str()),
            _ => {
                return Err(format!(
                    "invalid dynamic forward specification '{}' (expected [bind:]port)",
                    spec
                ));
            }
        };
        let bind_port: u16 = port_str
            .parse()
            .map_err(|_| format!("invalid bind port '{}' in '{}'", port_str, spec))?;
        let bind_addr = match bind_raw {
            None => "127.0.0.1".to_string(),
            Some("" | "*") => "0.0.0.0".to_string(),
            Some(addr) => addr.to_string(),
        };
        Ok(Self { bind_addr, bind_port })
    }
}

/// Handle one incoming SOCKS5 (RFC 1928) CONNECT client and bridge it through SSH direct-tcpip.
async fn handle_socks5(
    mut tcp: TcpStream,
    peer: SocketAddr,
    sess: Arc<russh::client::Handle<ClientHandler>>,
) {
    let mut header = [0u8; 2];
    if tcp.read_exact(&mut header).await.is_err() || header[0] != 0x05 {
        return;
    }
    let nmethods = header[1] as usize;
    let mut methods = vec![0u8; nmethods];
    if tcp.read_exact(&mut methods).await.is_err() {
        return;
    }
    if !methods.contains(&0x00) {
        let _ = tcp.write_all(&[0x05, 0xFF]).await;
        return;
    }
    if tcp.write_all(&[0x05, 0x00]).await.is_err() {
        return;
    }

    let mut req = [0u8; 4];
    if tcp.read_exact(&mut req).await.is_err() || req[0] != 0x05 {
        return;
    }
    if req[1] != 0x01 {
        let _ = tcp
            .write_all(&[0x05, 0x07, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
            .await;
        return;
    }

    let target_host = match req[3] {
        0x01 => {
            let mut b = [0u8; 4];
            if tcp.read_exact(&mut b).await.is_err() {
                return;
            }
            Ipv4Addr::from(b).to_string()
        }
        0x03 => {
            let mut len = [0u8; 1];
            if tcp.read_exact(&mut len).await.is_err() {
                return;
            }
            let mut domain = vec![0u8; len[0] as usize];
            if tcp.read_exact(&mut domain).await.is_err() {
                return;
            }
            match String::from_utf8(domain) {
                Ok(s) if !s.is_empty() => s,
                _ => {
                    let _ = tcp
                        .write_all(&[0x05, 0x04, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                        .await;
                    return;
                }
            }
        }
        0x04 => {
            let mut b = [0u8; 16];
            if tcp.read_exact(&mut b).await.is_err() {
                return;
            }
            Ipv6Addr::from(b).to_string()
        }
        _ => {
            let _ = tcp
                .write_all(&[0x05, 0x08, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await;
            return;
        }
    };

    let mut port_buf = [0u8; 2];
    if tcp.read_exact(&mut port_buf).await.is_err() {
        return;
    }
    let target_port = u16::from_be_bytes(port_buf) as u32;

    match sess
        .channel_open_direct_tcpip(
            target_host,
            target_port,
            peer.ip().to_string(),
            peer.port() as u32,
        )
        .await
    {
        Ok(channel) => {
            if tcp
                .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await
                .is_err()
            {
                return;
            }
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
        }
        Err(_) => {
            let _ = tcp
                .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await;
        }
    }
}

/// Wraps a `ProxyCommand` subprocess's stdin/stdout as a bidirectional async stream.
struct ProxyStream {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
}

impl ProxyStream {
    fn spawn(cmd: &str) -> io::Result<Self> {
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg(cmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("proxy stdin missing"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("proxy stdout missing"))?;
        Ok(Self { child, stdin, stdout })
    }
}

impl Drop for ProxyStream {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

impl AsyncRead for ProxyStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl AsyncWrite for ProxyStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stdin).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdin).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdin).poll_shutdown(cx)
    }
}

#[derive(Default, Clone)]
pub struct ConnectOptions {
    pub port: Option<u16>,
    pub login: Option<String>,
    pub identity: Option<String>,
    pub password: Option<String>,
    pub proxy_command: Option<String>,
    pub strict_host_key_checking: Option<String>,
    pub user_known_hosts_file: Option<String>,
    pub server_alive_interval: Option<u64>,
    pub server_alive_count_max: Option<usize>,
    pub connect_timeout: Option<u64>,
    pub batch_mode: bool,
    pub no_inactivity_timeout: bool,
    pub remote_forwards: Arc<Mutex<HashMap<u16, (String, u16)>>>,
    pub disconnected: Arc<Notify>,
    pub is_disconnected: Arc<AtomicBool>,
}

/// Checks the server's key against `~/.ssh/known_hosts`, handles reverse-forwarded TCP
/// channels (`-R`), and notifies tunnel loops when the connection closes.
pub struct ClientHandler {
    id: String,
    batch: bool,
    strict_host_key_checking: String,
    known_hosts_file: Option<String>,
    remote_forwards: Arc<Mutex<HashMap<u16, (String, u16)>>>,
    disconnected: Arc<Notify>,
    is_disconnected: Arc<AtomicBool>,
}

fn known_hosts_path(override_path: Option<&str>) -> String {
    if let Some(p) = override_path {
        return p.to_string();
    }
    format!("{}/.ssh/known_hosts", env::var("HOME").unwrap_or_else(|_| "/root".into()))
}

fn is_null_known_hosts(path: &str) -> bool {
    path == "/dev/null" || path.eq_ignore_ascii_case("none")
}

/// The file's text; empty when there is none yet. A file we cannot read must not look
/// like one without the host.
fn read_known_hosts(path: &str) -> io::Result<String> {
    if is_null_known_hosts(path) {
        return Ok(String::new());
    }
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// The key types and blobs recorded for the host `id`.
fn recorded<'a>(known: &'a str, id: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    known.lines().filter_map(move |line| {
        let mut f = line.split_whitespace();
        f.next()?.split(',').any(|host| host == id).then_some(())?;
        Some((f.next()?, f.next()?))
    })
}

#[derive(Debug, PartialEq)]
enum Known {
    Same,
    Changed,
    New,
}

/// A host with recorded keys is only itself with one of them, whatever type it offers.
fn check_known(known: &str, id: &str, alg: &str, blob: &str) -> Known {
    let mut seen = false;
    for entry in recorded(known, id) {
        if entry == (alg, blob) {
            return Known::Same;
        }
        seen = true;
    }
    if seen {
        Known::Changed
    } else {
        Known::New
    }
}

/// The host key algorithms to ask for: those of the recorded keys first, so that a server
/// with several keys shows the one we know.
fn host_key_order(known: &str, id: &str) -> Vec<Algorithm> {
    let mut order = russh::Preferred::DEFAULT.key.to_vec();
    order.sort_by_key(|a| {
        let kind = match a {
            Algorithm::Rsa { .. } => "ssh-rsa",
            other => other.as_str(),
        };
        !recorded(known, id).any(|(alg, _)| alg == kind)
    });
    order
}

fn ask_yes_no(prompt: &str) -> bool {
    let Ok(mut tty) = fs::OpenOptions::new().read(true).write(true).open("/dev/tty") else {
        return false;
    };
    let _ = tty.write_all(prompt.as_bytes());
    let mut line = String::new();
    let _ = io::BufReader::new(&tty).read_line(&mut line);
    matches!(line.trim(), "yes" | "y")
}

impl russh::client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_public_key else {
            eprintln!("ssh: host certificates are not supported");
            return Ok(false);
        };
        let strict = self.strict_host_key_checking.as_str();
        let path = known_hosts_path(self.known_hosts_file.as_deref());
        let line = key.to_openssh().unwrap_or_default();
        let mut parts = line.split_whitespace();
        let (Some(alg), Some(blob)) = (parts.next(), parts.next()) else {
            return Ok(false);
        };

        if matches!(strict, "no" | "off") {
            if !is_null_known_hosts(&path) {
                if let Ok(known) = read_known_hosts(&path) {
                    if check_known(&known, &self.id, alg, blob) == Known::New {
                        if let Some(dir) = Path::new(&path).parent() {
                            let _ = fs::create_dir_all(dir);
                        }
                        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
                            let gap = if known.is_empty() || known.ends_with('\n') { "" } else { "\n" };
                            let _ = writeln!(f, "{}{} {} {}", gap, self.id, alg, blob);
                        }
                    }
                }
            }
            return Ok(true);
        }

        let known = match read_known_hosts(&path) {
            Ok(k) => k,
            Err(e) => {
                eprintln!("ssh: {}: {}", path, e);
                return Ok(false);
            }
        };
        match check_known(&known, &self.id, alg, blob) {
            Known::Same => return Ok(true),
            Known::Changed => {
                eprintln!(
                    "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED for {}! @@@\nSomeone may be doing something nasty, or the server was reinstalled. Remove its line from {} if that is expected.",
                    self.id, path
                );
                return Ok(false);
            }
            Known::New => {}
        }
        let fingerprint = key.fingerprint(russh::keys::ssh_key::HashAlg::Sha256);
        let accept = if strict == "accept-new" || env::var_os("MOOLUX_SSH_ACCEPT_NEW").is_some() {
            true
        } else if self.batch || strict == "yes" {
            eprintln!("ssh: host key for {} is not known: {} ({})", self.id, fingerprint, alg);
            false
        } else {
            ask_yes_no(&format!(
                "The authenticity of host '{}' can't be established.\n{} key fingerprint is {}.\nContinue connecting (yes/no)? ",
                self.id, alg, fingerprint
            ))
        };
        if accept && !is_null_known_hosts(&path) {
            if let Some(dir) = Path::new(&path).parent() {
                let _ = fs::create_dir_all(dir);
            }
            if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
                let gap = if known.is_empty() || known.ends_with('\n') { "" } else { "\n" };
                let _ = writeln!(f, "{}{} {} {}", gap, self.id, alg, blob);
            }
        }
        Ok(accept)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<russh::client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut russh::client::Session,
    ) -> Result<(), Self::Error> {
        let target = {
            let map = self.remote_forwards.lock().unwrap();
            map.get(&(connected_port as u16))
                .or_else(|| map.get(&0))
                .cloned()
        };
        let Some((target_host, target_port)) = target else {
            reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        };
        match TcpStream::connect((target_host.as_str(), target_port)).await {
            Ok(mut tcp) => {
                reply.accept().await;
                tokio::spawn(async move {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
                });
            }
            Err(e) => {
                eprintln!("ssh: connect_to {}:{}: {}", target_host, target_port, e);
                reply.reject(ChannelOpenFailure::ConnectFailed).await;
            }
        }
        Ok(())
    }

    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        self.is_disconnected.store(true, Ordering::SeqCst);
        self.disconnected.notify_waiters();
        match reason {
            DisconnectReason::ReceivedDisconnect(_) => Ok(()),
            DisconnectReason::Error(e) => Err(e),
        }
    }
}

struct RawGuard {
    orig: Option<Termios>,
}

impl RawGuard {
    fn enter() -> Self {
        let fd = stdin();
        if !isatty(fd) {
            return Self { orig: None };
        }
        let Ok(orig) = tcgetattr(fd) else {
            return Self { orig: None };
        };
        let mut raw = orig.clone();
        raw.make_raw();
        let _ = tcsetattr(fd, OptionalActions::Now, &raw);
        Self { orig: Some(orig) }
    }
}

impl Drop for RawGuard {
    fn drop(&mut self) {
        if let Some(ref orig) = self.orig {
            let _ = tcsetattr(stdin(), OptionalActions::Now, orig);
        }
    }
}

fn read_password_prompt(prompt: &str) -> io::Result<String> {
    if let Ok(mut tty) = fs::OpenOptions::new().read(true).write(true).open("/dev/tty") {
        tty.write_all(prompt.as_bytes())?;
        tty.flush()?;
        let orig = tcgetattr(&tty).ok();
        if let Some(ref o) = orig {
            let mut no_echo = o.clone();
            no_echo.local_modes.remove(LocalModes::ECHO);
            let _ = tcsetattr(&tty, OptionalActions::Now, &no_echo);
        }
        let mut reader = io::BufReader::new(&tty);
        let mut line = String::new();
        let res = reader.read_line(&mut line);
        if let Some(ref o) = orig {
            let _ = tcsetattr(&tty, OptionalActions::Now, o);
        }
        let _ = writeln!(&mut tty);
        res?;
        return Ok(line.trim_end_matches(['\r', '\n']).to_string());
    }

    eprint!("{}", prompt);
    let _ = io::stderr().flush();
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn get_win_size() -> (u32, u32) {
    if let Ok(ws) = tcgetwinsize(stdout()).or_else(|_| tcgetwinsize(stdin())) {
        let c = if ws.ws_col > 0 { ws.ws_col as u32 } else { 80 };
        let r = if ws.ws_row > 0 { ws.ws_row as u32 } else { 24 };
        (c, r)
    } else {
        (80, 24)
    }
}

pub fn run_ssh_keygen(args: &[String]) -> i32 {
    let out_path = args
        .first()
        .map(String::as_str)
        .unwrap_or("/root/.ssh/id_ed25519");
    keygen(out_path, || ask_yes_no(&format!("{} already exists.\nOverwrite (yes/no)? ", out_path)))
}

/// Write a new key file with `mode`; what is there already is not written into (its mode,
/// or a link, would stay).
fn write_new(path: &str, mode: u32, data: &[u8]) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(path)?;
    f.write_all(data)
}

/// Make a key pair at `out_path`; `overwrite` is asked when there is one already.
fn keygen(out_path: &str, overwrite: impl FnOnce() -> bool) -> i32 {
    let pub_path = format!("{}.pub", out_path);
    let exists = |p: &str| fs::symlink_metadata(p).is_ok();
    if (exists(out_path) || exists(&pub_path)) && !overwrite() {
        eprintln!("ssh-keygen: {} exists; not overwritten", out_path);
        return 1;
    }
    if let Some(parent) = Path::new(out_path).parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(e) = fs::DirBuilder::new().recursive(true).mode(0o700).create(parent) {
            eprintln!("ssh-keygen: {}: {}", parent.display(), e);
            return 1;
        }
        if parent.file_name().is_some_and(|n| n == ".ssh") {
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let key = match PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("ssh-keygen: failed to generate key: {}", e);
            return 1;
        }
    };
    let priv_pem = match key.to_openssh(LineEnding::LF) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("ssh-keygen: encode private key: {}", e);
            return 1;
        }
    };
    let pub_line = match key.public_key().to_openssh() {
        Ok(p) => format!("{} root@moolux\n", p),
        Err(e) => {
            eprintln!("ssh-keygen: encode public key: {}", e);
            return 1;
        }
    };
    if let Err(e) = write_new(out_path, 0o600, priv_pem.as_bytes()) {
        eprintln!("ssh-keygen: write {}: {}", out_path, e);
        return 1;
    }
    if let Err(e) = write_new(&pub_path, 0o644, pub_line.as_bytes()) {
        eprintln!("ssh-keygen: write {}: {}", pub_path, e);
        return 1;
    }
    println!("Generated Ed25519 keypair:\n  Private: {}\n  Public : {}", out_path, pub_path);
    print!("{}", pub_line);
    0
}

/// Connect to `[user@]host` (a nickname from ~/.ssh/config works too) and log in, with a
/// key first and then a password. Shared by `ssh`, `scp` and `sftp`.
/// Returns the session, the user name and the host, or the exit code to give up with.
pub async fn connect(
    target: &str,
    port_opt: Option<u16>,
    login_opt: Option<String>,
    identity: Option<String>,
    password_opt: Option<String>,
) -> Result<(russh::client::Handle<ClientHandler>, String, String), i32> {
    let opts = ConnectOptions {
        port: port_opt,
        login: login_opt,
        identity,
        password: password_opt,
        ..Default::default()
    };
    connect_with_options(target, opts).await
}

pub async fn connect_with_options(
    target: &str,
    opts: ConnectOptions,
) -> Result<(russh::client::Handle<ClientHandler>, String, String), i32> {
    let (user_given, nickname) = match target.split_once('@') {
        Some((u, h)) => (Some(u.to_string()), h.to_string()),
        None => (opts.login.clone(), target.to_string()),
    };
    // ~/.ssh/config: nicknames, users, ports, keys, ProxyCommand and options (CLI wins).
    let conf = crate::ssh_config::lookup(&nickname);
    let user = user_given.or(conf.user.clone()).unwrap_or_else(|| "root".to_string());
    let host = conf.hostname.clone().unwrap_or(nickname);
    let port: u16 = opts.port.or(conf.port).unwrap_or(22);

    let proxy_cmd = opts.proxy_command.or(conf.proxy_command);
    let strict = opts
        .strict_host_key_checking
        .or(conf.strict_host_key_checking)
        .unwrap_or_else(|| "ask".to_string());
    let known_hosts_file = opts.user_known_hosts_file.or(conf.user_known_hosts_file);
    let keepalive_secs = opts.server_alive_interval.or(conf.server_alive_interval);
    let keepalive_max = opts
        .server_alive_count_max
        .or(conf.server_alive_count_max)
        .unwrap_or(3);

    let id = if port == 22 { host.clone() } else { format!("[{}]:{}", host, port) };
    let kh_path = known_hosts_path(known_hosts_file.as_deref());
    let known = read_known_hosts(&kh_path).unwrap_or_default();
    let keepalive_interval = keepalive_secs.filter(|&s| s > 0).map(Duration::from_secs);
    let inactivity_timeout = if opts.no_inactivity_timeout || keepalive_interval.is_some() {
        None
    } else {
        Some(Duration::from_secs(3600))
    };

    let config = Arc::new(russh::client::Config {
        inactivity_timeout,
        keepalive_interval,
        keepalive_max,
        preferred: russh::Preferred {
            key: host_key_order(&known, &id).into(),
            ..russh::Preferred::DEFAULT
        },
        ..Default::default()
    });

    let batch = opts.batch_mode || env::var_os("MOOLUX_SSH_BATCH").is_some();
    let handler = ClientHandler {
        id,
        batch,
        strict_host_key_checking: strict,
        known_hosts_file,
        remote_forwards: opts.remote_forwards,
        disconnected: opts.disconnected,
        is_disconnected: opts.is_disconnected,
    };

    let mut session = if let Some(raw_proxy) = proxy_cmd {
        let expanded = crate::ssh_config::expand_tokens(&raw_proxy, &host, port, &user);
        let stream = match ProxyStream::spawn(&expanded) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ssh: ProxyCommand '{}' failed to start: {}", expanded, e);
                return Err(255);
            }
        };
        match russh::client::connect_stream(config, stream, handler).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ssh: connect to {}:{} via ProxyCommand failed: {}", host, port, e);
                return Err(255);
            }
        }
    } else {
        let connect_fut = russh::client::connect(config, (host.as_str(), port), handler);
        let res = if let Some(secs) = opts.connect_timeout.filter(|&s| s > 0) {
            match tokio::time::timeout(Duration::from_secs(secs), connect_fut).await {
                Ok(r) => r,
                Err(_) => {
                    eprintln!("ssh: connect to {}:{} timed out after {}s", host, port, secs);
                    return Err(255);
                }
            }
        } else {
            connect_fut.await
        };
        match res {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ssh: connect to {}:{} failed: {}", host, port, e);
                return Err(255);
            }
        }
    };

    // 1. Try public-key authentication first if key exists
    let mut authed = false;
    let mut key_candidates = Vec::new();
    let explicit_key = opts.identity.is_some();
    if let Some(id) = opts.identity {
        key_candidates.push(id);
    } else {
        key_candidates.extend(conf.identities.iter().cloned());
        if let Ok(home) = env::var("HOME") {
            key_candidates.push(format!("{}/.ssh/id_ed25519", home));
        }
        key_candidates.push("/root/.ssh/id_ed25519".to_string());
        key_candidates.push("/etc/ssh/id_ed25519".to_string());
    }

    if !explicit_key {
        if let Ok(mut agent) = russh::keys::agent::client::AgentClient::connect_env().await {
            if let Ok(ids) = agent.request_identities().await {
                for id in ids {
                    let russh::keys::agent::AgentIdentity::PublicKey { key, .. } = id else { continue };
                    if let Ok(AuthResult::Success) = session.authenticate_publickey_with(&user, key, None, &mut agent).await {
                        authed = true;
                        break;
                    }
                }
            }
        }
    }

    for kp in if authed { Vec::new() } else { key_candidates } {
        if let Ok(pem) = fs::read_to_string(&kp) {
            if let Ok(priv_key) = PrivateKey::from_openssh(&pem) {
                let key_with_alg = PrivateKeyWithHashAlg::new(Arc::new(priv_key), None);
                if let Ok(AuthResult::Success) =
                    session.authenticate_publickey(&user, key_with_alg).await
                {
                    authed = true;
                    break;
                }
            }
        }
    }

    // 2. Fallback to password authentication (never when in batch mode)
    if !authed && batch && opts.password.is_none() {
        eprintln!("{}@{}: Permission denied (password needed).", user, host);
        return Err(255);
    }
    if !authed {
        for attempt in 0..3 {
            let pw = if attempt == 0 {
                if let Some(ref preset) = opts.password {
                    preset.clone()
                } else {
                    match read_password_prompt(&format!("{}@{}'s password: ", user, host)) {
                        Ok(p) => p,
                        Err(_) => break,
                    }
                }
            } else {
                if opts.password.is_some() {
                    break;
                }
                match read_password_prompt(&format!("{}@{}'s password: ", user, host)) {
                    Ok(p) => p,
                    Err(_) => break,
                }
            };

            match session.authenticate_password(&user, pw).await {
                Ok(AuthResult::Success) => {
                    authed = true;
                    break;
                }
                Ok(_) => {
                    if attempt == 2 || opts.password.is_some() {
                        break;
                    }
                    eprintln!("Permission denied, please try again.");
                }
                Err(e) => {
                    eprintln!("ssh: authentication error: {}", e);
                    return Err(255);
                }
            }
        }
    }

    if !authed {
        eprintln!("{}@{}: Permission denied.", user, host);
        return Err(255);
    }

    Ok((session, user, host))
}

fn apply_option(
    opt_str: &str,
    opts: &mut ConnectOptions,
    exit_on_forward_failure: &mut Option<bool>,
) {
    let Some((raw_k, raw_v)) = opt_str.split_once(|c: char| c == '=' || c.is_whitespace()) else {
        return;
    };
    let key = raw_k.trim().to_ascii_lowercase();
    let val = raw_v
        .trim_start_matches(|c: char| c == '=' || c.is_whitespace())
        .trim()
        .trim_matches('"');
    let home = env::var("HOME").unwrap_or_else(|_| "/root".into());
    match key.as_str() {
        "proxycommand" => {
            if val.eq_ignore_ascii_case("none") {
                opts.proxy_command = None;
            } else {
                opts.proxy_command = Some(val.to_string());
            }
        }
        "stricthostkeychecking" => {
            opts.strict_host_key_checking = Some(val.to_ascii_lowercase());
        }
        "userknownhostsfile" => {
            let expanded = match val.strip_prefix("~/") {
                Some(rest) => format!("{}/{}", home, rest),
                None => val.to_string(),
            };
            opts.user_known_hosts_file = Some(expanded);
        }
        "serveraliveinterval" => {
            if let Ok(n) = val.parse() {
                opts.server_alive_interval = Some(n);
            }
        }
        "serveralivecountmax" => {
            if let Ok(n) = val.parse() {
                opts.server_alive_count_max = Some(n);
            }
        }
        "exitonforwardfailure" => {
            if let Some(b) = crate::ssh_config::parse_bool(val) {
                *exit_on_forward_failure = Some(b);
            }
        }
        "connecttimeout" => {
            if let Ok(n) = val.parse() {
                opts.connect_timeout = Some(n);
            }
        }
        "batchmode" => {
            if let Some(b) = crate::ssh_config::parse_bool(val) {
                opts.batch_mode = b;
            }
        }
        "port" => {
            if let Ok(p) = val.parse() {
                opts.port = Some(p);
            }
        }
        "user" => {
            opts.login = Some(val.to_string());
        }
        "identityfile" => {
            let expanded = match val.strip_prefix("~/") {
                Some(rest) => format!("{}/{}", home, rest),
                None => val.to_string(),
            };
            opts.identity = Some(expanded);
        }
        _ => {}
    }
}

const USAGE: &str = "Usage: ssh [-N] [-p port] [-i keyfile] [-l user] [-L [bind:]port:host:hostport] [-R [bind:]port:host:hostport] [-D [bind:]port] [-o Option=Value] [user@]host [command...]";

pub async fn run_ssh_client(args: &[String]) -> i32 {
    let mut opts = ConnectOptions {
        password: env::var("SSHPASS").ok(),
        ..Default::default()
    };
    let mut no_exec = false;
    let mut local_forwards: Vec<ForwardSpec> = Vec::new();
    let mut remote_forwards: Vec<ForwardSpec> = Vec::new();
    let mut dynamic_forwards: Vec<DynamicForwardSpec> = Vec::new();
    let mut exit_on_forward_failure: Option<bool> = None;
    let mut target: Option<String> = None;
    let mut remote_cmd: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        if target.is_some() {
            remote_cmd.push(args[i].clone());
            i += 1;
            continue;
        }
        let arg = args[i].as_str();
        match arg {
            "-p" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("ssh: -p requires port");
                    return 1;
                };
                opts.port = match val.parse() {
                    Ok(p) => Some(p),
                    Err(_) => {
                        eprintln!("ssh: invalid port '{}'", val);
                        return 1;
                    }
                };
                i += 2;
            }
            "-i" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("ssh: -i requires identity file");
                    return 1;
                };
                opts.identity = Some(val.clone());
                i += 2;
            }
            "-l" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("ssh: -l requires username");
                    return 1;
                };
                opts.login = Some(val.clone());
                i += 2;
            }
            "-w" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("ssh: -w requires password");
                    return 1;
                };
                opts.password = Some(val.clone());
                i += 2;
            }
            "-N" => {
                no_exec = true;
                i += 1;
            }
            "-L" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("ssh: -L requires [bind:]port:host:hostport");
                    return 1;
                };
                match ForwardSpec::parse(val, false) {
                    Ok(spec) => local_forwards.push(spec),
                    Err(e) => {
                        eprintln!("ssh: {}", e);
                        return 1;
                    }
                }
                i += 2;
            }
            "-R" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("ssh: -R requires [bind:]port:host:hostport");
                    return 1;
                };
                match ForwardSpec::parse(val, true) {
                    Ok(spec) => remote_forwards.push(spec),
                    Err(e) => {
                        eprintln!("ssh: {}", e);
                        return 1;
                    }
                }
                i += 2;
            }
            "-D" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("ssh: -D requires [bind:]port");
                    return 1;
                };
                match DynamicForwardSpec::parse(val) {
                    Ok(spec) => dynamic_forwards.push(spec),
                    Err(e) => {
                        eprintln!("ssh: {}", e);
                        return 1;
                    }
                }
                i += 2;
            }
            "-o" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("ssh: -o requires an option");
                    return 1;
                };
                apply_option(val, &mut opts, &mut exit_on_forward_failure);
                i += 2;
            }
            "-h" | "--help" => {
                println!("{}", USAGE);
                return 0;
            }
            "--" => {
                if let Some(h) = args.get(i + 1) {
                    target = Some(h.clone());
                    i += 2;
                } else {
                    break;
                }
            }
            s if s.starts_with("-L") && s.len() > 2 => {
                match ForwardSpec::parse(&s[2..], false) {
                    Ok(spec) => local_forwards.push(spec),
                    Err(e) => {
                        eprintln!("ssh: {}", e);
                        return 1;
                    }
                }
                i += 1;
            }
            s if s.starts_with("-R") && s.len() > 2 => {
                match ForwardSpec::parse(&s[2..], true) {
                    Ok(spec) => remote_forwards.push(spec),
                    Err(e) => {
                        eprintln!("ssh: {}", e);
                        return 1;
                    }
                }
                i += 1;
            }
            s if s.starts_with("-D") && s.len() > 2 => {
                match DynamicForwardSpec::parse(&s[2..]) {
                    Ok(spec) => dynamic_forwards.push(spec),
                    Err(e) => {
                        eprintln!("ssh: {}", e);
                        return 1;
                    }
                }
                i += 1;
            }
            s if s.starts_with("-o") && s.len() > 2 => {
                apply_option(&s[2..], &mut opts, &mut exit_on_forward_failure);
                i += 1;
            }
            s if s.starts_with('-') => {
                // Ignore unsupported single-flag options like -t / -T / -v / -n gracefully
                i += 1;
            }
            host_arg => {
                target = Some(host_arg.to_string());
                i += 1;
            }
        }
    }

    let Some(target) = target else {
        eprintln!("{}", USAGE);
        return 1;
    };

    let nickname = target.split_once('@').map(|(_, h)| h).unwrap_or(&target);
    let conf = crate::ssh_config::lookup(nickname);
    let fail_on_fwd = exit_on_forward_failure
        .or(conf.exit_on_forward_failure)
        .unwrap_or(false);

    if no_exec {
        opts.no_inactivity_timeout = true;
    }

    let rfwd_map = opts.remote_forwards.clone();
    let disconnected = opts.disconnected.clone();
    let is_disconnected = opts.is_disconnected.clone();

    let (session, _, _) = match connect_with_options(&target, opts).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let session = Arc::new(session);

    // Set up remote port forwards (-R)
    for spec in &remote_forwards {
        {
            let mut map = rfwd_map.lock().unwrap();
            map.insert(spec.bind_port, (spec.target_host.clone(), spec.target_port));
        }
        match session
            .tcpip_forward(spec.bind_addr.as_str(), spec.bind_port as u32)
            .await
        {
            Ok(assigned) => {
                if spec.bind_port == 0 && assigned > 0 {
                    let mut map = rfwd_map.lock().unwrap();
                    map.insert(assigned as u16, (spec.target_host.clone(), spec.target_port));
                    eprintln!("Allocated port {} for remote forward to {}:{}", assigned, spec.target_host, spec.target_port);
                }
            }
            Err(e) => {
                eprintln!(
                    "ssh: remote port forwarding failed for listen port {}: {}",
                    spec.bind_port, e
                );
                if fail_on_fwd {
                    return 255;
                }
            }
        }
    }

    // Set up local port forwards (-L)
    for spec in local_forwards {
        let listener = match TcpListener::bind((spec.bind_addr.as_str(), spec.bind_port)).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!(
                    "ssh: local port forwarding failed for {}:{}: {}",
                    spec.bind_addr, spec.bind_port, e
                );
                if fail_on_fwd {
                    return 255;
                }
                continue;
            }
        };
        let sess = Arc::clone(&session);
        let target_host = spec.target_host;
        let target_port = spec.target_port as u32;
        tokio::spawn(async move {
            while let Ok((mut tcp, peer)) = listener.accept().await {
                let sess = Arc::clone(&sess);
                let host = target_host.clone();
                tokio::spawn(async move {
                    match sess
                        .channel_open_direct_tcpip(host, target_port, peer.ip().to_string(), peer.port() as u32)
                        .await
                    {
                        Ok(channel) => {
                            let mut stream = channel.into_stream();
                            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                        }
                        Err(e) => {
                            eprintln!("ssh: direct-tcpip open failed: {}", e);
                        }
                    }
                });
            }
        });
    }

    // Set up dynamic SOCKS5 port forwards (-D)
    for spec in dynamic_forwards {
        let listener = match TcpListener::bind((spec.bind_addr.as_str(), spec.bind_port)).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!(
                    "ssh: dynamic port forwarding failed for {}:{}: {}",
                    spec.bind_addr, spec.bind_port, e
                );
                if fail_on_fwd {
                    return 255;
                }
                continue;
            }
        };
        let sess = Arc::clone(&session);
        tokio::spawn(async move {
            while let Ok((tcp, peer)) = listener.accept().await {
                let sess = Arc::clone(&sess);
                tokio::spawn(handle_socks5(tcp, peer, sess));
            }
        });
    }

    // Tunnel-only mode (-N)
    if no_exec {
        while !is_disconnected.load(Ordering::SeqCst) && !session.is_closed() {
            let notified = disconnected.notified();
            if is_disconnected.load(Ordering::SeqCst) || session.is_closed() {
                break;
            }
            tokio::select! {
                _ = notified => break,
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        }
        return 255;
    }

    let mut channel = match session.channel_open_session().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ssh: channel open failed: {}", e);
            return 255;
        }
    };

    // Remote command mode (`ssh user@host cmd...`)
    if !remote_cmd.is_empty() {
        let cmd_str = remote_cmd.join(" ");
        if let Err(e) = channel.exec(true, cmd_str).await {
            eprintln!("ssh: exec failed: {}", e);
            return 255;
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut stdin = io::stdin();
            let mut buf = [0u8; 32768];
            while let Ok(n) = stdin.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut exit_code: i32 = 0;
        let mut stdin_open = true;
        loop {
            tokio::select! {
                maybe_in = rx.recv(), if stdin_open => match maybe_in {
                    Some(bytes) => {
                        if channel.data_bytes(Bytes::from(bytes)).await.is_err() {
                            stdin_open = false;
                        }
                    }
                    None => {
                        stdin_open = false;
                        let _ = channel.eof().await;
                    }
                },
                msg = channel.wait() => match msg {
                    Some(ChannelMsg::Data { ref data }) => {
                        if io::stdout().write_all(data).is_err() {
                            exit_code = 1;
                            break;
                        }
                    }
                    Some(ChannelMsg::ExtendedData { ref data, ext: 1 }) => {
                        let _ = io::stderr().write_all(data);
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        exit_code = exit_status as i32;
                    }
                    Some(ChannelMsg::Close) | None => break,
                    _ => {}
                },
            }
        }
        let _ = io::stdout().flush();
        return exit_code;
    }

    // Interactive PTY shell mode
    let (cols, rows) = get_win_size();
    let term = env::var("TERM").unwrap_or_else(|_| "xterm-256color".to_string());
    if let Err(e) = channel
        .request_pty(false, &term, cols, rows, 0, 0, &[])
        .await
    {
        eprintln!("ssh: pty request failed: {}", e);
        return 255;
    }
    if let Err(e) = channel.request_shell(true).await {
        eprintln!("ssh: shell request failed: {}", e);
        return 255;
    }

    let _raw = RawGuard::enter();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();

    std::thread::spawn(move || {
        let mut stdin = io::stdin();
        let mut buf = [0u8; 1024];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut exit_code: i32 = 0;
    let mut stdin_open = true;
    loop {
        tokio::select! {
            maybe_in = rx.recv(), if stdin_open => {
                match maybe_in {
                    Some(bytes) => {
                        if channel.data_bytes(Bytes::from(bytes)).await.is_err() {
                            break;
                        }
                    }
                    None => {
                        stdin_open = false;
                        let _ = channel.eof().await;
                    }
                }
            }
            maybe_msg = channel.wait() => {
                match maybe_msg {
                    Some(ChannelMsg::Data { ref data }) => {
                        let _ = io::stdout().write_all(data);
                        let _ = io::stdout().flush();
                    }
                    Some(ChannelMsg::ExtendedData { ref data, .. }) => {
                        let _ = io::stderr().write_all(data);
                        let _ = io::stderr().flush();
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        exit_code = exit_status as i32;
                    }
                    Some(ChannelMsg::Close) | None => break,
                    _ => {}
                }
            }
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn a_changed_host_key_of_another_type_is_refused() {
        let known = "web ssh-rsa AAAArsa\nother,db ssh-ed25519 AAAAdb\n";
        assert_eq!(check_known(known, "web", "ssh-rsa", "AAAArsa"), Known::Same);
        assert_eq!(check_known(known, "web", "ssh-ed25519", "AAAAevil"), Known::Changed);
        assert_eq!(check_known(known, "web", "ssh-rsa", "AAAAevil"), Known::Changed);
        assert_eq!(check_known(known, "db", "ssh-ed25519", "AAAAdb"), Known::Same);
        assert_eq!(check_known(known, "new", "ssh-ed25519", "AAAAevil"), Known::New);
        assert!(matches!(host_key_order(known, "web")[0], Algorithm::Rsa { .. }));
        assert_eq!(host_key_order(known, "db")[0], Algorithm::Ed25519);
        assert_eq!(host_key_order(known, "new"), russh::Preferred::DEFAULT.key.to_vec());
    }

    #[test]
    fn forward_spec_parsing() {
        assert_eq!(
            ForwardSpec::parse("4422:127.0.0.1:22", true).unwrap(),
            ForwardSpec {
                bind_addr: "127.0.0.1".into(),
                bind_port: 4422,
                target_host: "127.0.0.1".into(),
                target_port: 22,
            }
        );
        assert_eq!(
            ForwardSpec::parse("0.0.0.0:8082:localhost:8080", false).unwrap(),
            ForwardSpec {
                bind_addr: "0.0.0.0".into(),
                bind_port: 8082,
                target_host: "localhost".into(),
                target_port: 8080,
            }
        );
        assert_eq!(
            ForwardSpec::parse("*:5900:127.0.0.1:5900", false).unwrap().bind_addr,
            "0.0.0.0"
        );
        assert_eq!(
            ForwardSpec::parse("*:4422:127.0.0.1:22", true).unwrap().bind_addr,
            ""
        );
        assert_eq!(
            ForwardSpec::parse("[::1]:8080:127.0.0.1:80", false).unwrap().bind_addr,
            "::1"
        );
        assert!(ForwardSpec::parse("bad:spec", false).is_err());
    }

    #[test]
    fn dynamic_forward_spec_parsing() {
        assert_eq!(
            DynamicForwardSpec::parse("1080").unwrap(),
            DynamicForwardSpec {
                bind_addr: "127.0.0.1".into(),
                bind_port: 1080,
            }
        );
        assert_eq!(
            DynamicForwardSpec::parse("127.0.0.1:1080").unwrap(),
            DynamicForwardSpec {
                bind_addr: "127.0.0.1".into(),
                bind_port: 1080,
            }
        );
        assert_eq!(
            DynamicForwardSpec::parse("*:1080").unwrap().bind_addr,
            "0.0.0.0"
        );
        assert_eq!(
            DynamicForwardSpec::parse("[::1]:1080").unwrap().bind_addr,
            "::1"
        );
        assert!(DynamicForwardSpec::parse("127.0.0.1:1080:extra").is_err());
        assert!(DynamicForwardSpec::parse("notaport").is_err());
    }

    #[test]
    fn option_parsing() {
        let mut opts = ConnectOptions::default();
        let mut fail = None;
        apply_option("StrictHostKeyChecking=no", &mut opts, &mut fail);
        apply_option("UserKnownHostsFile=/dev/null", &mut opts, &mut fail);
        apply_option("ServerAliveInterval=15", &mut opts, &mut fail);
        apply_option("ServerAliveCountMax=3", &mut opts, &mut fail);
        apply_option("ExitOnForwardFailure=yes", &mut opts, &mut fail);
        apply_option("ProxyCommand=/data/bin/mango-cf-access.sh %h", &mut opts, &mut fail);
        assert_eq!(opts.strict_host_key_checking.as_deref(), Some("no"));
        assert_eq!(opts.user_known_hosts_file.as_deref(), Some("/dev/null"));
        assert_eq!(opts.server_alive_interval, Some(15));
        assert_eq!(opts.server_alive_count_max, Some(3));
        assert_eq!(fail, Some(true));
        assert_eq!(
            opts.proxy_command.as_deref(),
            Some("/data/bin/mango-cf-access.sh %h")
        );
    }

    #[test]
    fn keygen_keeps_the_private_key_private() {
        let dir = crate::sftp_server::tests::temp_dir("keygen");
        let key = dir.join(".ssh/id_ed25519");
        let path = key.to_str().unwrap();
        assert_eq!(keygen(path, || panic!("nothing to overwrite")), 0);
        let mode = |p: &Path| fs::metadata(p).unwrap().mode() & 0o777;
        assert_eq!((mode(&key), mode(&dir.join(".ssh"))), (0o600, 0o700));
        let first = fs::read(&key).unwrap();
        assert_eq!(keygen(path, || false), 1);
        assert_eq!(fs::read(&key).unwrap(), first);
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(keygen(path, || true), 0);
        assert_ne!(fs::read(&key).unwrap(), first);
        assert_eq!(mode(&key), 0o600);
        let _ = fs::remove_dir_all(&dir);
    }
}
