//! Programs added from Software that run on a Debian of their own: VS Code, ArtCraft,
//! Remmina, VLC, OnlyOffice, Firefox, tn5250j, Antigravity. That Debian is an overlay over the Chromium add-on (so nothing
//! of it is copied again), kept in /data/apps; its packages are fetched on this machine by
//! its own `apt`, which checks the publisher's signature, only when somebody asks for them.
//! A program runs as the logged-in user, in a view of the file system with that user's
//! home, and keeps whatever sandbox it has.

use std::ffi::CString;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::browser::{mount, own};
use crate::chromium::{Browser, ROOT as LEGACY_BASE};

const DATA: &str = "/data/apps";
/// The Debian that programs run on, apart from the Chromium add-on. Until the add-on bundle
/// carries a Debian of its own, this is a link to the add-on's (see `base`): nothing that is
/// installed moves, and the day the two are separate, only what this names changes.
pub const RUNTIME: &str = "/data/runtimes/debian-base";
const MERGED: &str = "/data/apps/root";

/// Where a program's package comes from.
enum Source {
    Debian,
    /// The publisher's own apt repository: its line, and the key it must be signed with.
    Repository { line: &'static str, key: &'static str },
    /// ArtCraft Launcher's signed release on GitHub.
    ArtCraft,
    /// A program from its project's own archive, pinned by SHA-256 here; the packages are
    /// what it runs on. Unpacked into /opt/ID.
    Archive { version: &'static str, url: &'static str, sha256: &'static str },
}

pub struct App {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// The group of the start menu.
    pub group: &'static str,
    /// Free space asked for before installing, in MB.
    need: u64,
    /// What is installed; the first is the program itself.
    packages: &'static [&'static str],
    source: Source,
    program: &'static str,
    args: &'static [&'static str],
    env: &'static [(&'static str, &'static str)],
    /// A command of the same program for the MooLux terminal.
    command: Option<&'static str>,
}

pub const APPS: [App; 11] = [
    App {
        id: "artcraft",
        name: "ArtCraft Launcher",
        about: "ArtCraft's installer for PdfCraft, WordCraft and the others (from GitHub)",
        group: "Office",
        need: 600,
        packages: &["artcraft-launcher", "libegl1", "libegl-mesa0", "libgl1", "libgl1-mesa-dri", "libwayland-egl1", "libwayland-cursor0", "libxkbcommon-x11-0", "ca-certificates"],
        source: Source::ArtCraft,
        program: "/usr/bin/artcraft-launcher",
        args: &[],
        env: &[],
        command: None,
    },
    App {
        id: "vscode",
        name: "VS Code",
        about: "Microsoft's editor and terms, from packages.microsoft.com. About 1.5 GB",
        group: "Programming",
        need: 2200,
        packages: &["code", "git"],
        // Microsoft (Release signing), BC52 8686 B50D 79E3 39D3 721C EB3E 94AD BE12 29CF.
        source: Source::Repository { line: "https://packages.microsoft.com/repos/code stable main", key: include_str!("../../../scripts/keys/microsoft.asc") },
        program: "/usr/share/code/code",
        args: &["--ozone-platform=wayland", "--disable-gpu", "--password-store=basic"],
        env: &[],
        command: Some("code"),
    },
    App {
        id: "remmina",
        name: "Remmina",
        about: "Remote desktop (RDP and VNC), from Debian. About 350 MB",
        group: "Internet",
        need: 600,
        packages: &["remmina", "remmina-plugin-rdp", "remmina-plugin-vnc"],
        source: Source::Debian,
        program: "/usr/bin/remmina",
        args: &[],
        // GTK 3 draws its own title bar unless told the desktop does.
        env: &[("GDK_BACKEND", "wayland"), ("GTK_CSD", "0")],
        command: Some("remmina"),
    },
    App {
        id: "vlc",
        name: "VLC",
        about: "Media player, from Debian. About 750 MB",
        group: "Media",
        need: 1200,
        // VLC 3's interface only starts on X11, so it gets an X server of its own like OnlyOffice.
        packages: &["vlc", "vlc-plugin-qt", "vlc-plugin-video-output", "libgl1-mesa-dri", "xwayland", "openbox", "xclip"],
        source: Source::Debian,
        program: "/usr/local/bin/moolux-x11",
        args: &["vlc"],
        env: &[],
        command: Some("vlc"),
    },
    App {
        id: "onlyoffice",
        name: "OnlyOffice",
        about: "Office documents, from onlyoffice.com (AGPL). About 1.8 GB",
        group: "Office",
        need: 2800,
        packages: &["onlyoffice-desktopeditors", "xwayland", "openbox", "libcups2", "xclip"],
        // Ascensio System, E09C A29F 6E17 8040 EF22 B409 8320 CA65 CB2D E8E5.
        source: Source::Repository { line: "https://download.onlyoffice.com/repo/debian squeeze main", key: include_str!("../../../scripts/keys/onlyoffice.asc") },
        program: "/usr/local/bin/moolux-x11",
        args: &["onlyoffice-desktopeditors"],
        env: &[],
        command: None,
    },
    App {
        id: "firefox",
        name: "Firefox",
        about: "Web browser (the long-term support release), from Debian. About 300 MB",
        group: "Internet",
        need: 600,
        packages: &["firefox-esr"],
        source: Source::Debian,
        program: "/usr/bin/firefox-esr",
        args: &[],
        // Without these it looks for an X server and draws a second title bar.
        env: &[("MOZ_ENABLE_WAYLAND", "1"), ("GTK_CSD", "0")],
        command: Some("firefox"),
    },
    App {
        id: "tn5250j",
        name: "tn5250j",
        about: "IBM i (AS/400) 5250 terminal, from github.com/tn5250j, with Java. About 500 MB",
        group: "Internet",
        need: 900,
        // Java Swing draws on X11, so it gets an X server of its own like VLC.
        packages: &["default-jre", "xwayland", "openbox", "xclip"],
        source: Source::Archive {
            version: "0.8.0-beta2",
            url: "https://github.com/tn5250j/tn5250j/releases/download/0.8.0-beta2/tn5250j-0.8.0-beta2.tgz",
            sha256: "2d5dd15fbfd7324702e3c2438cd29d81162e737c08a7d982404648b2aa1fadca",
        },
        program: "/usr/local/bin/moolux-x11",
        args: &["tn5250j"],
        env: &[],
        command: Some("tn5250j"),
    },
    App {
        id: "antigravity",
        name: "Antigravity",
        about: "Google's agent application, from antigravity.google. About 700 MB",
        group: "Programming",
        need: 1500,
        // Its libraries are Chromium's; signing in opens a browser through xdg-open.
        packages: &["git", "ca-certificates", "xdg-utils"],
        source: Source::Archive {
            version: "2.40.0",
            url: "https://storage.googleapis.com/antigravity-public/antigravity-hub/2.40.0-5902526466359296/linux-x64/Antigravity.tar.gz",
            sha256: "882cc0a539c703a7c568af7d57975cb66e4977df19843a90b0058829feb6866a",
        },
        program: "/opt/antigravity/antigravity",
        args: &["--ozone-platform=wayland", "--disable-gpu", "--password-store=basic"],
        env: &[],
        command: None,
    },
    App {
        id: "obsidian",
        name: "Obsidian",
        about: "Notes in Markdown files, from obsidian.md. About 400 MB",
        group: "Office",
        need: 900,
        // Electron, like Antigravity: its libraries are Chromium's.
        packages: &["ca-certificates", "xdg-utils"],
        source: Source::Archive {
            version: "1.15.1",
            url: "https://github.com/obsidianmd/obsidian-releases/releases/download/v1.15.1/obsidian-1.15.1.tar.gz",
            sha256: "09074f0635ecf366307d808d0fec06c01a87a0bcc66da6d34126ceece0eb8519",
        },
        program: "/opt/obsidian/obsidian",
        args: &["--ozone-platform=wayland", "--disable-gpu", "--password-store=basic"],
        env: &[],
        command: None,
    },
    App {
        id: "zed",
        name: "Zed",
        about: "Code editor, from zed.dev (GPL). About 350 MB",
        group: "Programming",
        need: 800,
        packages: &["git", "ca-certificates", "libvulkan1", "mesa-vulkan-drivers", "libxkbcommon0", "libasound2"],
        source: Source::Archive {
            version: "1.33.0",
            url: "https://github.com/zed-industries/zed/releases/download/v1.33.0/zed-linux-x86_64.tar.gz",
            sha256: "6faf1458d6b77315b9db8d1e5d2ce8d38bf0b0ed31b70d546abc040760da3eba",
        },
        program: "/opt/zed/bin/zed",
        args: &["--foreground"],
        env: &[],
        command: None,
    },
    App {
        id: "rustyteams",
        name: "Rusty Teams",
        about: "Microsoft Teams chat, a native client from github.com/danieldaeschle/rusty-teams (MIT, unofficial). About 450 MB",
        group: "Internet",
        need: 900,
        // One native program (GPUI); the packages are the libraries it opens, and the Mesa
        // drivers it draws with.
        packages: &["ca-certificates", "xdg-utils", "libglib2.0-0", "libpulse0", "libasound2", "libfontconfig1", "libxcb1", "libxkbcommon0", "libxkbcommon-x11-0", "libwayland-client0", "libegl1", "libgl1-mesa-dri", "libvulkan1", "mesa-vulkan-drivers"],
        source: Source::Archive {
            version: "0.11.0",
            url: "https://github.com/danieldaeschle/rusty-teams/releases/download/v0.11.0/rusty-teams-0.11.0-linux-amd64.tar.gz",
            sha256: "cd90f7ba954dfd2d562c745fef59460b56d1094e9887bc47634b336816ce35f2",
        },
        program: "/opt/rustyteams/teams",
        args: &[],
        env: &[],
        command: Some("rustyteams"),
    },
];

