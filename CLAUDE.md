# CLAUDE.md

This file provides guidance to Claude Code (claude.ai) and compatible AI assistants when working in this repository.

## Project Overview
**MooLux OS** is a minimalist `x86_64` Linux distribution / network appliance with a **100% pure-Rust userspace** statically compiled with `x86_64-unknown-linux-musl`, paired with a minimal Linux kernel (`bzImage`) and `initramfs.cpio.gz`.

Refer to:
- [README.md](./README.md) for the roadmap and planned layout
- [ARCHITECTURE.md](./ARCHITECTURE.md) for the boot lifecycle, crate responsibilities, and kernel config
- [AGENTS.md](./AGENTS.md) for strict project invariants and verification rules

## Key Rules
- **No C userspace:** Do not introduce BusyBox, glibc, `sh`, `ip`, `iptables`, or dynamic libraries into the target rootfs.
- **Static musl target:** Always compile target binaries for `x86_64-unknown-linux-musl`.
- **Syscalls & Netlink over subprocesses:** Prefer `rustix`/`nix` and `rtnetlink` over `std::process::Command` to external tools.
- **PID 1 discipline:** `/init` must handle `SIGCHLD` zombie reaping and must not return from `main()` without calling `reboot(2)`.
- **Auto-push after verification:** Once changes compile cleanly and pass QEMU verification, commit and `git push` directly to `origin main` on GitHub.

## Antigravity (Analyst) ↔ Claude (Executor) Queue Protocol
- **Role split:** **Antigravity** acts as the Analyst, Architect, and Code Reviewer; **Claude Code** acts as the Executor and Builder.
- **Primary work queue:** Always check `## Active Queue for Claude (Assigned by Antigravity)` at the top of [TODO.md](./TODO.md) first (or run `./scripts/claude-watch.sh` on the host).
- **Continuous execution loop for Claude:**
  1. Run `git pull --rebase` on `main` before picking a task so you have Antigravity's latest instructions.
  2. Pick the first unchecked `- [ ] **[Q-XX]**` ticket in `## Active Queue for Claude (Assigned by Antigravity)` in `TODO.md`.
  3. Implement the ticket according to its file/line spec, run the verification commands listed in the ticket (and `./tests/run.sh` or targeted `tests/qemu.py` groups), and preserve all core invariants.
  4. Mark the ticket `- [x] **[Q-XX]**` in `TODO.md`, commit cleanly, merge to `main`, and `git push origin main` (remove any temporary worktree/branch once merged).
  5. Re-read `TODO.md` after pushing; if more `- [ ] **[Q-XX]**` items remain (or new ones were added by Antigravity), continue to the next ticket automatically.

