# Contributing to MooLux OS

Thank you for helping build **MooLux OS**! Every contribution must preserve the project's core invariants.

## Core Rules

1. **100% Pure-Rust Native Userspace:** Never introduce BusyBox, GNU Coreutils, glibc, `iproute2`, `iptables`, or shell scripts into `initramfs`. All native target binaries must be Rust crates compiled for `x86_64-unknown-linux-musl`.
2. **Static Linking (`static-pie`):** Target binaries inside `initramfs` must have zero runtime `.so` dependencies.
3. **Direct Kernel Interfaces:** Use Linux syscalls (`rustix` / `libc`) and Netlink (`rtnetlink`, `nl80211`, `nfnetlink`) instead of shelling out to external CLI tools.
4. **PID 1 Safety:** `/init` (`moolux-init`) must never exit normally; always reap child processes and shut down via `reboot(2)`.

## Development Setup

```bash
rustup target add x86_64-unknown-linux-musl
./scripts/fetch-kernel.sh
./scripts/build-initramfs.sh
./scripts/run-qemu.sh
```

## Testing Before Opening a Pull Request

```bash
cargo test --workspace --target x86_64-unknown-linux-musl
python3 tests/qemu.py basic
# Or run the full suite:
./tests/run.sh
```

Ensure there are zero compiler warnings and all binaries remain statically linked (`file target/x86_64-unknown-linux-musl/release/<bin>`).