/// What `moolux-x11 tn5250j` finds in the PATH.
const TN5250J: &str = "#!/bin/sh\nexec java -jar /opt/tn5250j/tn5250j.jar \"$@\"\n";

/// ArtCraft Linux Release Signing Key, 2B76 741B 414A AD6C D33E 6312 13A0 05C0 B9D7 C3ED.
const ARTCRAFT_KEY: &str = include_str!("../../../scripts/keys/artcraft.asc");
const ARTCRAFT: &str = "https://github.com/storytold/craft-launcher/releases/latest/download";

/// OnlyOffice and VLC have no Wayland support: each gets an X server of its own, shown as
/// one window. The window manager inside draws nothing around the program and gives it all
/// of the screen (so the desktop's title bar is the only one, and no black frame is left);
/// MOOLUX_TITLE is what the desktop names the window after (Xwayland says "Xwayland on :10").
const X11: &str = r#"#!/bin/sh
n=10
while [ -e /tmp/.X11-unix/X$n ]; do n=$((n+1)); done
case "$1" in
    vlc) export MOOLUX_TITLE="VLC media player" ;;
    onlyoffice-desktopeditors) export MOOLUX_TITLE="ONLYOFFICE" ;;
    *) export MOOLUX_TITLE="$1" ;;
esac
cat > /tmp/openbox-rc.xml <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<openbox_config xmlns="http://openbox.org/3.4/rc">
  <applications>
    <application class="*" type="normal"><decor>no</decor><maximized>yes</maximized></application>
  </applications>
</openbox_config>
EOF
start() {
    Xwayland :$n -nolisten tcp -geometry 1200x700 "$@" &
    x=$!
    i=0
    while [ ! -S /tmp/.X11-unix/X$n ] && kill -0 $x 2>/dev/null && [ $i -lt 100 ]; do sleep 0.2; i=$((i+1)); done
}
# With -decorate the screen inside follows the window's size; the desktop still draws the
# title bar. An X server without it (or one that fails with it) keeps the fixed size.
if Xwayland -help 2>&1 | grep -q -- -decorate; then
    start -decorate
    kill -0 $x 2>/dev/null || start
else
    start
fi
export DISPLAY=:$n QT_QPA_PLATFORM=xcb
openbox --config-file /tmp/openbox-rc.xml &
# Text copied inside goes to the desktop's clipboard file, and what is copied outside
# comes in.
shared=/run/moolux-clipboard
if [ -f $shared ] && command -v xclip >/dev/null; then
    d=$(mktemp -d)
    : >$d/last
    while kill -0 $x 2>/dev/null; do
        if xclip -o -selection clipboard >$d/in 2>/dev/null && [ -s $d/in ] && ! cmp -s $d/in $d/last; then
            cp $d/in $d/last
            cat $d/in >$shared
        elif [ -s $shared ] && ! cmp -s $shared $d/last; then
            cp $shared $d/last
            xclip -i -selection clipboard <$d/last >/dev/null 2>&1
        fi
        sleep 0.5
    done &
fi
"$@"
kill $x
"#;

pub fn find(id: &str) -> Option<&'static App> {
    APPS.iter().find(|a| a.id == id)
}

fn marker(id: &str) -> String {
    format!("{}/installed/{}", DATA, id)
}

/// The version installed, if it is (and the add-on it runs on is there).
pub fn version(id: &str) -> Option<String> {
    let v = fs::read_to_string(marker(id)).ok()?;
    Browser::Chromium.installed().then(|| v.trim().to_string())
}

fn mounted() -> bool {
    fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split_whitespace().nth(1) == Some(MERGED))
}

/// Take the overlay away: before the add-on below it is replaced or removed.
pub fn unmount() {
    if mounted() {
        // SAFETY: plain syscall with a constant path.
        unsafe { libc::umount2(c"/data/apps/root".as_ptr(), libc::MNT_DETACH) };
    }
}

/// Where the programs' Debian is: the runtime folder if it has one, else the Chromium add-on's.
fn base() -> &'static str {
    if Path::new(RUNTIME).join("usr").is_dir() { RUNTIME } else { LEGACY_BASE }
}

/// The runtime folder for what was installed before it existed: a link to the add-on's
/// Debian, so that installed programs and their overlay keep working as they are. Does nothing
/// when the folder is there already or there is no add-on; never moves or deletes anything.
pub fn migrate_runtime(runtime: &Path, legacy: &Path) -> Result<bool, String> {
    if fs::symlink_metadata(runtime).is_ok() || !legacy.join("usr").is_dir() {
        return Ok(false);
    }
    if let Some(parent) = runtime.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {}", parent.display(), e))?;
    }
    std::os::unix::fs::symlink(legacy, runtime).map_err(|e| format!("{}: {}", runtime.display(), e))?;
    Ok(true)
}

