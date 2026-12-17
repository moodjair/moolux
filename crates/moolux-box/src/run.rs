//! `box run`: namespaces, a minimal /dev, reduced capabilities and cgroup limits.

use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};

use crate::{image, procs, seccomp};

const CGROUP: &str = "/sys/fs/cgroup";
/// chown, dac_override, fowner, fsetid, kill, setgid, setuid, setpcap,
/// net_bind_service, setfcap. Everything else is dropped.
const KEPT_CAPABILITIES: [u32; 10] = [0, 1, 3, 4, 5, 6, 7, 8, 10, 31];

#[derive(Default, Debug)]
struct Options {
    memory: Option<u64>,
    cpus: Option<f64>,
    pids: Option<u64>,
    env: Vec<(String, String)>,
    volumes: Vec<(String, String)>,
    dir: Option<String>,
    detach: bool,
    /// The root filesystem cannot be written (volumes and tmpfs mounts can).
    read_only: bool,
    tmpfs: Vec<String>,
    /// No network but the loopback.
    no_network: bool,
    /// A network of its own, reaching the world through the host (veth pair and NAT).
    private_net: bool,
    no_seccomp: bool,
    name: String,
    command: Vec<String>,
}

fn size(text: &str) -> Option<u64> {
    let (digits, unit) = match text.as_bytes().last()? {
        b'k' | b'K' => (&text[..text.len() - 1], 1 << 10),
        b'm' | b'M' => (&text[..text.len() - 1], 1 << 20),
        b'g' | b'G' => (&text[..text.len() - 1], 1 << 30),
        _ => (text, 1),
    };
    digits.parse::<u64>().ok()?.checked_mul(unit)
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{} needs a value", a));
        let bad = |v: &String| format!("invalid value for {}: '{}'", a, v);
        match a.as_str() {
            "--memory" => {
                let v = value()?;
                o.memory = Some(size(v).filter(|&n| n >= 1 << 20).ok_or_else(|| bad(v))?);
            }
            "--cpus" => {
                let v = value()?;
                let n = v.parse::<f64>().ok().filter(|n| (0.01..=1024.0).contains(n));
                o.cpus = Some(n.ok_or_else(|| bad(v))?);
            }
            "--pids" => {
                let v = value()?;
                o.pids = Some(v.parse().ok().filter(|&n| n >= 2).ok_or_else(|| bad(v))?);
            }
            "--env" => {
                let v = value()?;
                let (k, val) = v.split_once('=').ok_or_else(|| bad(v))?;
                o.env.push((k.into(), val.into()));
            }
            "--volume" => {
                let v = value()?;
                let (host, inside) = v.split_once(':').ok_or_else(|| bad(v))?;
                if !host.starts_with('/') || !inside.starts_with('/') || inside.contains("..") {
                    return Err(bad(v));
                }
                o.volumes.push((host.into(), inside.into()));
            }
            "--dir" => o.dir = Some(value()?.clone()),
            "--read-only" => o.read_only = true,
            "--tmpfs" => {
                let v = value()?;
                if !v.starts_with('/') || v.contains("..") {
                    return Err(bad(v));
                }
                o.tmpfs.push(v.clone());
            }
            "--net" => {
                let v = value()?;
                (o.no_network, o.private_net) = match v.as_str() {
                    "none" => (true, false),
                    "host" => (false, false),
                    "private" => (false, true),
                    _ => return Err(bad(v)),
                };
            }
            "--no-seccomp" => o.no_seccomp = true,
            "-d" | "--detach" => o.detach = true,
            flag if flag.starts_with('-') => return Err(format!("unknown option {}", flag)),
            name => {
                o.name = name.into();
                o.command = it.by_ref().cloned().collect();
            }
        }
    }
    if o.name.is_empty() {
        return Err("usage: box run [options] NAME [command...]".into());
    }
    Ok(o)
}

fn check(what: &str, result: libc::c_int) -> Result<(), String> {
    if result == 0 {
        return Ok(());
    }
    Err(format!("{}: {}", what, io::Error::last_os_error()))
}

fn c(s: impl AsRef<std::ffi::OsStr>) -> Result<CString, String> {
    CString::new(s.as_ref().as_encoded_bytes()).map_err(|_| "path contains NUL".into())
}

