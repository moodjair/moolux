# MooLux OS 7.0 — Architecture & Design

This document describes the architecture of **MooLux OS 7.0**, an `x86_64` desktop, server, and router OS whose entire native userspace is written in pure Rust (`x86_64-unknown-linux-musl`).

---

## 1. Core Design Principles

1. **100% Pure-Rust Native Userspace:**
   - Every core binary in `initramfs` is statically linked (`static-pie`) against `x86_64-unknown-linux-musl` with zero BusyBox, zero GNU Coreutils, zero glibc, and zero systemd.
   - Userspace interacts directly with the Linux kernel via syscalls (`rustix` / `libc`), Netlink (`rtnetlink`, `nl80211`, `nfnetlink`, `genetlink` WireGuard), DRM/KMS, ALSA, and `evdev`.
2. **Two-Artifact Boot Model:**
   - `bzImage`: Mainline Alpine `virt` (QEMU/server) or `lts` (desktop/laptop hardware + firmware) Linux kernel.
   - `initramfs.cpio.gz`: `zstd`-compressed (or `gzip` fallback) cpio `newc` rootfs containing `/init` and all native Rust binaries.
3. **Fail-Safe PID 1 & A/B OTA:**
   - `/init` (`moolux-init`) never exits normally, reaps orphaned children, runs a hardware `/dev/watchdog`, handles `KEY_POWER` / `SW_LID`, and shuts down via `reboot(2)`.
   - Installed systems use dual A/B root/kernel slots with automatic rollback if a new slot fails health verification, plus optional `--alongside` dual-boot and `--encrypt` (`dm-crypt` AES-XTS) personal storage.

---

## 2. Boot & PID 1 Lifecycle (`moolux-init`)

```text
Kernel boots (bzImage + initramfs)
  └── execve("/init") as PID 1
        ├── 1. Mount devtmpfs (/dev), proc (/proc), sysfs (/sys), tmpfs (/run, /tmp), devpts
        ├── 2. Early-boot /dev/fb0 splash (GUI mode) & rotating boot log (/var/log/boot.log)
        ├── 3. Unlock encrypted /data (dm-crypt) if configured, mount persistent storage & zram swap
        ├── 4. Apply kernel sysctls (/proc/sys/*) & firewall rules (/bin/netctl firewall apply)
        ├── 5. Start & supervise daemons: svcd, sshd, netctl mdns, wifi daemon, bt daemon, router daemon
        ├── 6. Arm /dev/watchdog, spawn KEY_POWER / SW_LID monitor, run `moolux confirm`
        └── 7. Launch desktop (`desk`) or console shell (`moolux-sh`) + reap loop
```

---

## 3. Cargo Workspace (`crates/`)

| Crate | Binary / Role | Key Responsibilities |
| :--- | :--- | :--- |
| `moolux-init` | `/init` (PID 1) | Mounts, splash, `dm-crypt` unlock, watchdog, `KEY_POWER`/`SW_LID`, service supervision. |
| `moolux-desk` | `desk` | Pure-Rust DRM/KMS Wayland compositor, Classic/Modern shell, Files, Terminal, Editor, Viewer, Settings, Software store, VNC remote. |
| `moolux-os` | `moolux` | A/B slot manager, signed OTA updater (`check`/`apply`/`auto`), `--alongside` GPT installer, `pkg`/`dev`, `share`, `mtp`, `print`, `web`, `sensors`, `doctor`, `bench`, `metrics`, `battery`, `suspend`. |
| `moolux-sh` | `/bin/sh` + applets | POSIX shell + 100+ pure-Rust coreutils (`ls`, `grep`, `awk`, `sed`, `base64`, `md5sum`, `sha256sum`, `hexdump`, `tree`, `dig`, `xdg-open`, `nano`, `vi`, `mc`, `top`). |
| `moolux-net` | `netctl` | Netlink link/IP/route, DHCP client/server (static leases), DNS forwarder/cache, mDNS (`.local`), WireGuard (`wg` + QR export), nftables firewall/NAT, `wol`. |
| `moolux-wifi` | `wifi` | Pure-Rust `nl80211` WPA2/WPA3-SAE/EAP supplicant, captive portal detection, daemon. |
| `moolux-bt` | `bt` | Pure-Rust Bluetooth MGMT, L2CAP, SDP, A2DP/HFP audio, HOGP HID daemon. |
| `moolux-sound` | `sound` | Pure-Rust ALSA mixer, PCM playback/capture, device switching, volume control. |
| `moolux-picture` | Library | Pure-Rust PNG, JPEG, GIF, BMP, and Netpbm (`PPM`/`PGM`) decoders + PNG encoder. |
| `moolux-sshd` | `sshd`, `ssh` | Pure-Rust SSH server & client with Ed25519 key auth and SFTP. |
| `moolux-svc` | `svcd`, `service` | Service supervisor, timers, and log management. |
| `moolux-box` | `box` | Lightweight Linux namespace/pivot_root containers. |
| `moolux-su` | `su`, `sudo` | Privilege escalation with seccomp BPF `TIOCSTI`/`TIOCLINUX` hardening (`x86_64` & `aarch64`-ready). |
| `moolux-ntp` | `ntp` | SNTP time synchronization. |
| `moolux-fetch` | Library | Pure-Rust HTTPS/TLS (`rustls`) downloader. |
| `moolux-health` | Library | zram swap & system health checks. |
| `moolux-users` | Library | `/etc/passwd`, `/etc/group`, Argon2 password hashing. |

---

## 4. Build & Test Pipeline

```bash
# Fetch kernel + modules (use KERNEL_FLAVOR=lts for real PCs)
./scripts/fetch-kernel.sh

# Build static musl binaries & pack initramfs (zstd)
./scripts/build-initramfs.sh

# Boot in QEMU
./scripts/run-qemu.sh

# Run workspace unit + host + QEMU tests
./tests/run.sh
```