/// Show the programs' Debian at /data/apps/root; it stays until a reboot.
fn mount_root() -> Result<(), String> {
    if mounted() {
        return Ok(());
    }
    for d in ["upper", "work", "root", "installed"] {
        fs::create_dir_all(format!("{}/{}", DATA, d)).map_err(|e| format!("{}/{}: {}", DATA, d, e))?;
    }
    let _ = Command::new("/bin/modprobe").arg("overlay").stderr(Stdio::null()).status();
    if let Err(e) = migrate_runtime(Path::new(RUNTIME), Path::new(LEGACY_BASE)) {
        eprintln!("desk: {}", e);
    }
    let options = CString::new(format!("lowerdir={},upperdir={}/upper,workdir={}/work", base(), DATA, DATA)).map_err(|e| e.to_string())?;
    // SAFETY: valid strings.
    let r = unsafe { libc::mount(c"overlay".as_ptr(), c"/data/apps/root".as_ptr(), c"overlay".as_ptr(), 0, options.as_ptr().cast()) };
    if r != 0 {
        return Err(format!("cannot mount {}: {}", MERGED, std::io::Error::last_os_error()));
    }
    Ok(())
}

fn write(path: &str, text: &str, mode: u32) -> Result<(), String> {
    let path = format!("{}{}", MERGED, path);
    if let Some(parent) = Path::new(&path).parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {}", path, e))?;
    }
    fs::write(&path, text).and_then(|()| fs::set_permissions(&path, fs::Permissions::from_mode(mode))).map_err(|e| format!("{}: {}", path, e))
}

/// What `apt` needs that the add-on was packed without.
fn prepare() -> Result<(), String> {
    for d in ["/var/lib/dpkg/info", "/var/lib/dpkg/updates", "/var/lib/dpkg/triggers", "/var/lib/apt/lists/partial", "/var/cache/apt/archives/partial", "/var/log/apt"] {
        fs::create_dir_all(format!("{}{}", MERGED, d)).map_err(|e| e.to_string())?;
    }
    // Stripped Debian roots omit /usr/share/man/man*; packages like openjdk-*-jre-headless
    // fail in `update-alternatives --slave /usr/share/man/man1/...` if the directory is missing.
    for n in 1..=8 {
        fs::create_dir_all(format!("{}/usr/share/man/man{}", MERGED, n)).map_err(|e| e.to_string())?;
    }
    let status = format!("{}/var/lib/dpkg/status", MERGED);
    if !Path::new(&status).exists() {
        // The accounts a new Debian starts with: its packages add their own to these.
        let master = |name: &str| fs::read_to_string(format!("{}/usr/share/base-passwd/{}.master", MERGED, name)).map_err(|e| format!("{}.master: {}", name, e));
        write("/etc/passwd", &(master("passwd")? + "_apt:x:42:65534::/nonexistent:/usr/sbin/nologin\n"), 0o644)?;
        write("/etc/group", &master("group")?, 0o644)?;
        write("/etc/shadow", "", 0o640)?;
        write("/etc/gshadow", "", 0o640)?;
        // Last: its presence says that the rest is done.
        write("/var/lib/dpkg/status", "", 0o644)?;
    }
    write("/etc/apt/apt.conf.d/99moolux", "APT::Sandbox::User \"root\";\nAPT::Install-Recommends \"false\";\nAcquire::Languages \"none\";\n", 0o644)?;
    // Installing must not start services.
    write("/usr/sbin/policy-rc.d", "#!/bin/sh\nexit 101\n", 0o755)?;
    // Programs that try an IPv6 address first should not get stuck on a network without it.
    write("/etc/gai.conf", "precedence ::ffff:0:0/96  100\n", 0o644)?;
    write("/usr/local/bin/moolux-x11", X11, 0o755)
}

/// Run a program of that Debian as root, for installing: its output; the last error it
/// reports when it fails.
fn inside(args: &[&str]) -> Result<String, String> {
    let mut c = Command::new(args[0]);
    c.args(&args[1..]).env_clear().env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin").env("DEBIAN_FRONTEND", "noninteractive").env("HOME", "/root").env("LANG", "C.UTF-8").stdin(Stdio::null());
    // SAFETY: this process has one thread; mounts and a chroot between fork and exec.
    unsafe {
        c.pre_exec(|| {
            let enter = || -> Result<(), String> {
                if libc::unshare(libc::CLONE_NEWNS) != 0 {
                    return Err("unshare".into());
                }
                mount("none", "/", "none", libc::MS_REC | libc::MS_PRIVATE)?;
                for d in ["/dev", "/proc", "/sys"] {
                    mount(d, &format!("{}{}", MERGED, d), "none", libc::MS_BIND | libc::MS_REC)?;
                }
                for d in ["/run", "/tmp"] {
                    mount("tmpfs", &format!("{}{}", MERGED, d), "tmpfs", 0)?;
                }
                mount("/etc/resolv.conf", &format!("{}/etc/resolv.conf", MERGED), "none", libc::MS_BIND)?;
                std::os::unix::fs::chroot(MERGED).map_err(|e| e.to_string())?;
                std::env::set_current_dir("/").map_err(|e| e.to_string())
            };
            enter().map_err(std::io::Error::other)
        });
    }
    let out = c.output().map_err(|e| format!("{}: {}", args[0], e))?;
    let (said, errors) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let log = format!("$ {}\n{}{}", args.join(" "), said, errors);
    let _ = fs::OpenOptions::new().create(true).append(true).open(format!("{}/install.log", DATA)).and_then(|mut f| std::io::Write::write_all(&mut f, log.as_bytes()));
    if out.status.success() {
        return Ok(said.into_owned());
    }
    let why = errors.lines().find(|l| l.starts_with("E:")).or_else(|| errors.lines().rev().find(|l| !l.trim().is_empty())).unwrap_or("failed");
    Err(format!("{} (see {}/install.log)", why, DATA))
}

/// MB free on the data disk.
fn free() -> u64 {
    // SAFETY: zeroed is a valid statvfs to be filled.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid path and struct.
    if unsafe { libc::statvfs(c"/data".as_ptr(), &mut s) } != 0 {
        return u64::MAX;
    }
    (s.f_bavail as u64 * s.f_frsize as u64) >> 20
}

/// The name of ArtCraft's Debian package in its list of checksums, and its checksum.
fn artcraft_package(sums: &str) -> Option<(&str, &str)> {
    sums.lines().find_map(|l| {
        let (sum, name) = l.split_once(char::is_whitespace)?;
        let name = name.trim().trim_start_matches('*').trim_start_matches("./");
        let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
        (plain && name.starts_with("artcraft-launcher-") && name.ends_with("-linux-x86_64.deb")).then_some((name, sum))
    })
}

/// The version in the name of ArtCraft's package.
fn artcraft_version(name: &str) -> &str {
    name.trim_start_matches("artcraft-launcher-").trim_end_matches("-linux-x86_64.deb")
}

/// The name and checksum of ArtCraft's newest package, from its signed list.
fn latest_artcraft() -> Result<(String, String), String> {
    let staging = format!("{}/download-{}", DATA, std::process::id());
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let (sums, signature) = (format!("{}/SHA256SUMS.txt", staging), format!("{}/SHA256SUMS.txt.asc", staging));
    crate::addons::fetch(&format!("{}/SHA256SUMS.txt", ARTCRAFT), &sums)?;
    crate::addons::fetch(&format!("{}/SHA256SUMS.txt.asc", ARTCRAFT), &signature)?;
    crate::addons::check_signature(&sums, &signature, ARTCRAFT_KEY)?;
    let list = fs::read_to_string(&sums).map_err(|e| e.to_string())?;
    let (name, sum) = artcraft_package(&list).ok_or("ArtCraft's list has no package for this computer")?;
    let _ = fs::remove_dir_all(&staging);
    Ok((name.to_string(), sum.to_string()))
}

