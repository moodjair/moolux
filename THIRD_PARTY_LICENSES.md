# Third-Party Licenses & Redistribution Notices

MooLux OS userspace crates (`crates/*`) and host build scripts (`scripts/*`) are licensed under the MIT License (see [LICENSE](./LICENSE)).

Bootable MooLux OS images and ISOs also bundle or redistribute the following third-party components under their respective licenses:

1. **Linux Kernel** (`bzImage`, kernel modules `*.ko.gz`)
   - **License:** GNU General Public License v2.0 (GPL-2.0-only)
   - **Source:** Alpine Linux kernel packages (`linux-virt` / `linux-lts`) fetched by `scripts/fetch-kernel.sh`.

2. **GNU GRUB** (`boot.img`, `core.img`, `BOOTX64.EFI`)
   - **License:** GNU General Public License v3.0 or later (GPL-3.0-or-later)

3. **Linux Firmware Blobs** (`/lib/firmware/*` in LTS images)
   - **License:** Redistributable hardware firmware licenses (`WHENCE` / `linux-firmware` upstream licenses for Intel `i915`, `iwlwifi`, Realtek `rtw89`, Intel/Realtek Bluetooth, AMD GPU, etc.).

4. **musl libc & CA Certificates** (`/lib/ld-musl-x86_64.so.1`, `/etc/ssl/certs/ca-certificates.crt`)
   - **musl libc:** MIT License
   - **Mozilla CA Certificates (`ca-certificates-bundle`):** MPL-2.0

5. **Rust Crate Dependencies** (`Cargo.lock`)
   - Permissive open-source licenses (`MIT`, `Apache-2.0`, `MPL-2.0`, `ISC`, `Unicode-3.0`, `BSL-1.0`, `Zlib`), verifiable via `cargo metadata` / `Cargo.lock`.
