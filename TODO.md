# MooLux OS — Comprehensive Engineering Backlog & Roadmap (`TODO.md`)

> **Handoff Note for Claude Sonnet / Coding Agents:**
> **Antigravity** acts as the Analyst/Reviewer and places prioritized work into `## Active Queue for Claude (Assigned by Antigravity)` below; **Claude Code** acts as the Executor/Builder (see [CLAUDE.md](./CLAUDE.md)).
> Work through `Active Queue for Claude` first (`[Q-72]` → `[Q-90]`), respecting `[~]` items awaiting NUC hardware checks, then continue through **P0 → P5**. Keep all core OS invariants intact (pure-Rust static `x86_64-unknown-linux-musl` for core userspace, direct kernel APIs, PID 1 safety, QEMU-verified tests before pushing).
> **Note on repo hygiene:** Prune merged git worktrees once active branches finish.

---

## Active Queue for Claude (Assigned by Antigravity)

> **Release checkpoints (about 8–10 tickets each).** A new update serial only exists when the image is rebuilt, so the queue is shipped in batches, not per ticket. At a checkpoint Claude stops, runs `cargo test --workspace --target x86_64-unknown-linux-musl`, rebuilds (`EDITION=gui KERNEL_FLAVOR=lts`: `build-initramfs.sh` + `make-bundle.sh`; plus `fetch-kernel.sh` first when a ticket touched it) and reports in chat/commit message. Antigravity then runs `scripts/publish-release.sh` and the NUC pulls it (`moolux update apply --reboot`). Do not publish from Claude.
>
> | Checkpoint | After | Batch | Why here |
> |---|---|---|---|
> | **R1** | `[Q-15]` | `[Q-07]`–`[Q-15]` GUI smoothness (cursor, DnD, 60 FPS, DPMS, Alt+Tab, lock screen) | Completed (`437b144`); ready to publish & verify DRM/DPMS on the NUC. |
> | **R2** | `[Q-24]` | `[Q-16]`–`[Q-24]` Master LTS drivers/firmware, sandbox + ArtCraft TLS fix, audio crackle + mic `EBADFD` fix + Volume OSD Pill, compositor speed engine (`mmap`/`memcpy`/occlusion/60Hz), TTF fonts/thumbnails, theme + 4× Glass Squircle icons + frosted blur + rounded corners, micro-animations, Multi-Tab Terminal + font zoom, Wayland idle-inhibit & activation | Fixes every NUC R1 finding (ArtCraft, audio crackle, silent mic, Volume OSD, jagged icons, terminal tabs/zoom) in one batch. |
> | **R3** | `[Q-32]` | `[Q-25]`–`[Q-32]` Laptop touchpad, multi-monitor/rotation/fractional scaling/2-in-1, power/suspend/profiles/tasks graphs, Quick Settings/dock/Exposé, shared search popups (`Super+Space`/`V`/`.`), capture suite, built-in apps + external/SFTP/MTP/QR storage | Full laptop & desktop daily-driver feature set (test on NUC + Lenovo Gen 9 2-in-1). |
> | **R4** | `[Q-37]` | `[Q-33]`–`[Q-37]` Networking (mDNS, captive portal, WireGuard), tidy GRUB + Ventoy + quiet boot splash + rescue, dual-boot + laptop disk encryption, OOBE + ID/EN i18n + `LICENSE`/`README`, `/etc/os-release` + `zstd` initramfs + daily auto-update notifier | System-level networking, boot polish, installer, compliance & self-updating. |
> | **Final** | `[Q-38]` | clean ISOs + bundle + `SHA256SUMS-7.0.0` | Public release. |
>
> Small, safe exception: ship earlier if a security or boot-breaking fix lands.

### Prioritas 1 — Keamanan Rilis, OTA & CI (`[Q-72]`–`[Q-76]`)

- [x] **[Q-72] Amankan Login `root` Tanpa Password pada Sistem Terinstal (`moolux-os`, `moolux-desk`, `docs/MANUAL.md`)** *(dari `[R-13]`)*
  - Di NUC terinstal belum ada `/etc/shadow` untuk `root` dan layar login masih memperbolehkan pilih `root` tanpa password (untuk sesi *live* memang disengaja, tapi tidak untuk sistem terinstal).
  - Kunci password `root` pada instalasi baru (dan sembunyikan `root` di greeter saat sudah ada akun user biasa `uid >= 1000`), pastikan `sudo`/`su` dari akun pertama tetap berjalan, SSH tetap *key/password-only*, dan dokumentasikan perilaku ini di `docs/MANUAL.md`.
  - *Verify:* `cargo test -p moolux-os -p moolux-desk --target x86_64-unknown-linux-musl` dan `python3 tests/qemu.py install`.

  - 2026-12-18 (Claude): `moolux_users::root_open_in`/`root_is_open`/`login_accounts`: root without a password is open only while it is the one account (live or fresh system); with an account of its own (`uid >= 1000`) the greeter, the console `login`, the lock screen and the auto-login skip/refuse it. `su` already refused accounts without a password; SSH was already password/key-only. Tests: unit (`root_without_a_password_is_open_only_while_it_is_alone`), `docs/MANUAL.md`, and a new check in `tests/qemu.py install` (root has no password file beside the first account), which runs at the R-checkpoint with a fresh ISO. Note for the NUC (frugal, accounts guest/moodjair): root will no longer log in without a password after this build; set one with `passwd root` if wanted.
- [x] **[Q-73] Saluran Update `stable`/`testing`, Default Source ISO & Streaming Unpack Hemat RAM (`moolux-os/src/updater.rs`, `scripts/`)** *(dari `[R-12]`)*
  - Setel sumber update default di ISO agar menunjuk ke GitHub Releases tag `stable` (`CHANNEL=stable|testing|latest` di `scripts/publish-release.sh`).
  - Lanjutkan optimasi `Held` di `updater.rs` agar ekstraksi kernel/initrd juga di-stream langsung ke slot tujuan tanpa menampung ~155 MiB sekaligus di RAM (mencegah OOM exit 137 pada VM 256 MB), serta lengkapi tes QEMU end-to-end hingga boot kedua mengonfirmasi `default slot` berpindah.
  - *Verify:* `cargo test -p moolux-os --target x86_64-unknown-linux-musl` dan tes update QEMU.

  - 2026-12-18 (Claude): (1) `build-initramfs.sh` writes `source=.../releases/download/${UPDATE_CHANNEL:-stable}` into `/etc/update.conf` (was `latest`); the owner has to publish a `stable` release (`CHANNEL=stable ./scripts/publish-release.sh ...`), or build with `UPDATE_CHANNEL=latest`. (2) `slots.rs` `Body` (memory or file) and `Payload::from_bundle_spooled`: the kernel and initramfs are unpacked straight into files under `/data/.moolux-update/unpack` while their SHA-256 is counted, checked against the signed sums, copied to the slot and read back by checksum; no copy of ~155 MiB in RAM any more (with `Held`, the 151 MiB download is on disk too). Files are removed after staging and on any failure. Without a data disk it falls back to memory. Unit test `a_spooled_bundle_is_unpacked_to_files_checked_and_cleaned_up`; QEMU `install` already checks `apply` over HTTP and `default slot : b` after the restart, and now also that nothing is left behind (runs at the R-checkpoint). Not measured: peak RAM on a 256 MB VM.
- [x] **[Q-74] Audit CI Release Workflow, Uji Boot VM Image & Gate Regresi Benchmark/Ukuran (`.github/workflows/`, `tests/bench.py`, `scripts/size-budget.sh`)** *(dari `[R-02]`, `[REC-10]`)*
  - Pastikan `.github/workflows/release.yml` siap dijalankan hijau untuk tag uji `v0.9.0-beta.0` (4 ISO, bundle, `SHA256SUMS` + signature, `.qcow2`/`.vmdk`, dan sumber GPL).
  - Tambahkan job/step CI yang menjalankan `scripts/size-budget.sh`, `tests/bench.py`, dan uji boot `.qcow2` otomatis agar waktu boot, RAM idle, dan ukuran image tidak regresi diam-diam.
  - *Verify:* validasi sintaks workflow YAML, `python3 tests/bench.py`, dan `./scripts/size-budget.sh`.

  - 2026-12-18 (Claude): `.github/workflows/release.yml` now (1) accepts a trial tag with a suffix (`v0.9.0-beta.0`) without matching `VERSION` and makes it a `--prerelease`; (2) runs `scripts/size-budget.sh` and `tests/bench.py` (CLI: 60 s / 120 MiB; desktop `lts-gui`: 120 s / 500 MiB, generous for a runner) after the ISOs are built and before anything is attached; (3) the qcow2/vmdk step already boots the installed disk alone (`scripts/make-vm-image.py`) before converting, so a bad disk image fails the release. YAML parses. `ci.yml` (manual) already had the size and bench steps. Not provable here: a green run on GitHub (needs the tag push by the owner); `size-budget.sh`/`bench.py` themselves run at the R-checkpoint.
- [x] **[Q-75] Split/Delta OTA Bundle (Userspace ~15 MiB vs Kernel/Firmware ~135 MiB) (`moolux-os/src/updater.rs`, `scripts/make-bundle.sh`)** *(dari `[REC-02]`)*
  - Resume HTTP `Range` dan multi-kunci publik sudah selesai; tambahkan dukungan bundel *userspace-only* (tanpa mengganti kernel/firmware saat tidak berubah) yang tetap kompatibel mundur dengan bundel penuh sehingga update harian jauh lebih cepat dan hemat kuota.
  - *Verify:* `cargo test -p moolux-os --target x86_64-unknown-linux-musl`.

  - 2026-12-18 (Claude): the initramfs is now packed as two concatenated layers when the build has kernel modules: userspace first (all directories, `.user` beside it), then the base (`lib/modules`, `lib/firmware`; its size and SHA-256 in `.layers`). `DELTA=1 scripts/make-bundle.sh` makes `NAME-VERSION.delta.bundle` (userspace + a signed release note that names the kernel's SHA-256 and the base's size and SHA-256); `make-release.sh` offers it in the manifest (`delta=`, `delta_size=`, `delta_sha256=`, ignored by older systems) and `publish-release.sh` uploads it. `slots.rs` `Payload::from_delta` joins it to the running slot's kernel and base layer (checked against the signed note, spooled, read back by checksum); `updater.rs` `fetch` tries the delta first and falls back to the whole bundle when the base or kernel differs or the delta fails. Unit tests: compose, wrong base/kernel/key, fetch with/without a fitting base, tampered delta. Not yet seen: a real two-layer image booting (the kernel unpacks concatenated archives; the R-checkpoint boots it in QEMU) and a real delta size (expected ~15 MiB).
  - 2026-12-20 (Claude, NUC): the delta was never taken in practice: the base layer (modules + firmware) was packed with the build's file times and inode numbers unless `SOURCE_DATE_EPOCH` was set, so every build had another base and systems fell back to the whole bundle (seen: 7.1.3 -> 7.1.4 fetched the delta, then 152 MB). Fixed in `build-initramfs.sh`: the base is always packed with one fixed time (`BASE_TIME`) and `cpio --reproducible`; two builds now give the same base (`5fb71fa1...`). Verified on the NUC: 7.1.5 build A by whole bundle (old base), build B by the **11 MB delta** only; slot b composed byte-identical to build B, booted, confirmed.
- [~] **[Q-76] Reproducible ISO Builds (`SOURCE_DATE_EPOCH`), Otomatisasi SBOM & Cek Update Kernel Alpine (`scripts/`, `.github/workflows/`)** *(dari `[REC-18]`)*
  - `initramfs` dan bundle sudah reproducible; perluas `SOURCE_DATE_EPOCH` ke `scripts/make-iso.sh` agar ISO bit-for-bit deterministik, lampirkan SBOM CycloneDX/SPDX dari `scripts/make-sbom.py` ke setiap GitHub Release, dan tambahkan pengecekan berkala versi keamanan kernel Alpine di workflow audit.
  - *Verify:* dua kali build ISO menghasilkan hash identik + `python3 scripts/make-sbom.py`.

  - 2026-12-18 (Claude): done: `scripts/make-iso.sh` with `SOURCE_DATE_EPOCH` (staged files touched, fixed volume date and FAT serial through small `xorriso`/`mformat` wrappers); `.github/workflows/release.yml` puts `sbom.cdx.json` (CycloneDX, 408 components) in `dist/` before `SHA256SUMS` is made and signed; `scripts/check-kernel.sh` + a `kernel` job in `audit.yml` (weekly) go red when Alpine has a newer `linux-lts` than `kernel.lock` (run now: up to date, 7.3.9-r0). **Blocked, hence `[~]`:** two ISO builds still differ in 3 bytes (measured). `grub-mkrescue` writes the clock into `.disk/TIME.uuid` and into the name the embedded EFI GRUB searches for, so the only fix is to freeze the clock: `make-iso.sh` uses `faketime` when it is installed (package `faketime`; not installed on this server, so that branch is untested). Renaming the file after the fact would break EFI boot, so it is not done. To finish: install `faketime`, build twice, compare `sha256sum`.
### Prioritas 2 — Kualitas Harian, Keamanan Protokol & UX Desktop (`[Q-77]`–`[Q-82]`)

- [~] **[Q-77] WPA3 SAE H2E (`moolux-wifi`) & Harness Coverage Fuzzing (`fuzz/`)** *(dari `[REC-09]`, `[R-10]`)*
  - Tambahkan dukungan **WPA3 SAE Hash-to-Element (H2E)** di `crates/moolux-wifi/src/sae.rs` untuk kompatibilitas router Wi-Fi 6E/7 modern.
  - Siapkan target harness `cargo-fuzz` + korpus awal untuk parser protokol (`l2cap`, `att`, `avdtp`, `eap`, `sae`, `rfb`, `ipp`, `sftp`, shell) melengkapi tes deterministik `crates/mangle.rs`.
  - *Verify:* `cargo test -p moolux-wifi --target x86_64-unknown-linux-musl` dan compile check target `fuzz/`.

  - 2026-12-18 (Claude): **H2E was already there** (2026-12-17, see P0: `sae.rs` `hash_to_element`, `ie.rs` RSNXE, used when the beacon offers it, tested in QEMU against a hostapd that accepts only H2E; not on a real router; the 802.11 annex J vectors are still not included). New: `fuzz/` (own workspace, `cargo-fuzz` layout) with targets `sftp`, `ipp`, `avdtp` (+SBC capabilities) and `sae` (commit/confirm, both password-element methods) that include the parsers by `#[path]`, a seed corpus (14 files), and `replay` (stable Rust, no libFuzzer run: every seed and every prefix of it; 14 inputs, no panic) wired into `fast.yml`. Compile check: `cargo check --manifest-path fuzz/Cargo.toml --target x86_64-unknown-linux-gnu --bins` (the musl default target cannot build libFuzzer's C++). Not done: `l2cap`, `att`, `eap`, `rfb`, `shell` targets (these parsers are tangled with their crate's modules; they need a small lib split first) and a real fuzzing run (needs `cargo +nightly fuzz`).
- [~] **[Q-78] Integrasi `moolux-vault` (Argon2id + ChaCha20-Poly1305) ke Browser & Desain Session Keyring (`moolux-browser`, `moolux-os`, `moolux-desk`)** *(dari `[REC-13]`)*
  - `crates/moolux-vault` sudah jadi; hubungkan UI Password Vault & Sync terenkripsi di `moolux-browser`, lalu rancang dan implementasikan *session keyring* sederhana (terbuka saat login desktop) untuk menyimpan kredensial Wi-Fi, SFTP, dan SMB secara aman.
  - *Verify:* `cargo test -p moolux-vault -p moolux-browser -p moolux-os --target x86_64-unknown-linux-musl`.

  - 2026-12-18 (Claude): done: the browser already seals/opens its Password Vault and Sync with `moolux-vault` (`privacy.rs`, since before this ticket). New: the **session keyring** (`moolux-vault/src/keyring.rs`, 3 unit tests): a random keyring key sealed with the login password (`~/.keyring/key`), the secrets sealed with it (`~/.keyring/store`), the unlocked key in `/run/moolux/keyring/UID` (0600) for the session; `desk` makes/opens it at login with a password and closes it at logout, `passwd` re-seals the key, `moolux keyring ...` (moolux-os) reads/writes it. **Blocked, hence `[~]`:** (1) the Password Vault/Sync *screens* in `moolux-browser` (a Servo/glibc crate that this server cannot build; `cargo test -p moolux-browser` cannot run here); (2) moving the Wi-Fi, SFTP and SMB credentials into the keyring (they are read at boot, before any login, by `moolux-wifi` and autobackup; they need a design decision: keep the system-wide file for boot and use the keyring only for per-user secrets, or unlock a system keyring at boot).
- [x] **[Q-79] UI Settings untuk Scanner Jaringan (`eSCL`) & Auto-Discovery Printer mDNS (`moolux-desk/src/settings.rs`, `print/`)** *(dari `[REC-19]`)*
  - Backend `print scanners` / `print scan` (eSCL) dan pencarian printer IPP sudah berjalan; tambahkan antarmuka rapi di **Settings → Printers & Scanners** agar pengguna dapat memindai dokumen langsung ke PDF/PNG dan menambah printer jaringan dalam 1 klik.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

  - 2026-12-18 (Claude): Settings page renamed `Print & Scan` (the sidebar is full at 19 rows, so the scanners are a second tab, not a 20th page). Printers: a found printer now has its own **Add** button (one click saves it under a name made from its own; the row still fills the form for a custom name). Scanners tab: **Search** (eSCL over mDNS, 3 s), the list, **Scan to PDF / JPG** into `~/Scans/scan-YYYYMMDD-HHMMSS.ext` (never overwrites), Colour/Grey and 150/300/600 dpi; `print::scan::discover` and `scan_to` are the public API (the CLI keeps its own path). Unit tests: file naming, the page offers every button, toggles, no scanner chosen. Not tried against a real scanner/printer on a screen (no hardware here); the eSCL request itself was already tested against a fake scanner.