/// Download ArtCraft's package into the programs' Debian and check it; its path there.
fn fetch_artcraft() -> Result<&'static str, String> {
    let (name, sum) = latest_artcraft()?;
    let deb = format!("{}/var/cache/artcraft-launcher.deb", MERGED);
    crate::addons::fetch(&format!("{}/{}", ARTCRAFT, name), &deb)?;
    crate::addons::check_sum(&deb, &sum)?;
    Ok("/var/cache/artcraft-launcher.deb")
}

/// Download a program's archive, check it, and unpack it into /opt/ID of the Debian.
fn unpack_archive(id: &str, url: &str, sha256: &str) -> Result<(), String> {
    let (inner, folder) = (format!("/var/cache/{}.tgz", id), format!("/opt/{}", id));
    let file = format!("{}{}", MERGED, inner);
    crate::addons::fetch(url, &file)?;
    crate::addons::check_sum(&file, sha256)?;
    let _ = fs::remove_dir_all(format!("{}{}", MERGED, folder));
    fs::create_dir_all(format!("{}{}", MERGED, folder)).map_err(|e| format!("{}: {}", folder, e))?;
    // Most archives hold one folder (zed.app/, Obsidian-1.x/), a few the program itself
    // (Rusty Teams: just `teams`); the folder is dropped only when there is one.
    let unpacked = inside(&["/usr/bin/tar", "-tzf", &inner]).and_then(|listing| {
        let strip = format!("--strip-components={}", strip_depth(&listing));
        inside(&["/usr/bin/tar", "-xzf", &inner, "-C", &folder, &strip, "--no-same-owner"])
    });
    let _ = fs::remove_file(&file);
    unpacked.map(|_| ())
}

/// 1 when every entry of a `tar -t` listing is inside one top folder, else 0.
fn strip_depth(listing: &str) -> u8 {
    let names: Vec<&str> = listing.lines().map(|l| l.trim_start_matches("./")).filter(|l| !l.is_empty()).collect();
    let Some(top) = names.first().map(|n| n.split('/').next().unwrap_or(n)) else {
        return 0;
    };
    let one_folder = names.iter().all(|n| n.split('/').next() == Some(top)) && names.iter().any(|n| n.len() > top.len() + 1 && n.starts_with(&format!("{}/", top)));
    u8::from(one_folder)
}

/// The installed and the newest version from `apt-cache policy`.
fn policy(said: &str) -> Option<(&str, &str)> {
    let field = |name: &str| said.lines().find_map(|l| l.trim().strip_prefix(name)).map(str::trim);
    Some((field("Installed:")?, field("Candidate:")?))
}

/// `VERSION SHA256 URL` as `moolux pkg app` prints it.
fn parse_pin(line: &str) -> Option<(String, String, String)> {
    let mut words = line.split_whitespace();
    let (version, sha256, url) = (words.next()?, words.next()?, words.next()?);
    (sha256.len() == 64 && url.starts_with("https://")).then(|| (version.to_string(), url.to_string(), sha256.to_string()))
}

