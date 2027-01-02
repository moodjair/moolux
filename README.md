# MooLux OS

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Target: x86_64-musl](https://img.shields.io/badge/target-x86__64--unknown--linux--musl-orange.svg)](ARCHITECTURE.md)
[![Releases](https://img.shields.io/github/v/release/moodjair/moolux?include_prereleases&label=release)](https://github.com/moodjair/moolux/releases)

**A fast, minimalist `x86_64` Linux desktop, server, and router OS whose entire native userspace is written in pure Rust.**

MooLux pairs a mainline Alpine LTS/Virt Linux kernel (`bzImage`) with a single statically linked `x86_64-unknown-linux-musl` initramfs (`initramfs.cpio.gz`) — zero BusyBox, zero GNU Coreutils, zero glibc, and zero systemd in the core OS.

---

**Why MooLux**

- **Small:** the whole desktop system is 136 MiB, the server edition 11 MiB; the login screen of a laptop-class machine is drawn about 9 s after power on.
- **One language, one kind of file:** every program of the system is a static Rust binary; there is no C userspace to patch, and no shell scripts running as root.
- **Updates that cannot strand you:** signed bundles, two boot slots, a trial boot, and an automatic rollback.
- **Private by default:** no default password, key-only SSH, nothing listens beyond loopback until you ask.

![MooLux Desktop](docs/img/desktop.png)

| Login | Menu | Files |
| --- | --- | --- |
| ![Login screen](docs/img/login.png) | ![Start menu](docs/img/menu.png) | ![File manager](docs/img/files.png) |

![Settings in the Nord, Slate, Kopi and Light themes](docs/img/themes.png)

*Screenshots of MooLux 7.1.8 on a real machine (Intel NUC), taken over `desk remote`; the top strip with the viewer notice is cut off.*

## Small and fast

Measured with `python3 tests/bench.py` (QEMU/KVM, 2 virtual CPUs; real hardware differs):

| | CLI / server | Desktop (LTS drivers) |
| --- | --- | --- |
| Kernel | 12.9 MiB | 14.7 MiB |
| System (initramfs) | 10.9 MiB | 136 MiB (drivers and firmware included) |
| Boot to a shell | about 4 s | about 4 s |
| Memory in use | 67 MiB | about 410 MiB with the desktop running |

On a real laptop-class machine (Intel NUC, Core i7-7567U, 12 GB, NVMe, MooLux 7.1.8, desktop installed frugally on the disk): the kernel starts `/init` at 0.5 s, the drivers are loaded by 4.9 s, the login screen is drawn at **8.7 s** after the firmware hands over, and **612 MiB** are in use there (zram swap on, Wi-Fi and Bluetooth up). `dmesg | grep moolux:` shows each stage.

With a data disk (an installed system), drivers and firmware are used from the disk instead of memory: about 80 MiB less on the desktop (QEMU, `free -m`).

## Try it

1. Download an ISO and `SHA256SUMS` from [Releases](https://github.com/moodjair/moolux/releases).
2. Check it: `sha256sum -c --ignore-missing SHA256SUMS`
3. Run it: `qemu-system-x86_64 -enable-kvm -m 2G -cdrom moolux-X.Y.Z.iso`, or write it to a USB stick (below).
   Without installing anything: `qemu-system-x86_64 -enable-kvm -m 1G -drive file=moolux-cli-X.Y.Z.qcow2,if=virtio` (`.vmdk` for VirtualBox and VMware).

What has been tried on which hardware, and how to add yours: [docs/hardware.md](docs/hardware.md).

Turn Secure Boot off in the firmware settings first ([how, and what to save before](docs/secure-boot.md)): the images are not signed for it.
This is early software and has been tried on little hardware; keep a backup before installing.

---

## Highlights

- **Pure-Rust Userspace (`x86_64-unknown-linux-musl`):** PID 1 (`/init`), Wayland desktop & compositor (`moolux-desk`), POSIX shell + 100+ coreutils/TUI tools (`moolux-sh`, `nano`, `mc`, `top`, `vi`), networking & NAT router (`moolux-net`, `moolux-wifi`), Bluetooth/audio (`moolux-bt`, `moolux-sound`), SSH server/client (`moolux-ssh`), service supervisor (`svcd`), and rootless Linux containers (`box`).
- **Desktop & Server Editions:**
  - **MooLux Desktop (`EDITION=gui`):** Hardware-accelerated DRM/KMS Wayland compositor with Classic (Cinnamon-style) & Modern (GNOME/COSMIC-style) layouts, file manager, multi-tab terminal (`Ctrl+Shift+T`, `Ctrl+Shift+F` search, `Ctrl` `+`/`-` zoom), dark/light/automatic/high-contrast themes, Software store with search, Settings (including sound device choice: `sound output|input`), and optional sandboxed browser/app add-ons (Chromium, Chrome, ArtCraft, VS Code).
  - **MooLux CLI (`EDITION=cli`):** Lightweight ~40 MB server & router appliance with `svcd`, `box` containers, WireGuard VPN, mDNS (`.local`), NAT/firewall, DHCP/DNS, and key-only SSH.
- **Safe Updates & Dual-Boot:** A/B boot slots with automatic rollback on failed boot, `moolux update` signed OTA bundles, optional `--alongside` GPT dual-boot, and `--encrypt` `dm-crypt` AES-XTS personal data encryption.

---

## Quick Start (QEMU)

```bash
# 1. Fetch the kernel and modules (use KERNEL_FLAVOR=lts for real PCs / GPU / Wi-Fi)
./scripts/fetch-kernel.sh

# 2. Build static Rust binaries and pack initramfs
./scripts/build-initramfs.sh

# 3. Boot in QEMU
./scripts/run-qemu.sh
```

For a bootable BIOS + UEFI hybrid ISO (`build/moolux-7.0.0.iso` or `EDITION=gui`):

```bash
KERNEL_FLAVOR=lts EDITION=gui ./scripts/fetch-kernel.sh
KERNEL_FLAVOR=lts EDITION=gui ./scripts/make-iso.sh
```

`kernel.lock` pins the Alpine kernel and firmware versions. When Alpine publishes newer ones `fetch-kernel.sh` stops and says so; run `./scripts/bump-kernel.sh` to move the lock (it runs the QEMU `basic` and `storage` tests, set `BUMP_TESTS` for others), or `KERNEL_LOCK=off` to build with the newest once.

Write to a USB stick (erases target device) or drop the ISO onto a Ventoy drive:

```bash
sudo dd if=build/moolux-gui-7.0.0.iso of=/dev/sdX bs=4M oflag=sync
```

---

## Testing

```bash
./tests/run.sh               # Workspace unit tests, static build, host & QEMU tests
python3 tests/qemu.py basic  # Run a specific QEMU test group
python3 tests/desktop.py     # Automated GUI desktop + compositor tests
```

---

## Documentation

- **[GitHub Releases](https://github.com/moodjair/moolux/releases)** — Pre-built bootable ISOs (`gui` & `cli`) and signed OTA bundles.
- **[Full User & Operator Manual](docs/MANUAL.md)** — Shell, SSH, hardware drivers, router mode, `box` containers, A/B slots, `moolux update`, and troubleshooting.
- **[Architecture Guide](ARCHITECTURE.md)** — Boot sequence, crate breakdown, syscall/Netlink design, and build pipeline.
- **[Changelog](CHANGELOG.md)** — Release history and highlights.
- **[Contributing](CONTRIBUTING.md)** & **[Security Policy](SECURITY.md)** — Development invariants, testing, and responsible disclosure.
- **[Roadmap & Queue](TODO.md)** — Active development milestones and backlog.
- **[Agent Handoff](AGENTS.md)** — Non-negotiable invariants and verification workflow.

---

## License

MooLux OS is licensed under the **MIT License** (see [LICENSE](LICENSE) and [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)).
