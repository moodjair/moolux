# AGENTS.md — AI Agent Handoff & Guidelines

This file provides shared context and rules for **any AI coding agent** (Claude Code, Codex, Antigravity, Cursor, Gemini CLI, etc.) working in this repository.

## Project Identity
- **Name:** MooLux OS
- **Goal:** Build a minimalist `x86_64` Linux OS / router appliance where **100% of userspace is written in pure Rust** from scratch.
- **Current Phase:** **MooLux OS 7.0** (`VERSION` = `7.0.0`): pure-Rust Wayland desktop (`moolux-desk`), Wi-Fi/BT/audio stack, A/B OTA updates, `--alongside` dual-boot & `--encrypt` `dm-crypt`, `zstd` initramfs, router/server stack, and 100+ pure-Rust coreutils.

## Non-Negotiable Invariants
1. **Pure Rust Userspace Only:** Never add BusyBox, GNU Coreutils, glibc, `iproute2`, `iptables`, or shell scripts inside `initramfs`. All target-side binaries must be Rust crates compiled for `x86_64-unknown-linux-musl`.
2. **Static Linking:** Target binaries in `initramfs.cpio.gz` must be statically linked (no runtime `.so` dependencies).
3. **Direct Kernel APIs:** Use Linux syscalls (`rustix` / `nix`) and Netlink (`rtnetlink`, `netlink-packet-*`) instead of spawning external CLI tools.
4. **PID 1 Safety:** `/init` must never exit normally (which causes a kernel panic). Always reap child processes and shut down via the `reboot(2)` syscall.
5. **Host Scripts:** Build/packaging scripts on the *host* (e.g., `scripts/build-initramfs.sh`, `scripts/run-qemu.sh`, `Makefile` / `justfile`) may use standard POSIX shell.

## Architecture & Docs
Read these before making changes:
- [README.md](./README.md) — Overview, planned directory structure, and roadmap.
- [ARCHITECTURE.md](./ARCHITECTURE.md) — Detailed boot sequence, crate breakdown, kernel config requirements, and QEMU pipeline.

## Environment State
- Target architecture: `x86_64` (`x86_64-unknown-linux-musl`).
- Host tools verified: `rustc 1.100.1`, `cargo`, `rustup` (`x86_64-unknown-linux-musl` installed), `qemu-system-x86_64`, `cpio`, `gzip`.
- Build/run scripts available:
  - `scripts/fetch-kernel.sh` — Fetches Alpine `linux-virt` `bzImage` to `build/bzImage`.
  - `scripts/build-initramfs.sh` — Builds static `moolux-init` and packs `build/initramfs.cpio.gz`.
  - `scripts/run-qemu.sh` — Boots `build/bzImage` + `build/initramfs.cpio.gz` in `qemu-system-x86_64`.

## Active Queue & Roadmap
See [TODO.md](./TODO.md) for the active `[Q-01]`–`[Q-48]` engineering queue and release milestones.

## Verification & Git Standard
- Run `./tests/run.sh` (unit, host terminal, QEMU and ISO tests) before committing.
- After any Rust code change, verify compilation with `cargo build --release --target x86_64-unknown-linux-musl` and confirm static linking with `file` or `ldd` (expect `statically linked` / `static-pie linked`).
- After any `initramfs` or `init` change, boot-test in `qemu-system-x86_64` and verify no kernel panic occurs.
- Once verified and working, always commit clean source changes and `git push` to `origin main` (`https://github.com/moodjair/moolux.git`).