fn mount(source: &str, target: &Path, kind: &str, flags: libc::c_ulong, data: &str) -> Result<(), String> {
    let (s, t, k, d) = (c(source)?, c(target)?, c(kind)?, c(data)?);
    // SAFETY: all pointers are NUL-terminated strings that outlive the call.
    let r = unsafe { libc::mount(s.as_ptr(), t.as_ptr(), k.as_ptr(), flags, d.as_ptr().cast()) };
    check(&format!("mount {}", target.display()), r)
}

/// A directory inside the root. Links in the image must not redirect mounts to the host.
fn inside(root: &Path, path: &str) -> Result<PathBuf, String> {
    let mut at = root.to_path_buf();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(format!("{} is a symbolic link in the image", path));
            }
            Ok(_) => {}
            Err(_) => fs::create_dir(&at).map_err(|e| format!("{}: {}", at.display(), e))?,
        }
    }
    Ok(at)
}

fn set_up_dev(root: &Path) -> Result<(), String> {
    let dev = inside(root, "/dev")?;
    mount("tmpfs", &dev, "tmpfs", libc::MS_NOSUID, "mode=0755")?;
    for (name, major, minor) in [
        ("null", 1, 3),
        ("zero", 1, 5),
        ("full", 1, 7),
        ("random", 1, 8),
        ("urandom", 1, 9),
        ("tty", 5, 0),
    ] {
        let path = c(dev.join(name))?;
        // SAFETY: valid NUL-terminated path.
        let r = unsafe { libc::mknod(path.as_ptr(), libc::S_IFCHR | 0o666, libc::makedev(major, minor)) };
        check(name, r)?;
        // SAFETY: as above; mknod is subject to the umask.
        unsafe { libc::chmod(path.as_ptr(), 0o666) };
    }
    let pts = inside(root, "/dev/pts")?;
    mount("devpts", &pts, "devpts", libc::MS_NOSUID, "newinstance,ptmxmode=0666,mode=0620")?;
    let shm = inside(root, "/dev/shm")?;
    mount("tmpfs", &shm, "tmpfs", libc::MS_NOSUID | libc::MS_NODEV, "mode=1777")?;
    for (link, target) in [
        ("ptmx", "pts/ptmx"),
        ("fd", "/proc/self/fd"),
        ("stdin", "/proc/self/fd/0"),
        ("stdout", "/proc/self/fd/1"),
        ("stderr", "/proc/self/fd/2"),
    ] {
        std::os::unix::fs::symlink(target, dev.join(link)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn read_only(path: &Path) -> Result<(), String> {
    let p = path.to_str().ok_or("bad path")?;
    mount(p, path, "", libc::MS_BIND | libc::MS_REC, "")?;
    mount(p, path, "", libc::MS_BIND | libc::MS_REMOUNT | libc::MS_RDONLY, "")
}

/// Everything below runs inside the new namespaces, as process 1.
fn enter(o: &Options, root: &Path) -> Result<(), String> {
    // Nothing mounted from here on is visible to the host.
    mount("none", Path::new("/"), "", libc::MS_REC | libc::MS_PRIVATE, "")?;
    let r = root.to_str().ok_or("bad path")?;
    mount(r, root, "", libc::MS_BIND | libc::MS_REC, "")?;

    let proc = inside(root, "/proc")?;
    mount("proc", &proc, "proc", libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC, "")?;
    // Root can write these without any capability, and they affect the whole machine.
    for part in ["sys", "sysrq-trigger", "irq", "bus"] {
        let p = proc.join(part);
        if p.exists() {
            read_only(&p)?;
        }
    }
    if proc.join("kcore").exists() {
        mount("/dev/null", &proc.join("kcore"), "", libc::MS_BIND, "")?;
    }
    let sys = inside(root, "/sys")?;
    let flags = libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    mount("sysfs", &sys, "sysfs", flags, "")?;
    set_up_dev(root)?;

    // Name resolution, shared with the host.
    if Path::new("/etc/resolv.conf").exists() {
        let target = inside(root, "/etc")?.join("resolv.conf");
        if fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
            fs::remove_file(&target).map_err(|e| e.to_string())?;
        }
        if !target.exists() {
            fs::write(&target, "").map_err(|e| e.to_string())?;
        }
        mount("/etc/resolv.conf", &target, "", libc::MS_BIND, "")?;
    }
    for (host, to) in &o.volumes {
        let target = inside(root, to)?;
        mount(host, &target, "", libc::MS_BIND | libc::MS_REC, "")?;
    }

    // Writable scratch space for a read-only root: asked for, and /tmp and /run when present.
    let mut scratch = o.tmpfs.clone();
    if o.read_only {
        for dir in ["/tmp", "/run"] {
            let at = root.join(dir.trim_start_matches('/'));
            if fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir()) && !scratch.iter().any(|t| t == dir) {
                scratch.push(dir.into());
            }
        }
    }
    for dir in &scratch {
        let target = inside(root, dir)?;
        mount("tmpfs", &target, "tmpfs", libc::MS_NOSUID | libc::MS_NODEV, "mode=1777")?;
    }
    if o.read_only {
        read_only(root)?;
    }
    if o.no_network {
        loopback_up()?;
    }

    // The initramfs cannot be pivoted away from, so move the new root over it.
    std::env::set_current_dir(root).map_err(|e| e.to_string())?;
    mount(".", Path::new("/"), "", libc::MS_MOVE, "")?;
    std::os::unix::fs::chroot(".").map_err(|e| format!("chroot: {}", e))?;
    std::env::set_current_dir("/").map_err(|e| e.to_string())?;
    // SAFETY: valid pointer and length.
    unsafe { libc::sethostname(o.name.as_ptr().cast(), o.name.len()) };
    drop_capabilities()?;
    if o.no_seccomp {
        Ok(())
    } else {
        seccomp::install()
    }
}

fn pipe() -> Result<(i32, i32), String> {
    let mut fds = [0; 2];
    // SAFETY: two integers are valid for the call.
    check("pipe", unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) })?;
    Ok((fds[0], fds[1]))
}

