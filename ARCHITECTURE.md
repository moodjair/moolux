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
| `moolux-ui` | Library | The desktop toolkit: canvas and fonts, widgets, theme, translations, the Wayland window (`app`). `moolux-desk` re-exports it. |
| `moolux-share` | Library | The small HTTP server behind `moolux share` and the Share on Wi-Fi window: a secret in the address, streamed transfers. |
| `moolux-vault` | Library | Passphrase encryption of small secrets (Argon2id, ChaCha20-Poly1305). |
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

---

## 5. Editions and the Core / Add-on Boundary

| | **MooLux CLI** | **MooLux** (GUI) |
| :--- | :--- | :--- |
| Initramfs | `build/initramfs.cpio.gz` | `build/initramfs-gui.cpio.gz` (adds `desk`, fonts, wallpapers) |
| Console | `moolux-sh` login on the serial/VT console | Wayland desktop (`desk`) with a graphical login |
| Kernel | `virt` (VMs, servers) or `lts` (hardware, firmware, modules) | `lts` |

**Core OS** is everything in the initramfs: static `x86_64-unknown-linux-musl` Rust binaries, no shared libraries, no C code of our own. **Add-ons** are optional programs that are not pure Rust and are never part of the core image. They are installed on demand into `/data` and run apart from the core:

- **Debian overlay** (`/data/apps/root`, `crates/moolux-desk/src/apps.rs`): glibc programs (VLC, Firefox, OnlyOffice, VS Code, ArtCraft...) run in a chroot made from a read-only Debian image with a writable overlay. `/dev`, the Wayland socket and the user's home are bound in; they run as the session user. Because it is a real glibc system, musl versus glibc is not what makes them slow or fast.
- **Chromium / Chrome** (`chromium.rs`): the same idea with its own root, a private `/run`, a print bridge (`print::cups`) and the download folder bound to the user's Downloads.
- **Servo browser** (`crates/moolux-browser`, not in the workspace because it needs glibc and a C toolchain; `scripts/build-browser.sh` builds it in Docker).

## 6. Desktop (`moolux-desk`)

`desk` is one binary with many roles, chosen by its first argument: the compositor (`desk` / `desk --boot`), and each application (`desk files`, `term`, `edit`, `settings`, ...), all the same program started again as the session user.

- **Compositor** (`server.rs` and `server/*`): a Wayland server over DRM/KMS dumb buffers (software compositing; `linux-dmabuf` buffers from clients are copied). `State` holds windows, popups, the panel and the Classic/Modern layouts. Features that grow it live in `server/` modules (`workspace`, `clocktools`, `updatenote`, `privacy`, `keyleds`...), each with an `impl State` block and its field in `Ext` (`server/proto.rs`).
- **Applications** implement the `App` trait of `app.rs` (size, draw, key, click, ...) and are drawn by `Canvas` into shared-memory buffers; `app::run` is their event loop. Windows that can be resized keep their size in `.desk.conf` (`winsize.rs`).
- **IPC**: each session has `desk.sock`; `ipc.rs` lets any program ask the desktop to open a window, show a notification, or power off.
- **Theme and scaling**: the interface is drawn with the dark palette's colours; `theme::map` turns each into the chosen theme's colour (Dark, Light, Auto, Contrast, Nord, Slate, Kopi) and accent. Text is a proportional TTF rasterised at 100/125/150/200 % (`canvas.rs`), a bitmap monospace for terminal and editor. Settings are plain `key=value` lines in `~/.desk.conf` (user) and `/etc/desk.conf` (system).
- **Input**: `input.rs` reads evdev; `input/touchpad.rs` turns raw touchpad reports into pointer, tap, scroll and three-finger swipe events.

## 7. Applications and Packages (three tiers)

1. **Native, static (`moolux pkg`)**: signed index (`pkg_index.rs`), single static binaries installed to `/data/bin`. Each is pinned by SHA-256 and the index by Ed25519.
2. **Desktop runtimes (`desk addon`, the Software store)**: Debian-overlay and Chromium add-ons above, pinned by SHA-256 in `apps.rs`.
3. **Containers (`moolux box`)**: namespaces and `pivot_root`, for server-style workloads.

## 8. Kernel, Updates and Rollback

- The kernel is Alpine's (`virt` or `lts`), with its modules and firmware copied into the initramfs by `scripts/fetch-kernel.sh` / `build-initramfs.sh`.
- Installed systems have two slots (`moolux.slot=a|b` on the kernel command line, one kernel + initramfs per slot). `moolux update apply` writes the other slot from a **signed bundle** (Ed25519 over the bundle's SHA-256; the public key is baked into the image), flips the default, and reboots once.
- On the first boot of a new slot, `moolux confirm` (run by init after the health checks of `moolux-health`) marks it good. If the new slot does not confirm before the hardware watchdog bites, GRUB boots the previous slot again.
- `moolux update check --cache` (run daily by the desktop) leaves its finding in `/run/moolux.update`; the desktop shows a notice. A folder install beside another Linux (`moolux frugal setup`, ext4 only) has the same two slots in `FOLDER/boot`; the other system's GRUB reads our menu with `configfile`, and a trial is booted only if the boot loader could first forget it.