## Current Status
v0.8.0 Complete (MooLux CLI): server features (`service`, `box`, logs, SNTP, console login, kernel signature check), Phase 4 router, persistent storage, BIOS/UEFI ISO, key-only SSH by default, shell/coreutils, net tools, nano/mc/top.
- Run `./tests/run.sh` before committing; add a test for every new behaviour (`tests/host.py`, `tests/qemu.py`).
- Never add a default password or expose guest ports beyond loopback by default.
- Workspace crates:
  - `moolux-init` (`/init`)
  - `moolux-sh` (`/bin/sh` with history & Tab-complete + coreutils and `nano`/`mc`/`top`/`less` applets linked into `/bin`)
  - `moolux-net` (`/bin/netctl` + symlinks: `ifconfig`, `ip`, `route`, `netstat`, `ss`, `arp`, `ping`, `wget`, ... see `netctl help`)
  - `moolux-sshd` (`/bin/sshd` + symlinks `/bin/ssh`, `/bin/ssh-keygen`, `passwd`, `login`, `scp`, `sftp`, `sftp-server`). The SFTP subsystem and `scp -t/-f` run after the switch to the user's uid; keep it that way (nothing in sshd touches user paths as root). `sshd -p PORT -b 127.0.0.1 -h KEY --passwd FILE --log FILE --path DIR` runs a private sshd for tests, without root.
  - `moolux-svc` (`/bin/svc` + symlinks `service`, `svcd`, `ntp`)
  - `moolux-box` (`/bin/box`, containers)
  - `moolux-os` (`/bin/moolux`: `install`, `update`, `status`, `rollback`, `confirm`, `swap`, `fsck`)
  - `moolux-web` (`/bin/moolux-web`: admin panel in a browser, off by default, 127.0.0.1 only through `ssh -L`; front without rights + root helper with a fixed action list, see README; `cargo test -p moolux-web` and `python3 tests/web.py`; every new helper action needs a line in `proto::TABLE` and a test)
  - `moolux-health` (library: zram/swap-file setup and the ext4 superblock check, shared by init and `moolux`)
  - `moolux-wifi` (`/bin/wifi`: TUI, nl80211, WPA2 and EAP-TTLS; test with `python3 tests/qemu.py wifi`, which needs the lts image)
  - `moolux-bt` (`/bin/bt`, alias `bluetooth`: kernel mgmt API, classic HID via L2CAP + HIDP, LE HID via GATT + uhid, A2DP source via AVDTP + our own SBC encoder; programs reach the earbuds through `moolux-sound` (`Output`) and /run/bluetooth.audio, never by opening /dev/snd themselves; `bt daemon` runs while /etc/bluetooth exists, keys in /etc/bluetooth/keys.conf (0600), log in /var/log/bluetooth.log). QEMU has no Bluetooth: test on real hardware; AVDTP/SBC have unit tests and `python3 tests/qemu.py sound microphone` covers the routing and the headset microphone with `bt audio-test`, `python3 tests/btaudio.py` the browser path through the loopback card. A headset's microphone is HFP (audio gateway) over kernel RFCOMM + SCO, only while something records (`record` on /run/bluetooth.audio; `moolux_sound::Input`). Browsers reach both through snd-aloop (`bridge.rs`, served all the time by `bt bridge`, which init starts next to `sound daemon`, the mixer all of our own sound goes through; a browser's stream shows there as "Browser" in `sound streams`); the loopback card is not a sound card and `moolux_sound::cards()` leaves it out. Alpine kernels have no per-stream ALSA status files: the bridge reads the loopback's `cable#N` files. AVRCP (`avrcp.rs`) turns the buttons into a uhid consumer device; volume goes straight to the hub.
- Drivers: add new ones to `WANTED` in `scripts/fetch-kernel.sh`. They load on demand (`crates/moolux-sh/src/applets/modules.rs`); do not go back to loading everything. After touching it run the whole `tests/run.sh` (disks, USB, NICs and install depend on it).
- WiFi: never add a way to skip server certificate verification, never reinstall keys on retransmitted handshake messages, and never retry a rejected password in a loop (accounts get locked).
- Robustness: init gives every child an explicit `oom_score_adj` (init -1000, sshd/svcd -900, desk -800, ordinary programs 0; sshd, svcd and desk reset what they start to 0). Keep that when adding spawn sites, or children inherit the protection.
- All 8 binaries are static-pie musl executables packed into `build/initramfs.cpio.gz`.
- The update path must never brick a remote server: keep `init=/init panic=10`, the trial boot and `moolux confirm`, and run `python3 tests/qemu.py install` after touching them.
- `scripts/fetch-kernel.sh` verifies the Alpine signature (`scripts/verify-apk.py`, key in `scripts/keys/`). Never skip that check.
- Shell applets live in `crates/moolux-sh/src/applets/`; when adding one, also add its name to `APPLETS` and to the symlink loop in `scripts/build-initramfs.sh`.
- Images carry no SSH key. For passwordless `ssh -p <SSH_PORT> root@127.0.0.1` in development, build with `AUTHORIZED_KEYS=host ./scripts/build-initramfs.sh` (or `AUTHORIZED_KEYS=/path/to/file`); never release such an image. There is no default password; `passwd` inside the guest enables password login.

## Commands
```bash
# Fetch minimal x86_64 kernel (build/bzImage)
./scripts/fetch-kernel.sh

# Build static userspace & pack initramfs
./scripts/build-initramfs.sh

# Boot in QEMU
./scripts/run-qemu.sh
```

## Names and versions
- This edition is **MooLux CLI** (text only). A graphical edition will be called plain **MooLux**.
- The version lives in the `VERSION` file (used by the boot banner, the GRUB menu and the artifact names). Bump it there only.
- Artifacts: `build/moolux-cli-VERSION.iso` (real hardware, lts kernel), `build/moolux-cli-VERSION-vm.iso` (QEMU/VMs), and `.update.tar` with the same names for `moolux update`.