/// The version, address and checksum to install of a pinned program: what a newer signed
/// list says (`moolux pkg check` fetches it), or else what this system was built with.
fn pinned(id: &str, version: &str, url: &str, sha256: &str) -> (String, String, String) {
    Command::new("/bin/moolux")
        .args(["pkg", "app", id])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| parse_pin(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_else(|| (version.to_string(), url.to_string(), sha256.to_string()))
}

/// The installed programs whose publisher has a newer version: id and version.
pub fn updates() -> Result<Vec<(&'static str, String)>, String> {
    let mine: Vec<&App> = APPS.iter().filter(|a| version(a.id).is_some()).collect();
    let mut found = Vec::new();
    if mine.is_empty() {
        return Ok(found);
    }
    mount_root()?;
    prepare()?;
    inside(&["/usr/bin/apt-get", "-o", "DPkg::Lock::Timeout=300", "update"])?;
    // Without a list (no network, no update key) the built-in versions still count.
    if mine.iter().any(|a| matches!(a.source, Source::Archive { .. })) {
        let _ = Command::new("/bin/moolux").args(["pkg", "check"]).stdin(Stdio::null()).output();
    }
    for app in mine {
        if let Source::Archive { version: built_in, url, sha256 } = app.source {
            let (new, ..) = pinned(app.id, built_in, url, sha256);
            if version(app.id).as_deref() != Some(new.as_str()) {
                found.push((app.id, new));
            }
        } else if let Source::ArtCraft = app.source {
            let (name, _) = latest_artcraft()?;
            let (new, old) = (artcraft_version(&name), version(app.id).unwrap_or_default());
            if old.split('-').next() != Some(new) {
                found.push((app.id, new.to_string()));
            }
        } else if let Some((old, new)) = policy(&inside(&["/usr/bin/apt-cache", "policy", app.packages[0]])?) {
            if old != new {
                found.push((app.id, new.to_string()));
            }
        }
    }
    Ok(found)
}

pub fn install(app: &App) -> Result<(), String> {
    if !Browser::Chromium.installed() {
        return Err("install Chromium first: this runs on its libraries".into());
    }
    let have = free();
    if version(app.id).is_none() && have < app.need {
        return Err(format!("not enough space: {} MB free on /data, {} needs {} MB", have, app.name, app.need));
    }
    crate::addons::set_progress(10, &format!("Preparing {}...", app.name));
    mount_root()?;
    prepare()?;
    let list = format!("/etc/apt/sources.list.d/{}.list", app.id);
    if let Source::Repository { line, key } = app.source {
        let keyring = format!("/usr/share/keyrings/{}.asc", app.id);
        write(&keyring, key, 0o644)?;
        write(&list, &format!("deb [arch=amd64 signed-by={}] {}\n", keyring, line), 0o644)?;
    }
    crate::addons::set_progress(25, "Updating package lists...");
    inside(&["/usr/bin/apt-get", "-o", "DPkg::Lock::Timeout=300", "update"])?;
    // Recover any interrupted package configuration from earlier runs before installing.
    let _ = inside(&["/usr/bin/dpkg", "--configure", "-a"]);
    // Other packages ask it questions while they are unpacked, so it goes first.
    inside(&["/usr/bin/apt-get", "-o", "DPkg::Lock::Timeout=300", "install", "-y", "debconf"])?;
    let mut args = vec!["/usr/bin/apt-get", "-o", "DPkg::Lock::Timeout=300", "install", "-y"];
    let mut packages = app.packages.to_vec();
    if let Source::ArtCraft = app.source {
        crate::addons::set_progress(40, "Downloading ArtCraft...");
        packages[0] = fetch_artcraft()?;
    }
    args.extend(&packages);
    crate::addons::set_progress(55, &format!("Installing {} dependencies...", app.name));
    inside(&args)?;
    let mut archive_version = None;
    if let Source::Archive { version, url, sha256 } = app.source {
        crate::addons::set_progress(75, &format!("Downloading {}...", app.name));
        let (version, url, sha256) = pinned(app.id, version, url, sha256);
        unpack_archive(app.id, &url, &sha256)?;
        archive_version = Some(version);
        if app.id == "tn5250j" {
            write("/usr/local/bin/tn5250j", TN5250J, 0o755)?;
        }
    }
    crate::addons::set_progress(95, &format!("Finishing {}...", app.name));
    let _ = inside(&["/usr/bin/apt-get", "-o", "DPkg::Lock::Timeout=300", "clean"]);
    let _ = fs::remove_file(format!("{}/var/cache/artcraft-launcher.deb", MERGED));
    // The repository's own package may add a second line for the same repository.
    if matches!(app.source, Source::Repository { .. }) {
        for extra in ["/etc/apt/sources.list.d/vscode.sources", "/etc/apt/sources.list.d/onlyoffice.sources"] {
            if extra.contains(app.id) {
                let _ = fs::remove_file(format!("{}{}", MERGED, extra));
            }
        }
    }
    let version = match archive_version {
        Some(version) => version,
        None => inside(&["/usr/bin/dpkg-query", "-W", "-f", "${Version}", app.packages[0]])?,
    };
    fs::write(marker(app.id), version.trim()).map_err(|e| e.to_string())?;
    if let Some(command) = app.command {
        fs::create_dir_all("/data/bin").map_err(|e| e.to_string())?;
        let path = format!("/data/bin/{}", command);
        let script = format!("#!/bin/sh\nexec /bin/desk app {} \"$@\"\n", app.id);
        fs::write(&path, script).and_then(|()| fs::set_permissions(&path, fs::Permissions::from_mode(0o755))).map_err(|e| format!("{}: {}", path, e))?;
    }
    Ok(())
}

pub fn remove(app: &App) -> Result<(), String> {
    let others: Vec<&App> = APPS.iter().filter(|a| a.id != app.id && Path::new(&marker(a.id)).exists()).collect();
    if let Some(command) = app.command {
        let _ = fs::remove_file(format!("/data/bin/{}", command));
    }
    let _ = fs::remove_file(marker(app.id));
    // With the last one the whole Debian goes, which frees all of it.
    if others.is_empty() {
        unmount();
        return fs::remove_dir_all(DATA).map_err(|e| format!("{}: {}", DATA, e));
    }
    mount_root()?;
    if let Source::Archive { .. } = app.source {
        let _ = fs::remove_dir_all(format!("{}/opt/{}", MERGED, app.id));
        let _ = fs::remove_file(format!("{}/usr/local/bin/{}", MERGED, app.id));
    }
    let mine: Vec<&str> = app.packages.iter().copied().filter(|p| !others.iter().any(|o| o.packages.contains(p))).collect();
    let _ = fs::remove_file(format!("{}/etc/apt/sources.list.d/{}.list", MERGED, app.id));
    let mut args = vec!["/usr/bin/apt-get", "-o", "DPkg::Lock::Timeout=300", "remove", "--purge", "--autoremove", "-y"];
    args.extend(mine);
    inside(&args).map(|_| ())
}

/// The first `Name=` and `Exec=` of a .desktop file's main section. Read with care: the
/// user can put anything in that folder, and the desktop reads it as root.
pub fn desktop_file(path: &Path) -> Option<(String, String)> {
    parse_desktop(&desktop_text(path)?)
}

fn desktop_text(path: &Path) -> Option<String> {
    let file = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(16 * 1024).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The `MimeType=` list of a .desktop file's main section.
fn parse_mimes(text: &str) -> Vec<String> {
    let mut main = false;
    for line in text.lines() {
        if line.starts_with('[') {
            main = line.trim() == "[Desktop Entry]";
        } else if main {
            if let Some(v) = line.strip_prefix("MimeType=") {
                return v.split(';').map(str::trim).filter(|m| !m.is_empty()).map(String::from).collect();
            }
        }
    }
    Vec::new()
}

/// The types a program takes when its entry does not say (the launcher's do not): told by its
/// name. `PdfCraft` has no `MimeType=` line, only `Categories=Office;Viewer;`.
fn mimes_by_name(name: &str) -> Vec<String> {
    let n = name.to_ascii_lowercase();
    let list: &[&str] = if n.contains("pdf") {
        &["application/pdf"]
    } else if n.contains("photo") || n.contains("light") || n.contains("image") {
        &["image/*"]
    } else {
        &[]
    };
    list.iter().map(|m| m.to_string()).collect()
}

/// The type of a file by its name, for the kinds an installed program is offered for.
pub fn mime_of(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp3" | "ogg" | "wav" | "flac" | "m4a" => "audio/x-generic",
        "mp4" | "mkv" | "webm" | "avi" | "mov" => "video/x-generic",
        "txt" | "md" => "text/plain",
        _ => return None,
    })
}

/// Whether a program that lists `mimes` takes a file of type `mime` (`image/*` counts).
pub fn mime_matches(mimes: &[String], mime: &str) -> bool {
    let group = mime.split('/').next().unwrap_or("");
    mimes.iter().any(|m| m == mime || m.strip_suffix("/*").is_some_and(|g| g == group))
}

/// The programs the launcher installed that take the file `name`: their names and entries.
pub fn entries_for_file(home: &str, name: &str) -> Vec<(String, PathBuf)> {
    let Some(mime) = mime_of(name) else { return Vec::new() };
    user_entries(home)
        .into_iter()
        .filter(|(name, path)| {
            let mut mimes = desktop_text(path).map(|t| parse_mimes(&t)).unwrap_or_default();
            if mimes.is_empty() {
                mimes = mimes_by_name(name);
            }
            mime_matches(&mimes, mime)
        })
        .collect()
}

fn parse_desktop(text: &str) -> Option<(String, String)> {
    let mut main = false;
    let (mut name, mut exec) = (None, None);
    for line in text.lines() {
        if line.starts_with('[') {
            main = line.trim() == "[Desktop Entry]";
        } else if main {
            if line.trim() == "NoDisplay=true" {
                return None;
            }
            if let Some(v) = line.strip_prefix("Name=") {
                name.get_or_insert_with(|| v.chars().filter(|c| !c.is_control()).take(24).collect::<String>());
            }
            if let Some(v) = line.strip_prefix("Exec=") {
                exec.get_or_insert_with(|| v.to_string());
            }
        }
    }
    Some((name?, exec?))
}

/// An `Exec=` line as arguments: quotes taken off, the %f-like places left out.
fn words(exec: &str) -> Vec<String> {
    let (mut all, mut word, mut quoted, mut escaped, mut any) = (Vec::new(), String::new(), false, false, false);
    for c in exec.chars() {
        match c {
            c if escaped => {
                word.push(c);
                escaped = false;
            }
            '\\' => escaped = true,
            '"' => (quoted, any) = (!quoted, true),
            ' ' if !quoted => {
                if any || !word.is_empty() {
                    all.push(std::mem::take(&mut word));
                }
                any = false;
            }
            c => word.push(c),
        }
    }
    if any || !word.is_empty() {
        all.push(word);
    }
    all.retain(|w| !(w.len() == 2 && w.starts_with('%')));
    all
}

/// Whether an `Exec=` line is the launcher itself (it has its own entry): its program with
/// nothing but options and field codes after it. A line that gives it something to start
/// (`artcraft-launcher --launch pdfcraft`) is an installed program's.
fn is_launcher_itself(exec: &str) -> bool {
    let w = words(exec);
    w.first().is_some_and(|p| p.rsplit('/').next() == Some("artcraft-launcher")) && w[1..].iter().all(|a| a.starts_with('-') || a.starts_with('%')) && !w[1..].iter().any(|a| a.starts_with("--launch") || a.starts_with("--app") || a.starts_with("--run"))
}

