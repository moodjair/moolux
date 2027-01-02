//! `moolux`: install the system to a disk, and update it with a way back.

mod gateway;
mod apk;
mod autobackup;
mod backup;
mod chunkstore;
mod s3;
mod bench;
mod dev;
mod diag;
mod disk;
mod diskmgr;
mod dmcrypt;
mod doctor;
mod frugal;
mod fsck;
#[path = "../../moolux-init/src/fsuuid.rs"]
mod fsuuid;
mod gpt;
mod crypt;
mod curl;
mod install;
mod keyring;
mod metrics;
mod mtp;
mod pkg;
mod power;
mod print;
mod seed;
mod sensors;
mod share;
mod slots;
mod updater;
mod usb;
mod web;

const USAGE: &str = "usage:
  moolux install DISK [--serial] [--from DIR|BUNDLE] [--yes]   ERASES the disk (unless --alongside)
          [--alongside]      keep existing OS & partitions, install in free GPT space
          [--encrypt]        encrypt the data partition (dm-crypt AES-XTS)
          [--hostname NAME]  the new system's computer name
          [--user NAME --password-stdin]  its first account (administrator); the password is the first line of stdin, needs --yes
          [--data DISK2]     keep files and settings on a second disk
          [--keep-data]      reinstall the system, leave files and settings as they are
  moolux frugal setup PARTITION         install into a folder of an ext4 partition, beside another Linux
  moolux seed [FILE]                    first-boot setup from moolux-init.conf (init runs it)
  moolux update BUNDLE|URL|- [--reboot] install a signed new version in the unused slot
  moolux update check|apply|source [..]  look for, fetch and install from the configured source
  moolux usb-data [DISK] [--yes]        live USB: use the free space for persistent data
  moolux pkg list|install|remove|info  extra programs (rg, fd, bat, ...)
  moolux dev install|claude|agy|status  Python, git, Node.js, Claude Code, Antigravity CLI
  moolux toolchain install go|rust      Go or Rust (Alpine packages, checked) in /data/dev
  moolux backup FILE                    save accounts, settings and personal files (encrypted once a key exists)
  moolux restore FILE [--passphrase-stdin]   put them back
  moolux autobackup status|run|list|verify|restore|set   scheduled backups to a stick or folder
  moolux disk format DEVICE ext4|fat32 [LABEL] --yes   ERASES a stick or partition
  moolux swap [status]                  swap in use, zram compression
  moolux swap zram 50%|2G|off           compressed swap in RAM (default 50%, at most 8 GB)
  moolux swap file 2G [PATH]|off        a swap file on the persistent disk (/data/swapfile)
  moolux fsck [DEVICE]                  read-only health check of an ext4 superblock
  moolux diag [--stdout] [FILE]         a report for a bug, without passwords or full addresses
  moolux status
  moolux rollback [--force]             boot the version before this one from now on
  moolux health                         would an update be kept like this (SSH, address, router)";

fn main() {
    // SAFETY: restoring the default disposition before any other thread exists.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    // Also run as `curl` through a link to this program.
    let name = std::env::args().next().unwrap_or_default();
    if name.rsplit('/').next() == Some("curl") {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if let Err(e) = curl::run(&args) {
            eprintln!("{}", e.strip_prefix("curl: ").map_or(e.clone(), |m| format!("curl: {}", m)));
            std::process::exit(1);
        }
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    let result = match args.first().map(String::as_str) {
        Some("install") => install::run(rest),
        Some("backup") => backup::backup(rest),
        Some("restore") => backup::restore(rest),
        Some("autobackup") => autobackup::run(rest),
        Some("update") => match rest.first().map(String::as_str) {
            Some("check") => updater::check(&rest[1..]),
            Some("apply") => updater::apply(&rest[1..]),
            Some("source") => updater::source(&rest[1..]),
            Some("auto") => updater::auto_cli(&rest[1..]),
            _ => slots::update(rest),
        },
        Some("pkg") => pkg::run(rest),
        Some("dev") => dev::run(rest),
        Some("toolchain") => dev::run_toolchain(rest),
        Some("curl") => curl::run(rest),
        Some("disk") => diskmgr::run(rest),
        Some("swap") => moolux_health::swap::command(rest),
        Some("fsck") => fsck::run(rest),
        Some("status") => slots::status(),
        Some("crypt-open") => dmcrypt::open_cli(rest),
        Some("mount-ext") => disk::mount_ext_cli(rest),
        Some("mount-smb") => disk::mount_smb_cli(rest),
        Some("eject") => disk::eject_cli(rest),
        Some("suspend") => power::suspend(),
        Some("power") => power::power_cli(rest),
        Some("battery") => power::battery_cli(rest),
        Some("kbd-backlight") => power::kbd_backlight_cli(rest),
        Some("privacy") => power::privacy_cli(rest),
        Some("print") => print::run(rest),
        Some("sensors") => sensors::run(rest),
        Some("web") => web::run(rest),
        Some("share") => share::run(rest),
        Some("mtp") => mtp::run(rest),
        Some("metrics") => metrics::run(rest),
        Some("keyring") => keyring::run(rest),
        Some("bench") => bench::run(rest),
        Some("doctor") => doctor::run(rest),
        Some("diag") => diag::run(rest),
        Some("seed") => seed::run(rest),
        Some("frugal") => frugal::run(rest),
        Some("usb-data") => usb::run(rest),
        Some("live-usb") => usb::live_usb(rest),
        Some("rollback") => slots::rollback(rest),
        // What decides whether an update is kept, checked now.
        Some("health") => slots::health(),
        // Run by init at boot.
        Some("confirm") => slots::confirm(),
        _ => Err(USAGE.into()),
    };
    if let Err(e) = result {
        eprintln!("moolux: {}", e);
        std::process::exit(1);
    }
}