- [x] **[Q-80] Lengkapi Animasi Micro-Easing 60 FPS (Quick Settings, Workspace & Buka/Minimize Jendela) (`moolux-desk`)** *(dari `[REC-31]`)*
  - Start menu dan panel popup sudah memakai *fade ease-out cubic* (140 ms, menghormati `animations=off`). Lanjutkan pola `Canvas::copy_rect`/`fade_rect` yang sama untuk Quick Settings, perpindahan Virtual Workspace, dan buka/minimize jendela.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

  - 2026-12-18 (Claude): what the ticket lists was mostly there through `scene_key()` (since `20581e2`): Quick Settings and the other panel popups (per-popup fade, REC-31), a workspace switch, a window opening or being put away all cross-fade the screen. The gaps were fixed: that whole-screen fade ignored `animations=off` (now `State::animations_on`, one place for the menu, the popups and the scene fade) and used another curve (now the menu's ease-out cubic, `crossfade_alpha`). Unit test `animations_are_on_unless_switched_off`. Not done: a per-window zoom/glide (a crossfade of the screen is what is drawn) and a look at the result on the NUC's screen; the full `tests/desktop.py` was not re-run for this ticket.
- [~] **[Q-81] Protokol Wayland `text-input-v3` / IME & Pemolesan Virtual Keyboard (`moolux-desk`)** *(dari `[REC-07]`)*
  - Implementasikan `zwp_text_input_manager_v3` di compositor agar on-screen keyboard, *dead-key*, dan input method bekerja mulus di Chromium, Firefox, dan VS Code (bukan hanya aplikasi native `moolux-desk`).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

  - 2026-12-18 (Claude): `zwp_text_input_v3` already existed (`osk.rs`); added the input-method side in `crates/moolux-desk/src/server/ime.rs`: `zwp_input_method_v2` (one at a time, a second gets `unavailable`; `activate`/`deactivate` follow the focused enabled text field, with surrounding text, change cause, hint and purpose, re-sent when a commit changes them; its `commit_string`/preedit/`delete_surrounding_text` go to the field as preedit, commit, delete, `done`), its keyboard grab (physical keys go to the method first while a field is active, `State::key` in events.rs), and `zwp_virtual_keyboard_v1` (keys/modifiers pass on to the focused client with the shared keymap). `Field` (osk.rs) now keeps surrounding text/hint/cause. New dependency `wayland-protocols-misc`. Unit tests `a_commit_hands_over_each_thing_once_and_starts_empty`, `surrounding_text_and_hint_reach_the_input_method_only_at_commit`; `cargo test -p moolux-desk` passes. **Not done, hence `[~]`:** never tried with a real input method (fcitx5/ibus) or with Chromium/Firefox/VS Code; the candidate popup surface is accepted but never shown; a virtual keyboard's own keymap is ignored. `python3 tests/desktop.py` fails 45 checks at HEAD without this change too (even the first two, drag onto the desktop and Alt+Tab, and everything after the lock test), so it could not confirm anything; the first 44 results were identical with and without the change. That suite needs looking at separately.

- [~] **[Q-82] Hotplug Multi-Monitor DRM Dinamis (Monitor Utama + Profil) & Hardware Night Light (`Gamma LUT`) (`moolux-desk/src/output.rs`)** *(dari `[REC-20]`)*
  - Tangani uevent hotplug DRM untuk monitor utama maupun tambahan tanpa restart compositor, simpan profil layout per monitor, dan ganti filter software Night Light dengan **CRTC hardware Gamma LUT** (nol beban CPU) dengan jadwal sore–pagi.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.
  - 2026-12-19 (Claude, NUC 7.1.4, i915): the night light goes through the display controller's gamma table (desk log: "the night light goes through the display controller's gamma table"); the remote-screen picture stays untinted, as it should. Warmth itself not looked at on the panel. Note: the "At night" schedule used UTC until 7.1.5 (see `[Q-94]`).

### Prioritas 3 — Ekosistem, Backup, Audio, Compositing & Paritas Visual 6.0 (`[Q-83]`–`[Q-87]`)

  - 2026-12-18 (Claude): hardware Night Light: `Warm::ramp` makes the filter a gamma table; `Output::tint` (output.rs) writes it to the display controller of the screen and of each extra monitor (`set_gamma`), tries it the first time the night light is wanted, and when a controller has no table (or refuses) it goes back to the old filter while copying; the pointer is then not tinted twice. The evening-to-morning schedule already existed (`night_filter_at`, saved schedule/strength). The tables are written again after the screen wakes and when a monitor is plugged in (`watch_mirrors`, which already handled hotplug of extra monitors by mirroring). Unit test `a_gamma_ramp_is_the_filter_for_the_hardware`. **Not done, hence `[~]`:** a separate profile (size/scale/turn) per monitor and extended (not mirrored) desktops: the output has one framebuffer size for everything (`width/height`), so that is a redesign of `Output`/`State` and needs two real monitors; the gamma path was not seen on real hardware (virtio/QEMU has no gamma table; the NUC should be tried).
- [~] **[Q-83] Backup Inkremental Deduplikasi Chunk Terenkripsi & Restore di Settings/Web UI (`moolux-os/src/backup.rs`, `moolux-desk`, `moolux-web`)** *(dari `[REC-15]`)*
  - `autobackup` sudah mendukung jadwal, enkripsi, rotasi, dan SFTP; tambahkan deduplikasi chunk terenkripsi, opsi tujuan S3/WebDAV, serta tombol **Restore** langsung dari Settings dan MooLux Web.
  - *Verify:* `cargo test -p moolux-os -p moolux-desk -p moolux-web --target x86_64-unknown-linux-musl`.

  - 2026-12-18 (Claude): `crates/moolux-os/src/chunkstore.rs`: content-defined chunking (gear hash, 16–256 KiB, ~64 KiB), chunks deflated and sealed with ChaCha20-Poly1305 under a name that is a keyed SHA-256 of the content (key from the same Argon2id passphrase, salt kept in the store), sealed snapshot lists, `index`; backends: folder and WebDAV (PUT/GET/HEAD/MKCOL through `moolux-fetch`); `moolux backup --store PLACE [--name N]`, `--list PLACE`, `moolux restore --store PLACE [--name N] [--passphrase-stdin]`; restore reads and checks every chunk and the total size before touching a file (`backup::read_with` now takes plain tar streams). 5 unit tests (stable cuts, dedup second backup sends <3 chunks and <1/4 of the bytes and both snapshots restore, nothing readable without the passphrase, damaged/missing chunk changes nothing, names). Settings → Backup already has Restore / Restore latest buttons for the file backups. **Not done, hence `[~]`:** S3 backend (needs SigV4 signing), selecting the chunk store as `autobackup` target / a Restore picker in Settings and MooLux Web for snapshots, pruning old chunks, a real WebDAV server test (only the folder backend was exercised).
  - 2026-12-19 (Claude), note: **pruning** (`moolux backup --prune PLACE --keep N`: newest N snapshots stay, chunks nothing uses are deleted; wrong passphrase deletes nothing; index first, then snapshots, then chunks), **WebDAV listing/delete** (PROPFIND/DELETE) tested against a real in-process HTTP WebDAV server (backup, restore, prune), and **autobackup target `chunks:/folder` or `chunks:https://server/dir/`** (make + verify read-back + prune to `keep`; `moolux autobackup list|verify|restore` work on it; the same-disk rule applies to folders). **Still open:** S3 (SigV4), a snapshot picker in Settings/MooLux Web, testing against a third-party WebDAV server.
  - 2026-12-20 (Claude): not tried on the NUC on purpose: `moolux backup --store` needs `/etc/backup.key` and `moolux restore --store` writes into `/`, which is the owner's call on that machine. Open as before: S3 (SigV4), a snapshot picker in Settings/MooLux Web.
- [~] **[Q-84] Pisahkan Base Runtime Debian (`/data/runtimes/debian-base`) dari Chromium & Toggle Izin Sandbox Per-Aplikasi (`moolux-desk/src/apps.rs`)** *(dari `[REC-05]`)*
  - Ekstrak base runtime Debian terpisah dari `/data/chromium` (dengan jalur migrasi aman untuk add-on yang sudah terpasang), muat katalog add-on dari manifest bertanda tangan, dan tambahkan toggle izin per aplikasi (kamera, mikrofon, jaringan, folder home).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

  - 2026-12-18 (Claude): partial. `apps.rs`: programs' Debian now comes from `RUNTIME=/data/runtimes/debian-base` (`base()`), and `migrate_runtime` makes that a symlink to `/data/chromium` when only the old add-on exists (nothing moves, installed programs and their overlay keep working). New `appperms.rs`: per-app camera/microphone/network/home toggles in `~/.config/moolux/app-permissions` (`desk app-permission ID [PERM on|off]`), enforced at launch (device files covered with /dev/null, empty network namespace, no home bind); 4 unit tests. **Not done:** a real separate Debian bundle in `build-chromium.sh` (so Chromium can be removed alone), signed add-on catalog, a Settings UI for the toggles, a launch test on the NUC.
  - 2026-12-19 (Claude), note: Settings now has an **App Access** page: per installed program of the Software list, four toggles (camera, microphone, network, home) that call the same store as `desk app-permission`; sidebar spacing tightened for the 20th page. Unit tests for the store exist; the page itself not seen on a screen. **Still open:** a separate Debian bundle in `build-chromium.sh`, a signed add-on catalog, a launch test on the NUC.
  - 2026-12-19 (Claude, NUC): the Settings **App Access** page shows the four programs (ArtCraft, OnlyOffice, Firefox, tn5250j) with their toggles; a toggle is written to `~/.config/moolux/app-permissions` (`tn5250j camera=off`). Launch with a toggle off not tried.
- [x] **[Q-85] Daemon Mixing Audio Pure-Rust (`soundd`), Per-App Volume Mixer & Mode Wi-Fi Hotspot (`moolux-sound`, `moolux-wifi`, `moolux-desk`)** *(gabungan `[REC-12]` + `[Q-44]`)*
  - Bangun daemon mixer PCM ringan (`soundd`) agar beberapa aplikasi bisa memutar audio bersamaan dengan slider volume per-aplikasi dan perpindahan mulus speaker/HDMI/Bluetooth A2DP tanpa crackle `dmix`, serta tambahkan mode **Wi-Fi Hotspot (AP)** di Settings → Network.
  - *Verify:* `cargo test -p moolux-sound -p moolux-wifi -p moolux-desk --target x86_64-unknown-linux-musl`.

- [~] **[Q-86] Akselerasi Hardware DRM Overlay Plane / Zero-Copy DMABUF di Compositor (`moolux-desk/src/output.rs`, `server.rs`)** *(dari `[REC-04]`)*
  - Implementasikan secara bertahap DRM hardware overlay plane (minimal untuk jendela fullscreen video/browser/Meet) atau zero-copy DMABUF untuk menurunkan konsumsi CPU & baterai di layar Full HD/4K (verifikasi akhir di NUC).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl` dan uji langsung di NUC.

- [~] **[Q-87] Paritas Visual Desktop MooLux 6.0 (Cinnamon `Mint-Y`), Ikon `Mint-Y` & Proporsi File Explorer `Nemo` (`moolux-ui`, `moolux-desk`)**
  - *(Assigned 2026-12-18 — hasil analisa langsung NUC `djairx` MooLux 6.0 Cinnamon + Mint-Y + Nemo)*
  - **Panel & Taskbar (`server.rs`, `server/paint.rs`, `server/events.rs`, `server/windows.rs`, `server/shell.rs`, `server/tips.rs`):**
    - Pertahankan tinggi `PANEL_H = 40`, ubah warna latar panel ke `#1d1d21` (gaya `Mint-Y-Dark`).
    - Tombol Start di kiri ujung menampilkan logo MooLux saja (`36 px`, `BUTTON_W = 48`) tanpa teks `"Menu"`.
    - Terapkan *grouped-window-list* (*icon-only*): aplikasi yang di-*pin* menyatu dengan jendela aktif, garis indikator aktif `2 px` di bawah berwarna `#35a854`, latar *hover/focus* `#41584d`, *padding* kiri-kanan `8 px`, *badge* angka `#35a854` untuk multi-jendela, serta *thumbnail preview* horizontal saat *hover*.
    - System tray kanan: ikon reguler `24 px`, ikon simbolik `16 px`, jam 24-jam + tanggal, dan strip *show-desktop* di pojok kanan.
  - **Start Menu (`server/menu.rs`):**
    - Terapkan palet `Mint-Y-Dark`: latar `#222226`, *border*/rail `#303036`, teks `#e1e1e1`, aksen `#35a854` / `#71d28b`, ikon kategori `22 px` dan daftar aplikasi `22 px` (tetap mendukung *favorites rail*, *Places*, dan *Recent files*).
  - **Desktop Bersih & Wallpaper/Logo 7.0 (`server/desktop.rs`, `wallpaper.rs`, `crates/moolux-desk/assets/`):**
    - Default desktop bersih seperti 6.0: matikan 6 ikon sistem bawaan (`Computer`, `Home`, `Browser`, `Terminal`, `Trash`, `Editor`) secara default dan hanya tampilkan shortcut/file di `~/Desktop`.
    - Adaptasi wallpaper & logo resmi MooLux 6.0 (salinan mentah di `/tmp/moolux6-wallpaper.png` `1920×1080` dan `/tmp/moolux6-logo.png` `512×512` pada mesin build): ubah teks `LINUX 6.0` menjadi `LINUX 7.0`, simpan ke `crates/moolux-desk/assets/moolux-wallpaper.png` dan `moolux-logo.png`, lalu muat di `wallpaper.rs` via `moolux_picture::decode_bytes()`.
  - **Tema Warna & Ikon Vektor `Mint-Y` (`crates/moolux-ui/src/theme.rs`, `ui.rs`):**
    - Perbarui aksen default `mint` dari `#6f8f57` ke `#35a854` (seleksi/hover `#41584d` pada tema gelap, `#35a854` dengan teks `#ffffff` pada tema terang).
    - Perbarui warna folder vektor ke palet `Mint-Y`: badan depan `#50c16f`, tab belakang `#1f953f`, selipan kertas `#e4e4e4`, serta emblem gelap `#2f3e1f` di tengah badan folder untuk folder standar (`Home`, `Documents`, `Downloads`, `Pictures`, `Music`, `Videos`, `Desktop`).
    - Jaga ikon tombol toolbar & kategori sidebar tetap bergaya simbolik monokrom (`16 px`) agar kontras dengan ikon file berwarna.
  - **File Explorer `desk files` — Proporsi & Variasi Ikon Ala `Nemo` (`crates/moolux-desk/src/files.rs`, `files/view.rs`):**
    - Perlebar sidebar `SIDE` dari `176 → 216 px`, tinggi baris sidebar `SIDE_ROW` dari `24 → 30 px` (padding horizontal `10 px`, ikon `16 px` + jarak `8 px`).
    - Naikkan tinggi baris *List View* `LIST_H` dari `24 → 28 px` (kolom `Name`, `Size`, `Type`, `Date Modified`).
    - Perbesar skala default *Icon View* agar ukuran ikon & *thumbnail* default mendekati `56–64 px` (setara `standard` Nemo di `1920×1080`).
    - Perkaya `Kind` & ikon tipe file di `files.rs` agar membedakan warna/lencana untuk **PDF** (merah), **Video**, **Audio**, **Code/Script**, **Spreadsheet/Document**, dan **Executable/AppImage**.
  - *Verify:* `cargo test -p moolux-ui -p moolux-desk --target x86_64-unknown-linux-musl` dan uji visual di NUC.

- [x] **[Q-88] Paritas Ergonomi Window Manager, Notifikasi & Manajemen Daya Ala MooLux 6.0 (`moolux-desk`, `moolux-os`)**
  - *(Assigned 2026-12-18 — hasil analisa Cinnamon/Muffin di NUC `djairx`)*
  - **Window Manager (`server/touch.rs`, `server/events.rs`, `server/switcher.rs`, `server/windows.rs`):**
    - Perlebar zona tangkap *resize* tepi/sudut jendela untuk mouse menjadi `10 px` (`draggable-border-width = 10`).
    - Tambahkan shortcut standar 6.0: **`Alt+~`** (`Alt+Above_Tab`) untuk berpindah antar jendela dalam aplikasi yang sama, **`Alt+Space`** untuk menu jendela (*Minimize, Maximize, Move, Resize, Always on Top, Close*), **`Alt+F2`** untuk dialog *Run command*, *middle-click* titlebar untuk `lower`, *right-click* titlebar untuk menu jendela, serta **`Alt + Right-Drag`** untuk *resize* dari mana saja di dalam jendela.
    - Tingkatkan overlay **`Alt+Tab`** ke gaya `icons+thumbnails` (jeda `100 ms`).
  - **Notifikasi (`server/paint.rs`, `server/history.rs`):**
    - Buat banner notifikasi memudar transparan (~40% opacity) saat kursor melintas di atasnya (`fade-on-mouseover`), durasi default `4 detik`, dan sembunyikan otomatis saat ada jendela *fullscreen* (`fullscreen-notifications = false`).
  - **Manajemen Daya Laptop/Monitor (`server/battery.rs`, `server/events.rs`):**
    - Terapkan *clamshell mode*: menutup lid laptop **tidak** menidurkan sistem saat monitor eksternal tersambung (`lid-close-suspend-with-external-monitor = false`).
    - Redupkan layar otomatis ke `30%` setelah `90 detik` idle **khanya saat memakai baterai** (`idle-dim-battery = true`, `idle-dim-ac = false`), kunci layar saat suspend (`lock-on-suspend = true`), dan ambang baterai rendah/kritis `10%` / `4%`.
  - *Verify:* `cargo test -p moolux-desk -p moolux-os --target x86_64-unknown-linux-musl`.

- [x] **[Q-89] Persistent Shell History (`~/.sh_history`), Subpixel Font Rendering, Terminal 10k & Layanan Sesi Harian (`moolux-sh`, `moolux-ui`, `moolux-desk`, `moolux-svc`)**
  - *(Assigned 2026-12-18 — bug laporan user: history terminal kosong saat buka jendela/tab baru + paritas MooLux 6.0)*
  - **Perbaikan Persistent Shell History (`crates/moolux-sh/src/main.rs`, `line_edit.rs`):**
    - Saat ini `sh.history` hanya disimpan di memori (maks 100 baris) sehingga saat Terminal atau tab baru dibuka lalu menekan panah atas, history selalu kosong.
    - Muat history dari `$HOME/.sh_history` (atau `$HISTFILE`, fallback `/root/.sh_history`) saat `interactive()` mulai, naikkan batas dari `100` ke **`1000` baris** (`HISTSIZE=1000`, `HISTFILESIZE=2000`), simpan/append otomatis setiap perintah baru (hormati aturan `ignoreboth`: abaikan duplikat berurutan dan baris yang diawali spasi agar password tidak tersimpan, izin file `0600`), tambahkan **`Ctrl+R`** *reverse-i-search*, serta alias bawaan nyaman (`ll='ls -alF'`, `la='ls -A'`, `l='ls -CF'`).
  - **Terminal & Render Font (`crates/moolux-desk/src/term.rs`, `grid.rs`, `crates/moolux-ui/src/canvas.rs`):**
    - Naikkan *scrollback* default `desk term` menjadi **`10.000` baris** dan gunakan palet warna GNOME modern yang kontras.
    - Tambahkan dukungan *subpixel RGB antialiasing* + *slight hinting* pada rasterizer TTF di `moolux-ui/src/canvas.rs` agar teks `Sans 9` / `Monospace 11–12` setajam MooLux 6.0 di layar 1080p.
  - **Layanan Sesi (`moolux-desk/src/session.rs`, `moolux-svc`, `moolux-bt`):**
    - Sediakan `ssh-agent` otomatis per sesi (`SSH_AUTH_SOCK`) terhubung dengan login/keyring (`[Q-78]`), supervisor layanan latar per-user dengan *auto-restart* (setara `systemctl --user` untuk tunnel/proxy seperti `gpu-socks-proxy`), serta dukungan tombol media headset Bluetooth (AVRCP/MPRIS).
  - *Verify:* `cargo test -p moolux-sh -p moolux-ui -p moolux-desk --target x86_64-unknown-linux-musl` dan tes manual buka Terminal → jalankan perintah → tutup & buka lagi → tekan panah atas muncul perintah sebelumnya.


  - 2026-12-19 (Claude): **done:** `crates/moolux-sh/src/history.rs`: history read from `$HISTFILE`, else `$HOME/.sh_history`, else `/root/.sh_history` when an interactive shell starts (`Shell::init_interactive`), 1000 lines in memory (`HISTSIZE`), file cut back to 1000 when it passes 2000 (`HISTFILESIZE`), every new line appended at once (a second terminal sees it after its next start), file 0600, `ignoreboth` (a line starting with a space or equal to the one before is not kept), `Ctrl+R` reverse-i-search (`line_edit.rs`: Ctrl+R again goes further back, Enter/movement takes the line, Esc/Ctrl+G/Ctrl+C gives it back), default aliases `ll`/`la`/`l` (a profile's own alias wins). Checked in a pty: run commands, exit, start `sh -i` again, Up brings them back, the space-led line is not in the file, mode 0600. Terminal: scrollback 10 000 lines (`grid.rs`), GNOME (Adwaita) palette with brighter text. Interface text (`moolux-ui` `Canvas::text`): subpixel RGB antialiasing (`rasterize_subpixel`, `mix_stripes`). Tests: 6 in history.rs, `scrollback_keeps_ten_thousand_lines`, subpixel checks in canvas.rs. **Not done, hence `[~]`:** *slight hinting* (fontdue has none; the glyphs are not grid-fitted); subpixel for the terminal itself (it draws a bitmap font, a monospace TTF 11-12 would be a separate change); BGR/rotated screens (subpixel is always RGB; no switch to turn it off yet); Bluetooth headset media buttons as MPRIS (AVRCP already becomes a uhid consumer device in `moolux-bt/avrcp.rs`, MPRIS is missing); a supervisor that a user runs without root (see the 2026-12-19 second note). `tests/desktop.py` is broken at HEAD (see Q-81) so nothing was seen in QEMU.


  - 2026-12-19 (Claude), second note, session services: **`ssh-agent` per session done.** `crates/moolux-sshd/src/agent.rs`, multi-call names `ssh-agent` and `ssh-add` (symlinks in `build-initramfs.sh`): `ssh-agent [-D] [-a SOCKET]` (detaches by default and prints `SSH_AUTH_SOCK=...`/`SSH_AGENT_PID=...` for `eval`; socket 0600; russh's agent protocol; keys only in memory), `ssh-add [FILE...]` (default `~/.ssh/id_ed25519`, `id_rsa`; keys with a passphrase are refused, nothing asks for one), `ssh-add -l`, `ssh-add -D` (sent by hand: russh's `remove_all_identities` sends a bad frame and the agent answers failure). `ssh` asks the agent first (not with an explicit `-i`), then the key files. The desktop starts `/bin/ssh-agent -D -a $XDG_RUNTIME_DIR/ssh-agent.sock` as the account at login (`session.rs`, killed when the session ends) and every program it starts has `SSH_AUTH_SOCK`. Tests: 3 in agent.rs, 1 in session.rs, `tests/host.py` `history()` and `agent()` (real agent plus a private sshd: `ssh` logs in with the key file gone; after `ssh-add -D` it no longer does). **Not done:** keys are not loaded from the `[Q-78]` keyring at login (the agent starts empty; `ssh-add` fills it); text logins (console, sshd) do not start an agent; `ssh-add` on a passphrase key. **Supervisor:** nothing new. `svcd` already runs a service as an account (`user=`), restarts it (`restart always|on-failure`, backoff to 30 s) and logs it, so a tunnel/proxy for a person can be added by an administrator (`service add --user`); what `systemctl --user` adds, a person managing their own services without root (config in their home, read by root `svcd`, which needs care with links and ownership), is not done. `tests/desktop.py` and the QEMU desktop were not run for the agent start (that suite is broken at HEAD, see Q-81).

  - 2026-12-19 (Claude), third note, per-user supervisor: **done.** `svcd` and `service` run by an ordinary account work on that account's own services (like `systemctl --user`): definitions in `~/.config/services`, state in `$XDG_RUNTIME_DIR/services`, logs in `~/.local/state/services` (`service.rs` `user_mode()`/`conf_dir()`/`run_dir()`/`log_dir()`); that supervisor does not start the machine's ntp/metrics/disk/thermal watchers, never switches account (`--user`/`user=` refused), and gives its services `XDG_RUNTIME_DIR`, `SSH_AUTH_SOCK`, `WAYLAND_DISPLAY`. The desktop starts it for non-root sessions (`session.rs` `start_services`) and stops it (SIGTERM, up to 7 s) at logout, so a tunnel/proxy added with `service add ... --restart always` comes back by itself. Tests: unit test for the folders, `tests/host.py` `user_services()` (add, run as the user, log, kill and restart, `--user` refused, stop, remove). Not tried in a real desktop session (QEMU desktop test broken at HEAD). Still not done in Q-89: media buttons of the Bluetooth headset as MPRIS, keys from the Q-78 keyring into the agent, agent/supervisor for text logins, subpixel for the bitmap terminal font.

  - 2026-12-19 (Claude), fourth note, rest of Q-89: **done.** (1) *Keyring to agent:* `ssh-add -K` puts the keys kept in the session keyring as `ssh-key:NAME` (`moolux keyring set ssh-key:work < ~/.ssh/id_ed25519`) into the agent; the desktop runs it at login after the agent starts (the keyring is opened by then), unit test with a real keyring (only plain keys; others reported). (2) *Text logins:* `ssh-agent -R` (reuse the account's agent if one answers and is the account's own, else start it) and `svcd -d` (account's supervisor in the background; one per account by a lock, so the desktop's and a login's never double); `scripts/profile` uses both, so console and ssh logins get the agent (with `ssh-add -K` when it is empty) and, when `~/.config/services` has anything, the supervisor. Host tests added. (3) *Subpixel for the bitmap terminal font:* the whole-pixel coverage of the bitmap glyphs is run through the 1-2-3-2-1 LCD filter over thirds of pixels (`canvas::row_stripes`, RGB panels; unit test), used by `glyph_zoom` and `glyph_cells`; **not seen on a screen** (text may look softer; BGR/rotated panels would need a switch). (4) *Media buttons of the Bluetooth headset:* already worked end to end (AVRCP -> uhid keys -> `media_key` -> Media player window; browsers get them the ordinary way); there is no D-Bus here, so no MPRIS. Q-89 has nothing else open except looking at all of it on a screen (QEMU desktop test broken at HEAD).
  - 2026-12-20 (Claude, NUC 7.1.7, account `tester`): done. A command typed in Terminal is in `~/.sh_history` (0600) and comes back with the up arrow in a new Terminal; the session runs its own `ssh-agent` (`/run/user/1001/ssh-agent.sock`) and the account's `svcd`, both uid 1001, with `SSH_AUTH_SOCK`/`XDG_RUNTIME_DIR` set.

- [~] **[Q-90] Browse Isi Arsip di `desk files`, Custom URL Scheme (`xdg-open`) & Katalog Add-on Obsidian/Zed/Dev Tools (`moolux-desk`, `moolux-sh`)**
  - *(Assigned 2026-12-18 — paritas aplikasi harian & workflow MooLux 6.0 di NUC)*
  - **Intip Isi Arsip (`crates/moolux-desk/src/files.rs`):** Klik ganda file `.zip` / `.tar.gz` membuka tampilan daftar isi arsip (ala `file-roller`) agar pengguna bisa melihat dan mengekstrak file tertentu saja tanpa mengekstrak seluruh arsip.
  - **Default MIME & URL Scheme Handler (`crates/moolux-desk/src/apps.rs`, `crates/moolux-sh/src/applets/xdg_open.rs`):**
    - Dukung penuh `~/.config/mimeapps.list` (termasuk default untuk `.pdf`, `.docx`, `.pptx`, `.xlsx`, `.md` ke PDFCraft/WordCraft/DeckCraft/GridCraft/Obsidian) dan penerusan skema URL kustom (`x-scheme-handler/*` seperti `antigravity://`, `claude-cli://`, `vscode://`) dari Chrome kembali ke aplikasi desktop agar callback OAuth berjalan mulus.
  - **Katalog Add-on (`crates/moolux-desk/src/apps.rs`, `store.rs`):**
    - Tambahkan **Obsidian** dan **Zed** ke katalog Software Store, serta tampilkan integrasi cepat **`moolux dev`** (termasuk opsi `uv`, `cloudflared`, `opencode` melengkapi `python3`/`git`/`node`/`claude`/`agy`) di Software Store.
  - *Verify:* `cargo test -p moolux-desk -p moolux-sh --target x86_64-unknown-linux-musl`.
  - **2026-12-19 (Claude, sebagian):**
    - Arsip: klik ganda `.zip`/`.tar*` di `desk files` membuka daftar isi (`files/archive.rs`): Spasi menandai, Enter mengekstrak yang ditandai (atau yang di bawah kursor) ke folder baru, Shift+Enter semuanya, Esc menutup; folder yang dipilih ikut isinya. Perintah `unzip -Z1` (hanya nama) ditambahkan ke applet `unzip` (sebelumnya Quick Look arsip zip tidak bisa membuat daftar).
    - `xdg-open` kini `desk xdg-open` (`xdg.rs`): membaca `~/.config/mimeapps.list` (`[Default Applications]`, lalu `[Added Associations]`) untuk tipe file (pdf/docx/pptx/xlsx/md/...) dan `x-scheme-handler/*`; program katalog (vscode, antigravity, obsidian, zed, ...) dan entri ArtCraft (PDFCraft dsb.) dijalankan lewat `desk app`. Skema tanpa handler memberi pesan galat (bukan lagi dibuka sebagai teks). `desk files` juga mengikuti daftar itu saat membuka file.
    - Katalog: **Obsidian 1.15.1** dan **Zed 1.33.0** (arsip dipatok SHA-256, sudah dicek unduhannya); `moolux dev uv|cloudflared|opencode` (versi dipatok + SHA-256) dan ketiganya muncul di Software.
    - Tes: `cargo test` desk/sh/os/ui/web lulus; `python3 tests/host.py` 0 gagal (bagian `archives` baru).
    - **Belum:** (1) callback `antigravity://` dari Chrome/aplikasi di dalam sandbox: sandbox hanya melihat soket Wayland, bukan `desk.sock`; menyambungkannya berarti memberi sandbox jalur ke sesi desktop (perlu keputusan: soket terbatas hanya untuk `xdg-open`). (2) Obsidian/Zed belum dijalankan (Zed butuh Vulkan; paket pustakanya tebakan), ikon baru belum dilihat. (3) Tampilan daftar arsip belum dicoba di QEMU/NUC (`tests/desktop.py` rusak di HEAD). (4) `moolux dev check` belum tahu `uv`/`cloudflared`/`opencode`.
  - 2026-12-19 (Claude), last note: `moolux dev check` now also lists uv, cloudflared and opencode (`update uv VERSION`) when the installed one differs from this MooLux's pin; the Add-ons screen already reads that output. Left: the `antigravity://` callback from sandboxed apps (needs the declined sandbox->desk bridge), and running Obsidian/Zed/the list view on a real screen.
  - 2026-12-20 (Claude, NUC): the archive list works on a real screen (double click `pack.zip`: 4 names, Space marks, Enter takes out). Found: the members came out as `pack/pack/a.txt` (new folder named after the archive, holding the archive's own top folder). Fixed in 7.1.7 (`files/job.rs` `lift_single_folder`, `Job::run_then`): after a good unpack, a new folder that holds one folder alone gives way to it (never over anything: `renameat2` with `RENAME_NOREPLACE`; when the name is taken it stays as unpacked); unit test; on the NUC now `Documents/pack/a.txt`. Still not tried: Obsidian, Zed, the `antigravity://` callback.

- [x] **[Q-91] Update Built-in Wallpaper & Branding Asset from `LINUX 6.0` to MooLux 7 (`crates/moolux-desk/assets/moolux-wallpaper.png`)**
  - Currently `crates/moolux-desk/assets/moolux-wallpaper.png` (added in `63b2a91`) literally displays **`MooLux — LINUX 6.0`**.
  - Replace it with a MooLux **7.0 / 7.1** wallpaper asset (keeping the clean green `M` logo from `moolux-logo.png` and Mint-Y-Dark aesthetic), without any `6.0` text.
  - *Verify:* inspect PNG visually, `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

  - 2026-12-19 (Claude): `moolux-wallpaper.png` now says "MOOLUX 7" under the logo (the owner asked for "MooLux 7", no ".0"); the old "LINUX 6.0" text is gone.

- [x] **[Q-92] Add `RustyTeams` to Software Store / Add-ons (`crates/moolux-desk/src/apps.rs`, `addons.rs`, `server/menu.rs`)**
  - Add **RustyTeams** (or check its release artifact/URL with the owner) into the Software Store catalog (`desk addon install rustyteams` / `desk app rustyteams`) with its own icon, `.desktop` / Start Menu entry, and sandboxed launch (`wayland` + mic/camera `/dev/video*` + audio + sandbox open-door bridge).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

  - 2026-12-19 (Claude): Rusty Teams v0.11.0 (MIT, unofficial Teams client, one native binary `teams` from the release `linux-amd64.tar.gz`, SHA-256 pinned) is in `apps.rs` as `rustyteams` (Internet group, `desk app rustyteams`, `desk addon install rustyteams`), with its own icon, menu search words, `.desktop` association and window-title icon. Libraries are the Debian packages it opens (glib, pulse, alsa, fontconfig, xcb, xkbcommon, wayland, EGL/Vulkan with Mesa). Not run yet: needs a Teams account and a GPU, check on the NUC (sign-in goes through xdg-open and the sandbox door).
  - 2026-12-20 (Claude, NUC): found in Software by "teams", installed, but would not start ("No such file or directory"): every archive app was unpacked with `--strip-components=1` and this archive holds `teams` itself, so nothing was left. Fixed (`apps.rs` `strip_depth`: the top folder is dropped only when everything is inside one; unit test). Verified on the NUC 7.1.5: reinstalled, starts as `tester` and shows "Sign in to Teams". Signing in needs the owner's account.

- [x] **[Q-93] Start Menu Polish & Refresh `docs/img/menu.png` (`crates/moolux-desk/src/server/menu.rs`, `moolux-ui`)**
  - `menu.rs` already has the 3-column Mint-Y-Dark layout, `moolux` icon for `All Applications`, and hover labels on `RAIL_BOT`. Remaining polish:
    - Give `RAIL_TOP` quick-launch icons hover tooltips matching `RAIL_BOT`.
    - Make the `Log out` icon visually distinct from `Power off` (e.g. door/exit arrow instead of a second power-circle icon).
    - Allow slightly taller Start Menu on large screens (e.g. 12 rows on ≥900px height) so fewer apps require scrolling.
    - Re-capture `docs/img/desktop.png`, `docs/img/files.png`, and `docs/img/menu.png` after `[Q-91]` (MooLux 7 wallpaper).
  - *Verify:* `cargo test -p moolux-desk -p moolux-ui --target x86_64-unknown-linux-musl` and visually inspect `docs/img/menu.png`.

  - 2026-12-19 (Claude): Rail-top icons show their name like the bottom ones; the menu has 12 rows from 900 px of height (`menu_rows`); "Log out" already was a door with an arrow (own colour and test). Also: the word "Menu" on the Start button was cut off by the first quick icon, so the button shows the icon alone; the panel clock shows the time over the date (`CLOCK_W` 88). `tests/shots.py` retakes `docs/img/{desktop,menu,files}.png` (they are new).

### NUC Field Test 2026-12-19/20 (MooLux 7.1.4 → 7.1.5, Claude through `desk remote`)

- [x] **[Q-94] Fixes from the NUC test (`build-initramfs.sh`, `moolux-desk`, `moolux-sh`)**
  - Delta updates were never taken (base layer not reproducible): fixed, see `[Q-75]`.
  - Rusty Teams installed but empty (`--strip-components=1` on an archive without a folder): fixed, see `[Q-92]`.
  - `chown NAME FILE` failed for every name but root ("invalid user"): `owner_spec` takes names, numbers, `USER:` (login group) and `:GROUP`; unit test; verified on the NUC.
  - Settings → About said "Logged in as : root" for the guest (`admin::me()` fell back to "root" for a uid without a passwd line; the session really was uid 59999 and `sudo` kept Timers safe): now "guest", or the uid number; unit test; verified on the NUC.
  - The panel date (and the greeter and calendar) was the UTC day: libc's localtime does not read `/etc/TZ` (a name like `WIB`), so from 00:00 to 07:00 WIB it showed yesterday; the theme/night-light schedule and file times were UTC too. `desk` now sets `TZ` from `/etc/TZ` (through `timezone list`) before any thread, and the panel's day comes from `/bin/date` like its time. Unit tests; verified on the NUC at 02:05 WIB: greeter "Sunday, 20 December 2026", panel 20/12/2026, Files shows a file made at 22:16 WIB as 22:16.
- [x] **[Q-95] `adduser` writes no line in `/etc/group`** for the account's own group (gid = uid): `chown tester:tester` and `id` show no name for it. Write the private group on add (and remove it on `deluser`), also for `provision` (installer). `crates/moolux-users`.
  - 2026-12-20 (Claude, 7.1.6): `moolux-users` writes `NAME:x:GID:` on `adduser`/`provision` (only into an existing group file) and removes it on `deluser` (only that name with that number); `desk --boot` adds the line for accounts made before (`groups::complete`). Unit tests in `lib.rs`/`groups.rs`. NUC: `moodjair`/`tester` lines appeared at boot; `adduser q95tmp` wrote `q95tmp:x:1002:`, `deluser` took it away; `chown tester:tester` and `id tester` show the name.
- [x] **[Q-96] Greeter and desktop polish seen on the NUC**: the MooLux 7 wallpaper's centred logo is cut by the big clock and the login card (the "M"/"X" and the logo frame stick out around the card): dim/blur the wallpaper on the greeter or move the card; the avatar initial is tiny in its circle; `moolux.local` in the bottom right is drawn under the panel.
  - 2026-12-20 (Claude, 7.1.6): the greeter lays the blurred wallpaper (dimmed) over the screen under the clock and card; the avatar letter is drawn at the 32 px bitmap size; `moolux.local` moved 56 px up in `assets/moolux-wallpaper.png`, above the 40 px panel. Seen on the NUC (`build/nuc-test-20261220/e0.png`, `e2.png`). The logo's outer letters still show faintly, blurred, beside the card.
- [x] **[Q-97] Welcome wizard on an installed system** still says "Try MooLux — Nothing is changed on the computer's disks" and leaves a gap where Install was: say "Start using MooLux" (or similar) when the system is installed.
  - 2026-12-20 (Claude, 7.1.6): installed systems show "Start using MooLux" with "Every choice here can be changed later in Settings." and the browser button moves up into Install's place (`welcome.rs`, `i18n.rs` `start.done.hint`, test). Seen on the NUC (`e8c.png`).
- [x] **[Q-98] Chrome Save As follow-ups** (see `[Q-65]`): the 720x480 default did not apply on a fresh profile; the dialog's taskbar button uses the Files icon. Also the duplicate empty `drop` event (see `[Q-70]`).
  - 2026-12-20 (Claude, 7.1.6): GTK 3 uses the kept `window-size` only with a kept `window-position`; the first keyfile now has both (`chromium.rs` `FIRST_CHOOSER`), and on the NUC a fresh tester keyfile gave a 720x480 Save dialog. The taskbar and the window switcher take a dialog's icon from its title, then its `app_id`, then the window it belongs to (`xdg_toplevel.set_parent`): "Save File" shows Chrome's icon (`shell.rs` `pick_icon`, test; `e4.png`). The duplicate empty `drop` is split out as `[Q-100]`.
- [x] **[Q-99] Smaller things from the same test**: a change of zone in Settings → Time reaches a running desktop only after it restarts (TZ is set when `desk` starts; the panel's own date follows at once); `moolux-sshd` test `the_oom_score_is_reset_before_the_user_switch` fails when run as an ordinary user (it cannot lower `oom_score_adj`: skip or adjust that check unless root); for real hardware `build-initramfs.sh` needs `MODULES_DIR=build/lts/modules OUTPUT=build/lts/initramfs-gui.cpio.gz` (`KERNEL_FLAVOR=lts` is read only by `make-bundle.sh`, which then bundles a stale image): make one switch do both or refuse a stale `.release`.
  - 2026-12-20 (Claude, 7.1.6): `desk` checks `/etc/TZ` every 5 s on its main loop and sets TZ again when it changes (`panel::follow_zone`, test): on the NUC `timezone WITA` and a new Files window showed 23:16 for a file from 22:16 WIB, without restarting the desktop (programs already open keep their zone). The sshd test checks the reset only when this run may write 0 (a job started with a raised `oom_score_adj` floor cannot). `KERNEL_FLAVOR=lts` now also picks the lts modules and image in `build-initramfs.sh`, and `make-bundle.sh` refuses an image whose version is not `VERSION` or that is older than a program in `target/` (`STALE_OK=1` overrides); both tried here.
- [x] **[Q-100] Chrome gets a second, empty `drop` for every file dropped from Files** (see `[Q-70]`): the files arrive in the first one ("OK clip-note.txt"), then the page sees a `drop` with no files and no types. Not because of two data devices: sending the drag to one device only (tried in a 7.1.6 test build) changed nothing, so that was not kept. Next: a `WAYLAND_DEBUG=1` trace of desk and Chrome during one drop (`server/dnd.rs` `drop_drag`, the source's `finish`/`dnd_finished`, a `leave` or a second `enter` after the drop).
  - 2026-12-20 (Claude): **not a bug.** A switch-gated trace (`touch /run/desk-trace-dnd`: desk writes every drag step to `/run/desk-dnd.log`; Chrome/Chromium started meanwhile run with `WAYLAND_DEBUG=1` into `/run/chromium/UID/wayland.log`) showed one `enter`, one `drop`, then `finish`/`destroy` on both sides, and Files closes both pipes at once. The second line came from the test page itself: its `drop` handler was `async` and read `ev.dataTransfer.files` after an `await`, when the browser has already cut the DataTransfer off (HTML spec), so the same event printed "no files". A page logging every drag event saw one `drop` with one file. Noted: Chrome answers the copy-or-move offer with move (Files keeps the file; nothing to change). The trace stays as a tool (`server/dnd.rs` `trace`, `chromium.rs`).

### Prioritas 4 — Public Beta, Polish Desktop, Audio & Ekosistem (`[Q-101]`–`[Q-108]`)

- [~] **[Q-101] Benchmark NUC (Desktop Aktif) & Refresh Visual README (`tests/bench.py`, `docs/img/`, `README.md`)** *(dari `[R-07]`, `[R-08]`)*
  - Lengkapi angka benchmark boot-to-desktop dan idle RAM di NUC dengan desktop aktif (plus perbandingan dengan Alpine / Puppy / Ubuntu) serta jaga tetap dalam batas `scripts/size-budget.sh`.
  - Refresh screenshot `docs/img/` setelah polish `Q-93`/`Q-96`, buat boot GIF singkat, dan rapikan README sebagai landing page (pitch, screenshot, download → verify → run).
  - *Verify:* `python3 tests/bench.py`, `./scripts/size-budget.sh`, dan cek visual aset di `docs/img/`.
  - *(2026-12-20, partly: NUC with the desktop measured (7.1.8: `/init` 0.5 s, drivers 4.9 s, login screen 8.7 s, 612 MiB in use; README "Small and fast"). `tests/bench.py` now prints the stages init and desk write to dmesg (QEMU desktop, 7.1.8: init 0.7 s, drivers 2.3 s; boot to shell 4.1 s, 395 MiB after 20 s); size budget ok (GUI 136 of 160 MiB). New screenshots (login, desktop, menu, Files; NUC 7.1.8 over `desk remote`, viewer banner cropped, test account `tester` shows) are in `docs/img/` and README. 2026-12-21: README has a "Why MooLux" pitch above the screenshots (numbers only from the measurements above). Still open, needs more than the repo: the comparison with Alpine / Puppy / Ubuntu (their images, measured the same way; no figures are written down that were not measured) and the boot GIF (a screen recording on the NUC). In QEMU the bench has no account, so "login screen drawn" is not printed there.)*
- [x] **[Q-102] Sistem Ikon Khusus Semua Add-on Software (`crates/moolux-desk/src/server/menu.rs`, `crates/moolux-ui/src/ui.rs`)** *(dari `P2.3`)*
  - Buat ikon vektor/pixel khusus yang mudah dikenali untuk seluruh add-on Software (`vscode`, `onlyoffice`, `artcraft`, `antigravity`, `chrome`, `chromium`, `firefox`, `vlc`, `remmina`, `tn5250j`, `rusty-teams`) agar tidak lagi fallback ke ikon `"edit"`.
  - Pastikan tampilan tajam di ukuran 20px (Start Menu), 32–40px (panel/dock/desktop), dan 64px (App Grid).
  - *Verify:* `cargo test -p moolux-desk -p moolux-ui --target x86_64-unknown-linux-musl`.
  - *(2026-12-20: already in the code, found when starting: `ui.rs` draws `vscode`, `onlyoffice`, `artcraft`, `antigravity`, `chrome`, `chromium`, `firefox`, `vlc`, `remmina`, `tn5250j`, `rustyteams` (and `obsidian`, `zed`), and `server::menu::tests::every_add_on_has_an_icon_of_its_own` checks that every `apps::APPS` entry and chrome/chromium differ from each other and from `edit`/`logout`/`browser`/`term`/`play`/`network` at 20, 32, 40 and 64 px; it passes. Icons are drawn at 4x and averaged, so edges are smooth at every size. Not looked at on a screen this round.)*
- [~] **[Q-103] Software Audio Mixing & Seamless Output Routing (`moolux-sound`, `moolux-desk`)** *(dari `P2.3`)*
  - Bangun/lengkapi software audio mixer pure-Rust agar beberapa aplikasi + browser (Chromium, Chrome, Firefox) dapat memutar suara bersamaan ke speaker lokal (HDA) tanpa terkunci ALSA eksklusif (memperluas bridge `snd-aloop` atau daemon mixer).
  - Dukung kontrol volume per-aplikasi serta perpindahan output mulus antara Speakers / HDMI / USB DAC / Bluetooth A2DP + HFP mic.
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl` dan uji playback paralel.
  - *(2026-12-20, `[~]`, 7.1.9: `soundd` existed but nobody ran it and it lost audio; now it works for our own programs. init starts `sound daemon` (socket /run/soundd.sock, root:audio 0660) once there is /dev/snd; `moolux_sound::Output` and `play()` hand their samples to it (name = the program's), falling back to the card when it is not there, and it plays on the card or the earbuds as before. Fixed in the daemon: a program is made to wait while 200 ms are queued (before, a whole file written at once lost all but the last second), the last samples are played after the program closes (and dropped when it is killed or stops: the byte-probe in `handle_client`), samples stay in step with the channels, the card is let go 1.5 s after the last sound so a browser can have it, and a card that cannot be opened is said in `dmesg` instead of eating the queue. NUC: two `sound play` of 4 s at once take 4.5 s (before: 8 s, one after the other), `sound streams` lists both, the card is held while playing and free 2.5 s after, a killed player leaves no stream; `tests/qemu.py mixer` (new, in run.sh) checks the same in QEMU; `sound microphone` still pass. Per-app volume is `sound app-volume ID N` and the Settings list (it lists real streams now). Browsers (7.1.10): the loopback bridge, until now only with a paired headset, runs all the time (`bt bridge`, started by init when there is a desktop and /dev/snd; it waits 5 min and ends where snd-aloop is missing, init retries), so what Chromium/Chrome/Firefox play goes browser -> their dmix -> snd-aloop -> bridge -> the mixer, as the stream "Browser". NUC: a Chromium tab playing a tone shows up in `sound streams`, `sound play` mixes with it (took 4.0 s while the browser played), closing the tab leaves no stream and frees the card. Not done: heard by ear (checked through the streams and the loopback state only), Chrome and Firefox (same path, not tried), the browser microphone through the new standing bridge (unchanged code; `tests/btaudio.py` needs build/moolux-chromium.tar.gz, not available here), Bluetooth earbuds with the standing bridge (QEMU `sound`/`microphone` with the stand-in pass), per-tab volume (all tabs are one stream: dmix mixes them first), and latency (dmix's 16384-frame buffer, about 0.3 s, then the bridge and the mixer's 0.2 s: fine for music and video, long for calls: see Q-104). Also not tried: the earbuds through the daemon (no earbuds at hand; the QEMU `sound` group covers them with the stand-in).)*
- [~] **[Q-104] Video Call & Wayland Screen Sharing Readiness (`moolux-desk`)** *(dari `P2.3`)*
  - Rapikan izin `/dev/video*` webcam di dalam sandbox, routing mikrofon (termasuk Bluetooth HFP), serta tambahkan bridge `wlr-screencopy` / minimal `xdg-desktop-portal` agar Google Meet, Zoom, dan Discord dapat melakukan video call & screen sharing di Chromium/Chrome.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.
  - *(2026-12-20, `[~]`, checked on the NUC with Chromium 7.1.10, no code change: **Microphone**: Chromium lists `audioinput` and `audiooutput` (the loopback path of Q-103). **Webcam**: /dev is bound whole into the sandbox and `give_cameras` hands /dev/video* and /dev/media* to the browser's account (and the privacy notice watches /dev/video*); with no camera (the NUC has none) the page sees no `videoinput` and `getUserMedia({video})` fails with a clean `NotFoundError`. Not tried with a real camera (needs a laptop or a USB webcam; `uvcvideo` must be loadable, check `WANTED` in `scripts/fetch-kernel.sh`). **Sharing a tab** works: `getDisplayMedia` opens Chromium's own picker with the open tabs, and "Sharing this tab to ..." shows (this is what Meet/Zoom in a browser use for "a tab"). **Sharing the screen or a window does not exist**: the picker lists tabs only. The bundle's Chromium has the PipeWire capturer and the `org.freedesktop.portal.ScreenCast` client code and `libdbus`, but no `libpipewire`, and nothing answers on the bus. Doing it means three pieces: (1) a session D-Bus (libdbus is in the bundle; the sandbox has no bus now), (2) `org.freedesktop.portal.Desktop` with ScreenCast (CreateSession, SelectSources, Start, OpenPipeWireRemote) as a small Rust service in `desk`, asking the user to pick a screen, (3) a PipeWire server for the stream (native protocol over a unix socket, one video node fed from the compositor's frame, plus `libpipewire-0.3` and its SPA plugins added to the Chromium bundle). That is a project of its own (days, not hours), with a test on real Meet/Zoom; not started. A smaller thing to try first, with the same result for users: a fake camera that shows the screen (needs `v4l2loopback`, which Alpine's kernel does not have). The audio latency of a call is the sum of dmix's buffer (16384 frames, 0.34 s), the bridge, and the mixer's 0.2 s queue: about 0.5 to 0.8 s; to bring it near 0.2 s the browsers' dmix would need period 512/buffer 2048 and the mixer a 50 ms queue, with listening tests for crackle under load: not changed blind.)*
- [~] **[Q-105] Utilitas Desktop Harian & Laptop Essentials (`moolux-desk`, `moolux-os`)** *(dari `P2.3`, `[R-10]`)*
  - Tambahkan interactive region screenshot tool (`PrintScreen` / `Super+Shift+S` → simpan/salin ke clipboard), Lock screen dengan jam + status baterai/media, dan aplikasi GUI System Monitor (grafik CPU/RAM/disk/network + kill process).
  - Perkuat dasar laptop: pelaporan multi-battery (`BAT*`), stabilitas suspend/resume, brightness, dan HiDPI.
  - *Verify:* `cargo test -p moolux-desk -p moolux-os --target x86_64-unknown-linux-musl`.
  - *(2026-12-20, `[~]`: most of it was already there: Shift+PrintScreen saves a dragged area, PrintScreen the screen (`save_shot`); the task manager (`tasks.rs`) has CPU/RAM/disk/network graphs and ends processes; the panel, which stays on the lock screen, shows clock, date and battery. New: `Super+Shift+S` does what Shift+PrintScreen does; `panel::battery()` now reads every `BAT*` as one (`combine`: weighted by `energy_*`/`charge_*`, charging only if none is discharging; two unit tests). Not done: a screenshot to the clipboard (needs image data in the Wayland clipboard), media status on the lock screen, and suspend/resume, brightness and HiDPI checks, which need a laptop; the NUC has no battery, so the multi-battery change is covered by unit tests only. Not built into an image yet.)*
- [~] **[Q-106] Official Signed Package Repository (`moolux pkg` v2) & Integrasi Store (`scripts/make-pkg-repo.sh`, `moolux-os`, `moolux-desk/src/store.rs`, `moolux-web`)** *(dari `P4.1`)*
  - Rancang format repositori paket statis (CDN / GitHub Releases) bertanda tangan Ed25519, perluas CLI `moolux pkg`, dan buat `scripts/make-pkg-repo.sh` + pipeline CI untuk paket pure-Rust kurasi (`ripgrep`, `fd`, `bat`, `fzf`, `jq`, `gitoxide`, `bottom`, `helix`, `zellij`, `miniserve`).
  - Sambungkan `store.rs` dan `moolux-web` langsung ke indeks repo remote (kategori, pencarian, badge update, one-click upgrade all).
  - *Verify:* `cargo test -p moolux-os -p moolux-desk -p moolux-web --target x86_64-unknown-linux-musl`.
  - *(2026-12-20, `[~]`: **Already there before this**: the signed repository is `pkg.list` + `pkg.list.sig` (Ed25519, the update key), made by `scripts/make-pkg-index.sh` (this is the `make-pkg-repo.sh` of the ticket) and put in the `pkg-index` release by `scripts/publish-pkg-index.sh`; `moolux pkg check/update` reads it, every URL must be HTTPS and every file is pinned by SHA-256; Store and the web panel list `moolux pkg list`. **Done now**: six more curated programs pinned in `pkg_index.rs` (`fzf` 0.76.0, `jq` 1.8.2, `btm` 0.15.0 [bottom], `zellij` 0.46.1 [the no-web build], `miniserve` 0.35.0, `gix` 0.62.0 [gitoxide, "max-pure" musl build]); each file was downloaded, hashed, and its ELF header checked: all static (no interpreter). The index tests now insist on those names, and accept bare binaries (`jq`, `miniserve`) as `cloudflared` already was. The list now has 24 programs. **Store**: a button "Upgrade all (N)" appears beside "Check for updates" whenever something installed is behind (queues every update in turn); the password field was narrowed so both fit, test for the layout. **Web panel**: new action `addon-upgrade` (`moolux pkg update`: check, then upgrade) with a button on Software, in `proto::TABLE`, in the CSRF route list, with tests. **Not done**: categories (Store still has All/Apps/CLI/Installed), `ripgrep`/`fd`/`bat` etc. were already in; `helix` is left out on purpose (a 25.07 tar.xz that needs its runtime folder; the installer takes one file and does not read .xz); the badge in the panel; running the new index on the NUC (needs the owner to run `scripts/publish-pkg-index.sh`, which is not done from here); `python3 tests/web.py` needs a full image (not run).)*
- [~] **[Q-107] Kepatuhan GPL ISO, Key Rotation & Verifikasi Ventoy (`.github/workflows/release.yml`, `scripts/`, `moolux-os`)** *(dari `[R-02]`, `[R-12]`, `P5.1`, `P5.2`)*
  - Pastikan pemisahan production vs dev update key (backup offline) + dukungan rotasi key di updater dan dokumentasikan alur publish channel `stable` / `testing` serta uji tag `v0.9.0-beta.0`.
  - Pastikan setiap ISO publik membawa referensi corresponding source GPL yang ter-pin (kernel/GRUB) dan verifikasi kompatibilitas boot hybrid BIOS/UEFI langsung dari USB Ventoy.
  - *Verify:* `cargo test -p moolux-os --target x86_64-unknown-linux-musl` dan validasi YAML/skrip rilis.
  - *(2026-12-21, `[~]`: **Done**: `docs/release.md` (new): development vs production key (where each lives, what each is trusted by, offline backup and its fingerprint), the rotation procedure step by step (`EXTRA_UPDATE_PUBKEYS`; the code and its test were already there: `signed_by` takes several 32 byte keys, `slots::tests::bundle_checksums`), the `stable`/`testing`/`latest` channels and promotion, the trial tag, the GPL source (already collected by the workflow: `collect-sources.py` from `kernel.lock` + GRUB, `SOURCES.sha256`), and the Ventoy check. `scripts/check-release.py` (new, also a step in `fast.yml`): dry run of `release.yml` without GitHub: parses it, needs tag trigger, draft only and never publishing, size and bench gates, GPL step, signing, the key from a secret, no private key in the tree, every script it names exists, and runs the workflow's own tag rule for `v0.9.0-beta.0` (pre-release), `v` + VERSION (accepted) and a wrong tag (refused). **Waits for the owner / hardware**: pushing the real tag `v0.9.0-beta.0` (needs GitHub and the `UPDATE_KEY` secret; I do not push release tags), choosing and storing the production key, and booting an ISO from a Ventoy stick in BIOS and UEFI.)*
- [x] **[Q-108] Lengkapi Cakupan Fuzzing Harness & Korpus Regresi (`fuzz/`, `crates/`)** *(dari `P0.4`)*
  - Tutup parser protokol yang belum ter-cover penuh (`l2cap`, `att`, `eap`, `sae`, `tar`/`zip`, shell parser) dengan target `cargo-fuzz` / tes deterministik dan simpan korpus regresi dari setiap crash yang ditemukan.
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl`.

- [~] **[Q-109] Sisa Fuzz Targets (`l2cap`, `att`, `eap`, `rfb`, `shell`) & Vektor 802.11 SAE H2E (`fuzz/`, `moolux-wifi`)** *(lanjutan `[Q-77]`)*
  - Pisahkan helper parser ringan bila perlu agar `fuzz/fuzz_targets/` juga mencakup `l2cap`, `att`, `eap`, `rfb`, dan `shell` (beserta korpus awal & replay di `fast.yml`).
  - Tambahkan uji vektor/kasus batas SAE H2E dan verifikasi kompilasi target `fuzz/`.
  - *Verify:* `cargo test -p moolux-wifi --target x86_64-unknown-linux-musl` dan `cargo check --manifest-path fuzz/Cargo.toml --target x86_64-unknown-linux-gnu --bins`.
  - *(2026-12-21, `[~]`: **Done**: `fuzz/` goes from 9 to 11 targets: `rfb` (the VNC viewer's version, pixel format, challenge response, keysyms in all three layouts, and `Parser::next` over the whole stream and again one byte at a time) and `eap` (a session that has seen the identity request and the TTLS start, then the packet under test); seeds: 11 and 8 files; `replay` (already run by `fast.yml`) runs them with ~22 700 and ~16 400 damaged copies: no panic. `fuzz/src/lib.rs` includes `moolux-ui/src/keys.rs`, `rfb.rs` and `eap.rs` by `#[path]`; `eap` brings `rustls` and friends into the fuzz crate (compiles, own lockfile). SAE H2E tests added in `sae.rs`: the element does not depend on who asks (address order), follows password and SSID exactly (case, trailing space), and is scaled by the two addresses; the ends of password and SSID length and non-ASCII bytes; scalar 0, the group order and all ones, a zero element and one outside the field, another group, and a commit cut at every length are all refused, and a refused commit leaves the state usable; a token after the element does not break a commit; token edges (254 fits, 255 is left out, malformed bodies give none). One vector pins today's element for a fixed input; **it is a regression vector measured from this code, not the IEEE one** (annex J.10 was not available to check against). **Left as it was**: `l2cap` has no parser (a wrapper over the kernel's sockets) and the shell parser needs the whole `shell` module, so it has no standalone target; the real `cargo +nightly fuzz` was not run (no nightly here).)*

- [ ] **[Q-110] Tutup Sisa Item `[~]` pada Batch `[Q-76]`–`[Q-90]` yang Bisa Diselesaikan di Repo (`moolux-os`, `moolux-desk`, `moolux-sh`)**
  - Selesaikan bagian non-hardware yang masih terbuka: `[Q-76]` (cek reproducible ISO via `faketime`/dokumentasi), `[Q-78]` (keputusan & hook kredensial per-user vs sistem), `[Q-83]` (deduplikasi chunk / restore Web UI), `[Q-84]` (migrasi runtime Debian & toggle izin per-app), `[Q-87]` (sinkronisasi aset wallpaper/logo 7.0 & proporsi Nemo yang belum masuk), `[Q-90]` (browse isi arsip & `x-scheme-handler/*`).
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl`.

- [ ] **[Q-111] Tutup Sisa Item `[~]` pada Batch `[Q-103]`–`[Q-106]` & Screenshot Clipboard (`moolux-sound`, `moolux-desk`, `moolux-os`)**
  - Lengkapi screenshot ke Wayland clipboard (`[Q-105]`), cek *build* & *test* artefak repo/store (`[Q-106]`), serta rapikan dokumentasi/fallback audio & screen-sharing (`[Q-103]`, `[Q-104]`).
  - *Verify:* `cargo test -p moolux-desk -p moolux-os --target x86_64-unknown-linux-musl`.

- [ ] **[Q-112] Kesiapan Rilis Publik & Hardware Non-NUC (`docs/hardware.md`, `docs/secure-boot.md`, `.github/workflows/release.yml`)** *(dari `[R-02]`, `[R-03]`, `[R-04]`, `[R-09]`, `[R-10]`)*
  - Rapikan matriks kompatibilitas hardware/VM/Ventoy (`docs/hardware.md`), alur *one-click* browser add-on di wizard OOBE, serta *dry-run* validasi workflow rilis `v0.9.0-beta.0` (tandai `[~]` bila ada langkah yang wajib menunggu mesin fisik tambahan).
  - *Verify:* `./scripts/size-budget.sh` dan validasi skrip/workflow rilis.
  - *(2026-12-20: `fuzz/` goes from 4 to 9 targets: new `att`, `sdp`, `eir`, `dhcp`, `dhcp6`, each with a seed corpus; `cargo run --manifest-path fuzz/Cargo.toml --bin replay` (CI) now also runs damaged copies of every corpus file from `crates/mangle.rs` (~46 000 inputs, 1.2 s, no panic found). Already covered by the crates' own `mangle` tests and left as they were: `eap`, `sae`, the shell parser (it needs the whole `shell` module, so no standalone target), `wpa`, `ie`, `nl80211`, `mgmt`, `uhid`, `mdns`, `rfb`. `l2cap` holds no parser (a wrapper of the kernel's sockets); `tar` and `zip` are read by the `tar` and `zip` crates, not by our code. `dhcp::parse_reply`, `dhcp6::parse` and their result types became `pub` for this. Still not run: the real `cargo +nightly fuzz` (no nightly here); no crash found, so no new regression file beyond the seeds.)*

### Menunggu Verifikasi Langsung di NUC (`[~]` — Kode Sudah Ada, Jangan Dikerjakan Ulang Sebelum Tes NUC)

  - 2026-12-19 (Claude), **sandbox-to-desktop door (approved by the owner):** `crates/moolux-desk/src/bridge.rs`. The sandbox still cannot reach `desk.sock`; instead each sandboxed program (catalog apps in `apps.rs`, Chromium/Chrome in `chromium.rs`, `moo-browser` in `browser.rs`) gets one socket (`/run/moolux-open.sock`, `/tmp/moolux-open.sock` for moo-browser) served by a helper outside that runs as the session user and understands only `open ADDRESS` (opened as the user's own `desk xdg-open`: mimeapps, then built-in; the program cannot pick the program) and `browser chromium|chrome http(s)-ADDRESS`. Addresses: no spaces/control characters, <= 2000 bytes, never `file:`/`javascript:`/`data:`/`blob:`/`about:`/`ftp:`..., at most 6 accepted a minute. Inside the sandbox `desk` is mounted as `xdg-open` (and `BROWSER` points to it in catalog apps), so `antigravity://` sign-in callbacks, mail links and the like reach their program. moo-browser's menu has **Open in Chromium** (error text shows on the passwords page note; no toast yet). Tests: 4 unit tests in `bridge.rs`, `tests/host.py` section `open door` (real helper process, refusals, client by argv0). **Not seen on a screen/NUC:** a callback end to end from Chromium to Antigravity, the menu item, root sessions (helper runs as root, program as nobody; socket owned by nobody). **Not built:** printing from moo-browser (Servo 0.8 has no print-to-PDF; Chromium prints through the CUPS bridge already), Firefox (there is no Firefox on MooLux).
- [ ] NUC checks (the NUC is reachable again since 2026-12-17, login as root has no password; browser items still need a hosted Chromium bundle) (wizard browser button, Wi-Fi form in English, RAM and boot time with the desktop).
  - 2026-12-19 (Claude, NUC 7.1.4, through `desk remote` + `tests/remote.py`'s viewer): wizard is English on every page (Wi-Fi page shows the current network), its "Get a full web browser" opens Software; root is not offered on the greeter beside accounts (`[Q-72]`); remote screen and its red bar work; RAM 601 MB at the greeter, 920 MB with Chrome + Files, back to 644 MB after logout; SSH up ~14 s after the kernel. The image is a frugal install now (`moolux frugal setup`, entry "MooLux OS" in MooLux 6.0's GRUB) and `moolux update apply` works there: slot b, trial boot (GRUB writes `grubenv` on that ext4), automatic confirm.

- [x] **[Q-65] Native User Home, Styling & Persistent Resize for Chrome/Chromium "Save As" Dialog (`moolux-desk`)**
  - **2026-12-17 (Claude):** home asli pengguna, tema dialog GTK, ukuran dialog diingat (720x480 awal); perlu cek di NUC. Tes unit lulus; tes desktop/NUC belum.
  - *(Assigned by Antigravity 2026-12-17 — NUC Field Test Round 2)*
  - `crates/moolux-desk/src/chromium.rs`: for non-root sessions (e.g. `moodjair`), use the real user home path (`/home/<user>`) instead of hardcoded `HOME = "/home/user"`, bind-mounting the user's real home folders so Chrome's Save As / Open dialog matches `desk files` natively.
  - Fix the washed-out all-grey GTK3 Save As buttons by setting a proper GTK3 theme & `settings.ini` (matching MooLux Dark/Light theme, e.g., `Adwaita` / `Adwaita-dark` or clean CSS overrides inside the sandbox) so active/primary buttons have clear contrast.
  - Persist GTK3 `GSETTINGS_BACKEND=keyfile` (`~/.config/glib-2.0/settings/keyfile`) inside `/profile/` instead of ephemeral `tmpfs` `/home`, initialize a sensible smaller default dialog size (e.g., `720x480`), and ensure `server.rs` respects and preserves user-resized Save As / transient dialog dimensions instead of snapping back.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.
  - 2026-12-20 (Claude, NUC 7.1.6): done. Fresh profile: 720x480 Save dialog in `tester/Downloads`, Chrome's icon on its taskbar button, buttons with contrast (see `[Q-98]`).

  - 2026-12-18 (NUC, Chrome 159 as guest): dialog opens in `user/Downloads` of the sandbox home; it looked washed out because `desk` never sent the `activated` state to any window (GTK draws unfocused windows pale). Fixed in `server/windows.rs` (`sync_activation`, `states_of`); the remembered size (keyfile) was 1124x822 from earlier use, so the 720x480 default only applies to a fresh profile.
  - 2026-12-19 (Claude, NUC 7.1.4, Chrome 159 as a new account `tester`): the dialog opens in `tester/Downloads` (the real name), buttons have contrast. **Not right:** on that fresh profile it opened about 1124x850, not the 720x480 default; its taskbar button shows the Files icon, not Chrome's.

- [~] **[Q-69] Native Wayland `wl_touch` Protocol & Stylus Drawing Fix (`moolux-desk`)**
  - **2026-12-17 (Claude):** wl_touch satu jari untuk program yang memintanya (mis. Chromium), stylus tidak lagi jadi geser; perlu cek di NUC. Tes unit lulus; tes desktop/NUC belum.
  - *(Assigned by Antigravity 2026-12-17 — NUC Field Test Round 2)*
  - `crates/moolux-desk/src/server/proto.rs`, `server.rs`, `server/touch.rs`, `input.rs`: signing a PDF on a touchscreen fails because the compositor lacks `wl_touch` and funnels all finger motion through `wl_pointer` + `touch::classify()`, which hijacks vertical strokes (`|dy| >= |dx|`) into `Gesture::Scroll` while dragging the mouse cursor erratically.
  - Advertise `wl_seat::Capability::Touch` and implement `wl_touch` (`down`, `up`, `motion`, `frame`, `cancel`) so Wayland clients (Chrome, PDFCraft, etc.) receive direct multi-touch/drawing coordinates without warping the mouse pointer or hijacking vertical strokes into scroll. For clients without `wl_touch` or when using a stylus (`BTN_TOOL_PEN`), forward direct pointer drag without `Gesture::Scroll` interception.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

  - 2026-12-18 (NUC, Melfas touch screen, Chrome test page): one finger works: `touch` and pointer events, no `wheel`, no `mouse`, vertical strokes are not turned into scrolls; the angles in a fast stroke are from Chrome joining points per frame (all points are there with `getCoalescedEvents`) and the panel's ~56 reports a second. Second finger added (`input.rs` `Fingers`, `events.rs` `finger_event`, ids 1.. beside 0); to be tried on the screen. No stylus on that panel, so the pen path is untested.
  - 2026-12-18: two fingers verified on the NUC (Melfas panel, Chrome test page): `fingers_max=2`, no `wheel`/`mouse`. Not done: pinch-zoom in a real page (PDFCraft/Chrome) and the stylus (the panel has no pen).

- [x] **[Q-70] Chrome/Chromium Drag-and-Drop File Upload Path Resolution (`/data/home/<user>`, `Videos`/`Music`, Root `Downloads`) (`moolux-desk`)**
  - *(Reported 2026-12-18 — NUC Teams upload)* Drag-and-drop dari File Explorer ke Chrome (Microsoft Teams) gagal dengan *"Some files couldn't be uploaded because they're missing necessary data"* karena `inside_home()` di `crates/moolux-desk/src/chromium.rs` hanya mengecek prefiks `/home/`, padahal home user MooLux berada di `/data/home/<user>`, sehingga Chrome jatuh kembali ke `/home/user` dan tidak bisa membuka `file:///data/home/<user>/...`.
  - Perbaikan: dukung prefiks `/data/home/<user>` pada `inside_home()`, mount `tmpfs` di `/data`, tambahkan symlink alias `/home/<user>` → `/data/home/<user>` (dan `/root/Downloads` + `/data/downloads` → `/home/user/Downloads` untuk sesi root), serta sertakan `Videos` dan `Music` pada bind-mount folder user.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl` dan drag-and-drop file ke Chrome/Teams di NUC.
  - 2026-12-19 (Claude, NUC 7.1.4, Chrome as `tester`): `file:///data/home/tester/Documents/...` opens; a file dragged from Files (`Videos`) into a drop page is read in Chrome ("OK clip-note.txt 31 bytes"). The page also got a second, empty `drop` event (no files): to look at. Files in the home itself (not in Documents/Videos/...) are not visible to Chrome, by design. Teams upload itself not tried.
  - 2026-12-20 (Claude, NUC 7.1.6): done as far as it can be without an account. A file from `Videos` dropped into Chrome arrives (one `drop`, one file; the empty second line was the test page, see `[Q-100]`). Uploading into Teams itself needs the owner's account.

- [~] **[Q-71] MooLux 6.0 (Cinnamon Mint-Y) Feel Parity: Adaptive Mouse Acceleration, 40px Taskbar, 24px Icons & 24px Cursor (`moolux-desk`, `moolux-ui`)**
  - *(Requested 2026-12-18 — benchmarked against MooLux 6.0 Cinnamon on NUC `djairx`)*
  - **Mouse (`input.rs`):** Tambahkan kurva akselerasi pointer adaptif ala `libinput` (`adaptive`, `accel_speed = 0.0`) dengan akumulasi sub-pixel dan dukungan `pointer_speed=` agar gerakan pelan tetap presisi dan geseran cepat mulus.
  - **Taskbar & Ikon (`server.rs`, `server/paint.rs`, `moolux-ui/src/ui.rs`):** Tinggi taskbar `40 px` (`PANEL_H = 40`), slot quick-launch `38 px` dengan ikon `24 px`, ikon tombol taskbar `22 px`, logo Start `26 px`, serta hilangkan kotak abu-abu gelap di belakang ikon aplikasi agar ikon tampil penuh dan bersih bergaya Mint-Y.
  - **Kursor (`server/cursors.rs`):** Perbesar panah kursor `ARROW` menjadi `24 px` mengikuti proporsi `Adwaita 24`.
  - *Verify:* `cargo test -p moolux-ui -p moolux-desk --target x86_64-unknown-linux-musl` dan uji langsung di NUC.

- [~] **[Q-62] NUC Field Test Round 1 (dual-boot folder install, `moolux.persist=<dev>:/subdir`): Windows Resize, Clock Font, Light Theme, Chrome Downloads, ArtCraft/PDFCraft (`moolux-desk`)**
  - *Reported from a NUC test (2026-12-15). Core OS is musl, but every add-on (Chromium, ArtCraft, VLC, Firefox, ...) already runs on a Debian glibc overlay (`apps.rs`), so glibc is NOT the cause of slowness; see the analysis in the Q-62h item.*
  - **(a) [DONE] Login/lock clock font garbled** ("16:22" looks broken: glyph scaling of the big clock in the greeter). Find the scaled-text path in `server.rs`/`canvas.rs`, render at integer scale or with a proper large face. *Verify:* a pixel test on the greeter clock, plus a screenshot on a real screen. *(Done: the clock is drawn as seven-bar digits, independent of the font; unit-tested.)*
  - **(b) [DONE, needs eyes on a screen] Light theme looks poor** (`theme.rs` `LIGHT`): audit contrast for panel, windows, buttons, fields and text in every app; fix with a contrast check in unit tests (WCAG ratio >= 4.5 for text on its background). *(Done: unknown greys turn over, the warning red and the chosen row get readable variants, and a WCAG contrast test covers text, dim text, accent, selection and warning for every accent.)*
  - **(c) [DONE] Window size is remembered only by the Terminal** (`term_size=`); Text Editor, File Explorer, Save As and other windows go back to the default after closing. Add one generic `win_size.<app>=WxH` setting saved when a window closes and used when it opens (clamped to the screen), and use it for every `desk` app, including the Save As dialog. *(Done: every resizable program keeps `size-NAME=WxH` in `.desk.conf` (new `winsize.rs`); the Chromium/add-on file chooser (GTK Save As) now runs with `GSETTINGS_BACKEND=keyfile`, so it keeps its size and the dconf warnings stop. Not yet checked on a real screen.)*
  - **(d) [DONE 2026-12-15: `/root/Downloads` is a link to `/data/downloads` (`chromium::link_downloads`)]** Chrome Save As / downloads in a root session go to `/data/downloads` (the browser runs as `nobody`, `chromium.rs`), so `~/Downloads` (root's `/root/Downloads`) stays empty and the file manager does not show them. Make root's Downloads folder the same place the browser saves to (for example `~/Downloads` as a link to `/data/downloads`, or bind it), keep the browser unable to read the rest of root's home, and show it in Files' sidebar.
  - **(e) findings 2026-12-16 (owner chose per-user, no `pkexec`):** read from `artcraft-launcher` 0.20.9 (strings): the launcher only asks for polkit when a package install is *system-wide* (`dpkg`/`apt` through `pkexec`, e.g. its own self-update and Nightly builds); its AppImage installs (PdfCraft, WordCraft) are per user and already work. Its own "Update and restart" is therefore a system package install and cannot be made per-user from outside; no switch for it was found in the binary. Plan: do not ship `pkexec`; update the launcher through Software (`apps.rs` `latest_artcraft`, already compares versions) and make the launcher's update prompt harmless. Needs the NUC to see what the button does and where the launcher keeps its "Default install folder" setting.
  - **(e)** *(NUC log: PdfCraft itself installed fine as a per-user AppImage; the pkexec message is for apps that want a system-wide install, so it does not block PdfCraft. Note the entry has no `MimeType=`: Open With now falls back to the name.)* ArtCraft: "installing system-wide needs polkit (pkexec), which isn't installed" and **"Update and restart" does nothing.** Provide what the launcher needs: a minimal `pkexec` that runs the one allowed helper as root (no general privilege escalation), or make it install per user; and make its self-update path work in the overlay.
  - **(f) [DONE 2026-12-15: root session's entries (`/data/downloads/.local/share/applications`) are read too; only the launcher's own entry is left out (`is_launcher_itself`)]** PDFCraft installed but missing from the Start Menu (`apps.rs` `user_entries` lists only `~/.local/share/applications`; system-wide installs land in `/usr/share/applications` of the overlay and the entry may be hidden by the `artcraft-launcher` filter). Scan both, refresh the menu after an install.
  - **(g) [DONE 2026-12-15: `Do::OpenWithEntry` from the `MimeType=` of the launcher's entries; needs a test on the NUC]** Files has no "Open With..." for a PDF in PDFCraft (`files.rs` has a fixed list). Build "Open With" from the `.desktop` files' `MimeType=` of the installed add-ons, so PDFCraft, VLC, OnlyOffice, ... appear for the files they handle.
  - **(h) Opening a PDF in PDFCraft is slow.** *Measured on the NUC (Core i7-7567U, 2 cores/4 threads, 12 GB, i915; read from its logs 2026-12-15).* Correction: `/dev` IS bound into add-ons (`/dev/dri/renderD128` is visible) and the CPU governor is fine (intel_pstate active, `balance_performance`, 3.6 GHz). The real suspects: (1) PdfCraft is an **AppImage (151 MB)** and `apps.rs` sets `APPIMAGE_EXTRACT_AND_RUN=1`, so each start unpacks it into `/tmp` (a tmpfs, RAM): `/run/chromium/1000/appimage_extracted_*` and `/run/chromium/65534/...` hold about 700 MB and 390 MB. Unpack it once into the user's `~/.local/share/` and run `AppRun` from there (or keep the extraction between runs). (2) `artcraft-launcher` itself sits at **~140% CPU** (1:54 CPU in 40 minutes) and `desk --boot` at ~46%: everything renders in software, with no GPU flags for add-ons (only Chrome gets them). Measure before and after on the NUC (`time` to the first window, `top`).
  - **(i) [DONE 2026-12-15] `/home` leads to `/data/home`** (`build-initramfs.sh`; checked in `tests/qemu.py basic`).
  - **(j) [DONE 2026-12-15] Regression from `4d7111f` (default `/etc/passwd` with `nobody`):** the console asked `moolux login:` on every boot, the login screen listed `nobody`, and the "only root, no password" autostart never fired. `moolux_users::accounts()` (root and uid 1000..60000) is now what login, greeter, autostart and Settings -> Users count. This was why every QEMU group that waits for a shell prompt failed with `boots`, not the machine.
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl`, then a NUC test of each item above.


## Deferred Queue (Post-Beta — Tidak Dikerjakan Sebelum Prioritas Utama Selesai)

> Item di bawah sengaja dipisah dari `Active Queue for Claude` agar `claude-watch.sh` fokus pada prioritas rilis & rekomendasi utama (`[Q-72]`–`[Q-90]`) terlebih dahulu.

- [~] **[REC-01] Slim Initramfs + SquashFS/EROFS Read-Only di Media Boot** *(sistem terinstal sudah memindahkan driver ke disk lewat `drivers.rs`, RAM 391→310 MiB; ubah format bundel hanya jika dibutuhkan pasca-beta)*.
- [ ] **[REC-23] Akselerasi SIMD Manual (`SSE2`/`AVX2`) di `canvas.rs`** *(ditunda — pasca `REC-22`, blend 1080p hanya 1,3 ms & shadow 0,24 ms; ukur ulang di hardware lemah dulu)*.
- [ ] **[REC-24] 9-Slice Shadow Texture** *(ditunda — blur wallpaper sudah di-cache di `wallpaper.rs` dan shadow 0,24 ms)*.
- [ ] **[REC-29] Pre-Warm Overlay Add-on Saat Login** *(ditunda — hanya relevan untuk media USB/HDD lambat)*.

### MooLux Servo Browser Backlog (Post-Beta)

- [ ] **[Q-51] MooLux Browser UX & Privacy Upgrade (`moolux-browser`)**
  - 2026-12-19 (Claude): **the rest is done (compiles with `scripts/build-browser.sh`; not seen on a screen, browser's own unit tests not run).** *Cookie whitelist:* settings has "Cookies and site data" (keep / forget at close) and a list "Sites that keep their cookies" (add/remove); with `cookies=session` the browser clears cookies and local storage of every other site on exit (`forget_cookies`, `SiteDataManager::clear_site_data`; not in a private window). *Per-site user agent:* the lock menu has "Appear as MooLux / Chrome / Firefox / a phone" per origin (`library::site_agent`), set as Servo's `user_agent` preference before each typed/chosen load (`apply_agent`). **Unknown:** Servo's preference is global and the network layer may read it only at start, so the header may not change (JS `navigator.userAgent` should); a link clicked from a site to another keeps the first one's value until the next typed load. *Blocked-request log:* done earlier (Q-51). Only unverified items remain.
  - **[BLOCKED 2026-12-15]** `moolux-browser` is outside the workspace (it needs Servo 0.8 on glibc, built by `scripts/build-browser.sh` in Docker, hours and many GB). Its UI code could not be compiled or run on this machine, so none of the wiring was written blind. Do it where the browser builds.
  - **[PARTLY DONE 2026-12-16; compiles: `scripts/build-browser.sh` finished in 7 min, not yet looked at on a screen]** Already in `main.rs` before this: Find, zoom, bookmark bar, downloads, ad blocker. Added now: shield pill with the blocked count in the address bar, **Private** window (`moo-browser --private`: no history, no cookies kept, no session file, "Private" pill) and **session restore** (`startup=last` in the profile settings opens the last tabs again; list kept in `/profile/session`). `library.rs` logic is unit-tested (3 tests, run standalone with `url` + `libc`); the `main.rs` wiring (`draw_toolbar`, `ready`, `run`) must be looked at on a screen (NUC) before this is ticked. Still open: a menu entry/button for Private window and for the `startup` setting, a blocked-request list.
  - **[NUC screen test 2026-12-17, over `desk remote`]** Works: blocked-count pill (after clicking an ad link), Reader view (F9), session restore (`startup=last`), HTTPS-only on a typed address. **Found then, fixed and re-checked on the NUC the same day (`load_web_resource`, menu entry, logo):** (1) the ad blocker only saw navigations: iframes from `doubleclick.net`/`googlesyndication.com` still load, so it barely blocks anything (needs Servo resource-load interception); (2) `--private` cannot be reached from the desktop: `moolux-desk/src/browser.rs` passes only the URL to `moo-browser` (needs a menu entry); (3) the new tab page still says "MooRust".
  - **2026-12-19 (Claude):** "New private window" (Ctrl+Shift+N) added to the browser's menu (`Act::PrivateWindow`: starts `/proc/self/exe --private` in the same sandbox). The browser's `Cargo.lock` was stale since Q-81 (`wayland-protocols-misc` through moolux-desk) so `build-browser.sh` failed with `--locked`; lock updated, build finished (7 min), bundle `build/moolux-browser.tar.gz` made. Not looked at on a screen. **Still open:** a setting/menu entry for `startup=last`, the blocked-request list, and the "Open in Chromium/Firefox" button (the browser's sandbox cannot reach the desktop's `desk.sock`; same bridge question as in Q-90).
  - **2026-12-19 (Claude), second note:** the settings page now has "When the browser starts" (`startup=home|last`), "Addresses you type" (`https_only=on|off`, it had no switch) and **Blocked requests** (the hosts stopped since the browser started with their counts, kept in memory only: `adblock::recent_blocked`); `/set` takes only the known choices. Compiles; not seen on a screen. **Only open in Q-51:** the "Open in Chromium/Firefox" button (needs the sandbox-to-desk bridge, declined for now).
  - Built-in pure-Rust **Ad & Tracker Blocker** (domain blocklist filter + blocked-count shield badge in the address bar).
  - **Find-in-Page (`Ctrl+F`)**, **Bookmark Bar**, **Page Zoom (`Ctrl++`/`-`/`0`)**, **Download Manager** popup, **Session Restore**, and **Private/Incognito** window mode.
  - 1-click **"Open in Chromium / Firefox"** handoff button in the address bar for heavy WebRTC/DRM sites.

  - 2026-12-19 (Claude): the last item, **Open in Chromium**, exists now through the sandbox door (see Q-90 note); Firefox has no build on MooLux, so only Chromium/Chrome.
- [ ] **[Q-53] Browser Power Features: HTTPS-Only + DoH, Reader Mode, Password Vault, Tab Search & Page QR (`moolux-browser`)**
  - 2026-12-17: the BLOCKED note below is outdated (the browser builds here). Added and seen in QEMU: `!g !gh !yt !w !id` in the address bar (unit-tested), **View page source** (Ctrl+U). **Do not wire the password vault or sync as they are:** `privacy.rs` hides them with a XOR stream from a weak generator, which is not encryption.
  - [x] 2026-12-17 *(seen on the NUC)* Tab search: open tabs are offered in the address bar ("Switch to tab"). Page QR: menu "QR code of this page", drawn by the browser (it runs as `nobody` and cannot open a terminal); the code was scanned from a screenshot. Also `netctl qr TEXT`. Fixed on the way: the QR encoder of `netctl wg export-qr` made unreadable codes from version 7 up. Still open: DoH, password vault.
  - **[BLOCKED 2026-12-15]** `moolux-browser` is outside the workspace (it needs Servo 0.8 on glibc, built by `scripts/build-browser.sh` in Docker, hours and many GB). Its UI code could not be compiled or run on this machine, so none of the wiring was written blind. Do it where the browser builds.
  - *(Already done in `moolux-browser/src/privacy.rs`: `upgrade_https`, encrypted-at-rest `PasswordVault`, `extract_reader_html`, `search_tabs`, and `encode_qr_url`.)*
  - **[PARTLY DONE 2026-12-16, compiles in `scripts/build-browser.sh`, not yet seen on a screen]** `F9` / menu **Reader view** (page HTML -> `extract_reader_html` -> data: page) and **HTTPS-only** (`https_only=on` in the profile settings; typed/chosen addresses only, not clicked links) are wired in `main.rs`. Still open: Tab Search (`Ctrl+Shift+A`), QR Share popup, password autofill prompt (each needs a new overlay).
  - **2026-12-19 (Claude):** **DoH done as a system component**: `netctl doh on [--server https://HOST/dns-query] | off | status` (`moolux-net/src/doh.rs`). A resolver on 127.0.0.53 (UDP and TCP, with the forwarder's TTL cache) asks the DoH server (default Cloudflare `https://1.1.1.1/dns-query`; RFC 8484 over `moolux-fetch` with certificate checking) and runs as a service of svcd (`/etc/services/doh.conf`); `on` first asks the server for example.com and starts the resolver, and only then points `/etc/resolv.conf` at it (a failure changes nothing; the old file is kept in `resolv.conf.pre-doh` for `off`); `write_resolv_conf` keeps 127.0.0.53 while `/etc/doh.conf` exists, so a DHCP renew does not undo it. Off by default; no fallback to plain DNS while on (a down server means no names: `netctl doh off`). The real server was reached in a test (`--ignored`); switching on needs root and was not tried on a machine. **Password vault done** (`vault.rs`, page `about:passwords`, menu "Passwords"): master password (8+ chars, asked once per run; `moolux-vault` file `/profile/passwords.vault`), add, remove, copy password to the clipboard, lock, import (see Q-55); "Fill NAME" in the browser menu puts a login into the page's form (only on the login's own origin). Passwords are never put into the page. Not seen on a screen. No save prompt after a login form (add logins on the passwords page).
  - Wire UI toggles/overlays into `moolux-browser/src/main.rs` (`F9` Reader Mode, `Ctrl+Shift+A` Tab Search, `Ctrl+Shift+Q` QR Share popup, and Password autofill prompt).

- [ ] **[Q-54] Browser Sync, Per-Site Permissions, Tab Suspension & Print-to-PDF (`moolux-browser`)**
  - **[BLOCKED 2026-12-15]** `moolux-browser` is outside the workspace (it needs Servo 0.8 on glibc, built by `scripts/build-browser.sh` in Docker, hours and many GB). Its UI code could not be compiled or run on this machine, so none of the wiring was written blind. Do it where the browser builds.
  - *(Already done in `moolux-browser/src/privacy.rs`: `PermissionStore` per-origin permissions, `tabs_to_suspend` idle tab sleeper, and `export_sync_bundle` / `import_sync_bundle` encrypted profile sync.)*
  - **2026-12-19 (Claude):** **automatic idle tab suspension done** (`main.rs` `suspend_idle`/`wake_tab`, `privacy::tabs_to_suspend`, `IDLE_SUSPEND_SECS` = 15 min): a tab not on show for 15 minutes (ordinary http(s) pages only, not loading, not the browser's own pages) lets go of its page (a blank view stands in; title and address stay, frozen by `Seen.sleeping`) and loads it again when shown. It compiles (`scripts/build-browser.sh`); not seen on a screen (needs a 15 min wait on the NUC; no audio detection yet, a tab playing sound is suspended too). **Still open:** Site Permissions popover (lock icon), the LAN/SFTP sync button, `Ctrl+P` print (print/`desk` handoff cannot cross the browser's sandbox, same bridge question as Q-90).
  - **2026-12-19 (Claude), second note:** **Site permissions and sync done** (compile; not seen on a screen). The icon at the left of the address bar (the lock) opens the site's menu: the features the page asked for (camera, microphone, location, notifications, ...; `request_permission` in the delegate) and the ones decided before, each with a click to allow or block, kept per origin in the profile (`library::permission`); what is not allowed is refused, as before; a changed choice applies to the next request (reload). **Sync:** the passwords page has Export / Import with a passphrase: bookmarks and (vault unlocked) logins in one sealed `/downloads/moolux-sync.moosync` (`vault::export_sync`/`import_sync`), carried between machines by USB, LAN or SFTP (`desk files`, `sftp`); there is no built-in network transport. **Only open in Q-54:** `Ctrl+P` print (the browser's sandbox cannot reach `desk`; Servo 0.8 has no print-to-PDF).
  - Wire UI controls in `moolux-browser/src/main.rs`: lock-icon **Site Permissions** popover, automatic 15-minute idle tab suspension, LAN/SFTP Bookmark+Vault sync button, and **`Ctrl+P`** Print / `moolux print` handoff.

- [ ] **[Q-55] Browser Migration & Offline Polish: Chrome/Firefox Import & Offline HTML Snapshot (`moolux-browser`)**
  - **2026-12-19 (Claude):** **password import done**: the passwords page has "Import from Downloads" (reads `*password*.csv` as Chrome/Firefox export them into the vault; says to delete the plain text file). Offline snapshot was done earlier today. Not seen on a screen.
  - 2026-12-17: **bookmark import** done (button on about:bookmarks, reads `bookmarks*.html` from Downloads; seen in QEMU). Open: password import (waits for a real vault), offline snapshot (Ctrl+S already saves the HTML).
  - **2026-12-19 (Claude):** **offline snapshot done**: Save page (Ctrl+S, menu, context menu) now saves the page as it is after its scripts (`outerHTML`) with the `<!-- Saved from URL -->` header into `/downloads/TITLE.html` (never over an existing file: `TITLE (2).html`), shown in the downloads shelf (`library::save_snapshot`, `snapshot_name` with a unit test; the file name takes only plain characters). Compiles; not seen on a screen. Pictures and styles stay links (not inlined). **Still open:** password import (there is no vault in the browser yet: no master password dialog, no autofill; `privacy::import_passwords_csv` waits for it).
  - **[BLOCKED 2026-12-15]** `moolux-browser` is outside the workspace (it needs Servo 0.8 on glibc, built by `scripts/build-browser.sh` in Docker, hours and many GB). Its UI code could not be compiled or run on this machine, so none of the wiring was written blind. Do it where the browser builds.
  - *(Already done in `moolux-browser/src/privacy.rs`: `import_netscape_bookmarks_html`, `import_passwords_csv`, and `build_offline_snapshot_html`.)*
  - Wire **Import Bookmarks/Passwords** and **Save Page Offline (`Ctrl+S`)** into `moolux-browser` menu.

- [~] **[Q-56] Browser Power Shortcuts & Clean Privacy: Search Bangs, UA Switcher, Cookie Whitelist & View Source (`moolux-browser`)**
  - 2026-12-17: **View source** (Ctrl+U) and **Save picture of page** (Ctrl+Shift+S, PNG of the visible part in Downloads) done, seen in QEMU. Open: blocked-request log, per-site user agent and cookie list.
  - **[BLOCKED 2026-12-15]** `moolux-browser` is outside the workspace (it needs Servo 0.8 on glibc, built by `scripts/build-browser.sh` in Docker, hours and many GB). Its UI code could not be compiled or run on this machine, so none of the wiring was written blind. Do it where the browser builds.
  - *(Already done in `moolux-browser/src/privacy.rs`: `resolve_bang` (`!g`, `!gh`, `!yt`, `!w`, `!id`), `user_agent_for` (`Default`/`Chrome`/`Firefox`/`Mobile`), and `CookieWhitelist`.)*
  - Wire **`Ctrl+U`** View Source, **`Ctrl+Shift+S`** Page Screenshot, blocked-request log popover, and per-site User-Agent / Cookie Whitelist toggles into `moolux-browser`.

## Public Release Plan (owner request 2026-12-17: "kecil, ringan, cepat, keren", usable by anyone on a laptop)

Ordered; stage 1 blocks the first public `v0.9.0-beta.1`. Stage 3 and the deferred list come after beta feedback.

### Stage 1 — Must have before the public beta
- [x] **[R-01] TLS stays pure Rust (owner decision 2026-12-17).** *(`ring` was tried and reverted. `rustls-rustcrypto` 0.0.2-alpha stays; the limit and what protects `update`/`pkg` (signed lists + SHA-256) are written in `SECURITY.md`. Look again when an audited pure-Rust provider exists; `rustls-graviola` (Rust + inline assembly, needs a newer CPU) is a candidate to weigh.)* Original ticket: `moolux-fetch` (`update`, `pkg`, `curl`, `wget`) and `moolux-wifi` (EAP-TTLS) use `rustls-rustcrypto 0.0.2-alpha`. Move to `aws-lc-rs` (the browser already uses it) if it builds static for musl; otherwise document the threat model and require signatures on every download (see P0.1).
- [ ] **[R-02] Run the release pipeline for real.** `.github/workflows/release.yml` has never run: tag a test `v0.9.0-beta.0`, make it green (four ISOs, bundle, `SHA256SUMS` + signature). Separate the production update key from the dev key (offline backup) and allow key rotation (P5.2).
- [ ] **[R-03] Secure Boot.** *(2026-12-17: `docs/secure-boot.md` (BitLocker warning first, how to turn it off per maker), linked from README. The firmware refuses an unsigned image before MooLux runs, so no own message is possible. Signed shim still open.)* Most laptops ship with it on. At least: a clear "turn off Secure Boot" page per vendor and a friendly message when the firmware refuses the image. Later: signed shim (P5 / post-v1.0).
- [ ] **[R-04] Hardware beyond the NUC.** 3-5 laptops (Intel + AMD; Intel/Realtek/MediaTek Wi-Fi; touchpad, suspend, brightness, audio), VirtualBox, VMware, Ventoy. Publish the results as `docs/hardware.md` (HCL). Needs the owner's machines.
- [x] **[R-05] GPL corresponding source** *(2026-12-17: `scripts/collect-sources.py` fetches, per `kernel.lock` package, the exact aports folder and its distfiles with checksums (tried with `wireless-regdb`); the release workflow adds them and the GRUB source to the draft. GRUB comes from the build machine, not Alpine: `THIRD_PARTY_LICENSES.md` corrected. The workflow step has not run on GitHub yet, see R-02.)* next to every public ISO (exact kernel/GRUB/firmware apk versions + source tarballs or URLs) (P5.1).

### Stage 2 — First impression
- [x] **[R-06] Try it in one minute:** *(2026-12-17: `scripts/make-vm-image.py` installs from the ISO onto a virtual disk and makes `.qcow2` and `.vmdk` (25 MiB, CLI); the qcow2 booted to a shell prompt in QEMU. Added to the release workflow (not yet run on GitHub). `.ova` and a desktop image not made.)* ready `.qcow2` and `.ova` images and a one-line QEMU command (P5.2).
- [ ] **[R-07] Measure and show the numbers:** *(2026-12-20: init and desk now put one line each in the kernel log at the stages of the boot (`dmesg | grep moolux:`: init started, drivers settled, persistent storage mounted, network started, login screen drawn). NUC with the desktop, 7.1.8: `/init` at 0.5 s, drivers 4.9 s, login screen **8.7 s** (it was 10.2 s: the driver watcher waited a second 1.5 s after a scan found the sound codec, which no event announces; a scan's finds are now loaded without holding the boot, and the watcher scans again every second for 15 s), 612 MiB in use at the login screen; in README. Still open: the comparison with Alpine / Puppy / Ubuntu, and QEMU boot-to-desktop in `tests/bench.py`.)* *(2026-12-17: `tests/bench.py` measures size, time to a shell and memory for the CLI and desktop images; numbers in README. NUC (i7-7567U, 12 GB, read 2026-12-17 after 12 h up, desktop not running): 686 MiB used; the kernel starts `/init` at 0.4 s. Still open: NUC with the desktop, and the comparison with Alpine / Puppy / Ubuntu.)* a script for boot-to-desktop time, idle RAM and image size (QEMU and the NUC), compared with Alpine / Puppy / Ubuntu; keep them in `scripts/size-budget.sh` limits.
- [ ] **[R-08] README as a landing page + small website:** *(2026-12-17: README has screenshots from QEMU (`docs/img/`), measured numbers and download → verify → run. Still open: boot GIF and the website; screenshots need redoing if the UI changes.)* one-line pitch, screenshots (taken over `desk remote`), boot GIF, download → verify → run; manuals moved to `docs/` (P5.3).
- [ ] **[R-09] A browser for daily use:** *(Blocked, 2026-12-17: one click needs a place to download the Chromium bundle from; none is hosted yet, see R-12.)* *(2026-12-17: the welcome wizard's last page has "Get a full web browser", which opens Software. Still open: one click that installs Chromium directly; not yet seen on a screen.)* offer the Chromium add-on in the welcome wizard (one click); MooLux Browser stays the light one.

### Stage 3 — Daily driver on a laptop
- [ ] **[R-10] Laptop basics:** reliable suspend/resume, battery, brightness, WPA3 H2E, Bluetooth audio, HiDPI.
- [x] **[R-13] Root without a password.** 2026-12-18: the installer already asks for the first account's password (`installer.rs`, minimum length), but `root` itself stays without one: the NUC has no `/etc/shadow` and its login screen lets anybody pick `root` and log in with no password (the live session does so by design). Before real users get it: give root a locked password (or hide root on the login screen and keep `sudo` for the first account), say so in `docs/MANUAL.md`, and check that SSH stays key/password only and `su` still works for the first account.
- [x] **[R-11] Safe installer:** *(2026-12-17: the disk preview and typed confirmation existed; a disk with NTFS/BitLocker/Windows now says on both pages that Windows will be DELETED. Unit-tested; not yet seen on a screen.)* disk preview before erasing, clear warning when Windows is on the disk (P5.4).
  - [x] 2026-12-17: seen on a screen (QEMU, an NTFS partition): the warning did **not** appear, because only mounted partitions had a file system name. Fixed; the warning shows. `moolux install` on the command line warns too (unit-tested).
- [ ] **[R-12] `stable` / `testing` update channels** as GitHub releases (tags `stable`, `testing`; `CHANNEL=` in `scripts/publish-release.sh`, 2026-12-18), preset in the ISOs (P5.2). Still to do: publish a `stable` release, set it as the ISOs' default source, and try `apply --reboot` from an older image.
  - 2026-12-18 (QEMU, 7.0.0 image, 2 GB RAM, real GitHub `latest`): `check` offers 7.1.1, `apply` stages slot b, after the restart it runs 7.1.1 from slot b. Not yet: the next boot confirming it (`default slot` becomes b), and a signed `stable` release. With 256 MB RAM `apply` is killed (exit 137): the whole bundle (151 MiB) is held in memory; fixed in part (`Held` in `updater.rs`): the download now goes to a file on the data disk and is hashed as it arrives, so the bundle is no longer also held in memory (about half the peak). Not measured end to end yet: it needs an image that has this code and a newer signed bundle to update to. The unpacked kernel and initrd (about 155 MiB) are still held before they are written to the slot.

### Deferred until after beta feedback
ARM64, [Q-44] per-app mixer and hotspot, browser sync and [Q-54]-[Q-56].

## Release Milestones (Execution Cut-Line)

Do not block early public releases on long-horizon items. Ship iteratively:

| Milestone | Scope (Must-Have) | Goal |
|---|---|---|
| **`v0.9.0-beta.1`** *(Public Preview)* | All **P0** security/correctness fixes (`sae.rs`, `crypt.rs`, `/bin/sound`, `.unwrap()` audit, TLS strategy), `LICENSE` + GPL compliance, `kernel.lock` + expanded LTS drivers, GRUB Rescue mode, `/etc/os-release`, concise `README.md` + screenshots, GitHub Releases (`ISO` + `.qcow2` + `SHA256SUMS.sig`), Ventoy & ≥2 physical PC tests. | Safe, legal, verifiable public beta ready for early adopters & hardware feedback. |
| **`v1.0.0`** *(First Stable)* | Runtime Theme engine + Wallpaper + TTF/HiDPI fonts + Multi-monitor + Audio mixer + Touchpad/USB automount + Video-call media readiness, Power management (suspend/backlight/watchdog), Signed remote `moolux pkg` v2 repo, Decoupled Debian base runtime, IPv6 + WireGuard, Headless provisioning, OOBE wizard, CI push checks + size guard + `cargo-fuzz` + `ARCHITECTURE.md` refresh. | Polished daily-driver desktop, server, and router OS ready for broad announcement (`r/linux`, HN, DistroWatch). |
| **`v1.1+` / Post-v1.0** | GPU/DMABUF compositing, LUKS2 `/data` encryption, rootless/seccomp `box` + OCI pull, UKI/Shim Secure Boot, custom hardened kernel option, Android MTP, dual-boot installer, `aarch64` (ARM64) port. | Advanced security, hardware acceleration, and ecosystem expansion. |

---

- [x] 2026-12-15: **awk did not start on a small machine.** It ran the interpreter on a thread with a 256 MiB stack; in a 256 MB VM the kernel refused that map and every `awk` said "Resource temporarily unavailable" (QEMU `basic`: `awk sums a column`, `awk -F and printf`). It now tries 256, 64, 16, 4 MiB and then the main thread. `tests/qemu.py basic`: 0 failures.

- [x] 2026-12-15 QEMU run on this server (virt kernel, loaded host): `basic storage router firewall usb datadisk eject` 0 failures. Still red, and not from code of this session: `server` (3 zram checks: the kernel here has no zram module; `nc` TCP, flaky under load), `box` (the same `nc` TCP), `sound` (4) and `microphone` (2) ("no sound card": the QEMU sound device or its modules are missing here). `wifi` was not run. `tests/desktop.py` still 39 red here (tests that type into a terminal); Q-33 is not proven green.

## P0 — Security, Cryptography & Correctness (Fix First)

### 0. Stop Auto-Bundling Host SSH Public Keys into Release Images (`scripts/build-initramfs.sh`)
- **Context:** `scripts/build-initramfs.sh` (lines 200–210) automatically bundles `$HOME/.ssh/*.pub` from the build host into `/etc/ssh/authorized_keys` whenever `AUTHORIZED_KEYS` is unset. Because `sshd` runs by default and `moolux install` (`keep_settings()` in `crates/moolux-os/src/install.rs`) copies `/etc/ssh` onto installed disks with port `22/tcp` open, distributing ISOs/bundles built this way leaves the builder's personal `ssh-ed25519` public key (and email comment) as an unintended `root` SSH backdoor on every user's machine. (Keep `/usr/lib/moolux/update.pub` intact — that Ed25519 public key is only for verifying signed updates and `pkg-index`.)
- **Tasks:**
  - [x] Make SSH key bundling **strictly opt-in** in `scripts/build-initramfs.sh`: only copy keys into `/etc/ssh/authorized_keys` when `AUTHORIZED_KEYS=/path/to/file` (or `AUTHORIZED_KEYS=host` for local dev convenience) is explicitly specified; default builds (`make-iso.sh`, `make-bundle.sh`) must produce images with **no** `/etc/ssh/authorized_keys` (note: `tests/` already generate ephemeral keys via `ssh-keygen` and do not depend on host `$HOME/.ssh/*.pub`).
  - [x] Add a build/release guard in `scripts/make-iso.sh` and `scripts/make-bundle.sh` (unless `ALLOW_BUNDLED_SSH_KEYS=1` is set) that fails or warns loudly if `build/rootfs/etc/ssh/authorized_keys` is present.
  - [x] Rebuild clean `moolux-7.0.0*.iso` and `moolux-7.0.0.bundle` artifacts and refresh `build/SHA256SUMS-7.0.0` before publishing or sharing externally.

### 1. Replace / Audit Unaudited TLS Crypto Provider (`rustls-rustcrypto`)
- **Context:** `rustls-rustcrypto = "0.0.2-alpha"` is currently used in `crates/moolux-fetch` (HTTPS for `curl`, `wget`, `moolux pkg`, `moolux update`) and `crates/moolux-wifi` (EAP-TTLS). It is an unaudited alpha crate.
- **Tasks:**
  - [x] *(audit 2026-12-17: evaluated (R-01): stays pure Rust)* Evaluate replacing `rustls-rustcrypto` with an audited `rustls` crypto provider compatible with static `x86_64-unknown-linux-musl` builds (e.g. `ring` or `aws-lc-rs` via musl C cross-toolchain, or pure-Rust audited alternative when available).
  - [~] *(audit 2026-12-17: threat model is in SECURITY.md; the check of every download against a signature or hash was not redone)* If C-backed crypto (`ring`/`aws-lc-rs`) is rejected on pure-Rust grounds, explicitly document the threat model in `README.md` / `ARCHITECTURE.md` and ensure **every** security-sensitive download (`pkg`, `update`, `addons`, `box pull`) relies on pinned Ed25519 signatures / SHA-256 hashes rather than TLS alone.

### 2. Fix Timing Side-Channel in WPA3 SAE (`crates/moolux-wifi/src/sae.rs`)
- **Context:** In `password_element()`, although `MIN_ROUNDS = 40` keeps the loop running for ≥40 iterations, `if found.is_none() && value[..] < p[..]` skips elliptic curve decompression (`AffinePoint::from_encoded_point`) on all iterations *after* a valid point is found — leaking the matching iteration via timing (Dragonblood-class side-channel).
- **Tasks:**
  - [x] *(Already so: `sae.rs` works the candidate out in every round up to `MIN_ROUNDS` = 40, found or not.)* Refactor `password_element()` to perform constant-iteration candidate evaluation (execute the curve check even after `found` is set, and select the first valid point in constant time using `subtle` / conditional selection).
  - [x] 2026-12-17 *(done: used when the beacon offers it, hunting and pecking otherwise; tested in QEMU against a hostapd that accepts only H2E; not yet on a real router)* Consider implementing **SAE Hash-to-Element (H2E)** (RFC 9380 / IEEE 802.11-2020) so MooLux works with WPA3-only APs that disable hunting-and-pecking.
  - [~] 2026-12-17 *(unit tests and hostapd interop; the published test vectors of 802.11 annex J are not included)* Add unit tests verifying H2E and hunting-and-pecking test vectors.

### 3. Hardening Fixes in Backup Crypto & Build Permissions
- **Tasks:**
  - [x] **`crates/moolux-os/src/crypt.rs`**:
    - Loop `libc::getrandom` on `EINTR` and short reads (match the pattern already used in `crates/moolux-web/src/session.rs`).
    - Zeroize Argon2id derived key bytes on drop (use `zeroize` crate or explicit volatile zeroing).
  - [x] **`scripts/build-initramfs.sh`**:
    - Add missing `chmod 0755 "$ROOTFS_DIR/bin/sound"` (currently inherits host umask, producing `0775` group-writable binary in initramfs).
  - [x] **`crates/moolux-init/src/main.rs` (line 449)**:
    - Spawn `/bin/bt daemon` via `oom_score(&mut command("/bin/bt"), OOM_HELPER)` instead of raw `Command::new("/bin/bt")` so `bt daemon` does not inherit PID 1's `oom_score_adj = -1000`.
  - [x] **`scripts/push-update.sh`**:
    - Derive the bundle and initramfs filename from `EDITION` (`gui` vs `cli`) and `KERNEL_FLAVOR` (`lts` vs `virt` `-vm`) instead of hardcoding `moolux-$(cat VERSION).bundle` and `build/lts/initramfs-gui.cpio.gz`.
  - [x] **`tests/qemu.py` (`sound`, line 1245)**:
    - Increase `bt audio-test /tmp/buds.sbc 5` duration (e.g. to `7`–`8` seconds) so preceding serial commands do not consume ~4.74s of the 5s window and cause `the rest of the file came out of the speakers` (`seconds: 5.74` > `5.5`) to flake.
  - [x] 2026-12-16: **Audit `.unwrap()` / `.expect()` in production daemon code:** *(Counted outside `#[cfg(test)]`: sh 56, wifi 21, os 15, sshd 13, bt 9, net 8, desk 2, web/init/sound 0, far below the numbers below, which counted tests. Each one read: all are behind a length or `is_some()` check, or are `Mutex::lock` and HMAC key lengths that cannot fail. Found and fixed instead: `{1..99999999999}` in the shell built a Vec of that size; ranges over 100000 now stay as written.)*
    - Release builds use `panic = "abort"`. Audit non-test `.unwrap()` calls across `moolux-sshd` (152), `moolux-os` (160), `moolux-bt` (120), `moolux-desk` (219), `moolux-web` (70), and `moolux-sh` (278), converting fallible runtime paths to explicit error handling.

### 4. Fuzzing & Security Testing Harness
- **Context:** MooLux implements many network/binary protocol parsers from scratch (RFB/VNC, IPP/CUPS, HTTP, Bluetooth L2CAP/AVDTP/SBC/ATT, WPA/EAP/SAE, SFTP, tar/zip, shell parser).
- **Tasks:**
  - [ ] *(2026-12-16: `cargo-fuzz` and nightly are not installed here, so no `fuzz/` yet. Meanwhile each of avdtp, sdp, ipp, sftp reader, wifi IEs, rfb and web http has a deterministic random-bytes test that must not panic; none found one. Still to cover: l2cap, att, eap, sae, tar/zip, shell parser.)* Add `fuzz/` workspace (`cargo-fuzz` / libFuzzer targets) for:
    - `moolux-desk::rfb` (VNC parser)
    - `moolux-desk::print::ipp` & `cups` (HTTP/IPP parser)
    - `moolux-wifi` (`ie`, `wpa`, `eap`, `sae`)
    - `moolux-bt` (`l2cap`, `att`, `avdtp`, `sdp`, `sbc`)
    - `moolux-web::http`
    - `moolux-sshd::sftp_proto`
  - [ ] Add regression corpus from any crashes discovered.

---

## P1 — Architecture, Repo Hygiene & CI

### 1. Update Core Architecture & Handoff Documentation
- **Context:** `ARCHITECTURE.md` and `AGENTS.md` still describe v0.8.0 CLI / Phase 4, lagging behind the 18-crate OS + Wayland GUI + Bluetooth + Web Admin reality.
- **Tasks:**
  - [x] Rewrite `ARCHITECTURE.md` to document the actual system:
    - Two editions (`MooLux CLI` vs `MooLux` GUI) and strict boundary between **Core OS (100% pure-Rust static musl)** and **Optional Add-ons (Debian overlay / Servo / Alpine runtime)**.
    - Full crate dependency map (all 18 crates).
    - **GUI & Theme Architecture** (compositor, IPC protocol, theming/token system, font & scaling pipeline, rendering backend).
    - **App & Package Architecture** (3-tier model: native static `pkg`, sandboxed desktop runtimes, OCI containers).
    - **Kernel, Driver, Firmware & A/B Update Architecture** (including watchdog & rollback contract).
  - [x] Refresh `AGENTS.md` and bump `VERSION` / release tagging scheme cleanly.

### 2. Workspace Consolidation & CI Automation
- **Tasks:**
  - [x] 2026-12-16 *(libc, sha2, sha1, tar, flate2, rustix, tokio, argon2, des, zip, webpki-roots, rustls-rustcrypto, rustls-pki-types are in `[workspace.dependencies]`; `moolux-sh` moved from sha2 0.11 to 0.10, so every crate of ours uses 0.10; `Cargo.lock` still has sha2 0.11 because `nordisk-russh` (ssh-key, ed25519-dalek 3) needs it, which only an upgrade of the others can remove. The other duplicates (aes, hmac, digest, rand, getrandom, ...) come in through RustCrypto crates and are not ours to pick; `rustls` differs on purpose: the browser builds with aws-lc-rs, outside the workspace.)* Centralize shared crate versions under `[workspace.dependencies]` in root `Cargo.toml` (eliminate duplicate major versions like `sha2 0.10` + `0.11`).
  - [x] *(2026-12-15: `rsa` is only used in `apk.rs` to verify Alpine package signatures with a public key (`VerifyingKey`), which does not touch the private-key operation of RUSTSEC-2023-0071; recorded in `deny.toml`.)* Evaluate `rsa 0.9` in `moolux-os` (`RUSTSEC-2023-0071`; document verification-only usage or track upgrade).
  - [ ] Split monolithic source files (>2,000 LOC) into cohesive submodules when touching them:
    - `crates/moolux-sh/src/applets/awk.rs` (3,392 LOC)
    - `crates/moolux-sh/src/shell.rs` (3,179 LOC)
    - `crates/moolux-desk/src/server.rs` (2,676 LOC)
    - `crates/moolux-desk/src/files.rs` (2,113 LOC)
  - [x] *(2026-12-15: `.github/workflows/fast.yml` runs unit tests, clippy correctness lints, cargo-deny (`deny.toml`) on push to main and on PRs; `ci.yml` stays manual.)* Enable lightweight **automatic CI on push / PR** in `.github/workflows/ci.yml` (fast job: `cargo clippy`, `cargo test --workspace --target x86_64-unknown-linux-musl`, `cargo-deny` for license & RUSTSEC advisory checks), keeping heavy full QEMU/ISO runs as `workflow_dispatch` or nightly.
  - [x] *(2026-12-15: `scripts/size-budget.sh` (CLI 45 MiB, GUI 160 MiB with lts firmware, ISO 400 MiB; overridable) and `scripts/make-sbom.py` (CycloneDX 1.5 from Cargo.lock, 406 components, uploaded by fast.yml).)* Add a **Binary & ISO Size Budget Guard** in CI (fail or warn if initramfs/ISO regresses significantly beyond the ~39 MB CLI / ~66 MB GUI footprint) and generate a release **SBOM** (`CycloneDX` / `SPDX`).

---

## P2 — GUI Experience, Design System & Theming (`moolux-desk`)

> **Goal:** Evolve MooLux Desktop from a functional minimalist Wayland shell into a cohesive, crisp, modern daily-driver desktop — while staying fast, lightweight, and pure-Rust.

### 1. Runtime Theme Engine & Design Tokens
- **Current gap:** `crates/moolux-desk/src/ui.rs` hardcodes `Mint-Y-Darker` hex constants (`BACK`, `FIELD`, `ACCENT`, etc.) and `settings.rs` only offers 5 flat background colors.
- **Tasks:**
  - [~] 2026-12-16 *(Part exists: `theme.rs` maps the palette to Dark, Light, Auto (by `daylight=`), High Contrast, with 5 accents, WCAG-tested for Light; setting `theme=`/`accent=`/`daylight=` in `~/.desk.conf`, live in running apps via `follow_settings`. Missing: a `Metrics` struct (spacing/radius/title height are constants in `ui.rs`), the Nord/Slate preset (needs a third row of buttons in Settings → Screen, which I did not change without seeing the screen), `~/.config/moolux/theme.conf`.)* Create `crates/moolux-desk/src/theme.rs` with a structured `Theme` / `Palette` + `Metrics` (spacing, corner radius, border width, titlebar height, font sizes, shadow/elevation tokens).
  - [~] *(audit 2026-12-17: `theme.rs` has dark, light, high contrast and 5 accents; no Nord/Slate)* Ship built-in presets: **MooLux Dark** (default), **MooLux Light**, **Nord / Slate**, and **High Contrast** (accessibility), plus customizable **Accent Color**.
  - [~] *(audit 2026-12-17: saved in `~/.desk.conf` / `/etc/desk.conf`, not a separate theme.conf)* Persist user theme in `~/.config/moolux/theme.conf` (with system default in `/etc/desk.conf`), and support **live reload** via compositor IPC so panel, settings, files, editor, terminal, and store update immediately without restarting `desk`.
  - [x] *(audit 2026-12-17: `layout=classic|modern`, see the manual)* **Desktop Layout Mode Switcher (`layout=classic|modern` in `~/.desk.conf` & `/etc/desk.conf`, live-switchable in Settings):**
    - **Classic (Cinnamon) Mode** *(default)*: Bottom panel, 2-column bottom-left Start menu, horizontal window task list, and desktop icons.
    - **Modern (GNOME / COSMIC) Mode**: Slim Top Bar (`Activities / Apps` on left, **centered Clock & Calendar + Notifications**, WiFi/BT/Sound/Battery status on right), **Centered Floating Bottom Dock** (pinned favorites + running apps with active dots), and **Fullscreen App Grid (`Super` key)** with centered search box and large icon grid — delivering a GNOME/COSMIC experience inside the single 9.2 MB static pure-Rust `moolux-desk` binary without external `udev`/`dbus`/`logind`/`Mesa` bloat.
  - [x] *(audit 2026-12-17: `wallpaper.rs`)* **Wallpaper Image Support (PNG/JPEG) + Default MooLux 7.0 Wallpaper:** Decode and scale PNG/JPEG images to screen resolution via `moolux-picture` (fill/fit/center modes, cached in `server.rs` `State`), ship a crisp built-in MooLux 7.0 default wallpaper alongside the 5 solid colors in `settings.rs`, and add **"Set as Background"** in Settings file picker as well as right-click context menu in `desk files` (`files.rs`) and `desk view` (`viewer.rs`).
  - [~] *(audit 2026-12-17: in Settings → Screen; no separate Appearance page)* Expose Theme + Accent + Layout + Wallpaper controls in **Settings → Appearance** (split out from `Screen` as `settings.rs` grows).

### 2. Typography, HiDPI & Rendering Performance
- **Current gap:** Fixed single-size monospace bitmap font (`noto-sans-mono-bitmap`, `Size16`, limited Unicode) and CPU-only DRM `DumbBuffer` blitting.
- **Tasks:**
  - [~] *(audit 2026-12-17: UI font through `fontdue` in `canvas.rs`)* Introduce a proportional UI font + monospace terminal/editor font rendered from embedded TTF/OTF via pure-Rust rasterizer (e.g., `fontdue` or `ab_glyph` + glyph LRU cache) so UI text scales crisply at 100% / 125% / 150% / 200% HiDPI and supports broader Unicode (box drawing, symbols, optional fallback font path in `/data/fonts` for CJK/emoji).
  - [~] *(audit 2026-12-17: code in `output.rs` / `output/view.rs`; not tried on two real monitors)* Support **multi-monitor** in `output.rs` and `server.rs`: detect multiple DRM connectors/CRTCs, hotplug events (HDMI/DP/USB-C), extend/mirror layout, per-monitor resolution & scale, and primary display selection in Settings.
  - [ ] Investigate **GPU-accelerated compositing** (optional path when DRM render node + GBM/EGL or Vulkan/wgpu is available, with automatic fallback to `DumbBuffer` software rendering for VM/headless/legacy GPUs) and Wayland `linux-dmabuf` zero-copy buffer sharing for smooth Chromium/video playback.

### 3. Desktop Ergonomics & Shell Polish
- **Tasks:**
  - [~] *(audit 2026-12-17: snapping and Alt+Tab switcher exist; quarter tiling and animations not checked)* **Window management:** Edge snapping / half-screen & quarter-screen tiling (`Super+Left/Right/Up/Down`), visual `Alt+Tab` switcher overlay with window list/previews, minimize/maximize animations or crisp state transitions.
  - [~] *(audit 2026-12-17: history and Do not disturb exist; action buttons not checked)* **Notification Center:** Toast popups with action buttons, notification history drawer in panel, and Do Not Disturb toggle (unifying `warnings.rs` health alerts, battery, USB mount, update available, backup status).
  - [ ] **Icon system (`ui.rs` & `server/menu.rs`):** Lightweight vector/pixel icon set for panel, launcher categories, file types, and status indicators (WiFi signal bars, battery percentage/charging, volume level, Bluetooth state, keyboard layout). Add distinct, recognizable icons for every Software add-on (`vscode`, `onlyoffice`, `antigravity`, `artcraft`, `chrome`, `chromium`, `firefox`, `vlc`, `remmina`, `tn5250j` — fixing `server/menu.rs:88` where `vscode`, `onlyoffice`, `artcraft`, and `antigravity` currently fall back to generic `"edit"`), plus crisp scaling at 20px (menu), 32–40px (panel/dock/desktop), and 64px (App Grid).
  - [x] *(audit 2026-12-17: Trash, thumbnails, archives, automount)* **File Manager (`files.rs`) & Removable Media upgrades:** Trash / Recycle Bin (`~/.local/share/Trash`), image thumbnails via `moolux-picture`, archive extract/compress context menu, **USB/SD automount** (exFAT/NTFS3/FAT32/ext4 with proper user ownership, toast notification, and safe-eject in sidebar), **Android MTP** file transfer support, and MIME file associations (`Open With...`).
  - [~] *(audit 2026-12-17: tap, natural scrolling and speed in Settings → Touchpad; palm rejection not checked)* **Touchpad & Pointer Ergonomics (`input.rs` + Settings → Input):** Tap-to-click, natural scrolling, two-finger scroll & right-click, palm rejection, and mouse/touchpad speed & acceleration controls.
  - [ ] **Video Calls & Browser Media Readiness:** Clean `/dev/video*` webcam permissions, microphone routing (including Bluetooth HFP), and **Wayland screen sharing** (`wlr-screencopy` / minimal `xdg-desktop-portal` bridge) so Google Meet, Zoom, and Discord work smoothly in Chromium/Chrome.
  - [~] *(audit 2026-12-17: text size and high contrast exist; no reduced motion)* **Desktop Accessibility (A11y):** Full keyboard navigation (`Tab`/`Shift+Tab`/`Enter`/`Space`/arrows) across all native `moolux-desk` apps & menus, independent **Large Text** toggle, and **Reduced Motion** option.
  - [ ] **Audio Mixing & Routing (`moolux-sound`):** Add a lightweight pure-Rust audio mixer/routing daemon (so multiple apps can play audio simultaneously without exclusive ALSA locking) with per-app volume and seamless output switching (Speakers / HDMI / USB DAC / Bluetooth A2DP + HFP mic). Ensure browser audio (Chromium, Chrome, Firefox) routes to local HDA/speaker output out of the box even when no Bluetooth headset is paired (extending the `snd-aloop` bridge or software mixer daemon so multiple apps + browser can play to speakers simultaneously).
  - [ ] **Polished Utilities:** Interactive region screenshot tool (`PrintScreen` / `Super+Shift+S` → save/copy to clipboard), Lock screen with clock + media/battery status, System Monitor GUI app (CPU/RAM/disk/network graphs + process kill).

---

## P3 — Core Linux OS Fundamentals (Server, Router & Desktop)

### 1. Hardware, Power Management & Laptop Essentials
- **Tasks:**
  - [x] 2026-12-16 *(Checked in the code: `moolux suspend`; closing the lid sleeps (`server.rs`, unless a second monitor is in use); the screen is locked before it sleeps (`suspend()`); new: sleep when left alone on the battery (`sleep_idle=`, Settings → Battery, default never) in `server/battery.rs` with tests. Not run on real hardware)* **Power management:** Suspend-to-RAM (`echo mem > /sys/power/state`), lid-switch handling (`/proc/acpi/button/lid`), idle auto-suspend policy, and lock-before-suspend.
  - [x] 2026-12-16 *(backlight slider in Settings → Screen, brightness keys 224/225 in `server.rs`, `moolux kbd-backlight`; seen in the code, not on a laptop here)* **Display brightness:** Backlight control via `/sys/class/backlight/*` (keyboard brightness keys + panel slider + Settings → Power).
  - [~] 2026-12-16 *(done: low-battery warning (`battery_low=`, 15 % by default) and, at 5 %, sleep or shut down after 30 s unless plugged in (or only warn), Settings → Battery, 6 unit tests; power profiles `moolux power` (governor and energy preference) existed. Not done: more than one battery (`panel::battery()` reads the first `BAT*`), thermal limits. The actions were not tried on a real battery)* **Battery & Thermal:** Accurate multi-battery reporting, low-battery warning & safe auto-suspend/poweroff threshold, CPU governor / power profiles (`powersave` / `schedutil` / `performance` via `/sys/devices/system/cpu/cpu*/cpufreq`).
  - [x] 2026-12-16 *(`moolux-init/src/power.rs`: opens `/dev/watchdog`, pets it every 15 s from PID 1, magic-close on poweroff; arms only when the driver is there. Whether a hung new kernel then rolls back by itself was not tested here)* **Hardware Watchdog:** Open & pet `/dev/watchdog` during boot/runtime (when driver present) so A/B updates auto-reboot and roll back even if a new kernel/init hangs completely.
  - [~] 2026-12-16 *(`moolux.rescue` boots to a plain shell without the desktop (init `rescue_mode`), with a hint of `moolux fsck | rollback | restore`, `firewall off`; GRUB entry in `make-iso.sh`. Not done: a guided menu, resetting broken network/desk configs)* **GRUB Rescue / Recovery Mode (`moolux.rescue`):** Add a dedicated safe-mode boot entry that skips `desk`/router/user services and opens a guided recovery shell (`fsck` on `/data`, reset broken network/firewall/desk configs, restore encrypted backup from USB, or force A/B slot rollback).

### 2. Storage & Security at Rest
- **Tasks:**
  - [x] *(audit 2026-12-17: `moolux install --encrypt`, `dmcrypt.rs`)* **Encrypted `/data` partition (LUKS2 / `dm-crypt`):** Add optional disk encryption during `moolux install` with passphrase unlock prompt in `moolux-init` (console + graphical splash for GUI edition).
  - [~] 2026-12-16 *(Done: baseline seccomp filter (denylist of 33 calls, `clone` with namespace flags, x32 ABI killed, `clone3` answers ENOSYS; BPF checked by a mini interpreter in the tests and `Seccomp: 2` in QEMU), `--read-only` with `--tmpfs`, `--net none` (own network namespace, loopback up); QEMU `box` group 0 failures. `--net private` (2026-12-16: own namespace, veth pair `vbN`/`eth0`, a /30 of 10.77.0.0/16, NAT by `netctl boxnat` in its own nft table `moolux_box`; QEMU `box` checks host and world reached). Not done: user-namespace mapping of root (the image's file owners would need mapping), published ports (`-p`), DNS for hosts whose resolver is on 127.0.0.1, IPv6 in containers, container-to-container rules.)* **Container Isolation (`moolux-box`):**
    - Add optional rootless / user-namespace mapping (`CLONE_NEWUSER`), private network namespace (`CLONE_NEWNET` + `veth` + NAT), read-only rootfs mode, and baseline seccomp profile so `box` becomes a real security boundary.
  - [~] 2026-12-16 *(Done: `/etc/group` management (`moolux-users::groups`: `groupadd [-g]`, `groupdel`, `gpasswd -a|-d`, `usermod -aG`), refusal of system groups, main groups and bad names, members are dropped when an account is removed; console login, SSH, `su`/`sudo`, desktop sessions and `svcd --user` services now get the supplementary groups instead of none; `id` shows them; unit tests and QEMU checks (`server`). `sudo` and `su` now write `/var/log/sudo.log` (mode 0600, time, user, command cut at 160 characters, ok or why denied; unit tests, QEMU check). Deliberately not done: a password cache (`sudo` asks every time, the safer choice; a cache would need a tty-bound timestamp) and per-command rules. Not done: groups in Chromium/app sandboxes (they still drop all groups on purpose); a private group per account.)* **Multi-user & Permissions Hygiene:**
    - Complete `/etc/group` + `groupadd`/`usermod`/`groups` support in `moolux-users` and `moolux-sh`.
    - Clean `sudo` rule granularity (timeout cache, optional per-command policy, audit logging).
  - [x] 2026-12-16 *(`svcd` (`disk.rs`) rotates every `/var/log/*.log` over 1 MiB, once a minute and on `svc disk`: copy-truncate into `NAME.log.1.gz` (gzip), 4 generations, copies older than 30 days deleted, init's plain `NAME.log.1` is folded in as a compressed copy; at 97 % full the biggest logs are still cut to 256 KB as before. Unit tests and a QEMU check (`basic`). Size and age are fixed constants, not yet in `/etc`.)* **Centralized Log Rotation:** Add size- and age-based rotation + compression for `/var/log/*` inside `svcd` (prevent disk exhaustion on small SSDs/USB sticks).

### 3. Modern Linux Networking
- **Tasks:**
  - [~] 2026-12-16 *(Done: the kernel does SLAAC (checked in QEMU: `fec0::` address and RA default route); the firewall already uses `inet` tables, so IPv6 is filtered; `ping -4/-6`, `nslookup` A+AAAA with a v4 or v6 server, `nc -4/-6`, `telnet`/`http` with IPv6 addresses, with unit tests and QEMU checks (`box` group). `netctl dhcp6 [-S] [IF]` (2026-12-16: DHCPv6 client, RFC 8415: Solicit/Advertise/Request/Reply for an address or Information-request with `-S` for name servers and search domains; addresses a /128, adds the name servers to resolv.conf; unit tests include a server on the loopback; QEMU only proves it sends and gives up cleanly, since SLIRP has no DHCPv6 server). Not done: running `dhcp6` automatically at boot or from `/etc/network.conf`, renewal/rebind of DHCPv6 leases, prefix delegation, DNS server from router advertisements (RDNSS), the dual-stack DNS forwarder (`dnsfwd`), IPv6 NAT/forwarding and prefix delegation in router mode, `ifconfig` add/del for IPv6, zone ids (`fe80::1%eth0`). DNS over an IPv6 transport was not proved here: QEMU's `fec0::3` does not answer without a host IPv6 resolver.)* **IPv6 Support:** SLAAC / DHCPv6 client in `moolux-net`, `inet` family nftables rules in `firewall.rs` and `nft.rs`, dual-stack DNS forwarder, and dual-stack LAN router mode.
  - [~] *(audit 2026-12-17: `netctl wg`, `wg.rs` and the desktop `vpn.rs` exist; MooLux Web part not checked)* **WireGuard VPN:** Ship `wireguard.ko` module + pure-Rust Generic Netlink configuration (`wg` CLI in `moolux-net`) + VPN profile management in Settings & MooLux Web.
  - [ ] **Advanced Router / Server L2-L3:** VLANs (802.1Q), Linux bridges, PPPoE WAN client, DNS-over-HTTPS / DNS-over-TLS upstream option for `dnsfwd.rs`, and DHCPv4 lease persistence across reboot.
  - [x] *(audit 2026-12-17: `moolux-net/src/mdns.rs`, `moolux-wifi/src/portal.rs`)* **System-wide mDNS (`.local`)** & **WiFi Captive Portal Detection** (probe endpoint on WiFi join and prompt to open browser).

### 4. Coreutils, Shell & Diagnostics Completeness
- **Tasks:**
  - [~] 2026-12-17 *(`sort` rewritten with GNU's orderings, several `-k` keys, `-c -m -z -s`; `head -n -N`, `-c -N`, `-v`; `tail -c +N`; `seq -s`, `-w`, decimals. `tests/gnu_gaps.py` 470 → 449 of 2240; most left: `ulimit`, `du`, `df`, `ls`, `tar`, `awk`, `diff`.)* Complete GNU/POSIX compatibility gap remediation driven by `tests/gnu_gaps.py` (coreutils flags, exit codes, UTF-8 handling, `sed`/`awk`/`grep`/`find`/`sort`/`tar` edge cases).
  - [~] 2026-12-16 *(`moolux diag [--stdout] [FILE]` done: version, CPU, memory, `doctor`, sensors, PCI/USB/modules, disks, addresses, routes, dmesg and logs in one file, with MACs (also inside EUI-64 IPv6 addresses), public IPs, the computer's name, user names and any line with password/psk/ssid/secret/token removed; unit tests plus a QEMU check. User-level timers already existed (`--user` on a service schedule, Settings → Timers; docs/MANUAL.md); still to do: more `man` pages.)* Add user-level timers/cron (non-root scheduled tasks), `moolux diag` (bundles sanitized hardware, dmesg, network, storage, service logs for bug reports), and expand built-in `man` pages.
  - [ ] Keyboard layout switcher shortcut (`Super+Space`) + extended XKB/dead-key support and groundwork for UI localization (i18n string table).
  - [ ] **Headless First-Boot Provisioning (Cloud-Init / NoCloud-lite):** Support a declarative seed file (`moolux-init.conf` on a FAT boot/USB partition or NoCloud ISO for Proxmox/VPS/headless routers) to pre-configure hostname, SSH `authorized_keys`, static IP/WiFi, timezone, and firewall rules on first boot without needing a monitor or keyboard.

---

## P4 — Application Ecosystem, Package Repository & Kernel Strategy

### 1. Official Signed Package Repository (`moolux pkg` v2)
- **Current gap:** `crates/moolux-os/src/pkg_index.rs` hardcodes the package catalog at compile time; adding or updating CLI apps requires rebuilding the OS or hand-editing `/etc/pkg.list`.
- **Tasks:**
  - [ ] Design a static, CDN/GitHub-Releases-hostable **MooLux Package Repository** format:
    - `repo/index.toml` (or tab-separated manifest) + `repo/index.sig` (signed with official Ed25519 repo key in `/usr/lib/moolux/pkg.pub`, supporting key rotation).
    - Fields: `name`, `version`, `release`, `arch`, `category`, `sha256`, `size`, `depends`, `license`, `url`, `summary`, `bin_paths`, optional `desktop_entry`.
  - [ ] Extend `moolux pkg` CLI:
    - `moolux pkg update` (fetch & verify signed index, cache in `/data/pkg/index`)
    - `moolux pkg upgrade [NAME...]` (atomic binary swap + rollback on failure)
    - `moolux pkg search <query>` & `moolux pkg repo add/list/remove`
    - Support both single static binaries and multi-file tarballs (e.g. binary + assets + manpage + `.desktop`).
  - [ ] Add repo publishing script (`scripts/make-pkg-repo.sh`) and CI pipeline to build & sign curated pure-Rust static packages (`ripgrep`, `fd`, `bat`, `fzf`, `jq`, `git`/`gitoxide`, `htop`/`bottom`, `helix`, `zellij`, `miniserve`, etc.).
  - [ ] Connect `moolux-desk/src/store.rs` and `moolux-web` directly to the remote repo index (categories, search, update badges, one-click upgrade all).

### 2. Decoupled Desktop Application Runtime (3-Tier App Architecture)
- **Current gap:** In `crates/moolux-desk/src/apps.rs`, Debian desktop apps (VS Code, VLC, OnlyOffice, Remmina, ArtCraft) mount an overlay on top of `/data/chromium`, coupling unrelated apps to Chromium.
- **Tasks:**
  - [ ] **Decouple base runtime:** Extract a minimal shared base runtime (`/data/runtimes/debian-base`) independent of Chromium so users can install VLC / OnlyOffice / VS Code without installing Chromium first.
  - [ ] **App manifest & `.desktop` discovery:** Stop hardcoding every third-party app inside `apps.rs`; load catalog entries from signed repo metadata (keeping publisher GPG/Ed25519 verification intact) and auto-register `.desktop` entries into the start menu and MIME associations.
  - [ ] **Per-app sandbox permissions:** Isolate app home/data dirs and optionally restrict network/filesystem/audio/camera access per app.
  - [ ] **Native MooLux GUI App SDK:** Stabilize a clean internal crate (`moolux-ui` extracted from `moolux-desk/src/{app,canvas,ui,theme}.rs`) so new native pure-Rust GUI apps (Notes, Calendar, Image Editor, Archive Manager, System Monitor, Mail) can be built cleanly as separate binaries or applets.
  - [~] *(audit 2026-12-17: `box pull` is in `pull.rs`; no compose)* **Server/Dev Containers (`moolux-box`):** Add OCI Registry pull (`box pull ghcr.io/...` / Docker Hub v2 manifest + layer unpacking) and simple declarative multi-container startup (`box compose` / service integration).

### 3. Kernel Upgrade Pipeline & Bare-Metal Hardware Readiness
- **Current gap:** `scripts/fetch-kernel.sh` floats on Alpine `latest-stable` without lockfile pinning, lacks major GPU/WiFi/crypto/VPN drivers, and has not been validated on physical `x86_64` machines.
- **Tasks:**
  - [x] 2026-12-16 *(`kernel.lock` (15 Alpine packages: linux-lts/virt 7.3.9-r0, firmware 20261124-r0, sof-firmware, wireless-regdb, with SHA-256) and `scripts/bump-kernel.sh`. `fetch-kernel.sh` stops before downloading when Alpine's index is ahead of the lock, and checks the SHA-256 after; `KERNEL_LOCK=off` skips it, `KERNEL_BUMP=1` rewrites. Checked here: a wrong pin is refused, a right one builds. `bump-kernel.sh` ran without tests (`BUMP_TESTS=`); its test step (`basic storage`, set `BUMP_TESTS` for wifi/desktop/rollback) is untried. Alpine drops old versions from its mirror, so a pinned build works only while the mirror has that file; keep the apk files with each release if you need to rebuild later.)* **Reproducible Kernel Pinning & Bump Workflow:**
    - Add `kernel.lock` (pinned Alpine branch, `linux-virt` / `linux-lts` version, firmware package versions, expected SHA-256).
    - Create `scripts/bump-kernel.sh` to fetch newest Alpine LTS kernel, update `kernel.lock`, build ISO, and run QEMU smoke + WiFi + desktop + rollback tests before committing.
  - [ ] **Expand LTS Hardware & Feature Driver Matrix (`scripts/fetch-kernel.sh`):**
    - **GPUs:** Add `amdgpu`, `radeon`, `nouveau`, plus Intel Gen 10–14 (`i915` / `xe`) DMC/GuC/HuC firmware (`tgl`, `adl`, `mtl`, `rkl`, `dg2`) and essential `linux-firmware-amdgpu` slices (with size budget tracking so ISO stays lean, or split firmware pack).
    - **WiFi & Networking:** Add `ath10k_pci`, `ath11k_pci`, `ath12k`, `mt7921e`, `mt7921u`, `rtw88_*`, newer `iwlwifi` (AX210/AX211/BE200), USB tethering (`cdc_ether`, `rndis_host`, `cdc_ncm`, `ipheth`), `wireguard`, `bridge`, `8021q` (VLAN), `pppoe`.
    - **Storage / Virtualization / Security:** Add `dm_crypt`, `dm_mod`, `aesni_intel`, `xts`, `sha256_ssse3`, `fuse`, `btrfs` (optional), `kvm`, `kvm_intel`, `kvm_amd`, hardware watchdogs (`iTCO_wdt`, `sp5100_tco`).
    - **Laptop/Input/Audio:** Add `sof-pci-dev` / SOF audio drivers & firmware for modern Intel/AMD laptops, `thinkpad_acpi`/`asus_wmi`/`dell_laptop` (backlight/fn keys), `uvcvideo` (webcam), `mmc_block`/`sdhci_pci` (SD card readers).
  - [ ] **Bootloader Update & Secure Boot Path:**
    - Allow `moolux update` to safely refresh GRUB EFI/BIOS binaries when needed (currently bootloader is frozen after install).
    - Investigate **UKI (Unified Kernel Image)** + **Shim / MOK signing** so MooLux can boot on bare-metal PCs with UEFI Secure Boot enabled.
  - [ ] **Custom Kernel Option (Medium-Term):**
    - Add `kernel/` config fragments + build script to optionally compile a hardened mainline LTS kernel directly (enabling `CONFIG_LOCK_DOWN_KERNEL`, `CONFIG_HARDENED_USERCOPY`, `CONFIG_INIT_ON_ALLOC_DEFAULT_ON`, trimmed unused subsystems) without depending solely on Alpine's packaging cadence.
  - [ ] **Bare-Metal Test Matrix:**
    - Verify Live USB + disk install + WiFi + audio + suspend + A/B rollback on at least 2–3 real `x86_64` machines (e.g., Intel laptop, AMD mini-PC, dual-NIC router box) and log hardware compatibility results in `docs/hardware.md`.

---

## P5 — Public Distribution & Launch Readiness

> **Goal:** Make MooLux legally compliant, trustworthy to download, effortless to try in 5 minutes, and ready for public distribution (GitHub Releases, Reddit `r/linux`, Hacker News, DistroWatch).

### 1. Licensing & Legal Compliance (Mandatory Before Publishing ISOs)
- **Current gap:** No root `LICENSE` file exists yet, while published ISOs redistribute GPLv2 Linux kernel binaries, GPLv3 GRUB binaries, and redistributable firmware blobs.
- **Tasks:**
  - [x] *(2026-12-16: already in the repo: MIT, chosen by the owner's earlier commit)* Add an explicit root `LICENSE` file for MooLux userspace (e.g., MIT / Apache-2.0 or GPLv3).
  - [x] *(2026-12-16: file exists; extended today with the corresponding-source section)* Add `THIRD_PARTY_LICENSES.md` / `NOTICE` documenting licenses for bundled Linux kernel (GPLv2), GRUB (GPLv3), Alpine `linux-firmware-*`, embedded fonts, and Rust crate dependencies.
  - *(2026-12-16: the source references are now in `THIRD_PARTY_LICENSES.md`. The kernel is now pinned by `kernel.lock`, so an ISO can name its exact source; what is still missing is copying the apk files next to each release.)*
  - [ ] Ensure every public ISO release includes GPL-compliant corresponding source references (exact pinned kernel/GRUB package versions + upstream source URLs or mirrored source tarballs).

### 2. Release Pipeline, Trust Chain & VM/Cloud Images
- **Tasks:**
  - [~] 2026-12-16 *(`.github/workflows/release.yml` written, YAML parses, **never run on GitHub**. On a `v*` tag equal to `VERSION` it builds the four ISOs from `kernel.lock`, the signed bundle and `SHA256SUMS` (+ `.sig`, public key) and makes a DRAFT release; signing happens only if the repository secret `UPDATE_KEY` is set, which is the owner's decision (it puts the private update key on GitHub). NOT done: `.qcow2`/`.vmdk`/`.ova` images and `moolux disk grow` (needs an installed-disk image builder), and no key other than the update key signs SHA256SUMS. Try with a tag `v0.0.0-test` before trusting it.)* Create `.github/workflows/release.yml` triggered on version tags (`v*`) to build and publish official release artifacts on GitHub Releases:
    - `moolux-X.Y.Z.iso` (GUI Desktop, LTS drivers)
    - `moolux-cli-X.Y.Z.iso` (CLI/Server/Router, LTS drivers)
    - `moolux-cli-X.Y.Z-vm.iso` (lean VM edition)
    - Pre-built virtual disk images (`.qcow2` for QEMU/KVM/Proxmox, `.vmdk` / `.ova` for VirtualBox/VMware) so users can test-drive MooLux in 1 minute without flashing a USB stick, with **safe `/data` auto-grow** (`moolux disk grow` / first-boot resize when a VM disk is enlarged).
    - `SHA256SUMS` + detached cryptographic signature (`SHA256SUMS.sig` via Ed25519/minisign or GPG) with the public key published in the repo and website.
  - [ ] **Ventoy Boot Compatibility:** Verify hybrid BIOS/UEFI ISOs boot cleanly when copied directly onto a Ventoy USB drive (not just `dd`/Etcher).
  - [ ] **Production Update Key Management:**
    - Separate development signing keys from the official production Ed25519 release key; back up the production key offline.
    - Support **key rotation** in `moolux-os/src/updater.rs` (`/usr/lib/moolux/update.pub` accepting a list of trusted public keys so key rotation never strands installed systems).
  - [ ] **Official Update & Package Hosting:**
    - Host signed update manifests, bundles, and `moolux pkg` repository on a stable static CDN/domain (e.g., `dl.moolux.org` / Cloudflare R2 / GitHub Releases) with `stable` and `testing` channels.
      - 2026-12-18: decided to use GitHub Releases, not an own domain (`dl.moolux.org` was tried and dropped: about 180 KB/s for big files, no Cloudflare cache for `.bundle`; GitHub 9.5 MB/s). Channels are releases: `CHANNEL=testing|stable|latest ./scripts/publish-release.sh BUNDLE`. See `docs/hosting.md`.
    - Pre-configure the official `stable` update URL as the default inside release ISOs so installed machines get one-click updates out of the box.

### 3. First-Impression, Landing Page & Documentation Structure
- **Current gap:** `README.md` is 54 KB with no screenshots/media, making it dense for first-time visitors.
- **Tasks:**
  - [ ] Split deep manuals out of `README.md` into `docs/` (`docs/install.md`, `docs/desktop.md`, `docs/router.md`, `docs/server.md`, `docs/wifi.md`, `docs/security.md`, `docs/hardware.md`).
  - [ ] Turn `README.md` into a crisp landing page:
    - Clear 1-sentence value proposition & comparison table (size, boot time, pure-Rust core, atomic A/B rollback).
    - Screenshots & short demo GIFs (Desktop GUI, `mc`/`wifi` TUI, Web Admin UI, boot speed).
    - 3-step Quick Start (Download → Verify checksum → Run in QEMU / VirtualBox / USB via Ventoy, Etcher, or Rufus).
  - [ ] Publish a clean static website (GitHub Pages / Cloudflare Pages) with direct ISO/VM downloads, checksum verification commands, screenshots, Hardware Compatibility List (HCL), and Getting Started docs.

### 4. First-Boot UX, OS Identity & Community Governance
- **Tasks:**
  - [x] *(2026-12-16: written by `scripts/build-initramfs.sh`, now with `VERSION` and `BUG_REPORT_URL`)* **Standard `/etc/os-release`:** Populate freedesktop-compliant `/etc/os-release` (`NAME`, `PRETTY_NAME`, `ID=moolux`, `VERSION_ID`, `HOME_URL`, `DOCUMENTATION_URL`, `BUG_REPORT_URL`).
  - [~] *(audit 2026-12-17: exists (language, keyboard, WiFi, look, try/install); no account or time zone step)* **First-Boot Welcome Wizard (OOBE):** On first live/installed desktop boot, guide new users through keyboard layout, WiFi, account creation, timezone, and "Install to Disk" vs "Try Live".
  - [x] *(audit 2026-12-17: preview, typed confirmation, alongside, Windows warning)* **Installer Safety & Clarity:** Show clear disk/partition preview before erasing any drive (highlighting existing OS partitions to prevent accidental data loss), and evaluate future dual-boot / custom-partition support.
  - [~] *(audit 2026-12-17: CHANGELOG has 7.1.0; the public beta version is not chosen (R-02))* **Release Cadence & `CHANGELOG.md`:** Move past static `0.8.0` to disciplined SemVer releases (`v0.9.0-beta.1` → `v1.0.0`) with user-facing release notes, breaking changes, and known limitations.
  - [x] *(2026-12-16: `SECURITY.md`, `CONTRIBUTING.md`, `.github/ISSUE_TEMPLATE/bug_report.md` and `feature_request.md` existed; `hardware_report.md` added (asks for `moolux doctor`; `moolux diag` does not exist yet, see P3 §4))* **Open-Source Governance Files:** Add `SECURITY.md` (vulnerability disclosure policy), `CONTRIBUTING.md`, and `.github/ISSUE_TEMPLATE/` (Bug Report requesting `moolux diag` output, and Hardware Compatibility Report).
  - [ ] **Pre-Launch Verification Gate:** Before public announcement (HN / `r/linux` / DistroWatch), verify boot + install + networking + rollback across ≥3 physical `x86_64` machines and major hypervisors (QEMU, VirtualBox, VMware, Proxmox), and publish an honest breakdown of beta limits and Core Pure-Rust vs Add-on boundaries.

---

## Post-v1.0 / Future Architecture

- [ ] **ARM64 (`aarch64-unknown-linux-musl`) Readiness:** Keep focus on `x86_64` through v1.0, while keeping architecture-specific code (seccomp BPF syscall/audit tables in `moolux-su`, GRUB EFI target, kernel fetch scripts) cleanly isolated behind `#[cfg(target_arch = "...")]` boundaries so future `aarch64` support (Raspberry Pi, ARM mini-routers, Apple Silicon VMs, cloud ARM servers) is straightforward.
- [x] 2026-12-16: **DHCPv4 lease renewal** (`netctl dhcp-keep IFACE`, started by `dhcp_up` for every lease that ends): renews at T1 (unicast to the server), rebinds at T2 (broadcast), retries by halving the time left (not under 10 s), gives up the address when the lease ends or the server answers NAK, then asks again (5 s doubling to 60 s) until someone answers. Server's T1/T2 (options 58/59) used when they make sense. `dhcp release`, `iface ... down/static` and a new `dhcp_up` stop the old keeper. Log: `/var/log/dhcp.log`. Unit tests (timers, retry, lease text, packets) and QEMU `router`: lease 60 s renewed, server stopped → address lost, server back → address again, internet works. Before this the client asked once and never again, so a short lease silently ran out.
- [x] 2026-12-16: **init reaped only children of its own process group** (`waitpid(None)` in rustix means that; `wait` means any child). A program in a group of its own (the new DHCP keeper, `setsid` daemons) stayed a zombie after it died, found while checking the keeper (two `netctl` zombies with PPid 1 that did not go away). `reap_zombies` and `all_gone` now use `wait`. QEMU `basic` check: renewing the lease twice leaves one keeper and no zombie. Also: the `server` disk test now accepts the log rotation (a log over 1 MiB is compressed before the 256 KB cut), which had made it fail since the rotation commit; I overlooked that failure among the known zram ones.
- [x] 2026-12-16: **Images rebuilt from origin/main 7ac3283** (four 7.0.0 ISOs + `moolux-7.0.0.bundle`, signed with the owner's key; bundle signature and file checksums verified; earlier ones kept in `build/old-2026-12-15/`). Boot-tested in QEMU: `moolux-cli-7.0.0.iso` all `iso` checks (BIOS CD + SATA + e1000e, UEFI USB + NVMe + igb, network, persistent disk, poweroff); `moolux-7.0.0.iso` (GUI) boots on BIOS and UEFI with network and disk but needs more than 256 MB RAM (the 136 MB initramfs panics "deadlocked on memory" at 256 MB; tests use `MEM=2G`), and its keyboard/shell-on-screen check is meant for the CLI image; both `-vm` ISOs boot and get an address. NOT done: tag, GitHub release, publishing; real hardware.
- [x] 2026-12-16: VERSION raised to 7.1.0 on the owner's word (the 7.0.0 images built earlier the same day had fewer changes); CHANGELOG `[Unreleased]` became `[7.1.0]`. Images for 7.1.0 built next (`build/*7.1.0*`, `SHA256SUMS-7.1.0`); the 7.0.0 files stay in `build/` and `build/old-2026-12-15/`, never published.
  - *(2026-12-16: built from origin/main with the owner's key; bundle signature and checksums verified; boot-tested like 7.0.0 (CLI ISO all `iso` checks; GUI ISO needs MEM=2G and boots; both `-vm` ISOs boot). `build/SHA256SUMS-7.1.0`: moolux-cli-7.1.0-vm.iso fe5c8433, moolux-7.1.0-vm.iso 925bb9e4, moolux-cli-7.1.0.iso caf101a8, moolux-7.1.0.iso c595a000, moolux-7.1.0.bundle dc8ad2b2. Not tagged, not published.)*

---

## Indeks Status Rekomendasi Strategis (`[REC-01]`–`[REC-31]`)

> Seluruh rekomendasi yang belum selesai telah dipromosikan menjadi tiket eksekusi `[Q-72]`–`[Q-90]` di **Active Queue for Claude** di atas (atau masuk **Deferred Queue** di bawah), sehingga tidak ada duplikasi antrean.

| ID | Ringkasan | Status | Lokasi / Referensi |
|---|---|---|---|
| **REC-01** | Pindahkan firmware & modul ke disk/SquashFS | `[~]` Selesai untuk sistem terinstal (`drivers.rs`, RAM 391→310 MiB); slim ISO SquashFS ditunda | Deferred Queue |
| **REC-02** | Split/Delta OTA, HTTP Resume & Multi-Key | `[x]` Resume, multi-key & bundel userspace-only (delta) selesai 2026-12-18 | **`[Q-75]`** |
| **REC-03** | Slot A/B untuk instalasi frugal/dual-boot | `[x]` Selesai (`moolux frugal setup`, QEMU 15/15) | Completed Archive |
| **REC-04** | DRM Hardware Overlay Plane / Zero-Copy DMABUF | `[ ]` Dipromosikan | **`[Q-86]`** |
| **REC-05** | Pisahkan Debian base runtime & izin sandbox per-app | `[ ]` Dipromosikan | **`[Q-84]`** |
| **REC-06** | Remote Signed Package Repo (`moolux pkg` v2) | `[x]` Selesai (`pkg search`/`upgrade` + Store + Web) | Completed Archive |
| **REC-07** | Wayland `text-input-v3` / IME & OSK polish | `[ ]` Dipromosikan | **`[Q-81]`** |
| **REC-08** | Pecah file monolitik & ekstrak `moolux-ui` | `[x]` Selesai (`crates/moolux-ui`, `server.rs`/`files.rs`/`shell.rs` dipecah) | Completed Archive |
| **REC-09** | Fuzzing parser protokol & WPA3 SAE H2E | `[~]` `mangle.rs` + `fuzz/` (sftp, ipp, avdtp, sae); H2E sudah ada; target l2cap/att/eap/rfb/shell belum | **`[Q-77]`** |
| **REC-10** | Headless provisioning, CI release dry-run & bench gate | `[x]` `moolux seed`, CI release gate (ukuran + bench) selesai 2026-12-18 | **`[Q-74]`** |
| **REC-11** | Hardening TLS & Custom CA Store (`/etc/ssl/local/`) | `[~]` Custom CA selesai; `rustls-rustcrypto` tetap (keputusan `[R-01]`) | `[R-01]` / `SECURITY.md` |
| **REC-12** | Daemon mixing audio `soundd` & per-app volume | `[ ]` Dipromosikan (digabung dengan `[Q-44]`) | **`[Q-85]`** |
| **REC-13** | Enkripsi `moolux-vault` & session keyring | `[~]` Vault + session keyring (CLI, login, passwd) selesai; UI browser & pemakai keyring (Wi-Fi/SFTP/SMB) belum | **`[Q-78]`** |
| **REC-14** | Log terstruktur, crash records & `/metrics` loopback | `[x]` Selesai (`service logs`, `moolux diag`, `/var/log/crash/`) | Completed Archive |
| **REC-15** | Backup inkremental deduplikasi chunk & Web UI restore | `[ ]` Dipromosikan | **`[Q-83]`** |
| **REC-16** | `moolux-box`: cgroups v2 & `box pull` OCI | `[x]` Selesai (diuji `hello-world`, `busybox`, `nginx:alpine`) | Completed Archive |
| **REC-17** | IPv6 Dual-Stack & firewall `inet` penuh | `[x]` Selesai (tabel `inet` aktif) | Completed Archive |
| **REC-18** | Reproducible builds, SBOM & audit CVE | `[~]` SBOM di rilis + cek kernel Alpine selesai; ISO bit-for-bit butuh `faketime` | **`[Q-76]`** |
| **REC-19** | Auto-discovery printer IPP & scanner `eSCL` | `[~]` Backend `print scan` selesai; UI Settings dipromosikan | **`[Q-79]`** |
| **REC-20** | Hotplug multi-monitor DRM & hardware Gamma LUT | `[ ]` Dipromosikan | **`[Q-82]`** |
| **REC-21** | Auto-increment `VERSION` (`7.1.x`) tiap release | `[x]` Selesai di `scripts/publish-release.sh` (`7.1.2 → 7.1.3`) | Completed Archive |
| **REC-22** | `opt-level = 3` untuk crate grafis | `[x]` Selesai (`moolux-ui`, `moolux-desk`, `moolux-picture`) | Completed Archive |
| **REC-23** | SIMD manual `SSE2`/`AVX2` di `canvas.rs` | `[ ]` Ditunda (blend 1,3 ms & shadow 0,24 ms pasca `REC-22`) | Deferred Queue |
| **REC-24** | Cache backdrop glass & 9-slice shadow | `[ ]` Ditunda (wallpaper frost sudah di-cache; shadow 0,24 ms) | Deferred Queue |
| **REC-25** | VSync frame coalescing & resize throttling | `[x]` Selesai (1× configure per frame 16 ms) | Completed Archive |
| **REC-26** | Hardware Video Decode (VA-API) & Mesa di Chrome | `[x]` Selesai & terbukti di NUC (H.264 720p30 VA-API `iHD`) | Completed Archive |
| **REC-27** | Parallel early-boot (desktop mulai lebih awal) | `[x]` Selesai (`netctl init` max 1,5 dtk) | Completed Archive |
| **REC-28** | Kernel MGLRU & THP `madvise` | `[x]` Selesai (`scripts/sysctl.conf`, `moolux-init`) | Completed Archive |
| **REC-29** | Pre-warm overlay add-on saat login | `[ ]` Ditunda (hanya relevan untuk flashdisk/HDD lambat) | Deferred Queue |
| **REC-30** | Dynamic Accent Color dari wallpaper | `[x]` Selesai (`accent=auto`) | Completed Archive |
| **REC-31** | Animasi micro-easing 60 FPS & thermal guard | `[~]` Thermal guard + menu/popup fade selesai; sisa animasi dipromosikan | **`[Q-80]`** |


## Completed Queue Archive (`[Q-01]`–`[Q-68]`, `[REC-*]`)

> Riwayat tiket yang sudah selesai (`[x]`), diarsipkan dari Active Queue agar antrean kerja Claude tetap ringkas dan cepat dibaca.

- [x] **[Q-01] Quick MooLux 7.0 Bug & Flaky-Test Fixes**
  - `scripts/build-initramfs.sh` (around line 138): add `chmod 0755 "$ROOTFS_DIR/bin/sound"` (fixes `0775` group-writable mode).
  - `crates/moolux-init/src/main.rs` (line 449): spawn `/bin/bt daemon` via `oom_score(&mut command("/bin/bt"), OOM_HELPER)` instead of raw `Command::new("/bin/bt")` so it does not inherit PID 1's `oom_score_adj = -1000`.
  - `scripts/push-update.sh`: compute the bundle and initrd path from `EDITION` (`gui` → `moolux` / `initramfs-gui.cpio.gz`, `cli` → `moolux-cli` / `initramfs.cpio.gz`) and `KERNEL_FLAVOR` (`lts` vs `virt` `-vm`) instead of hardcoding `moolux-$(cat VERSION).bundle` and `build/lts/initramfs-gui.cpio.gz`.
  - `tests/qemu.py` (`sound()`, line 1245): increase `bt audio-test /tmp/buds.sbc 5` to `7` seconds so preceding serial commands do not consume ~4.74s of the 5s window and fail `the rest of the file came out of the speakers` (`0.5 < rest < 5.5`) with `5.74s`.
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl` and `python3 tests/qemu.py sound`.

- [x] **[Q-02] P0 Crypto Hardening (`sae.rs` & `crypt.rs`)**
  - `crates/moolux-wifi/src/sae.rs` (`password_element()`): run the P-256 point decompression check on every iteration up to `MIN_ROUNDS` even after `found.is_some()` (keeping the first valid point) to eliminate the hunting-and-pecking timing side-channel.
  - `crates/moolux-os/src/crypt.rs`: loop `libc::getrandom` on `EINTR` / short reads (matching `crates/moolux-web/src/session.rs`) and zeroize the Argon2id derived key bytes after initializing `ChaCha20Poly1305`.
  - *Verify:* `cargo test -p moolux-wifi -p moolux-os --target x86_64-unknown-linux-musl`.

- [x] **[Q-03] Distinct App Icons for All Software Add-ons (`moolux-desk`)**
  - `crates/moolux-desk/src/ui.rs` (`pub fn icon`) and `crates/moolux-desk/src/server/menu.rs` (`fn icon`): add distinct icons for `vscode`, `onlyoffice`, `antigravity`, `artcraft`, `chrome`, `chromium`, `firefox`, `vlc`, `remmina`, and `tn5250j` so add-ons no longer fall back to generic `"edit"` (`menu.rs:88`), scaling cleanly at 20px, 32–40px, and 64px.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-04] PNG/JPEG Wallpaper Support + Default MooLux 7.0 Wallpaper (`moolux-desk`)**
  - `crates/moolux-desk/src/settings.rs` and `crates/moolux-desk/src/server.rs`: allow `background=` in `~/.desk.conf` / `/etc/desk.conf` to select a built-in default MooLux 7.0 wallpaper, one of the 5 solid colors, or a user PNG/JPEG file decoded and scaled to screen size via `moolux-picture` (cached in `State`). Add a file picker in Settings → Screen and a **"Set as Background"** action on image files in `desk files` (`files.rs`) and `desk view` (`viewer.rs`).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-05] Desktop Layout Switcher: Classic (Cinnamon) vs. Modern (GNOME / COSMIC) (`moolux-desk`)**
  - Add `layout=classic|modern` in `~/.desk.conf` / `/etc/desk.conf` with a live toggle in Settings → Screen.
  - `classic` (default): current bottom panel, 2-column bottom-left Start menu, taskbar window list, desktop icons.
  - `modern`: slim Top Bar (`Activities / Apps` on left, centered Clock/Calendar + Notification bell, status indicators on right), centered Floating Bottom Dock (pinned favorites + running windows with active indicator dot), and Fullscreen App Grid on `Super` / `Activities` (dimmed screen with centered search bar and 64px icon grid).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-06] Caret Blinking, Unfocused Hollow Cursor, Shared TextInput Widget & Word Navigation (`moolux-desk`)**
  - Add ~500 ms cursor blink (`tick()`, reset solid on keypress) in `crates/moolux-desk/src/editor.rs` (`draw`, lines 413–418) and `crates/moolux-desk/src/term.rs` (`draw`, lines 144–145), plus render an unfocused terminal cursor as a hollow 1px outline box so window focus is obvious.
  - Create a reusable single-line `TextInput` helper in `crates/moolux-desk/src/ui.rs` (vertical blinking caret `|`, Left/Right/Home/End cursor movement, click-to-position caret, `Ctrl+A` select-all, `Ctrl+Backspace` delete-word) and replace the static trailing `_` prompt across `settings.rs` (line 1176), `server/menu.rs` (line 257), `dialog.rs` (line 303), and `store.rs` (line 208).
  - In `crates/moolux-desk/src/editor.rs`: add `Ctrl+Left` / `Ctrl+Right` word jump, `Ctrl+Y` / `Ctrl+Shift+Z` Redo stack, and triple-click whole-line selection.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-07] Dynamic Mouse Cursor Shapes (`TEXT` / `HAND`) & Button Hover/Pressed States (`moolux-desk`)**
  - Bind `wp_cursor_shape_manager_v1` in `crates/moolux-desk/src/app.rs` and add `fn cursor(&self, x: i32, y: i32) -> CursorShape` on `trait App` so native MooLux apps switch to I-beam (`Text`) over editable text (`editor.rs`, `term.rs`, text inputs) and pointing finger (`Pointer`/`HAND`) over clickable buttons/links/sidebar items (compositor panel/dock/menus in `server.rs` should also show `cursors::HAND` on hover).
  - Enhance `ui::button` (and titlebar `[–]` `[□]` `[×]` buttons in `server.rs`, highlighting `[×]` in `ui::WARN` red on hover) with subtle hover-lighten and pressed-darken visual feedback.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-08] Rich Drag-and-Drop (`~/Desktop`, Rubber-Band Lasso, Drop-to-Open in Apps, Auto-Scroll & NoDrop Badge) (`moolux-desk`)**
  - Show real `~/Desktop` files/folders alongside system desktop icons in `server.rs`, accept file drops onto the desktop background (copy/move into `~/Desktop`) and onto the desktop `Trash` / `Editor` icons, and show a red `NoDrop` badge in `server/dnd.rs` (`draw_drag`) when hovering a target that rejects the drop.
  - Add click-drag **rubber-band / lasso rectangle selection** on empty space in `files.rs` plus auto-scrolling when dragging near the top/bottom edge of `files.rs`.
  - Implement `App::drag_over` & `App::dropped` (`text/uri-list`) in `editor.rs` (open dropped file), `term.rs` (paste shell-quoted dropped file/folder paths into PTY), `play.rs` (play dropped audio), `pdf.rs` (open dropped PDF), and `viewer.rs` (open dropped image).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-09] 60 FPS Smooth Compositing: DRM Hardware Cursor Plane, Double-Buffered Page Flip & Dirty-Rect Damage Tracking (`moolux-desk`)**
  - In `crates/moolux-desk/src/output.rs`: use DRM hardware cursor plane (`set_cursor2` / `move_cursor` with a 64×64 ARGB dumb buffer, falling back cleanly to software `draw_pointer` if the driver/VM rejects hardware cursor) so mouse motion does not force full-screen software redraws.
  - Allocate two `DumbBuffer` framebuffers in `Output` for tear-free double-buffered presentation and track a bounding damage rectangle (`dirty_rect: Option<Rect>`) in `server.rs` so small updates (like a blinking caret or clock tick) only composite and copy the changed region instead of the entire 1080p/4K screen.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl` and `python3 tests/desktop.py` (if GUI ISO/VM available).

- [x] **[Q-10] Draggable Scrollbars, Window Snap Ghost Preview & Panel/Dock Tooltips (`moolux-desk`)**
  - Add interactive vertical scrollbars with clickable track and draggable thumb to `editor.rs`, `term.rs`, and `files.rs`.
  - Draw a translucent accented **snap preview rectangle** in `server.rs` while dragging a window into the left/right/top snap zones (`self.snap.is_some()`), and show a small hover tooltip after ~600 ms over panel/dock icons (app name, WiFi SSID/signal, volume %, battery %).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-11] Visual `Alt+Tab` MRU Switcher Overlay & Keyboard Window Tiling (`Super+Arrows` / `Super+D`) (`moolux-desk`)**
  - Track Most-Recently-Used (MRU) focus order per workspace in `crates/moolux-desk/src/server/workspace.rs` and `server.rs`; show a centered visual switcher popup (app icons + titles, highlighting selected window) while `Alt` is held during `Alt+Tab` / `Alt+Shift+Tab`, committing focus when `Alt` is released (so a quick `Alt+Tab` toggles between the two most recent windows).
  - Add keyboard window management shortcuts in `server.rs`: `Super+Left` / `Super+Right` (half-screen snap), `Super+Up` (maximize), `Super+Down` (restore or minimize), and `Super+D` (toggle show desktop / minimize all on current workspace).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-12] DRM DPMS Monitor Power-Saving (Auto Screen Blank When Idle/Locked, Wake on Input) (`moolux-desk`)**
  - Add `Output::set_power(&mut self, on: bool)` in `crates/moolux-desk/src/output.rs` (setting connector `DPMS` property to `Off`/`On` or disabling/re-enabling the CRTC cleanly).
  - In `server.rs`, automatically blank/power off the physical monitor 2 minutes after the lock screen engages (or after the configured idle timeout), and wake the display immediately on any keyboard, mouse, or touch input event.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-13] Async File Operations (`Copy`/`Move`/`Extract`/`Compress`) with Progress Bar & Cancel in `desk files` (`moolux-desk`)**
  - Move long-running file operations (`paste`, `drop_files`, `extract`, `compress`) out of the UI thread in `crates/moolux-desk/src/files.rs` and `files/drag.rs` onto a background worker thread reporting `(bytes_done, bytes_total, current_file)` and supporting an `AtomicBool` cancel flag.
  - Render a non-blocking progress bar (percentage, throughput, `[Cancel]` button) in the bottom bar of `desk files` so copying large ISOs/videos to USB drives never freezes the window.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-14] Screenshot-to-Clipboard (`image/png`), Horizontal/Hi-Res Scroll & Mouse Back/Forward Buttons (`moolux-desk`)**
  - In `crates/moolux-desk/src/screenshot.rs` and `server/proto.rs`, place captured PNG bytes onto the Wayland clipboard as `image/png` whenever `PrintScreen` / `Shift+PrintScreen` saves a screenshot so users can immediately `Ctrl+V` paste screenshots into Chromium/Chrome web apps.
  - In `crates/moolux-desk/src/input.rs` and `server.rs`, support horizontal wheel (`REL_HWHEEL` code `6`), smooth high-resolution wheel (`REL_WHEEL_HI_RES` code `11` / `REL_HWHEEL_HI_RES` code `12` via `wl_pointer::axis_value120` / pixel scroll), and forward mouse side buttons (`BTN_SIDE = 0x113`, `BTN_EXTRA = 0x114`) to Wayland clients and `desk files` (navigate Back/Forward in folder history).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-15] Lock Screen Polish, Standard Global Shortcuts & Graceful Logout Unsaved-Work Check (`moolux-desk`)**
  - In `crates/moolux-desk/src/session.rs`: display a prominent clock & date above the lock/login card, show a `"Caps Lock is ON"` warning badge when Caps Lock (`locked & 2 != 0`) is active, and add a show/hide password toggle button in the password field.
  - Add standard Linux shortcuts: `Ctrl+Alt+T` (launch `desk term`), `Super+E` (launch `desk files`), `Ctrl+Shift+Esc` (launch `desk tasks`) in `server.rs`, plus `Ctrl+H` (toggle hidden files) and `Ctrl+L` (focus editable location/path bar) in `files.rs`.
  - Before logging out, restarting, or shutting down from `desk`, send `xdg_toplevel::close()` to open windows and allow a short grace period / warning if an app (`editor.rs` with `changed == true`) declines immediate close due to unsaved changes.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-16] Master LTS Driver & Firmware Matrix (`scripts/fetch-kernel.sh`)**
  - Consolidate all hardware kernel modules and firmware slices in a single pass of `scripts/fetch-kernel.sh` so future tickets never re-edit it:
    - **GPUs & Display:** expand `linux-firmware-i915` (`icl_dmc*`, `tgl_dmc*`, `adlp_dmc*`, `adls_dmc*`, `dg2_dmc*`, `mtl_dmc*`), add Intel `xe` (Core Ultra / Lunar Lake), and AMD `amdgpu` (essential `linux-firmware-amdgpu` display/GMC/PSP blobs within LTS size budget).
    - **WiFi & Audio:** Intel AX210/AX211 (`ty-a0-gf-a0-*`, `so-a0-gf-a0-*`, `ma-b0-gf-a0-*` + `.pnvm`), Intel WiFi 7 (`BE200` / `iwlmld`), MediaTek (`mt7921e`, `mt7921u`, `mt7925e`), Qualcomm (`ath10k_pci`, `ath11k_pci`, `ath12k`), Realtek PCIe (`rtw89_8852ae`, `rtw89_8852be`, `rtw89_8852ce`, `rtw88_8821ce`, `rtw88_8822ce`), Intel SOF audio (`snd_sof_pci_intel_*`), USB audio/mic (`snd_usb_audio`), and webcams (`uvcvideo`, `videobuf2_v4l2`, `videobuf2_vmalloc`).
    - **USB Net, Storage, Crypto & Platform:** USB Ethernet/tethering (`r8152`, `r8153_ecm`, `ax88179_178a`, `asix`, `cdc_ether`, `cdc_ncm`, `cdc_eem`, `rndis_host`, `usbnet`, `ipheth`), SD card readers (`mmc_block`, `sdhci_pci`, `sdhci_acpi`, `rtsx_pci`, `rtsx_pci_sdmmc`, `rtsx_usb`, `rtsx_usb_sdmmc`), filesystems (`exfat`, `ntfs3`), `loop`, `dm_mod`, `wireguard`, disk encryption (`dm_crypt`, `aes_generic`, `aesni_intel`, `xts`, `sha256_generic`), watchdogs (`iTCO_wdt`, `sp5100_tco`), and 2-in-1/laptop platform/stylus/sensors (`ideapad_laptop`, `thinkpad_acpi`, `lenovo_ymc`, `asus_nb_wmi`, `dell_laptop`, `hp_wmi`, `intel_hid`, `soc_button_array`, `wacom`, `hid_sensor_hub`, `hid_sensor_accel_3d`, `intel_ish_ipc`, `amd_sfh`).
  - *Verify:* `KERNEL_FLAVOR=lts ./scripts/fetch-kernel.sh` and check `build/lts/modules/modules.dep` + `build/lts/firmware` size.

- [x] **[Q-17] Browser & Debian Add-on Sandbox: ArtCraft TLS Fix, User Folders/USB/Webcam Bind-Mounts & Xwayland Clipboard/Resize (`moolux-desk`)**
  - In `crates/moolux-desk/src/apps.rs`: include `"ca-certificates"` in `artcraft`'s `packages` list (and ensure `/etc/ssl/certs` is available inside Debian add-on chroots) so ArtCraft Launcher's HTTPS checks to GitHub for `PdfCraft`, `GridCraft`, etc. succeed instead of stalling on `CHECKING...`.
  - In `crates/moolux-desk/src/chromium.rs` and `apps.rs`: for non-root sessions bind-mount `~/Documents`, `~/Pictures`, and `~/Desktop` alongside `~/Downloads`, bind-mount `/media` (`MS_BIND | MS_REC` + `MS_SLAVE`), and bind-mount `/dev/video*` (when present) so webcams (Google Meet/Zoom/Teams) and user/USB files work inside Chromium, Chrome, Firefox, VS Code, and OnlyOffice.
  - Bridge X11 `CLIPBOARD` ↔ Wayland session clipboard bidirectionally in `apps.rs` (`X11` wrapper) and `server/proto.rs`, and allow Xwayland apps (`OnlyOffice`, `VLC`, `tn5250j`) to resize dynamically with the MooLux window instead of staying locked at `1200x700`.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-18] Fix Crackling Audio & Silent Mic (`EBADFD`), Always-On Browser Audio, Output/Input Selector, Volume OSD Pill & Media Keys (`moolux-sound`, `moolux-bt` & `moolux-desk`)**
  - **Fix Silent Browser Microphone (`EBADFD os error 77` observed in `/var/log/bluetooth.log`):** call `pcm.start()` (`SNDRV_PCM_IOCTL_PREPARE`) in `Pcm::capture()` (`crates/moolux-sound/src/alsa.rs:194-201`), recover from both `EPIPE` and `EBADFD` in `Pcm::read()`, auto-call `enable_mic()` at boot/startup, and also raise zeroed `Headset Mic Boost Volume` / `Headphone Mic Boost Volume` / `Mic Boost` controls to a usable non-zero level in `enable_mic()`.
  - **Fix Crackling Browser/Speaker Audio:** increase ALSA playback/capture buffers in `crates/moolux-sound/src/alsa.rs` (`period_size 2048`, `8 periods`, plus `sw_params` `start_threshold` so the first write never XRUNs) and `TO_BRIDGE` `dmix`/`dsnoop` in `crates/moolux-desk/src/chromium.rs` (`period_size 2048, buffer_size 16384`), stop polling `/proc/asound/card*/cable#*` on every 21 ms chunk in `crates/moolux-bt/src/bridge.rs:74` (check periodically or on error/silence), disable `snd_hda_intel` `power_save=0` when loading HDA audio, and keep browser loopback audio playing to local speakers/HDMI out of the box even when no Bluetooth earbuds are paired.
  - **Output/Input Device Selector & Volume OSD Pill:** enumerate all non-loopback playback/capture PCMs in `moolux-sound` (including HDMI/DP `pcmC*D3p`/`pcmC*D7p` with software PCM volume scaling when no hardware `Master` mixer exists) and expose selectors in `sound` CLI and Settings → Sound. Replace stacking `self.flash("volume +5")` toasts in `crates/moolux-desk/src/server.rs:1451-1462` with a single non-stacking bottom-center **OSD Pill** (~1.2 s auto-dismiss) showing speaker/mute/brightness icon, progress bar, and actual percentage (`65%`, `Muted`).
  - Handle keyboard and Bluetooth headset media keys (`KEY_PLAYPAUSE`, `KEY_NEXTSONG`, `KEY_PREVIOUSSONG`, `KEY_STOPCD`) in `server.rs` plus optional subtle synthesized UI sounds (`sounds=on|off` in Settings → Sound).
  - *Verify:* `cargo test -p moolux-sound -p moolux-bt -p moolux-desk --target x86_64-unknown-linux-musl` and `python3 tests/qemu.py sound`.

- [x] **[Q-19] Compositor Speed & Low-CPU Engine: Persistent `mmap`, Row `memcpy`, Occlusion Culling & 60Hz Frame Pacing (`moolux-desk`)**
  - In `crates/moolux-desk/src/output.rs`: keep each `Screen`'s dumb buffer persistently mapped (instead of calling `map_dumb_buffer` ioctl + `mmap`/`munmap` on every frame in `present()`), and replace the per-pixel `to_le_bytes()` copy loop with a fast row `memcpy` slice copy when `scale == 1` and `warm.is_none()`.
  - In `crates/moolux-desk/src/server.rs` and `server/proto.rs`: skip compositing the wallpaper and fully occluded windows behind an opaque maximized window (occlusion culling), coalesce pending relative pointer (`EV_REL`) events per poll tick before redrawing, and pace `wl_surface::frame` callbacks to ~60Hz so Chromium/VS Code/Firefox do not waste CPU rendering invisible excess frames.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-20] Proportional TTF UI Font Rasterizer & Async Image Thumbnails in `desk files` (`moolux-desk`)**
  - Integrate a lightweight pure-Rust TTF/OTF rasterizer (`ab_glyph` or `fontdue` with glyph cache) in `crates/moolux-desk/src/canvas.rs` with an embedded clean proportional Sans-Serif UI font for panel, menus, buttons, Settings, and Files (retaining crisp monospace for `term.rs` and `editor.rs`) and proper Unicode symbol coverage (`→`, `•`, `✓`, `…`).
  - Render asynchronous cached PNG/JPEG **image thumbnails** (via `moolux-picture`) in `desk files` icon view so picture folders show real photo previews.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-21] Runtime Theme Engine, Auto Day/Night Schedule, Rounded Window Corners & Cached Frosted Glass (`moolux-desk`)**
  - Extract hardcoded colors in `crates/moolux-desk/src/ui.rs` into a runtime `Theme` palette (`MooLux Dark`, `MooLux Light`, `High Contrast`, plus Accent Colors: Mint, Blue, Purple, Teal, Amber) configurable live in Settings → Screen/Appearance, with configurable **Auto-Schedule** for both Night Light hours and automatic **Light (day) ↔ Dark (night)** theme switching.
  - Add rounded top window corners (`radius = 8px`), a subtle 1px highlight border around the active window, and deeper active vs. softer inactive drop shadows in `server.rs`.
  - Implement a fast 2-pass separable box blur helper in `crates/moolux-desk/src/canvas.rs` and cache the blurred wallpaper backdrop for the panel, floating dock, Start menu/App Grid, and lock screen (`session.rs`) so frosted glass looks crisp with near-zero per-frame CPU cost.
  - **4× Supersampled Glass Squircle Icons (`crates/moolux-desk/src/ui.rs`):** replace jagged 1-bit `disc()`/`circle()` icon drawing with a cached 4× supersampled (16× MSAA box-downsampled) ARGB icon renderer styled as uniform glass squircle tiles (soft vertical gradient, 1px top specular rim highlight, subtle inner symbol drop shadow) so icons are razor-smooth at `18px`, `20px`, `32px`, `40px`, and `64px`; for installed Debian add-ons (`chrome`, `chromium`, `firefox`, `vscode`, `onlyoffice`, `vlc`, `artcraft`), prefer downsampled native high-res PNG icons from `/usr/share/icons/hicolor/` when present.
  - **Taskbar Window Icons, Bottom-Right "Show Desktop / Minimize All" Corner & Start Menu Power Actions (`crates/moolux-desk/src/server.rs` & `server/menu.rs`):** render each open window's matched `18px` app icon inside its taskbar button in `classic` layout (matching `app_id`/title for native apps and Debian add-ons instead of plain text), add a slim clickable **"Show Desktop / Minimize All"** strip at the far bottom-right corner of the panel (1 click toggles minimizing/restoring all windows on the current workspace, reusing `Super+D`'s logic, with hover highlight & tooltip), and add **`Restart`** and **`Power off`** alongside `Lock screen` and `Log out` in the Start Menu footer (and Modern Top Bar power menu), routing through `leave::Leaving` graceful unsaved-work check before calling `/bin/reboot` or `/bin/poweroff`.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-22] Event-Driven Micro-Animations, Smooth Pixel Scrolling, Instant Launch Feedback & Software Store Polish (`moolux-desk`)**
  - Add lightweight, event-driven ease-out animations (120–150 ms, zero CPU when idle) in `crates/moolux-desk/src/server.rs` for opening/closing the Start menu / App Grid, panel popups, window minimize/restore, and workspace switching (`Super+Ctrl+Left/Right`).
  - Upgrade scrolling in `files.rs`, `editor.rs`, `settings.rs`, and `store.rs` to smooth pixel-level inertial steps (compatible with hi-res wheel & 2-finger touchpad scrolling).
  - Show immediate (<50 ms) launch feedback (pulsing dock/taskbar indicator or busy cursor cleared when the new toplevel maps) when launching heavy add-ons (Chromium, Firefox, VS Code, OnlyOffice, ArtCraft).
  - Polish **Software** (`crates/moolux-desk/src/store.rs`): add a visible draggable `ui::Scrollbar`, a live search box + category filter (`All` / `Apps` / `CLI Packages` / `Installed`) so entries past row 8 (such as `VLC`, `OnlyOffice`, `Firefox`, `tn5250j`, and all `moolux pkg` items like `tn5250`) are immediately discoverable, and an animated indeterminate/streaming progress bar showing live install output instead of a static `"this can take several minutes"` line.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-23] Linux Mint-Style Multi-Tab Terminal (`Ctrl+Shift+T`, `[+]` Tab Bar, Context Menu, Find & Zoom) (`moolux-desk`)**
  - Refactor `crates/moolux-desk/src/term.rs` from a single PTY into `tabs: Vec<Tab>` + `active: usize`, and extend `trait App` in `crates/moolux-desk/src/app.rs` with `fn fds(&self) -> Vec<RawFd> { self.fd().into_iter().collect() }` (polling all returned FDs with `O_NONBLOCK` on PTY masters) so background tabs continuously drain output, answer queries, track unread activity/bell dots, and close individually on shell exit.
  - Render a slim top tab bar (`TAB_H = 28`, matching `files.rs` `ui::ACCENT` active tab style) with dynamic OSC/cwd titles, per-tab `[×]` (plus middle-click close), always-visible **`[+]` New Tab** button, and `TIOCSWINSZ` resize propagation across all tabs.
  - Add Linux Mint shortcuts & mouse UX: `Ctrl+Shift+T` (new tab inheriting `/proc/<child_pid>/cwd`), `Ctrl+Shift+W` (close tab), `Ctrl+Shift+N` (new window in cwd), `Ctrl+PageUp/PageDown`, `Ctrl+Tab`/`Ctrl+Shift+Tab`, `Alt+1`..`Alt+9`, right-click context menu (`Copy`, `Paste`, `New Tab`, `New Window`, `Find...`, `Clear Scrollback`), middle-click paste, `Ctrl+Shift+F` inline scrollback search, and `Ctrl++`/`Ctrl+-`/`Ctrl+0` (`Ctrl+Scroll`) zoom.
  - Persist the last resized window dimensions (`term_size=WxH` in `~/.desk.conf`, clamped cleanly to screen bounds) and font zoom (`term_zoom=`) so closing and reopening Terminal restores the user's preferred size instead of resetting to `80×25`.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl` (with unit tests for tab lifecycle, cwd helper, size/zoom persistence, and scrollback search).

- [x] **[Q-24] Wayland Protocols (`zwp_idle_inhibit_manager_v1` & `xdg_activation_v1`) + Keep-Awake Toggle (`moolux-desk`)**
  - Implement `zwp_idle_inhibit_manager_v1` / `zwp_idle_inhibitor_v1` in `crates/moolux-desk/src/server/proto.rs` and `server.rs` so video players (Chromium, Firefox, VLC) and presentations automatically prevent idle screen lock and DPMS blanking while active, plus a manual **Keep Awake (Caffeine)** toggle.
  - Implement `xdg_activation_v1` in `server/proto.rs` and `server.rs` so clicking links from Terminal/VS Code/Antigravity or invoking an already-open single-instance app raises and focuses the target window automatically.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-25] Fix Laptop I2C Precision Touchpad Detection & Multi-Touch Gestures (`moolux-desk`)**
  - Fix `is_touch()` in `crates/moolux-desk/src/input.rs` (line 84): only treat devices with `INPUT_PROP_DIRECT` (bit 1) — or `EV_ABS` without `INPUT_PROP_POINTER` (bit 0) and without `BTN_TOOL_FINGER` — as direct touchscreens; classify `INPUT_PROP_POINTER` + `EV_ABS`/`BTN_TOUCH` devices (modern laptop I2C precision touchpads) as **Touchpads** emitting relative pointer deltas (`dx`/`dy`).
  - Implement multi-touch touchpad ergonomics (`ABS_MT_SLOT` / `BTN_TOOL_DOUBLETAP` + Settings toggles): 1-finger tap-to-click, 2-finger tap right-click, smooth 2-finger vertical/horizontal scrolling, natural scrolling toggle, pointer speed/acceleration, and disable-while-typing (DWT) palm rejection.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl` (with unit tests for touchscreen vs. I2C precision touchpad `input_event` streams).

- [x] **[Q-26] Multi-Monitor, Fractional Scaling (`125%`/`150%`/`175%`), Screen Rotation & 2-in-1 Convertible Support (`moolux-desk`)**
  - Extend `crates/moolux-desk/src/output.rs`, `settings.rs`, and `server/proto.rs` (on top of `[Q-19]`) in one clean display pass:
    - **Multi-Monitor:** detect multiple connected DRM outputs (internal panel + external HDMI/USB-C DP), hotplug events, and **Mirror** / **Extend** layouts.
    - **Fractional Scaling:** support `125%`, `150%`, and `175%` alongside `100%`/`200%` and advertise `wp_fractional_scale_manager_v1` + `wp_viewporter` for sharp rendering on 13"–14" HiDPI laptops (Lenovo Gen 9 2-in-1).
    - **2-in-1 & Rotation:** screen rotation (`0°`/`90°`/`180°`/`270°` + accelerometer auto-rotate in tablet mode) with matching touch/stylus coordinate transforms, `SW_TABLET_MODE` (auto tablet/OSK readiness), `SW_LID` (lock + suspend on lid close; auto-suspend on critical battery <5%), and active stylus (`BTN_TOOL_PEN`/`BTN_STYLUS` with touch palm rejection).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-27] Power Management (`KEY_POWER`, Suspend, Watchdog, Power Profiles) & `desk tasks` Live Sparklines/Thermal (`moolux-desk` & `moolux-init`)**
  - *(Already done in `moolux-init` & `moolux-os`: headless `KEY_POWER` + `SW_LID` listener & `/dev/watchdog` keepalive/disarm in `moolux-init/src/power.rs`, `moolux suspend`, and `moolux power [performance|balanced|power-saver]` in `moolux-os/src/power.rs`.)*
  - Handle `KEY_POWER` (`code == 116`) in `server.rs` (power confirmation / suspend / shutdown), add **Suspend / Sleep** button to Settings → Power & power menu, and add Power Profile selector in Settings → Power.
  - Enhance `crates/moolux-desk/src/tasks.rs` with lightweight real-time sparkline graphs for CPU%, RAM%, Network RX/TX, and CPU temperature (`/sys/class/thermal` / `hwmon`).
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl`.

- [x] **[Q-28] Unified Quick Settings Grid, OSD Pill, Pin/Intellihide Dock, Window Exposé & Smart Window Placement (`moolux-desk`)**
  - Combine quick toggles (Wi-Fi, Bluetooth, Night Light, Dark/Light theme, Power Profile, Keep Awake, Do Not Disturb) plus Volume/Brightness sliders into one clean **Quick Settings** panel popup (`server.rs` / `panel.rs`), and render a floating bottom-center **OSD Pill** (~1.2 s auto-dismiss) when Volume, Mute, Brightness, or Caps Lock changes.
  - Upgrade Dock/Taskbar (`server/shell.rs`): right-click **Pin to Dock / Unpin**, drag-to-reorder pinned icons, **Intellihide / Auto-Hide Dock** (`dock_hide=never|intellihide|always`) for `modern` layout, **right-click window context menu** on taskbar/dock buttons (`Minimize`, `Maximize/Restore`, `Move to Workspace 1–4`, `Close`, plus middle-click to close), **right-click desktop background menu** (`New Folder`, `Open Terminal Here`, `Change Wallpaper`, `Display Settings`), double-click titlebar to maximize/restore, and **True Fullscreen** (`xdg_toplevel::set_fullscreen` / `F11` hiding titlebar and panel cleanly for YouTube/VLC).
  - Add **Window Exposé / Overview** (`Super+Tab` or top-left hot corner showing live scaled thumbnails of open windows) and **Smart Window Placement** (cascade offset + remember last native app sizes in `~/.desk.conf`).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-29] Shared Floating Search Popups: Quick Launcher (`Super+Space`), Clipboard History (`Super+V`) & Emoji/Symbol Picker (`Super+.`) (`moolux-desk`)**
  - Build one reusable centered floating searchable popup widget in `crates/moolux-desk/src/server/` powering:
    - **Quick Launcher (`Super+Space` / `Alt+Space`)**: instant fuzzy app search, inline math (`= 25000*12`), recent files, and quick system actions (`lock`, `sleep`, `reboot`, `poweroff`).
    - **Clipboard History (`Super+V`)**: backed by `server/cliphist.rs` to re-copy/paste prior clipboard entries.
    - **Emoji & Symbol Picker (`Super+.`)**: searchable common symbols (`✓`, `×`, `→`, `•`, `°`, `±`, `€`, `£`, `¥`) and popular emoji categories.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-30] Screen Capture Suite: Interactive Region Screenshot (`Shift+PrintScreen`) & Screen Recorder (`Ctrl+Alt+Shift+R`) (`moolux-desk`)**
  - Upgrade `Shift+PrintScreen` in `server.rs` and `screenshot.rs` to an interactive dimmed-screen drag-box overlay with crosshair cursor, live `W×H` badge, `Esc` cancel, and instant save + `image/png` clipboard copy on release.
  - Add a lightweight built-in screen recorder (`Ctrl+Alt+Shift+R` start/stop, saving to `~/Videos/recording-YYYYMMDD-HHMMSS.avi` or `.webm`/MJPEG with a blinking red recording dot + elapsed timer in the panel).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-31] Built-in Daily Apps & Smart File Associations (`desk edit`, `desk view`, `desk files` Quick Look & `/bin/xdg-open`) (`moolux-desk` & `moolux-sh`)**
  - *(Already done in `moolux-picture` & `moolux-sh`: pure-Rust GIF/BMP/PPM decoders in `moolux-picture` and `/bin/xdg-open` applet in `moolux-sh`.)*
  - `crates/moolux-desk/src/editor.rs`: multi-tab editing (`Ctrl+T`/`Ctrl+W`), line numbers gutter, and lightweight syntax highlighting (`.rs`, `.sh`, `.py`, `.json`, `.toml`, `.yaml`, `.md`, `.conf`).
  - `crates/moolux-desk/src/viewer.rs`: WebP decoding alongside PNG/JPEG/GIF/BMP/PPM, 90° rotation, Fit-to-Window / 1:1 zoom toggle, and resolution/size overlay.
  - `crates/moolux-desk/src/files.rs`: macOS-style **Quick Look** (`Spacebar` instant preview popup for images, text, PDF), smart file associations (`.docx`/`.xlsx`/`.pptx`/`.odt` → `OnlyOffice`, videos → `VLC`, `.html`/`.svg`/`.webp` → installed browser), **"Open With..."** context menu, and `/bin/xdg-open` applet forwarding URLs/paths to `desk` IPC.
  - *Verify:* `cargo test -p moolux-desk -p moolux-picture --target x86_64-unknown-linux-musl`.

- [x] **[Q-32] External & Network Storage in `desk files`: `exFAT`/`NTFS` Auto-Mount, Android MTP, SFTP Drives & Wi-Fi QR Share (`moolux-desk` & `moolux-os`)**
  - *(Already done in `moolux-os`: `mount_external` for `exfat`/`ntfs3`/`vfat`/`ext4` + `eject` in `disk.rs`, pure-Rust USB MTP client `moolux mtp` in `mtp.rs`, and LAN HTTP/QR share `moolux share` in `share.rs`.)*
  - Expose clickable **[⏏ Eject]**, Android MTP sidebar entries, **"Connect to Server" (`sftp://user@host[:port]/path`)**, and right-click **"Share on Wi-Fi (QR Code)"** in `crates/moolux-desk/src/files.rs` & `media.rs`.
  - **Not done (2026-12-15, Claude):** Android phones are not in the file explorer (only `moolux mtp` in a root terminal: the session user has no access to the USB device and MTP is not a mounted file system); `sftp://` opens the sftp program in a terminal rather than showing the server's files in the window.
  - *Verify:* `cargo test -p moolux-desk -p moolux-os --target x86_64-unknown-linux-musl`.

- [x] **[Q-33] Networking Suite: System-Wide mDNS (`.local`), Captive Portal Detection & Built-in WireGuard VPN (`moolux-net`, `moolux-wifi` & `moolux-desk`)**
  - *(Already done in `moolux-net`, `moolux-wifi` & `moolux-init`: `mdns.rs` `.local` responder/resolver + `diag.rs` integration, auto-start `netctl mdns` in `moolux-init`, `wg.rs` WireGuard `.conf` parser + Generic Netlink `netctl wg up|down|status`, and `portal.rs` captive portal HTTP probe writing `/run/wifi.portal` in `wifi daemon`.)*
  - Add `moolux-desk` GUI integration: clickable **"Sign in to Wi-Fi network"** notification when `/run/wifi.portal` exists (opens portal URL in default browser), **Import `.conf`** & **VPN On/Off** toggle in Settings → Network and Quick Settings, GUI **DHCP / Static IP / Gateway / Custom DNS** (`1.1.1.1`, `8.8.8.8`) fields in Settings → Network (`network.rs` / `settings.rs`), and allow hot-plugged USB Ethernet/tethering `usb*`/`eth*` interfaces to enable DHCP easily.
  - **Not done (2026-12-15, Claude):** no VPN switch in Quick Settings (switching changes the whole system's network, so it stays on the Settings page, which asks for an administrator's password); the interface buttons show only the first four interfaces (a USB Ethernet or tethering `usb*`/`eth*` shows up there once plugged in and the page is reopened, and Automatic (DHCP) sets it up; nothing refreshes it by itself). **Test note:** `tests/desktop.py` failed 4 times in a row with this change while `cargo` of another session was compiling in `~/moolux` (the guest drops and repeats keys, a different step each time) and passed 0 failures for the previous commit on a quiet machine; the code added for this ticket cannot slow the desktop down that I can see. It must be run again at the next checkpoint on a quiet machine.
  - *Verify:* `cargo test -p moolux-net -p moolux-wifi -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-34] Tidy GRUB Boot Menu, Ventoy Compatibility, Quiet Pure-Rust Boot Splash & Rescue Mode (`moolux-os`, `moolux-init` & `make-iso.sh`)**
  - Rewrite `crates/moolux-os/src/slots.rs` (`menu()`) and `scripts/make-iso.sh` in one clean pass: top-level shows only **`MooLux OS`** (with `quiet loglevel=3`), **`MooLux OS (previous version)`** (only if the other slot's `vmlinuz` exists; keep `fallback=` numbering, `moolux.slot=`, `moolux.wait=`, and trial/rollback logic intact), and **`Advanced options`** `submenu` containing safe graphics (`nomodeset`), ignore persistent disk (`moolux.nopersist`), text console, **`MooLux Rescue` (`moolux.rescue`)**, and explicit `slot a`/`slot b`. Auto-rewrite `grub/grub.cfg` on already-installed systems after a successful `confirm` when content differs (temp file + `sync` + rename).
  - Teach `Payload::find` in `slots.rs` to locate `moolux*.iso` inside Ventoy / exFAT / NTFS / FAT32 / ext4 partitions when no raw `"CD001"` block device is present, and draw a minimalist pure-Rust **MooLux** boot splash on `/dev/fb0` early in `moolux-init` during GUI boot (no-op on serial/headless/rescue).
  - *Verify:* `cargo test -p moolux-os -p moolux-init --target x86_64-unknown-linux-musl` and QEMU boot/trial/rollback check (`python3 tests/qemu.py`).

- [x] **[Q-35] Safe Dual-Boot Installer (Alongside Windows) & Optional Laptop Disk Encryption (`moolux install --encrypt`) (`moolux-os`, `moolux-init` & `moolux-desk`)**
  - *(Already done in `moolux-os` & `moolux-init`: `moolux install --alongside` free-space GPT allocator + existing ESP `EFI/moolux/` install + `Windows Boot Manager` chainload in `slots.rs`, and `moolux install --encrypt` `MOOCRYPT1` `dm-crypt` AES-XTS + `moolux-init` early-boot passphrase unlock.)*
  - Expose **"Install Alongside Existing OS"** and **"Encrypt personal data"** checkboxes in the desktop Guided Installer (`crates/moolux-desk/src/installer.rs`) forwarding `--alongside` and `--encrypt --passphrase-stdin` to `moolux install`.
  - *Verify:* `cargo test -p moolux-os -p moolux-init -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-36] First-Boot Welcome Wizard (OOBE), Bahasa Indonesia / English UI (`i18n`), `LICENSE` Compliance & Public Landing `README.md`**
  - *(Already done: root `LICENSE`, `THIRD_PARTY_LICENSES.md`, `CONTRIBUTING.md`, `SECURITY.md`, `CHANGELOG.md`, and public landing `README.md` + `docs/MANUAL.md`.)*
  - Add a friendly **First-Boot Welcome Wizard** (`desk welcome`, shown once on first live/installed boot) guiding users through **Language (Bahasa Indonesia / English)**, Keyboard layout, WiFi, Desktop Layout (Classic vs. Modern), Theme (Dark/Light), and *"Try MooLux"* vs. *"Install MooLux"*, backed by a lightweight `i18n` string table (`lang=id|en`).
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl`.

- [x] **[Q-37] OS Packaging & Self-Updating: `/etc/os-release`, `zstd` Initramfs Compression, Official Update Channel & Daily Update Notifier (`build-initramfs.sh`, `moolux-os` & `moolux-desk`)**
  - *(Already done: `zstd` initramfs compression in `scripts/build-initramfs.sh`, CLI progress bar & `--reboot` + `update check --cache` (`/run/moolux.update`) in `moolux-os/src/updater.rs`, 2 MiB log rotation in `moolux-init/src/bootlog.rs`, `/etc/os-release` + `MooLux` cow label in `fetch.rs` & `build-initramfs.sh`, default `/etc/update.conf`, and `"repeated N times"` rate-limiting in `bt daemon` & `wifi daemon`.)*
  - Add a lightweight daily background timer calling `moolux update check --cache` and posting a non-intrusive **"MooLux Update Available"** notification + panel badge in `moolux-desk` linking directly to **Settings → Update** (`Check` / `Install` / `Restart`).
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl` and QEMU boot test (`python3 tests/qemu.py`).

- [x] **[Q-38] Rebuild Clean MooLux 7.0 ISOs & Signed Update Bundle**
  - *(2026-12-15: built from origin/main with the owner's key, no authorized_keys in the images. `build/SHA256SUMS-7.0.0`: moolux-cli-7.0.0-vm.iso f733eb1f, moolux-7.0.0-vm.iso c1c64718, moolux-cli-7.0.0.iso 17854df5, moolux-7.0.0.iso fc07e0c5, moolux-7.0.0.bundle caf4328b (signature verified).)*
  - Once `[Q-01]`–`[Q-37]` are merged, rebuild all four `7.0.0` ISOs (`cli`/`gui` × `virt`/`lts`) and `build/moolux-7.0.0.bundle` without `/etc/ssh/authorized_keys` and refresh `build/SHA256SUMS-7.0.0`.

- [x] **[Q-39] Daily-Driver Hardware Polish: Night Light (DRM Gamma LUT), Battery Conservation Mode (80%) & Camera/Mic Privacy Indicator (`moolux-desk` & `moolux-os`)**
  - *(Already done in `moolux-os`: `moolux battery limit <20..100>` and `moolux privacy [--json]` in `power.rs`.)*
  - Add zero-CPU **Night Light / Blue-Light Filter** via `DRM_IOCTL_MODE_SETGAMMA`, Settings → Power battery 80% toggle, and panel **Camera & Mic Privacy Indicator** + `rfkill` status in `moolux-desk`.

- [x] **[Q-40] Wireless Printing (Pure-Rust IPP Everywhere / AirPrint) & 1-Click Firewall Profiles (`Home` vs `Public Wi-Fi`) (`moolux-net`, `moolux-os` & `moolux-desk`)**
  - *(Already done in `moolux-os` & `moolux-net`: pure-Rust `moolux print` (`discover` + IPP/2.0 `Print-Job`) in `print.rs` and `netctl firewall profile <home|public>` in `firewall.rs`.)*
  - Add Settings → Printers UI and Quick Settings / Settings → Network **Home / Public Wi-Fi** firewall toggle in `moolux-desk`.

- [x] **[Q-41] Desktop Ergonomics: Trash / Recycle Bin, UI Font Size Slider & Startup Apps / Multi-User Login (`moolux-desk`)**
  - Add `~/.local/share/Trash` support in `desk files` (`Delete` moves to Trash with *Restore* & *Empty Trash*; `Shift+Delete` deletes permanently).
  - Add a **UI Font Size** selector (`Small / Normal / Large / XL`) in Settings → Display alongside the proportional TTF font rasterizer.
  - Add a **Startup Apps** manager in Settings and support standard non-root user login + ephemeral **Guest Session** at the lock/login screen.

- [x] **[Q-42] Laptop `Fn` Polish (`KEY_MICMUTE` + LED, Keyboard Backlight, `CapsLock` OSD) & Two-Way Wi-Fi Drop (`moolux-desk` & `moolux-os`)**
  - *(Already done in `moolux-os`: `moolux kbd-backlight` in `power.rs` and `moolux share --receive [DIR]` HTTP multipart upload + QR in `share.rs`.)*
  - Add `KEY_MICMUTE` + mic-mute LED, `CapsLock`/`NumLock` OSD pills, keyboard backlight slider, and `desk files` *"Receive over Wi-Fi"* popup in `moolux-desk`.

- [x] **[Q-43] Hardware Sensors, Wake-on-LAN & Scheduled Auto-Updates (`moolux-os` & `moolux-net`)**
  - *(Done: `moolux sensors [--json]` in `moolux-os/src/sensors.rs`, `netctl wol <MAC>` in `moolux-net/src/wol.rs`, and `moolux update auto on|off|status` in `moolux-os/src/updater.rs`.)*

- [x] **[Q-45] Lightweight Web Admin Dashboard (`moolux web`), SMB/CIFS Shares & Cloud Encrypted Backup (`moolux-os` & `moolux-desk`)**
  - *(Already done in `moolux-os`: `moolux web [--port 8080]` HTTP admin dashboard in `web.rs`, `moolux mount-smb` in `disk.rs`, and HTTPS/WebDAV/S3 `PUT`/`GET` remote targets in `backup.rs`.)*
  - Add *"Connect to SMB Share (`smb://`)"* in `desk files`.

- [x] **[Q-46] Custom Global Keyboard Shortcuts & Screen Recorder Audio (`moolux-desk`)**
  - Add **Settings → Keyboard Shortcuts** allowing users to bind/edit custom global hotkeys (`Super+E`, `Super+B`, custom commands) persisted in `/etc/desk.conf`.
  - Extend Screen Recorder (`[Q-30]`) with optional microphone/system audio capture toggle.

- [x] **[Q-47] Panel Calendar & Timer, Do Not Disturb Mode & Virtual Workspaces (`moolux-desk`)**
  - Clickable panel clock popup showing a monthly calendar and quick countdown timer/stopwatch.
  - 1-click **Do Not Disturb (DND)** / Presentation toggle in Quick Settings & panel to suppress notification toasts during calls/presentations.
  - Taskbar **Virtual Workspaces** (`1 | 2 | 3 | 4`) indicator with `Ctrl+Alt+Left/Right` and 3-finger touchpad swipe switching.

- [x] **[Q-48] WireGuard Mobile QR Export & Portable Persistent Live-USB (`moolux-net` & `moolux-os`)**
  - *(Already done in `moolux-net` & `moolux-os`: `netctl wg export-qr <name|path.conf>` in `wg.rs` and `moolux live-usb /dev/sdX --iso MOOLUX.iso` in `usb.rs`.)*
  - Add Settings → Network **Export QR** button in `moolux-desk`.

- [x] **[Q-49] Nemo-Class File Manager Upgrades (`desk files` in `moolux-desk`)**
  - Multi-tab (`Ctrl+T`) and side-by-side **Split View (`F3`)** dual-pane mode.
  - Clickable breadcrumb path bar (`Ctrl+L` editable path) and instant recursive search/filter (`Ctrl+F`).
  - **Grid vs List/Details View** toggle with sortable columns (Name, Size, Modified, Type).
  - Context menu **"Open Terminal Here"**, **Properties (`Alt+Enter`)** dialog (total size, item count, Copy Path, executable bit toggle), sidebar **Bookmarks (`Ctrl+D`)**, and per-drive free-space bars.

- [x] **[Q-50] File Manager Safety & Workflow Polish (`desk files` in `moolux-desk`)**
  - **Conflict dialog** on copy/move name collisions (**Replace / Skip / Keep Both** + *"Apply to all"*).
  - **Undo / Redo (`Ctrl+Z` / `Ctrl+Y`)** for rename, move, and Trash actions.
  - Inline **archive browsing/preview** (`.zip`, `.tar.gz`, `.tar.xz`, `.tar.zst`) with *"Extract Here"* and *"Compress to..."* context actions.
  - **Show Hidden Files (`Ctrl+H`)**, multi-file **Batch Rename (`F2`)**, and a sidebar **Recent Files** view.

- [x] **[Q-52] Firefox Add-on, Native Wayland Browsers & Web Apps Manager (`moolux-desk`)**
  - Add **Firefox** alongside Chromium/Chrome in Software Store (`desk addon`) and launch browsers in native Wayland mode (`--ozone-platform=wayland` / `MOZ_ENABLE_WAYLAND=1`) with VA-API hardware video decode.
  - *(2026-12-15: Firefox is in the Software store, Chromium runs `--ozone-platform=wayland`, Firefox `MOZ_ENABLE_WAYLAND=1`; VA-API flags are set when a GPU is present but the libva driver in the Debian image was not verified on hardware. Web Apps Manager: `desk webapp list|add|remove`, Settings → Web Apps (WhatsApp, Gmail, Meet, Teams, Notion, YouTube presets and your own), entries in the Start Menu under Internet, run as `chromium --app=URL`.)*
  - Add a Linux Mint-style **Web Apps Manager** (`desk webapp`) turning web apps (WhatsApp Web, Gmail, Meet, Teams, Notion) into standalone Start Menu & Taskbar apps (`--app=URL`).

- [x] 2026-12-17: Found while testing before release, all fixed: `tar -x` could write outside the destination; browser bundle install failed (hard links); a VM's absolute mouse was taken for a touchscreen; the installer gave no Windows warning for unmounted partitions; `tests/desktop.py` was out of date (now 78/78). `du` and `df` follow GNU.

- [x] **[Q-57] Chrome / Chromium / Electron Speed, File Chooser (`Save As`/`Upload`) & Hardware GPU Compositing (`moolux-desk`)**
  - *(Done in `45ebc7f`, `5e21365`, `2880198`: RAM `--disk-cache-dir=/tmp/chrome-cache`, `DBUS_*=disabled:`, `--disable-background-networking`, `--disable-component-update`, `--disable-features=MediaRouter`, `--num-raster-threads=4`, Wayland `zwp_linux_dmabuf_v1` v3 + `/dev/dri/renderD128` sandbox bind-mount, and `/run/wayland-0` + GTK3 Wayland env for `Save As`/`Upload` file chooser in Chrome/Chromium/apps.)*

- [x] **[Q-58] NUC / Bare-Metal System & Compositor Performance Tuning (`scripts/sysctl.conf`, `moolux-init`, `moolux-health`, `moolux-desk`, `moolux-wifi`)**
  - *(Done in `b83d3f5`, `5859c67`, `5ca2616`: VM writeback tuning in `scripts/sysctl.conf`, `MS_NOATIME` on `/persist` `ext4`, `coretemp`/`x86_pkg_temp_thermal` in `fetch-kernel.sh`, `moolux swap algo zstd|lz4|lzo-rle`, `nl80211` `/run/wifi.signal` reporting, and `wl_shm` buffer reuse + opaque-row fast-path `blit` in `moolux-desk`.)*

- [x] **[Q-59] NUC Live-Test UX & Wi-Fi Auto-Connect Fixes (`moolux-wifi`, `moolux-desk`, `moolux-init`)**
  - *(Done in `c76c1cb`, `4d7111f`: fixed `wifi daemon` treating AP timeout hint as 1-hour wrong-password lockout; fixed sticky Volume OSD expiry; native sharp `Size16`/`20`/`24`/`32` Terminal zoom glyphs; visible **Empty Trash** button in Files; Start Menu group icons + **Screenshot / Snip** entry; Software Store FIFO install queue; default `/etc/passwd` & `/etc/group` at boot fixing `tn5250` `getpwuid`.)*

- [x] **[Q-60] `tn5250j` Install Error & Software Store Progress Percentage Polish (`moolux-desk`)**
  - *(Done: `apps.rs` creates `/usr/share/man/man1..8` and runs `dpkg --configure -a` so `openjdk-21-jre-headless` `update-alternatives` succeeds; `addons.rs`/`apps.rs`/`store.rs` publish and render real determinate `%` + stage text via `/run/desk-store.progress`.)*

- [x] **[Q-61] Spacious Mint-Style 3-Column Classic Start Menu (`moolux-desk`)**
  - *(Done in `crates/moolux-desk/src/server/menu.rs`: 560 px wide 3-column Mint Cinnamon layout with 52 px left icon rail, 176 px categories starting with `"All Applications"`, 332 px scrollable app list with 34 px rows & 24 px icons, and wide top search bar.)*
---

- [x] **[Q-63] Classic Taskbar Height & Official MooLux 6.0 Start Menu Logo (`moolux-desk`)**
  - **2026-12-17 (Claude):** taskbar 42 px, logo MooLux di tombol Menu. Tes unit lulus; tes desktop/NUC belum.
  - *(Assigned by Antigravity 2026-12-17 — NUC Field Test Round 2)*
  - `crates/moolux-desk/src/server.rs`: increase Classic taskbar height (`PANEL_H`) from `34` to `42`–`44` px (adjusting button padding, quick-launch icons, clock/tray vertical centering, and popup offsets) so it feels more comfortable on desktop & touchscreen.
  - Replace the plain accent circle (`c.circle(20, ...)`) in the Classic Start button with the official **MooLux 6.0 mark** (reference: `/home/moolux/moolux-build/branding/moolux-mark.svg` — dark green rounded tile `#12201a`, green gradient border `#5fd47f`→`#2b9a4d`, bold curved green `M`, and two green dots underneath).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl` and `python3 tests/desktop.py`.

- [x] **[Q-64] Distinct, High-Contrast Start Menu Power/Session Icons (`moolux-desk`)**
  - **2026-12-17 (Claude):** empat ikon sesi berbeda bentuk & warna, nama saat disorot. Tes unit lulus; tes desktop/NUC belum.
  - *(Assigned by Antigravity 2026-12-17 — NUC Field Test Round 2)*
  - `crates/moolux-desk/src/ui.rs` (`icon()` for `"poweroff"`, `"restart"`, `"logout"`, `"lock"`) and `crates/moolux-desk/src/server/menu.rs`: `"poweroff"` and `"restart"` currently share nearly identical grey rings at 20 px rail size and are hard to tell apart.
  - Redesign each with distinct silhouettes and clear semantic colors (e.g., **Power off** in red `#e05252`, **Restart** in amber/blue `#e5a93b` with a bold circular arrow head, **Log out** as a crisp door + exit arrow in cyan/teal, **Lock** as a bold gold padlock) plus ensure hover tooltips on the Start Menu rail clearly display the action label.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-66] Text Editor Essentials: Word Wrap, Line Numbers, Find & Replace, Go to Line & Status Bar (`moolux-desk`)**
  - **2026-12-17 (Claude):** word wrap (Alt+Z), ganti (Ctrl+H), ke baris (Ctrl+G, cari lagi = F3), indentasi otomatis; zoom huruf belum ada. Tes unit lulus; tes desktop/NUC belum.
  - *(Assigned by Antigravity 2026-12-17 — NUC Field Test Round 2)*
  - `crates/moolux-desk/src/editor.rs`: add **Word Wrap** toggle (toolbar/View button + `Alt+Z`), **Line Numbers** gutter on the left, **Find & Replace** (`Ctrl+H`), **Go to Line** (`Ctrl+G`), font zoom (`Ctrl++`/`-`/`0`), auto-indent on Enter, and a clearer status bar showing `Ln X, Col Y`, total lines, `Wrap: ON/OFF`, and modified indicator (`*`).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

  - 2026-12-18: dicoba di NUC: bungkus baris (Wrap: on, nomor baris per baris asli), ganti Ctrl+H, lompat Ctrl+G, indentasi otomatis, status bar.

- [x] **[Q-67] Desktop Shortcuts & Taskbar Pinning / Reordering (`moolux-desk`)**
  - **2026-12-17 (Claude):** pin/pindah/lepas di taskbar, shortcut ke desktop; hanya tata letak classic. Tes unit lulus; tes desktop/NUC belum.
  - *(Assigned by Antigravity 2026-12-17 — NUC Field Test Round 2)*
  - `crates/moolux-desk/src/server/menu.rs` & `crates/moolux-desk/src/server.rs`: add right-click context menu on Start Menu apps with **Pin to Taskbar** and **Add to Desktop** (creates a `.desktop` shortcut in `~/Desktop`).
  - Add right-click context menu on Classic Taskbar items (both pinned quick-launch icons and running app buttons) with **Pin to Taskbar** / **Unpin**, **Move Left** / **Move Right** (reorder shortcuts), and **Close**, persisting pinned shortcuts in `~/.desk.conf` (`pinned=...`).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [x] **[Q-68] Hardware GPU Acceleration for ArtCraft / PDFCraft & Debian Add-ons (`moolux-desk`)**
  - **2026-12-17 (Claude):** program add-on diberi akses renderD128; perlu cek di NUC. Tes unit lulus; tes desktop/NUC belum.
  - *(Assigned by Antigravity 2026-12-17 — NUC Field Test Round 2)*
  - `crates/moolux-desk/src/apps.rs` (`run()`): unlike `chromium.rs`, `apps.rs` does not grant `/dev/dri/renderD128` ownership/permissions to the session user (causing Mesa EGL/OpenGL in ArtCraft/PDFCraft to fail GPU access and fall back to slow CPU `llvmpipe` rendering).
  - Grant `/dev/dri/renderD128` access (`chown` / `0o660`, matching `chromium.rs`) for add-on sandboxes when `MOOLUX_SW_GL` is not set, ensure required Mesa DRI/EGL/Vulkan libraries are available for ArtCraft/PDFCraft, and verify `appimage_unpacked` cache is reused cleanly without repeated `/tmp` extraction.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl` (and measure PDFCraft smoothness/CPU on NUC).

  - 2026-12-18: diuji di NUC sebagai user guest: izin sudah benar (`renderD128` milik user itu, mode 0660) tetapi ArtCraft tetap memakai llvmpipe, karena `desk` hanya mengumumkan `linux-dmabuf` v3 tanpa umpan balik perangkat, jadi Mesa tidak tahu render node mana. Perbaikan: `linux-dmabuf` v4 dengan `main_device`, tabel format dan tranche (`server/dmabuf.rs`).
  - 2026-12-18: terbukti di NUC (guest): ArtCraft membuka `renderD128`, memuat driver `iris`, tanpa peringatan software rasterizer.

- [x] **[REC-03] Dukungan Slot A/B untuk Instalasi Frugal / Dual-Boot (`--alongside`) (`moolux-os/src/install.rs`, `slots.rs`)**
  - *(Assigned by Antigravity 2026-12-17)* `ARCHITECTURE.md` mencatat instalasi folder/frugal di samping Windows/Linux lain belum punya slot A/B sehingga tidak bisa memakai `moolux update` otomatis.
  - Dukung folder `slot-a/` & `slot-b/` + GRUB env flip agar pengguna dual-boot juga mendapat OTA atomik & rollback otomatis (pertahankan `init=/init panic=10`, trial boot, dan `moolux confirm`).
  - *Verify:* `cargo test -p moolux-os --target x86_64-unknown-linux-musl` dan `python3 tests/qemu.py install`.
  - 2026-12-17: `moolux frugal setup` (ext4 only), QEMU group `frugal` 15/15. Not tried on a real dual-boot machine.

- [x] **[REC-06] Remote Signed Package Repository (`moolux pkg` v2) Terintegrasi ke Software Store & Web UI (`moolux-os/src/pkg_index.rs`, `moolux-desk/src/store.rs`)**
  - *(Assigned by Antigravity 2026-12-17)* Katalog `moolux pkg` masih di-hardcode saat kompilasi.
  - Pindahkan ke repositori statis (`index.toml` + `index.sig` Ed25519) dengan perintah `moolux pkg update`, `upgrade`, `search`, dan hubungkan langsung ke `desk store` serta `moolux-web` agar aplikasi CLI/GUI baru bisa dirilis tanpa rebuild seluruh OS.
  - *Verify:* `cargo test -p moolux-os -p moolux-desk -p moolux-web --target x86_64-unknown-linux-musl`.
  - 2026-12-17: the signed downloadable list, `check`/`update` and the store (with search box) already existed; added `pkg search`/`upgrade` and the programs in MooLux Web. The list format stays `pkg.list`+`.sig` (no `index.toml`): changing it would cut off installed systems.

- [x] **[REC-08] Pecah File Monolitik & Ekstrak Crate Internal `moolux-ui` (`moolux-desk`, `moolux-sh`)**
  - *(Assigned by Antigravity 2026-12-17)* Beberapa file inti sudah sangat besar (`moolux-desk/src/server.rs`, `moolux-sh/src/shell.rs`, `moolux-desk/src/files.rs`).
  - Ekstrak komponen bersama (`canvas`, `ui`, `theme`, `app`, widget) ke crate `moolux-ui` dan pecah file raksasa menjadi submodul terfokus untuk mempercepat kompilasi inkremental, mengurangi konflik antar-branch, dan mempermudah pembuatan aplikasi GUI native baru.
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl` dan `./tests/run.sh`.
  - 2026-12-17: `crates/moolux-ui` extracted; `server.rs` 3646 → 1180, `files.rs` 2838 → 830, `shell.rs` 3198 → 1930 lines (moves only). Unit test counts unchanged. Still large: `impl Shell` (the executor).

  - 2026-12-17: selesai: `moolux-ui` (canvas, ui, theme, app) diekstrak; server.rs, files, shell dipecah. Peringatan kompilasi moolux-sh (19) ada di applets/ dan sudah ada sebelumnya.

- [x] **[REC-21] Auto-Increment Patch Version (`7.1.x`) pada Setiap Build / Release (`scripts/publish-release.sh`, `VERSION`)**
  - *(Assigned by Antigravity 2026-12-17)* Pastikan setiap release baru otomatis menaikkan angka patch (`x` pada `7.1.x`) di file `VERSION` dan menyinkronkannya ke banner boot, GRUB menu, serta nama artifact (`bundle` / `ISO`).
  - Integrasikan juga pengecekan agar `build-initramfs.sh` dan `make-bundle.sh` membaca `VERSION` yang sama dan tidak memakai timestamp/build ID lama.
  - *Verify:* `./scripts/publish-release.sh build/moolux-$(cat VERSION).bundle --dry-run`.
  - **2026-12-18:** Selesai — `scripts/publish-release.sh` sudah otomatis menaikkan patch version di `VERSION`, commit, dan push ke `origin/main` (terverifikasi `7.1.2 → 7.1.3`).