/// The /30 for container number `k`: (host address, container address) inside 10.77.0.0/16.
pub(crate) fn subnet(k: u32) -> (String, String) {
    let base = (k % 16384) * 4;
    let (a, b) = ((base >> 8) & 255, base & 255);
    (format!("10.77.{}.{}", a, b + 1), format!("10.77.{}.{}", a, b + 2))
}

fn tool(program: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("{}: {}", program, e))?;
    if out.status.success() {
        Ok(())
    } else {
        let text = String::from_utf8_lossy(&[out.stderr, out.stdout].concat()).trim().to_string();
        Err(format!("{} {}: {}", program, args.join(" "), text))
    }
}

/// In the container's namespace, before it has a root of its own: say it exists, wait for
/// its end of the veth pair, and set it up.
fn private_network(ready: i32, go: i32) -> Result<(), String> {
    // SAFETY: plain system calls on descriptors this process owns.
    unsafe {
        check("unshare net", libc::unshare(libc::CLONE_NEWNET))?;
        libc::write(ready, b"1".as_ptr().cast(), 1);
    }
    let mut text = Vec::new();
    // SAFETY: the descriptor is ours and closed once; `File` takes it over.
    std::io::Read::read_to_end(&mut unsafe { <fs::File as std::os::fd::FromRawFd>::from_raw_fd(go) }, &mut text).map_err(|e| e.to_string())?;
    // SAFETY: closing the descriptor this side no longer needs.
    unsafe { libc::close(ready) };
    let text = String::from_utf8_lossy(&text).to_string();
    let Some((host, guest)) = text.trim().split_once(' ') else {
        return Err("the network could not be made".into());
    };
    loopback_up()?;
    tool("ip", &["addr", "add", &format!("{}/30", guest), "dev", "eth0"])?;
    tool("ip", &["link", "set", "eth0", "up"])?;
    tool("ip", &["route", "add", "default", "via", host])
}