/// The folders the launcher's entries are in for a session: the user's own, and, in a root
/// session (whose programs run as nobody, at /data/downloads), the nobody's.
pub(crate) fn entry_dirs(home: &str) -> Vec<String> {
    let mut dirs = vec![format!("{}/.local/share/applications", home)];
    if home == "/root" {
        dirs.push("/data/downloads/.local/share/applications".into());
    }
    dirs
}

/// What the installed ArtCraft Launcher has put in the user's menu: names and files.
pub fn user_entries(home: &str) -> Vec<(String, PathBuf)> {
    if version("artcraft").is_none() {
        return Vec::new();
    }
    let mut found: Vec<(String, PathBuf)> = entry_dirs(home)
        .into_iter()
        .flat_map(|dir| fs::read_dir(dir).into_iter().flatten().flatten().take(64).map(|e| e.path()).collect::<Vec<_>>())
        .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
        .filter_map(|p| desktop_file(&p).filter(|(_, exec)| !is_launcher_itself(exec)).map(|(name, _)| (name, p)))
        .collect();
    found.sort();
    found.dedup_by(|a, b| a.0 == b.0);
    found
}

/// Where an AppImage is unpacked to be run: one folder per file and version, so a newer
/// AppImage is unpacked afresh and the old folder can go.
fn appimage_clean(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect()
}

fn appimage_key(name: &str, size: u64, mtime: i64) -> String {
    format!("{}-{}-{}", appimage_clean(name), size, mtime)
}

/// The part of an AppImage's name before its version ("pdfcraft-"), which its unpackings share.
fn appimage_program(name: &str) -> String {
    appimage_clean(name.split(|c: char| c.is_ascii_digit()).next().unwrap_or(name))
}

/// An AppImage cannot be mounted here (no FUSE), and running it with
/// `APPIMAGE_EXTRACT_AND_RUN` unpacks it into /tmp, which is memory, at every start. Unpack
/// it once, into the user's cache, and give the `AppRun` to start. Done with the user's rights.
fn appimage_unpacked(image: &str, home: &str) -> Result<PathBuf, String> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(image).map_err(|e| format!("{}: {}", image, e))?;
    let name = Path::new(image).file_name().and_then(|n| n.to_str()).unwrap_or("app");
    let base = PathBuf::from(format!("{}/.cache/moolux-appimage", home));
    let key = appimage_key(name, meta.len(), meta.mtime());
    let ready = base.join(&key).join("squashfs-root");
    if ready.join("AppRun").exists() {
        return Ok(ready);
    }
    fs::create_dir_all(&base).map_err(|e| format!("{}: {}", base.display(), e))?;
    // Older unpackings of the same program go; a half-done one is started again.
    let program = appimage_program(name);
    if program.len() >= 3 {
        for old in fs::read_dir(&base).into_iter().flatten().flatten() {
            let n = old.file_name().to_string_lossy().into_owned();
            if n.starts_with(&program) && n != key {
                let _ = fs::remove_dir_all(old.path());
            }
        }
    }
    let part = base.join(format!("{}.part", key));
    let _ = fs::remove_dir_all(&part);
    fs::create_dir_all(&part).map_err(|e| e.to_string())?;
    let status = Command::new(image).arg("--appimage-extract").current_dir(&part).env("APPIMAGE_EXTRACT_AND_RUN", "1").stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(|e| format!("{}: {}", image, e))?;
    if !status.success() || !part.join("squashfs-root/AppRun").exists() {
        let _ = fs::remove_dir_all(&part);
        return Err(format!("{}: could not be unpacked", name));
    }
    fs::rename(&part, base.join(&key)).map_err(|e| e.to_string())?;
    Ok(ready)
}

