## Summary
<!-- Describe what this PR changes and why. -->

## Checklist
- [ ] Pure-Rust static `x86_64-unknown-linux-musl` userspace preserved (no C userspace tools in `initramfs`)
- [ ] `cargo test --workspace --target x86_64-unknown-linux-musl` passes
- [ ] Release binaries verified as statically linked (`static-pie linked`)
- [ ] Boot-tested in QEMU (`python3 tests/qemu.py basic`) if `init` / `initramfs` / `moolux-sh` changed