/// In the host's namespace: make the pair, give the container its end, set up NAT.
/// `ip` is started after the unshare, so it lives in the container's pid namespace, where the
/// container's first process is number 1 (the number it has for the host is not known there).
fn host_side(ready: i32, go: i32) -> Result<(), String> {
    // SAFETY: plain read of one byte from a pipe this process owns.
    let mut byte = 0u8;
    let n = unsafe { libc::read(ready, (&mut byte as *mut u8).cast(), 1) };
    unsafe { libc::close(ready) };
    if n != 1 {
        return Err("the container did not start".into());
    }
    let mut made = None;
    let mut last = String::from("no free veth name (vb0..vb63)");
    for k in 0..64 {
        let name = format!("vb{}", k);
        if Path::new("/sys/class/net").join(&name).exists() {
            continue;
        }
        match tool("ip", &["link", "add", &name, "type", "veth", "peer", "name", "eth0", "netns", "1"]) {
            Ok(()) => {
                made = Some((k, name));
                break;
            }
            Err(e) => last = e,
        }
    }
    let (k, name) = made.ok_or(last)?;
    let (host, guest) = subnet(k);
    tool("ip", &["addr", "add", &format!("{}/30", host), "dev", &name])?;
    tool("ip", &["link", "set", &name, "up"])?;
    tool("netctl", &["boxnat", "on", "10.77.0.0/16"])?;
    // The container sets up its own end, and learns the addresses from this line.
    // SAFETY: the descriptor is ours; `File` closes it, which ends the child's read.
    let mut pipe = unsafe { <fs::File as std::os::fd::FromRawFd>::from_raw_fd(go) };
    std::io::Write::write_all(&mut pipe, format!("{} {}\n", host, guest).as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

/// A network namespace of its own starts with `lo` down.
fn loopback_up() -> Result<(), String> {
    // SAFETY: a plain datagram socket, closed below; the request structure is zeroed first.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
        if fd < 0 {
            return Err(format!("socket: {}", io::Error::last_os_error()));
        }
        let mut request: libc::ifreq = std::mem::zeroed();
        for (i, b) in b"lo".iter().enumerate() {
            request.ifr_name[i] = *b as libc::c_char;
        }
        let mut result = libc::ioctl(fd, libc::SIOCGIFFLAGS as _, &mut request);
        if result == 0 {
            request.ifr_ifru.ifru_flags |= (libc::IFF_UP | libc::IFF_RUNNING) as libc::c_short;
            result = libc::ioctl(fd, libc::SIOCSIFFLAGS as _, &mut request);
        }
        libc::close(fd);
        check("loopback up", result)
    }
}

fn drop_capabilities() -> Result<(), String> {
    let kept: u64 = KEPT_CAPABILITIES.iter().fold(0, |m, &cap| m | 1 << cap);
    for cap in 0..64u64 {
        if kept & (1 << cap) == 0 {
            // SAFETY: plain prctl; unknown capability numbers just return an error.
            unsafe { libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0) };
        }
    }
    #[repr(C)]
    struct Header {
        version: u32,
        pid: i32,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Data {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    let header = Header {
        version: 0x2008_0522,
        pid: 0,
    };
    let word = |w: u32| Data {
        effective: w,
        permitted: w,
        inheritable: 0,
    };
    let data = [word(kept as u32), word((kept >> 32) as u32)];
    // SAFETY: the structures match the version 3 capset ABI.
    let r = unsafe { libc::syscall(libc::SYS_capset, &header, data.as_ptr()) };
    check("capset", r as libc::c_int)?;
    // SAFETY: plain prctl.
    let r = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    check("no_new_privs", r)
}

/// Fill what the command line left out from what the image says (see `oci::settings`):
/// its command, environment and working folder.
fn defaults(o: &mut Options, kept: &str) {
    let of = |key: &str| kept.lines().filter_map(|l| l.split_once('=')).filter(|p| p.0 == key).map(|p| p.1.to_string()).collect::<Vec<_>>();
    // A command given replaces the image's arguments, not its entry point.
    let given = std::mem::take(&mut o.command);
    let mut command = of("entrypoint");
    command.extend(if given.is_empty() { of("cmd") } else { given });
    o.command = if command.is_empty() { vec!["/bin/sh".into()] } else { command };
    let mut env: Vec<(String, String)> = of("env").iter().filter_map(|e| e.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
    env.retain(|e| !o.env.iter().any(|g| g.0 == e.0));
    env.append(&mut o.env);
    o.env = env;
    if o.dir.is_none() {
        o.dir = of("dir").pop();
    }
}

/// Put this process (and so the container) into its own limited cgroup.
fn cgroup(o: &Options) -> Result<PathBuf, String> {
    let parent = Path::new(CGROUP).join("box");
    let group = parent.join(format!("{}-{}", o.name, std::process::id()));
    let limited = o.memory.is_some() || o.cpus.is_some() || o.pids.is_some();
    let write = |path: PathBuf, value: String| {
        fs::write(&path, value).map_err(|e| format!("{}: {}", path.display(), e))
    };
    fs::create_dir_all(&parent).map_err(|e| format!("cgroup: {}", e))?;
    if limited {
        for dir in [Path::new(CGROUP), &parent] {
            write(dir.join("cgroup.subtree_control"), "+cpu +memory +pids".into())?;
        }
    }
    fs::create_dir_all(&group).map_err(|e| format!("cgroup: {}", e))?;
    if let Some(bytes) = o.memory {
        write(group.join("memory.max"), bytes.to_string())?;
        let _ = fs::write(group.join("memory.swap.max"), "0");
    }
    if let Some(cpus) = o.cpus {
        write(group.join("cpu.max"), format!("{} 100000", (cpus * 100_000.0) as u64))?;
    }
    if let Some(n) = o.pids {
        write(group.join("pids.max"), n.to_string())?;
    }
    write(group.join("cgroup.procs"), std::process::id().to_string())?;
    Ok(group)
}

static CHILD: AtomicI32 = AtomicI32::new(0);

extern "C" fn forward(signal: libc::c_int) {
    let child = CHILD.load(Ordering::SeqCst);
    if child > 0 {
        // SAFETY: kill is async-signal-safe.
        unsafe { libc::kill(child, signal) };
    }
}

fn forward_signals(child: i32) {
    CHILD.store(child, Ordering::SeqCst);
    for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGQUIT] {
        // SAFETY: the handler only loads an atomic and calls kill.
        unsafe { libc::signal(s, forward as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
}

fn wait_for(pid: i32) -> i32 {
    let mut status = 0;
    loop {
        // SAFETY: status points to a live integer. -1 also reaps orphans as process 1.
        let done = unsafe { libc::waitpid(-1, &mut status, 0) };
        if done == pid {
            break;
        }
        if done < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return 125;
        }
    }
    let status = std::process::ExitStatus::from_raw(status);
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// Process 1 of the container: start the program, pass on signals, collect children.
fn init(o: &Options, root: &Path, link: Option<(i32, i32)>) -> Result<i32, String> {
    // SAFETY: die with the `box run` process that watches over us.
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) };
    if let Some((ready, go)) = link {
        private_network(ready, go)?;
    }
    enter(o, root)?;
    let term = std::env::var("TERM").unwrap_or_else(|_| "xterm".into());
    let mut command = Command::new(&o.command[0]);
    command
        .args(&o.command[1..])
        .env_clear()
        .env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
        .env("HOME", "/root")
        .env("TERM", term)
        .envs(o.env.iter().map(|(k, v)| (k, v)));
    if let Some(d) = &o.dir {
        command.current_dir(d);
    }
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(|| {
            for s in [libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGPIPE] {
                libc::signal(s, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    match command.spawn() {
        Ok(child) => {
            let pid = child.id() as i32;
            forward_signals(pid);
            Ok(wait_for(pid))
        }
        Err(e) => {
            eprintln!("box: {}: {}", o.command[0], e);
            Ok(127)
        }
    }
}

/// Go to the background: the parent prints and exits, the child keeps the container.
fn detach(name: &str) -> Result<(), String> {
    let log = procs::log_file(name)?;
    let out = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|e| format!("{}: {}", log.display(), e))?;
    let null = fs::File::open("/dev/null").map_err(|e| e.to_string())?;
    fs::create_dir_all("/run/box").map_err(|e| format!("/run/box: {}", e))?;
    // SAFETY: no other threads exist yet, so fork is safe.
    match unsafe { libc::fork() } {
        -1 => Err(format!("fork: {}", io::Error::last_os_error())),
        0 => {
            use std::os::fd::AsRawFd;
            // SAFETY: new session, and standard streams pointed at files we hold open.
            unsafe {
                libc::setsid();
                libc::dup2(null.as_raw_fd(), 0);
                libc::dup2(out.as_raw_fd(), 1);
                libc::dup2(out.as_raw_fd(), 2);
            }
            let _ = fs::write(procs::pid_file(name), std::process::id().to_string());
            Ok(())
        }
        pid => {
            println!("box: {} started in the background (pid {}); box logs {} / box stop {}", name, pid, name, name);
            std::process::exit(0);
        }
    }
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let mut o = parse(args)?;
    let root = image::rootfs(&o.name)?;
    let kept = root.parent().and_then(|home| fs::read_to_string(home.join("config")).ok()).unwrap_or_default();
    defaults(&mut o, &kept);
    if !root.is_dir() {
        return Err(format!("no container named '{}' (box import)", o.name));
    }
    if o.detach {
        if procs::running(&o.name).is_some() {
            return Err(format!("'{}' is already running (box stop {})", o.name, o.name));
        }
        detach(&o.name)?;
    }
    let group = cgroup(&o)?;
    // Pipes for the private network: the child says its namespace exists, the parent says
    // the veth pair is in place (a closed pipe means it could not be made).
    let pipes = if o.private_net { Some((pipe()?, pipe()?)) } else { None };
    let mut flags = libc::CLONE_NEWNS | libc::CLONE_NEWPID | libc::CLONE_NEWUTS | libc::CLONE_NEWIPC;
    if o.no_network {
        flags |= libc::CLONE_NEWNET;
    }
    // SAFETY: no other threads exist, so unshare and fork are safe here.
    let code = check("unshare", unsafe { libc::unshare(flags) }).and_then(|()| {
        // SAFETY: as above; the child only continues in this single thread.
        match unsafe { libc::fork() } {
            -1 => Err(format!("fork: {}", io::Error::last_os_error())),
            0 => {
                let link = pipes.map(|(ready, go)| {
                    // SAFETY: closing the ends this side does not use.
                    unsafe {
                        libc::close(ready.0);
                        libc::close(go.1);
                    }
                    (ready.1, go.0)
                });
                let code = init(&o, &root, link).unwrap_or_else(|e| {
                    eprintln!("box: {}", e);
                    125
                });
                std::process::exit(code);
            }
            pid => {
                if let Some((ready, go)) = pipes {
                    // SAFETY: closing the ends this side does not use.
                    unsafe {
                        libc::close(ready.1);
                        libc::close(go.0);
                    }
                    if let Err(e) = host_side(ready.0, go.1) {
                        eprintln!("box: private network: {}", e);
                        // SAFETY: the child is ours; it dies, and `wait_for` collects it.
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                        wait_for(pid);
                        return Err(e);
                    }
                }
                forward_signals(pid);
                Ok(wait_for(pid))
            }
        }
    });
    if o.detach {
        let _ = fs::remove_file(procs::pid_file(&o.name));
    }
    // Leave the group so that it can be removed.
    let _ = fs::write(Path::new(CGROUP).join("cgroup.procs"), std::process::id().to_string());
    let _ = fs::remove_dir(&group);
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split(' ').map(String::from).collect()
    }

    #[test]
    fn options() {
        assert_eq!(size("256M"), Some(256 << 20));
        assert_eq!(size("x"), None);
        let o = parse(&args("--memory 64M --cpus 0.5 --env A=1 web nginx -g x")).unwrap();
        assert_eq!((o.memory, o.cpus, o.name.as_str()), (Some(64 << 20), Some(0.5), "web"));
        assert_eq!(o.command, ["nginx", "-g", "x"]);
        let mut o = parse(&args("web")).unwrap();
        defaults(&mut o, "");
        assert_eq!(o.command, ["/bin/sh"]);
        let kept = "entrypoint=/docker-entrypoint.sh\ncmd=nginx\ncmd=-g\nenv=A=1\nenv=B=2\ndir=/srv\n";
        let mut o = parse(&args("web")).unwrap();
        defaults(&mut o, kept);
        assert_eq!(o.command, ["/docker-entrypoint.sh", "nginx", "-g"]);
        let mut o = parse(&args("--env A=9 web sh")).unwrap();
        defaults(&mut o, kept);
        assert_eq!((o.command, o.dir.as_deref()), (vec!["/docker-entrypoint.sh".to_string(), "sh".into()], Some("/srv")));
        assert_eq!(o.env, [("B".to_string(), "2".to_string()), ("A".into(), "9".into())]);
        assert!(parse(&args("--volume /a:/b/../c web")).is_err());
        assert!(parse(&args("--bogus web")).is_err());
        let o = parse(&args("--read-only --tmpfs /var/cache --net none --no-seccomp web")).unwrap();
        assert!(o.read_only && o.no_network && o.no_seccomp);
        assert_eq!(o.tmpfs, ["/var/cache"]);
        assert!(!parse(&args("--net host web")).unwrap().no_network);
        let p = parse(&args("--net private web")).unwrap();
        assert!(p.private_net && !p.no_network);
        assert!(parse(&args("--net bogus web")).is_err());
        assert_eq!(subnet(0), ("10.77.0.1".to_string(), "10.77.0.2".to_string()));
        assert_eq!(subnet(1), ("10.77.0.5".to_string(), "10.77.0.6".to_string()));
        assert_eq!(subnet(64), ("10.77.1.1".to_string(), "10.77.1.2".to_string()));
        assert_eq!(subnet(16383).1, "10.77.255.254");
        assert!(parse(&args("--net bridge web")).is_err());
        assert!(parse(&args("--tmpfs ../x web")).is_err());
        assert!(parse(&args("--tmpfs tmp web")).is_err());
    }
}