/// `desk app ID [FILE...]`, or `desk app artcraft --entry FILE.desktop` for what the
/// launcher installed.
pub fn run(args: &[String]) -> Result<(), String> {
    let app = args.first().and_then(|a| find(a)).ok_or("usage: desk app artcraft|vscode|remmina|vlc|onlyoffice|firefox|tn5250j|antigravity|obsidian|zed|rustyteams [FILE...]")?;
    if version(app.id).is_none() {
        return Err(format!("{} is not installed: see Software in the menu", app.name));
    }
    // SAFETY: plain getter.
    if unsafe { libc::getuid() } != 0 || std::env::var_os("DESK_UID").is_none() {
        // The desktop starts it; names of files are made whole first.
        let here = std::env::current_dir().unwrap_or_else(|_| "/".into());
        let whole: Vec<String> = args[1..].iter().map(|a| if !a.starts_with('-') && !a.contains("://") && here.join(a).exists() { here.join(a).to_string_lossy().into_owned() } else { a.clone() }).collect();
        let mut send = vec!["app", app.id];
        send.extend(whole.iter().map(String::as_str));
        return crate::ipc::open(&send);
    }
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u32>().ok()).ok_or(format!("bad {}", name));
    let (session_uid, session_gid) = (number("DESK_UID")?, number("DESK_GID")?);
    // As with the browsers, a root session's programs are nobody's.
    let (uid, gid) = if session_uid == 0 { (65534, 65534) } else { (session_uid, session_gid) };
    let name = std::env::var("USER").unwrap_or_else(|_| "root".into());
    let home = if session_uid == 0 {
        fs::create_dir_all("/data/downloads").map_err(|e| e.to_string())?;
        own("/data/downloads", uid, gid)?;
        "/data/downloads".to_string()
    } else {
        std::env::var("HOME").map_err(|_| "no HOME".to_string())?
    };
    let tmp = format!("/run/chromium/{}", uid);
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    own(&tmp, uid, gid)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    mount_root()?;
    // What this program may reach: the user's own choices, which only take things away.
    let perms = crate::appperms::load(&home, app.id);

    // SAFETY: plain unshare of the mount namespace.
    if unsafe { libc::unshare(libc::CLONE_NEWNS) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // No network: a network namespace with nothing in it (the desktop's own sockets are files).
    // SAFETY: plain unshare.
    if !perms.network && unsafe { libc::unshare(libc::CLONE_NEWNET) } != 0 {
        return Err(format!("cannot cut {} off the network: {}", app.name, std::io::Error::last_os_error()));
    }
    // As for the browsers: USB sticks plugged in or out later are seen (chromium.rs).
    mount("none", "/", "none", libc::MS_REC | libc::MS_SLAVE)?;
    mount(MERGED, MERGED, "none", libc::MS_BIND)?;
    let at = |p: &str| format!("{}{}", MERGED, p);
    for d in ["/dev", "/proc", "/sys"] {
        mount(d, &at(d), "none", libc::MS_BIND | libc::MS_REC)?;
    }
    for d in ["/dev/shm", "/run"] {
        mount("tmpfs", &at(d), "tmpfs", libc::MS_NOSUID | libc::MS_NODEV)?;
    }
    fs::set_permissions(at("/dev/shm"), fs::Permissions::from_mode(0o1777)).map_err(|e| e.to_string())?;
    mount(&tmp, &at("/tmp"), "none", libc::MS_BIND)?;
    // The user's own files at their own place, and the USB sticks.
    for d in [home.as_str(), "/media"] {
        if Path::new(d).is_dir() {
            fs::create_dir_all(at(d)).map_err(|e| e.to_string())?;
            // Without the home folder the program starts in an empty one of its own.
            if d == home && !perms.home {
                continue;
            }
            mount(d, &at(d), "none", libc::MS_BIND | libc::MS_REC)?;
        }
    }
    // Camera and microphone: the device files are covered with an empty one.
    let mut devices: Vec<String> = fs::read_dir("/dev").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    devices.extend(fs::read_dir("/dev/snd").into_iter().flatten().flatten().map(|e| format!("snd/{}", e.file_name().to_string_lossy())));
    for name in perms.hidden(&devices) {
        let (device, over) = (format!("/dev/{}", name), at(&format!("/dev/{}", name)));
        if let Err(e) = mount("/dev/null", &over, "none", libc::MS_BIND) {
            return Err(format!("cannot hide {} from {}: {}", device, app.name, e));
        }
    }
    for file in ["/etc/resolv.conf", "/etc/hosts", "/etc/passwd", "/etc/localtime"] {
        if Path::new(file).exists() {
            mount(file, &at(file), "none", libc::MS_BIND)?;
        }
    }
    // The group of the sound devices, as in chromium.rs.
    let audio = if session_uid == 0 { crate::chromium::AUDIO_GROUP } else { gid };
    if session_uid == 0 {
        for device in fs::read_dir("/dev/snd").into_iter().flatten().flatten() {
            let path = device.path();
            std::os::unix::fs::chown(&path, None, Some(audio)).and_then(|()| fs::set_permissions(&path, fs::Permissions::from_mode(0o660))).map_err(|e| format!("{}: {}", path.display(), e))?;
        }
    }
    crate::session::give_cameras(uid, gid);
    // Without the graphics card, programs such as ArtCraft draw on the processor, slowly.
    if std::env::var_os("MOOLUX_SW_GL").is_none() && Path::new("/dev/dri/renderD128").exists() {
        if let Err(e) = crate::chromium::give_gpu(session_uid, uid, gid) {
            eprintln!("desk: {}: no graphics card: {}", app.name, e);
        }
    }
    let groups = fs::read_to_string("/etc/group").unwrap_or_default();
    let mut groups: String = groups.lines().filter(|l| !l.starts_with("audio:")).map(|l| format!("{}\n", l)).collect();
    groups.push_str(&format!("audio:x:{}:\n", audio));
    fs::write(at("/run/group"), groups).map_err(|e| e.to_string())?;
    mount(&at("/run/group"), &at("/etc/group"), "none", libc::MS_BIND)?;
    // The programs on their own X server copy and paste through the desktop's clipboard
    // file, which their helper watches (see X11).
    if session_uid != 0 && app.program.ends_with("/moolux-x11") {
        let file = format!("{}/desk-clipboard", std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/run".into()));
        let made = crate::chromium::as_user(uid, gid, || fs::OpenOptions::new().append(true).create(true).mode(0o600).open(&file).map(drop));
        let shared = made.map_err(|e| format!("{}: {}", file, e)).and_then(|()| {
            fs::File::create(at("/run/moolux-clipboard")).map_err(|e| e.to_string())?;
            crate::chromium::bind_own(&file, &at("/run/moolux-clipboard"), uid, gid)
        });
        if let Err(e) = shared {
            eprintln!("desk: {}: no clipboard: {}", app.name, e);
        }
    }
    // Printing: the programs' libcups finds a server at this socket (see print/cups.rs).
    let downloads = if session_uid == 0 { home.clone() } else { format!("{}/Downloads", home) };
    if session_uid != 0 {
        if let Err(e) = crate::chromium::user_folder(&downloads, uid, gid) {
            eprintln!("desk: {}: {}", app.name, e);
        }
    }
    if let Err(e) = moolux_desk::print::cups::start(&at(moolux_desk::print::cups::SOCKET_IN), uid, gid, &downloads) {
        eprintln!("desk: {}: no printing: {}", app.name, e);
    }
    // The one thing it may ask of the desktop: to open an address (xdg-open, sign-in callbacks).
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", session_uid));
    let door = (|| -> Result<(), String> {
        let _ = fs::create_dir_all(at("/usr/local/bin"));
        fs::File::create(at("/usr/local/bin/xdg-open")).map_err(|e| e.to_string())?;
        mount("/bin/desk", &at("/usr/local/bin/xdg-open"), "none", libc::MS_BIND)?;
        crate::bridge::start(&at(crate::bridge::SOCKET_IN), (uid, gid), (session_uid, session_gid), &runtime, &home)
    })();
    if let Err(e) = door {
        eprintln!("desk: {}: cannot open addresses on the desktop: {}", app.name, e);
    }
    let socket = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| crate::session::SOCKET.into());
    if session_uid == 0 {
        std::os::unix::fs::chown(&socket, None, Some(crate::chromium::AUDIO_GROUP))
            .and_then(|_| fs::set_permissions(&socket, std::os::unix::fs::PermissionsExt::from_mode(0o660)))
            .map_err(|e| format!("{}: {}", socket, e))?;
    }
    fs::File::create(at("/run/wayland-0")).map_err(|e| e.to_string())?;
    mount(&socket, &at("/run/wayland-0"), "none", libc::MS_BIND)?;
    mount("none", MERGED, "none", libc::MS_BIND | libc::MS_REMOUNT | libc::MS_RDONLY)?;
    std::env::set_current_dir(MERGED).map_err(|e| e.to_string())?;
    mount(".", "/", "none", libc::MS_MOVE)?;
    std::os::unix::fs::chroot(".").map_err(|e| format!("chroot: {}", e))?;
    std::env::set_current_dir(&home).map_err(|e| e.to_string())?;
    // SAFETY: dropping privileges for good, groups first.
    if unsafe { libc::setgroups(1, &audio) != 0 || libc::setgid(gid) != 0 || libc::setuid(uid) != 0 } {
        return Err(format!("cannot drop privileges: {}", std::io::Error::last_os_error()));
    }

    let mut line: Vec<String> = std::iter::once(app.program).chain(app.args.iter().copied()).map(String::from).collect();
    match args.get(1).map(String::as_str) {
        // Read only now, with the user's rights.
        Some("--entry") => {
            let file = args.get(2).ok_or("which entry?")?;
            let (_, exec) = desktop_file(Path::new(file)).ok_or_else(|| format!("{}: no program in it", file))?;
            line = words(&exec);
            // What the entry is to open: the files after it (its %f and %U places).
            line.extend(args[3..].iter().cloned());
        }
        _ => line.extend(args[1..].iter().cloned()),
    }
    // An AppImage is unpacked once and started from there; when that fails, it runs as before.
    let mut appimage_env: Vec<(&str, String)> = Vec::new();
    if line.first().is_some_and(|p| p.to_ascii_lowercase().ends_with(".appimage")) {
        let image = line[0].clone();
        match appimage_unpacked(&image, &home) {
            Ok(dir) => {
                line[0] = dir.join("AppRun").to_string_lossy().into_owned();
                appimage_env = vec![("APPIMAGE", image), ("APPDIR", dir.to_string_lossy().into_owned())];
            }
            Err(e) => eprintln!("desk: {} (starting it the slow way)", e),
        }
    }
    let mut c = Command::new(line.first().ok_or("nothing to start")?);
    c.args(&line[1..]);
    c.env_clear()
        .env("HOME", &home)
        .env("USER", &name)
        .env("LOGNAME", &name)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .env("XDG_RUNTIME_DIR", "/tmp")
        .env("GSETTINGS_BACKEND", "keyfile")
        .env("XDG_SESSION_TYPE", "wayland")
        .env("XDG_CURRENT_DESKTOP", "GNOME")
        .env("XDG_DATA_DIRS", "/usr/share")
        .env("GDK_BACKEND", "wayland")
        .env("GTK_USE_PORTAL", "0")
        .env("WAYLAND_DISPLAY", "/run/wayland-0")
        .env("BROWSER", "/usr/local/bin/xdg-open")
        .env("CUPS_SERVER", moolux_desk::print::cups::SOCKET_IN);
    // There is no FUSE: AppImages unpack themselves instead.
    c.env("APPIMAGE_EXTRACT_AND_RUN", "1");
    c.envs(appimage_env);
    c.envs(app.env.iter().copied());
    Err(format!("{}: {}", app.name, c.exec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_archive_loses_its_top_folder_only_when_it_has_one() {
        // zed, obsidian, antigravity: one folder around everything.
        assert_eq!(strip_depth("zed.app/\nzed.app/bin/zed\nzed.app/lib/libx.so\n"), 1);
        assert_eq!(strip_depth("./Antigravity/\n./Antigravity/antigravity\n"), 1);
        // Rusty Teams: the program alone at the top.
        assert_eq!(strip_depth("teams\n"), 0);
        // Several things at the top, or a single folder that is the only entry.
        assert_eq!(strip_depth("bin/a\nlib/b\n"), 0);
        assert_eq!(strip_depth("teams\nREADME\n"), 0);
        assert_eq!(strip_depth("onlydir/\n"), 0);
        assert_eq!(strip_depth(""), 0);
    }

    #[test]
    fn only_the_launchers_own_entry_is_left_out_of_the_menu() {
        assert!(is_launcher_itself("/usr/bin/artcraft-launcher"));
        assert!(is_launcher_itself("artcraft-launcher --no-sandbox %U"));
        assert!(!is_launcher_itself("artcraft-launcher --launch pdfcraft"));
        assert!(!is_launcher_itself("/home/u/.local/share/pdfcraft/pdfcraft %U"));
        assert_eq!(entry_dirs("/data/home/budi"), ["/data/home/budi/.local/share/applications"]);
        assert_eq!(entry_dirs("/root").len(), 2);
    }

    #[test]
    fn each_appimage_version_has_its_own_unpacking() {
        let a = appimage_key("pdfcraft-0.23.2-linux-x86_64.AppImage", 151_304_696, 1_765_000_000);
        assert_eq!(a, "pdfcraft-0.23.2-linux-x86_64.AppImage-151304696-1765000000");
        assert_ne!(a, appimage_key("pdfcraft-0.24.0-linux-x86_64.AppImage", 151_304_696, 1_765_000_000));
        assert_ne!(a, appimage_key("pdfcraft-0.23.2-linux-x86_64.AppImage", 151_304_697, 1_765_000_000));
        // Nothing in a name can leave the cache folder.
        assert!(!appimage_key("../../etc/x y", 1, 2).contains('/'));
        assert_eq!(appimage_program("pdfcraft-0.23.2-linux-x86_64.AppImage"), "pdfcraft-");
        assert_eq!(appimage_program("42.AppImage"), "");
    }

    #[test]
    fn pdfcraft_has_no_mimetype_and_is_still_offered_for_pdfs() {
        // The entry as the launcher wrote it on a real machine.
        let text = "[Desktop Entry]\nType=Application\nName=PdfCraft\nComment=Reading, organizing and protecting PDFs\nExec=\"/data/home/moodjair/Applications/pdfcraft-0.23.2-linux-x86_64.AppImage\" %F\nIcon=ai.storyteller.pdfcraft\nTerminal=false\nCategories=Office;Viewer;\nStartupWMClass=pdfcraft\nX-ArtCraft-Launcher=true\n";
        assert!(parse_mimes(text).is_empty());
        let (name, exec) = parse_desktop(text).unwrap();
        assert_eq!(name, "PdfCraft");
        assert!(!is_launcher_itself(&exec));
        assert!(mime_matches(&mimes_by_name(&name), mime_of("Regression Test.pdf").unwrap()));
        assert!(!mime_matches(&mimes_by_name(&name), mime_of("a.png").unwrap()));
        assert!(mimes_by_name("DesignCraft").is_empty());
    }

    #[test]
    fn a_program_is_offered_for_the_files_it_lists() {
        let mimes = parse_mimes("[Desktop Entry]\nName=x\nMimeType=application/pdf;image/*;\n[Other]\nMimeType=text/plain;\n");
        assert_eq!(mimes, ["application/pdf", "image/*"]);
        assert!(mime_matches(&mimes, mime_of("Report.PDF").unwrap()));
        assert!(mime_matches(&mimes, mime_of("a.jpg").unwrap()));
        assert!(!mime_matches(&mimes, mime_of("a.txt").unwrap()));
        assert_eq!(mime_of("noext"), None);
        assert_eq!(mime_of("a.unknown"), None);
    }

    #[test]
    fn desktop_entries() {
        let text = "[Desktop Entry]\nName=PdfCraft\nExec=\"/home/a b/pdfcraft\" --x %F\n[Desktop Action new]\nName=Other\n";
        let (name, exec) = parse_desktop(text).unwrap();
        assert_eq!((name.as_str(), words(&exec)), ("PdfCraft", vec!["/home/a b/pdfcraft".to_string(), "--x".to_string()]));
        assert_eq!(parse_desktop("[Desktop Entry]\nName=x\nExec=y\nNoDisplay=true\n"), None);
    }

    #[test]
    fn versions() {
        assert_eq!(policy("code:\n  Installed: 1.0-1\n  Candidate: 1.1-1\n  Version table:\n"), Some(("1.0-1", "1.1-1")));
        assert_eq!(artcraft_version("artcraft-launcher-0.20.9-linux-x86_64.deb"), "0.20.9");
    }

    #[test]
    fn artcraft_list() {
        let sums = "aa  artcraft-launcher-1.0-linux-aarch64.deb\nbb  artcraft-launcher-1.0-linux-x86_64.deb\ncc  artcraft-launcher-1.0-linux-x86_64.deb.asc\n";
        assert_eq!(artcraft_package(sums), Some(("artcraft-launcher-1.0-linux-x86_64.deb", "bb")));
    }

    #[test]
    fn pin_from_the_list() {
        let sha = "c".repeat(64);
        let (version, url, sum) = parse_pin(&format!("2.0 {sha} https://x.example/a.tgz\n")).unwrap();
        assert_eq!((version.as_str(), url.as_str(), sum), ("2.0", "https://x.example/a.tgz", sha.clone()));
        assert!(parse_pin("").is_none() && parse_pin(&format!("2.0 {sha} http://x.example/a")).is_none());
    }

    #[test]
    fn pinned_programs() {
        for app in &APPS {
            if let Source::Archive { url, sha256, version } = app.source {
                assert!(url.starts_with("https://") && url.contains(version) && sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit()));
                if app.program == "/usr/local/bin/moolux-x11" {
                    assert_eq!(app.args, [app.id]);
                } else {
                    assert!(app.program.starts_with(&format!("/opt/{}/", app.id)));
                }
            }
        }
        assert!(TN5250J.starts_with("#!/bin/sh\n") && TN5250J.contains("\"$@\""));
    }

    #[test]
    fn every_app_has_a_group_and_a_package() {
        for app in &APPS {
            assert!(["Internet", "Office", "Programming", "Media", "System"].contains(&app.group) && !app.packages.is_empty());
        }
    }
}
