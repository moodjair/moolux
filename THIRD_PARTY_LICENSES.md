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

## Corresponding source (GPL)

The Linux kernel (GPL-2.0-only) and firmware in an image are Alpine Linux packages, unchanged; their complete corresponding source is Alpine's. GRUB (GPL-3.0-or-later) is the one of the machine that built the ISO (`grub-mkrescue` in `scripts/make-iso.sh`; Ubuntu in the release workflow). `scripts/collect-sources.py` fetches the Alpine sources for `kernel.lock`, and a release carries them and the GRUB source next to the ISOs.

- **Exact versions:** `kernel.lock` lists every Alpine package an image is built from (name, version, SHA-256 of the file), and the release that built an image names the commit of this repository.
- **Kernel:** the `linux-lts` (real hardware) or `linux-virt` (virtual machines) package. The version in an image is in `/lib/modules/<version>` and in `build/lts/kernel-version` (or `build/kernel-version`) of the tree that built it. Source: `https://gitlab.alpinelinux.org/alpine/aports` (directory `main/linux-lts`, the tag of that Alpine release) and the tarball it names from `https://cdn.kernel.org/pub/linux/kernel/`.
- **GRUB:** the build machine's `grub2` source package (`apt-get source grub2`, saved by the release workflow), upstream at `https://ftp.gnu.org/gnu/grub/`.
- **Firmware:** `linux-firmware` (`main/linux-firmware`); the license of each blob is in its `WHENCE` file.

On request MooLux sends the same source on a USB stick or by download for three years after a release; ask through the project's issue tracker.

MooLux's own code is MIT and is not linked into the kernel or GRUB.
