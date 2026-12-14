# MooLux OS — Comprehensive Engineering Backlog & Roadmap (`TODO.md`)

> **Handoff Note for Claude Sonnet / Coding Agents:**
> **Antigravity** acts as the Analyst/Reviewer and places prioritized work into `## Active Queue for Claude (Assigned by Antigravity)` below; **Claude Code** acts as the Executor/Builder (see [CLAUDE.md](./CLAUDE.md)).
> Work through `Active Queue for Claude` first (`[Q-01]` → `[Q-60]`), then continue through **P0 → P5**. Keep all core OS invariants intact (pure-Rust static `x86_64-unknown-linux-musl` for core userspace, direct kernel APIs, PID 1 safety, QEMU-verified tests before pushing).
> **Note on repo hygiene:** Prune merged git worktrees once active branches finish.

---

## Active Queue for Claude (Assigned by Antigravity)

> **Release checkpoints (about 8–10 tickets each).** A new update serial only exists when the image is rebuilt, so the queue is shipped in batches, not per ticket. At a checkpoint Claude stops, runs `cargo test --workspace --target x86_64-unknown-linux-musl`, rebuilds (`EDITION=gui KERNEL_FLAVOR=lts`: `build-initramfs.sh` + `make-bundle.sh`; plus `fetch-kernel.sh` first when a ticket touched it) and reports in chat/commit message. Antigravity then runs `scripts/publish-release.sh` and the NUC pulls it (`moolux update apply --reboot`). Do not publish from Claude.
>
> | Checkpoint | After | Batch | Why here |
> |---|---|---|---|
> | **R1** | `[Q-15]` | `[Q-07]`–`[Q-15]` GUI smoothness (cursor, DnD, 60 FPS, DPMS, Alt+Tab, lock screen) | Biggest felt change; DRM/DPMS tickets (`Q-09`, `Q-12`) need real-hardware proof on the NUC before more is stacked on them. |
> | **R2** | `[Q-26]` | `[Q-16]`–`[Q-26]` NUC drivers/firmware, audio, theme, power button/suspend, file associations, Ventoy, USB net, mDNS | Needs `fetch-kernel.sh` and a bigger initramfs; keep kernel/firmware changes together; suspend (`Q-22`) is the riskiest. |
> | **R3** | `[Q-34]` | `[Q-27]`–`[Q-34]` touchpad, 2-in-1, universal drivers, dual-boot, multi-monitor/OOBE, MTP/LICENSE, multi-tab terminal, tidy GRUB menu | Laptop work; needs the Lenovo Gen 9 2-in-1 for a real test. |
> | **R4** | `[Q-39]` | `[Q-35]`–`[Q-39]` ArtCraft TLS fix, persistent `mmap` + `memcpy` + occlusion culling, micro-animations, rounded corners + cached frosted blur, `Super+Space` launcher, OSD pill & `Super+V` clipboard | Final visual polish & compositor speedups before public release. |
> | **R5** | `[Q-44]` | `[Q-40]`–`[Q-44]` idle inhibit/Caffeine, fractional scaling (`125%`/`150%`/`175%`), `xdg_activation_v1`, interactive drag-box region screenshot, Quick Settings grid & smart window memory/dock pin | Laptop HiDPI & daily-driver Wayland protocol polish. |
> | **R6** | `[Q-49]` | `[Q-45]`–`[Q-49]` intellihide dock + window Exposé, power profiles + `tasks` sparklines/thermal, `edit`/`view`/`files` Quick Look upgrades, hardware media keys, `Super+.` emoji/symbol picker | Power efficiency, built-in app polish & daily workflow speed. |
> | **R7** | `[Q-54]` | `[Q-50]`–`[Q-54]` webcam/USB audio (`uvcvideo`/`snd_usb_audio`), captive portal detection, WireGuard VPN, SFTP drives + Wi-Fi QR share, screen recorder & day/night auto-theme | Video calls, public Wi-Fi, VPN, wireless sharing & recording. |
> | **R8** | `[Q-59]` | `[Q-55]`–`[Q-59]` exFAT/NTFS USB drives, quiet pure-Rust boot splash, `zstd` initramfs compression, daily auto-update notifier & default release channel, laptop disk encryption (`--encrypt`) | Flagship boot feel, universal USB media, self-updating & laptop data security. |
> | **Final** | `[Q-60]` | clean ISOs + bundle + `SHA256SUMS-7.0.0` | Public release. |
>
> Small, safe exception: ship earlier if a security or boot-breaking fix lands.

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

- [ ] **[Q-15] Lock Screen Polish, Standard Global Shortcuts & Graceful Logout Unsaved-Work Check (`moolux-desk`)**
  - In `crates/moolux-desk/src/session.rs`: display a prominent clock & date above the lock/login card, show a `"Caps Lock is ON"` warning badge when Caps Lock (`locked & 2 != 0`) is active, and add a show/hide password toggle button in the password field.
  - Add standard Linux shortcuts: `Ctrl+Alt+T` (launch `desk term`), `Super+E` (launch `desk files`), `Ctrl+Shift+Esc` (launch `desk tasks`) in `server.rs`, plus `Ctrl+H` (toggle hidden files) and `Ctrl+L` (focus editable location/path bar) in `files.rs`.
  - Before logging out, restarting, or shutting down from `desk`, send `xdg_toplevel::close()` to open windows and allow a short grace period / warning if an app (`editor.rs` with `changed == true`) declines immediate close due to unsaved changes.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-16] Expand Intel NUC Gen 10–14 Graphics, WiFi & SOF Audio Firmware (`scripts/fetch-kernel.sh`)**
  - In `scripts/fetch-kernel.sh`: expand `linux-firmware-i915` beyond `kbl_dmc*` to include `icl_dmc*`, `tgl_dmc*`, `adlp_dmc*`, `adls_dmc*`, `dg2_dmc*`, and `mtl_dmc*` (keeping display power states / DPMS wake reliable on Gen 10–14 Intel NUCs).
  - Expand `iwlwifi` firmware patterns to cover **Intel AX210 / AX211** (`ty-a0-gf-a0-*`, `so-a0-gf-a0-*`, `ma-b0-gf-a0-*` including matching `.pnvm` files where present in `linux-firmware-intel`), and include `snd_sof_pci_intel_*` modules in `WANTED` (plus essential Intel SOF firmware if within reasonable LTS initramfs size budget).
  - *Verify:* `KERNEL_FLAVOR=lts ./scripts/fetch-kernel.sh` and check `build/lts/firmware` size & module dependencies.

- [ ] **[Q-17] Always-On Browser Speaker Audio & HDMI/DP Output Selector (`moolux-sound` & `moolux-desk`)**
  - Allow browser audio (Chromium, Chrome, Firefox via `snd-aloop`) and multiple native apps to play to local speakers/HDMI out of the box even when **no** Bluetooth earbuds are paired (run a lightweight pure-Rust audio mixer/loopback bridge to the selected local ALSA PCM output whenever Bluetooth A2DP is not active).
  - Enumerate all non-loopback playback PCMs in `crates/moolux-sound/src/lib.rs` (including Intel HDMI/DisplayPort `pcmC*D3p` / `pcmC*D7p` outputs that have no `Master` hardware mixer), expose an **Output Device** selector in `sound` CLI and **Settings → Sound**, and apply software PCM volume scaling when the active output lacks a hardware volume control.
  - *Verify:* `cargo test -p moolux-sound -p moolux-desk --target x86_64-unknown-linux-musl` and `python3 tests/qemu.py sound`.

- [ ] **[Q-18] Xwayland Bidirectional Clipboard Sync & Dynamic Window Resize (`OnlyOffice` / `VLC` / `tn5250j`) (`moolux-desk`)**
  - In `crates/moolux-desk/src/apps.rs` (`X11` wrapper) and `server/proto.rs`: bridge clipboard text between X11 `CLIPBOARD` inside the per-app Xwayland session and the Wayland session clipboard so `Ctrl+C` / `Ctrl+V` works seamlessly in both directions between Wayland apps (Chromium, Editor, Terminal) and Xwayland apps (`OnlyOffice`, `VLC`, `tn5250j`).
  - Allow Xwayland app windows to resize dynamically with the MooLux window (updating the Xwayland output mode / geometry when maximized or resized rather than staying locked at `1200x700`).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-19] Proportional TTF UI Font Rasterizer & Image Thumbnails in `desk files` (`moolux-desk`)**
  - Integrate a lightweight pure-Rust TTF/OTF rasterizer (`ab_glyph` or `fontdue` with glyph cache) in `crates/moolux-desk/src/canvas.rs` with an embedded clean proportional Sans-Serif UI font for panel, menus, buttons, Settings, and Files (retaining crisp monospace for `term.rs` and `editor.rs`) and proper Unicode symbol coverage (`→`, `•`, `✓`, `…`).
  - Render asynchronous cached PNG/JPEG **image thumbnails** (via `moolux-picture`) in `desk files` icon view so picture folders show real photo previews.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-20] Runtime Theme Engine (Dark / Light / Accent Colors) & Standard `/etc/os-release` (`moolux-desk` & `build-initramfs.sh`)**
  - Extract hardcoded colors in `crates/moolux-desk/src/ui.rs` into a runtime `Theme` palette (`MooLux Dark`, `MooLux Light`, `High Contrast`, plus selectable Accent Colors: Mint, Blue, Purple, Teal, Amber) configurable live in **Settings → Screen / Appearance**.
  - Generate a standard freedesktop `/etc/os-release` file (`NAME="MooLux"`, `ID=moolux`, `VERSION_ID` from `VERSION`, `PRETTY_NAME="MooLux <VERSION>"`) in `scripts/build-initramfs.sh` and update `neofetch` / About page to read it.
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl`.

- [ ] **[Q-21] Browser & Add-on Access to `~/Documents`, `~/Pictures`, `~/Desktop` & `/media` USB Drives (`moolux-desk`)**
  - In `crates/moolux-desk/src/chromium.rs` (and `apps.rs` where isolated): for non-root user sessions, create and bind-mount `~/Documents`, `~/Pictures`, and `~/Desktop` alongside `~/Downloads` inside `/home/user`, and bind-mount `/media` (`MS_BIND | MS_REC` + `MS_SLAVE`) so file upload/open dialogs in Chromium, Chrome, Firefox, VS Code, and OnlyOffice can directly access screenshots, documents, desktop files, and hot-plugged USB drives.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-22] Physical Power Button (`KEY_POWER`), Suspend-to-RAM (`Sleep`) & Hardware Watchdog (`moolux-desk`, `moolux-init`, `fetch-kernel.sh`)**
  - Handle `KEY_POWER` (`code == 116`) cleanly in `crates/moolux-desk/src/server.rs` (open power confirmation / clean suspend or shutdown instead of swallowing it via `EVIOCGRAB`) and add a lightweight ACPI power-button listener in `moolux-init` when running headless/CLI so pressing a PC/laptop power button shuts down cleanly.
  - Add **Suspend / Sleep** (`echo mem > /sys/power/state`, locking the screen first when a password is set) to **Settings → Power**, the Start menu / Top Bar power menu, and a `moolux suspend` CLI subcommand.
  - Add hardware watchdog drivers (`iTCO_wdt`, `sp5100_tco`) to `scripts/fetch-kernel.sh` and pet `/dev/watchdog` (when present) in `moolux-init` so a hung kernel/boot during an A/B trial update automatically resets back to the previous slot.
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl`.

- [ ] **[Q-23] Smart File Associations (`OnlyOffice`, `VLC`, Browsers), `"Open With..."` Menu & `/bin/xdg-open` (`moolux-desk` & `moolux-sh`)**
  - In `crates/moolux-desk/src/files.rs` (`open` & `item_menu`): route `.docx`/`.xlsx`/`.pptx`/`.odt`/`.ods`/`.odp`/`.rtf` to `OnlyOffice` when installed, video files (`.mp4`/`.mkv`/`.webm`/`.avi`/`.mov`) to `VLC` when installed, and `.html`/`.htm`/`.svg`/`.webp` to the installed browser (`Chrome` → `Chromium` → `Firefox` → `browser`), plus add an **"Open With..."** context-menu option listing compatible installed apps.
  - Provide a `/bin/xdg-open` applet/symlink (forwarding URLs and file paths to `desk` IPC when in a desktop session) so terminal commands, `OnlyOffice`, `VS Code`, and `Antigravity` OAuth login links open seamlessly.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-24] Ventoy ISO Boot/Install Compatibility & GRUB Rescue Mode (`moolux.rescue`) (`moolux-os`, `moolux-init`, `make-iso.sh`, `fetch-kernel.sh`)**
  - Add `loop` and `dm_mod` modules to `WANTED` in `scripts/fetch-kernel.sh`, and teach `Payload::find` in `crates/moolux-os/src/slots.rs` to locate `moolux*.iso` inside Ventoy / exFAT / NTFS / FAT32 / ext4 partitions (loop-mounting or reading the ISO image directly) when no raw `"CD001"` block device is present so `moolux install` works out of the box from Ventoy USB sticks.
  - Add a **"MooLux Rescue / Safe Recovery"** GRUB menu entry (`moolux.rescue`) in `scripts/make-iso.sh` and installed `slots::menu` that boots straight into a root recovery console (skipping `desk`, router, and user services) with a concise recovery banner (`moolux fsck`, `moolux rollback`, `moolux restore`, network/firewall reset).
  - *Verify:* `cargo test -p moolux-os --target x86_64-unknown-linux-musl`.

- [ ] **[Q-25] USB-C / USB3 Ethernet Dongles & Phone USB Tethering Drivers (`scripts/fetch-kernel.sh`)**
  - Add USB Ethernet and smartphone USB tethering kernel modules to `WANTED` in `scripts/fetch-kernel.sh`: `r8152`, `r8153_ecm`, `ax88179_178a`, `asix`, `cdc_ether`, `cdc_ncm`, `cdc_eem`, `rndis_host`, `usbnet`, and `ipheth` (and allow hot-plugged `usb*` / `eth*` interfaces to be easily enabled via DHCP in `netctl` / Settings → Network).
  - *Verify:* `KERNEL_FLAVOR=lts ./scripts/fetch-kernel.sh`.

- [ ] **[Q-26] System-Wide mDNS (`.local`) Hostname Responder & Name Resolution (`moolux-net`)**
  - Add lightweight pure-Rust multicast DNS (`224.0.0.251:5353`) support in `moolux-net`: announce `<hostname>.local` on active LAN/WiFi interfaces and resolve `*.local` names in MooLux networking tools / local DNS stub so machines on the LAN can reach `moolux.local` (and MooLux can reach `nas.local`, `printer.local`, etc.) without manual IP lookup.
  - *Verify:* `cargo test -p moolux-net --target x86_64-unknown-linux-musl`.

- [ ] **[Q-27] Fix Laptop I2C Precision Touchpad Detection & Multi-Touch Gestures (`moolux-desk`)**
  - Fix `is_touch()` in `crates/moolux-desk/src/input.rs` (line 84): only treat devices with `INPUT_PROP_DIRECT` (bit 1) — or `EV_ABS` without `INPUT_PROP_POINTER` (bit 0) and without `BTN_TOOL_FINGER` — as direct touchscreens; classify `INPUT_PROP_POINTER` + `EV_ABS`/`BTN_TOUCH` devices (such as modern laptop I2C precision touchpads) as **Touchpads** emitting relative pointer deltas (`dx`/`dy`) instead of absolute screen jumps.
  - Implement multi-touch touchpad ergonomics (`ABS_MT_SLOT` / `BTN_TOOL_DOUBLETAP` + **Settings → Screen / Input** toggles): 1-finger tap-to-click, 2-finger tap right-click, smooth 2-finger vertical/horizontal scrolling, natural scrolling toggle, pointer speed/acceleration, and disable-while-typing (DWT) palm rejection.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl` (with unit tests for touchscreen vs. I2C precision touchpad `input_event` streams).

- [ ] **[Q-28] 2-in-1 Convertible Laptop Support: Tablet Mode (`SW_TABLET_MODE`), Screen Rotation, Stylus Pen & Lid Switch (`moolux-desk` & `fetch-kernel.sh`)**
  - Add laptop/convertible platform, stylus, and accelerometer modules to `WANTED` in `scripts/fetch-kernel.sh`: `ideapad_laptop`, `thinkpad_acpi`, `lenovo_ymc`, `asus_nb_wmi`, `dell_laptop`, `hp_wmi`, `intel_hid`, `soc_button_array`, `wacom`, `hid_sensor_hub`, `hid_sensor_accel_3d`, `intel_ish_ipc`, and `amd_sfh`.
  - Support screen rotation (`0°`, `90°`, `180°`, `270°` manual selector in Settings + optional accelerometer auto-rotate in tablet mode) in `crates/moolux-desk/src/output.rs` and `server.rs` with matching touch/stylus coordinate transformation.
  - Handle `EV_SW` `SW_TABLET_MODE` (auto-enable tablet-friendly mode & on-screen keyboard readiness when folded 360°), `SW_LID` (lock screen + suspend-to-RAM when laptop lid closes; auto-suspend on critical battery <5%), and active stylus (`BTN_TOOL_PEN` / `BTN_STYLUS` with touch palm rejection while pen is in proximity).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-29] Universal PC & Laptop Driver Matrix: AMD `amdgpu`, Intel `xe`, Laptop PCIe WiFi (MediaTek/Qualcomm/Realtek/WiFi 7) & SD Card Readers (`scripts/fetch-kernel.sh`)**
  - Expand `WANTED` and firmware extraction in `scripts/fetch-kernel.sh` so MooLux boots cleanly across general consumer laptops and desktops:
    - **GPUs:** `amdgpu` (with essential `linux-firmware-amdgpu` display/GMC/PSP blobs within a tracked LTS size budget) and Intel `xe` (Core Ultra / Lunar Lake).
    - **Laptop PCIe WiFi:** MediaTek (`mt7921e`, `mt7921u`, `mt7925e`), Qualcomm (`ath10k_pci`, `ath11k_pci`, `ath12k`), Realtek PCIe (`rtw89_8852ae`, `rtw89_8852be`, `rtw89_8852ce`, `rtw88_8821ce`, `rtw88_8822ce`), and Intel WiFi 7 (`BE200` / `iwlmld`) + matching firmware slices.
    - **SD / microSD Card Readers:** `mmc_block`, `sdhci_pci`, `sdhci_acpi`, `rtsx_pci`, `rtsx_pci_sdmmc`, `rtsx_usb`, `rtsx_usb_sdmmc`.
  - *Verify:* `KERNEL_FLAVOR=lts ./scripts/fetch-kernel.sh` and verify module dependency resolution and initramfs size.

- [ ] **[Q-30] Safe Dual-Boot Installer ("Install Alongside Windows / Existing OS") (`moolux-os` & `moolux-desk`)**
  - Extend `moolux install` (`crates/moolux-os/src/install.rs`) and the desktop Guided Installer (`crates/moolux-desk/src/installer.rs`) with an **"Install to Free Space / Selected Partition (Keep Existing OS)"** mode alongside full-disk erase:
    - Reuse an existing EFI System Partition safely (installing MooLux GRUB under `EFI/moolux/grubx64.efi` without overwriting `EFI/Microsoft/Boot/bootmgfw.efi`), create MooLux boot/data partitions in unallocated GPT space (or use user-selected target partitions), and auto-add a **"Windows Boot Manager"** chainload entry to `grub.cfg` when `EFI/Microsoft/Boot/bootmgfw.efi` is detected.
  - *Verify:* `cargo test -p moolux-os -p moolux-desk --target x86_64-unknown-linux-musl` and QEMU GPT dual-boot layout test.

- [ ] **[Q-31] Multi-Monitor (Extend / Mirror), First-Boot Welcome Wizard (OOBE) & Bahasa Indonesia / English UI (`moolux-desk`)**
  - Extend `crates/moolux-desk/src/output.rs` and `server.rs` to detect multiple connected DRM outputs (laptop internal panel + external HDMI/USB-C DP), hotplug events, and **Mirror** / **Extend** display layouts configurable in Settings → Screen.
  - Add a friendly **First-Boot Welcome Wizard** (`desk welcome`, shown once on first live/installed boot) guiding everyday users through **Language (Bahasa Indonesia / English)**, Keyboard layout, WiFi, Desktop Layout (Classic Cinnamon vs. Modern GNOME), Theme (Dark/Light), and *"Try MooLux"* vs. *"Install MooLux"*, backed by a lightweight `i18n` string table (`lang=id|en`).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-32] Android USB MTP File Transfer in `desk files`, `LICENSE` Compliance & Public Landing `README.md`**
  - Add pure-Rust USB **MTP** device access (via `/dev/bus/usb/*` libusb-free USB bulk ioctls) so connected Android phones appear in the `desk files` sidebar for browsing, copying, and importing photos/files.
  - Add root `LICENSE` + `THIRD_PARTY_LICENSES.md` (documenting MooLux userspace license alongside GPLv2 Linux kernel, GPLv3 GRUB, and redistributable firmware notices) and reorganize `README.md` into a clean public landing page (splitting deep technical manuals into `docs/`).
  - *Verify:* `cargo test --workspace --target x86_64-unknown-linux-musl`.

- [ ] **[Q-33] Linux Mint-Style Multi-Tab Terminal (`Ctrl+Shift+T`, `[+]` Tab Bar, Context Menu, Find & Zoom) (`moolux-desk`)**
  - Refactor `crates/moolux-desk/src/term.rs` from a single PTY into `tabs: Vec<Tab>` + `active: usize`, and extend `trait App` in `crates/moolux-desk/src/app.rs` with `fn fds(&self) -> Vec<RawFd> { self.fd().into_iter().collect() }` (polling all returned FDs in `app::run` with `O_NONBLOCK` on PTY masters) so background tabs continuously drain output, answer terminal queries, track unread activity/bell dots, and close individually when their shell exits (closing the window only when the last tab exits).
  - Render a slim Linux Mint / MATE-style top tab bar (`TAB_H = 28`, matching `files.rs` `ui::ACCENT` active tab styling) with dynamic OSC/cwd tab titles, per-tab `[×]` close button (plus middle-click on tab to close), and an always-accessible **`[+]` New Tab** button so mouse users can add a tab even when only 1 tab is open; propagate `TIOCSWINSZ` across all tabs on window resize (`h - TAB_H`).
  - Add full Linux Mint Terminal shortcuts & mouse ergonomics:
    - **`Ctrl+Shift+T`**: Open new tab inheriting the active tab's current working directory (`/proc/<child_pid>/cwd`, fallback `$HOME`).
    - **`Ctrl+Shift+W`**: Close active tab; **`Ctrl+Shift+N`**: Open new `desk term` window in active tab's `cwd`.
    - **`Ctrl+PageDown` / `Ctrl+Tab`** (next tab), **`Ctrl+PageUp` / `Ctrl+Shift+Tab`** (previous tab), and **`Alt+1`..`Alt+9`** (jump directly to tab 1..9).
    - **Right-click context menu** (`Copy`, `Paste`, `New Tab`, `New Window`, `Find...`, `Clear Scrollback`) + **Middle-click paste** (`App::middle`), **`Ctrl+Shift+F`** inline scrollback search bar, and **`Ctrl++`/`Ctrl+-`/`Ctrl+0`** (plus `Ctrl+Scroll`) font zoom.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl` (including unit tests for tab lifecycle, cwd inheritance helper, and scrollback search).

- [ ] **[Q-34] Tidy GRUB Boot Menu: No More "slot a / slot b" (`moolux-os` `slots::menu`, `scripts/make-iso.sh`)**
  - In `crates/moolux-os/src/slots.rs` (`menu()`): the top-level menu shows only **`MooLux OS`** (default: the confirmed slot, or the slot on trial), **`MooLux OS (previous version)`** (the other slot, only if its `vmlinuz` exists on the boot partition; keep `fallback=` numbering working), and **`Advanced options`** as a `submenu` holding: safe graphics (`nomodeset`), ignore persistent disk (`moolux.nopersist`), text console, rescue (`moolux.rescue`, from `[Q-24]`), and the explicit `slot a` / `slot b` entries. Use the same wording and entry set in `scripts/make-iso.sh`'s live menu (no `slot` there).
  - Keep `moolux.slot=` and `moolux.wait=` on every kernel line (`booted_slot()` and `confirm` depend on them); `set timeout=2`, `set default=0`, serial/graphics setup and the trial logic (`try_slot`, `save_env`, `fallback`) must not change. Update the unit test `menu_has_a_picture_on_bios_and_a_safe_graphics_entry` and add one for the submenu and the missing-other-slot case.
  - Installed systems get the new menu on their next `moolux install`; for already installed ones add `moolux update` support to rewrite `grub/grub.cfg` after a successful `confirm` when its content differs (write to a temp file on the boot partition, `sync`, then rename).
  - *Verify:* `cargo test -p moolux-os --target x86_64-unknown-linux-musl` and a QEMU boot/trial/rollback run (`python3 tests/qemu.py`).

- [ ] **[Q-35] Fix ArtCraft Launcher HTTPS/TLS (`ca-certificates`) in Debian Add-on Chroot (`moolux-desk`)**
  - In `crates/moolux-desk/src/apps.rs`: include `"ca-certificates"` in `artcraft`'s `packages` list (and ensure `ca-certificates` is present in the shared Debian add-on base or bind-mount `/etc/ssl/certs` alongside `/etc/resolv.conf` in `apps.rs:666`) so ArtCraft Launcher's HTTPS checks to GitHub for `PdfCraft`, `GridCraft`, etc. succeed instead of stalling on `CHECKING...`.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-36] Compositor Speed & Low-CPU Engine: Persistent `mmap`, Row `memcpy`, Occlusion Culling & 60Hz Frame Pacing (`moolux-desk`)**
  - In `crates/moolux-desk/src/output.rs`: keep each `Screen`'s dumb buffer persistently mapped (instead of calling `map_dumb_buffer` ioctl + `mmap`/`munmap` on every frame in `present()`), and replace the per-pixel `to_le_bytes()` copy loop with a fast row `memcpy` slice copy when `scale == 1` and `warm.is_none()`.
  - In `crates/moolux-desk/src/server.rs` and `server/proto.rs`: skip compositing the wallpaper and fully occluded windows behind an opaque maximized window (occlusion culling), coalesce pending relative pointer (`EV_REL`) events per poll tick before redrawing, and pace `wl_surface::frame` callbacks to the display refresh cadence (~60Hz) so Chromium/VS Code/Firefox do not waste CPU rendering invisible excess frames.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-37] Event-Driven Micro-Animations, Smooth Pixel Scrolling & Instant Launch Feedback (`moolux-desk`)**
  - Add lightweight, event-driven ease-out animations (120–150 ms, zero CPU when idle) in `crates/moolux-desk/src/server.rs` for opening/closing the Start menu / App Grid, panel popups (WiFi/Volume/Notifications), window minimize/restore, and workspace switching (`Super+Ctrl+Left/Right`).
  - Upgrade scrolling in `files.rs`, `editor.rs`, `settings.rs`, and `store.rs` to smooth pixel-level inertial steps (compatible with hi-res wheel & 2-finger touchpad scrolling from `[Q-14]`/`[Q-27]`).
  - Show immediate (<50 ms) launch feedback (pulsing dock/taskbar indicator or busy cursor state cleared when the new toplevel maps) when launching heavy add-ons like Chromium, Firefox, VS Code, OnlyOffice, or ArtCraft.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-38] Modern Visual Polish: Rounded Window Corners, 1px Active Border & Cached Fast Box-Blur Frosted Glass (`moolux-desk`)**
  - Add rounded top window corners (`radius = 8px`), a subtle 1px highlight border around the active window, and deeper active vs. softer inactive drop shadows in `crates/moolux-desk/src/server.rs` (using `Canvas::round` / `Canvas::shadow` in `canvas.rs`).
  - Implement a fast 2-pass separable box blur helper in `crates/moolux-desk/src/canvas.rs` and cache the blurred wallpaper backdrop for the panel, floating dock, Start menu/App Grid, and lock screen (`session.rs`) so frosted glass looks crisp with near-zero per-frame CPU cost.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-39] Quick Launcher (`Super+Space`), Floating OSD Pill & `Super+V` Clipboard History Popup (`moolux-desk`)**
  - Add a centered Spotlight/COSMIC-style **Quick Launcher / Command Palette** (`Super+Space` / `Alt+Space`) in `crates/moolux-desk/src/server/` supporting instant fuzzy app search, inline math (`= 25000*12`), recent files, and quick system actions (`lock`, `sleep`, `reboot`, `poweroff`).
  - Render a clean floating **OSD Pill** (bottom-center, auto-dismiss after ~1.2 s) when Volume, Mute, Brightness, or Caps Lock changes.
  - Bind **`Super+V`** to open a floating **Clipboard History Popup** backed by `crates/moolux-desk/src/server/cliphist.rs` so clicking or pressing Enter on an entry immediately re-copies/pastes it.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-40] Wayland Idle Inhibit (`zwp_idle_inhibit_manager_v1`) & Keep-Awake (Caffeine) Toggle (`moolux-desk`)**
  - Implement `zwp_idle_inhibit_manager_v1` / `zwp_idle_inhibitor_v1` in `crates/moolux-desk/src/server/proto.rs` and `server.rs` so video players (Chromium, Firefox, VLC) and presentations automatically prevent idle screen lock and DPMS monitor blanking while an inhibitor is active on a visible surface.
  - Add a manual **Keep Awake (Caffeine)** toggle in the panel / Quick Settings so users can hold the screen awake on demand.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-41] Fractional Scaling (`125%` / `150%` / `175%`) & `wp_fractional_scale_manager_v1` (`moolux-desk`)**
  - Extend `crates/moolux-desk/src/output.rs`, `settings.rs`, and `server/proto.rs` beyond integer `1x`/`2x` scaling to support **`125%`, `150%`, and `175%`** display scaling (ideal for 13"–14" laptops such as Lenovo Gen 9 2-in-1 with 1920×1200 / 2.2K / 2.8K panels) and advertise `wp_fractional_scale_manager_v1` + `wp_viewporter` so Chromium, Firefox, VS Code, and native MooLux apps render sharply at fractional scales.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-42] Wayland Window Activation (`xdg_activation_v1`) for Seamless Link & App Focus (`moolux-desk`)**
  - Implement `xdg_activation_v1` in `crates/moolux-desk/src/server/proto.rs` and `server.rs` so clicking a link in Terminal, VS Code, or Antigravity (or invoking an already-open single-instance app like Chromium/Firefox) raises and focuses the target window automatically instead of leaving it hidden behind the active window.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-43] Interactive Region Screenshot (`Shift+PrintScreen` Drag-Box, Crosshair & Instant Clipboard Copy) (`moolux-desk`)**
  - Upgrade `Shift+PrintScreen` in `crates/moolux-desk/src/server.rs` and `screenshot.rs` to enter an interactive dimmed-screen capture overlay with crosshair cursor, drag-box selection, live `W×H` dimension badge, `Esc` to cancel, and instant save + `image/png` clipboard copy on mouse release.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-44] Unified Quick Settings Panel Grid, Smart Window Placement/Memory & Pin/Reorder Dock Icons (`moolux-desk`)**
  - Combine quick toggles (Wi-Fi, Bluetooth, Night Light, Dark/Light theme, Keep Awake, Do Not Disturb) plus Volume and Brightness sliders into a single clean **Quick Settings** popup in the panel (`server.rs` / `panel.rs`).
  - Add **Smart Window Placement** (cascade offset so newly opened windows do not stack directly on top of each other) and remember last window sizes for native apps (`desk term`, `desk files`, `desk edit`) in `~/.desk.conf`.
  - Allow right-clicking Dock/Taskbar app icons to **Pin to Dock / Unpin** and drag-to-reorder pinned favorites in `modern` and `classic` layouts.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-45] Intellihide / Auto-Hide Floating Dock & Window Exposé Overview (`Super+Tab` / Hot Corner) (`moolux-desk`)**
  - Add an **Intellihide / Auto-Hide Dock** option in Settings → Screen (`dock_hide=never|intellihide|always`) for `modern` layout in `crates/moolux-desk/src/server/shell.rs` and `server.rs` so the dock smoothly hides when overlapped by a maximized/active window and reveals when the pointer hits the bottom screen edge.
  - Add a **Window Exposé / Overview** mode (`Super+Tab` or top-left hot corner) rendering live scaled thumbnails of all open windows on the current workspace in a clean grid (click to focus, `[×]` to close, `Esc` to dismiss).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-46] Power Profiles (`Power Saver` / `Balanced` / `Performance`) & Live Sparklines/Thermal Monitor in `desk tasks` (`moolux-desk`)**
  - Read and switch Linux power profiles via `/sys/firmware/acpi/platform_profile` and `/sys/devices/system/cpu/cpufreq/policy*/energy_performance_preference` (fallback cleanly when unsupported), exposing **Power Saver / Balanced / Performance** in Quick Settings and Settings → Power.
  - Enhance `crates/moolux-desk/src/tasks.rs` with lightweight real-time sparkline graphs for CPU%, RAM%, Network RX/TX throughput, and CPU package temperature (`/sys/class/thermal/thermal_zone*` / `hwmon`).
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-47] Built-in Daily App Upgrades: `desk edit` Tabs & Syntax Highlighting, `desk view` WebP/GIF/Rotate & `desk files` Quick Look (`moolux-desk`)**
  - In `crates/moolux-desk/src/editor.rs`: add multi-tab editing (`Ctrl+T` / `Ctrl+W`), toggleable line numbers gutter, and lightweight keyword/comment/string syntax highlighting for `.rs`, `.sh`, `.py`, `.json`, `.toml`, `.yaml`, `.md`, and `.conf`.
  - In `crates/moolux-desk/src/viewer.rs` (and `moolux-picture`): add WebP and GIF decoding support alongside PNG/JPEG, 90° clockwise/counter-clockwise rotation, Fit-to-Window / 1:1 zoom toggle, and image resolution/size overlay.
  - In `crates/moolux-desk/src/files.rs`: add macOS-style **Quick Look** (`Spacebar` on selected image, text file, or PDF opens an instant centered preview popup; press `Space` or `Esc` to close).
  - *Verify:* `cargo test -p moolux-desk -p moolux-picture --target x86_64-unknown-linux-musl`.

- [ ] **[Q-48] Hardware Media Keys (`Play`/`Pause`/`Next`/`Prev`) & Optional Desktop Sound Effects (`moolux-desk` & `moolux-sound`)**
  - Handle keyboard and Bluetooth headset media keys (`KEY_PLAYPAUSE`, `KEY_NEXTSONG`, `KEY_PREVIOUSSONG`, `KEY_STOPCD`) in `crates/moolux-desk/src/server.rs` to control active `desk play` playback (and forward to focused media windows).
  - Add optional subtle synthesized UI sound feedback (notification ping, USB device plug-in/unplug chime, volume tick) toggleable in Settings → Sound (`sounds=on|off`).
  - *Verify:* `cargo test -p moolux-desk -p moolux-sound --target x86_64-unknown-linux-musl`.

- [ ] **[Q-49] Emoji & Technical Symbol Picker (`Super+.`) (`moolux-desk`)**
  - Add a lightweight floating searchable picker triggered by `Super+.` (`crates/moolux-desk/src/server/`) containing common symbols (`✓`, `×`, `→`, `←`, `•`, `°`, `±`, `≈`, `€`, `£`, `¥`) and popular emoji categories; selecting an item inserts/copies it immediately into the focused window.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-50] Webcam & USB Audio/Mic Readiness for Video Calls (`uvcvideo`, `snd_usb_audio` & `/dev/video*` in Browser) (`fetch-kernel.sh` & `moolux-desk`)**
  - Add `uvcvideo`, `videobuf2_v4l2`, `videobuf2_vmalloc`, and `snd_usb_audio` kernel modules to `WANTED` in `scripts/fetch-kernel.sh`.
  - Bind-mount `/dev/video*` (when present) into the browser sandbox (`crates/moolux-desk/src/chromium.rs` and `apps.rs` for Firefox) with appropriate group/device permissions so Google Meet, Zoom Web, and Teams work out of the box on laptops and USB webcams/headsets.
  - *Verify:* `KERNEL_FLAVOR=lts ./scripts/fetch-kernel.sh` and `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-51] Public Wi-Fi Captive Portal Detection & Auto-Login Prompt (`moolux-wifi` & `moolux-desk`)**
  - After obtaining a DHCP lease on Wi-Fi, perform a lightweight non-blocking HTTP connectivity probe (`http://nmcheck.gnome.org/check_network_status.txt` or configurable probe URL, following zero redirects); if an HTTP `3xx` redirect or captive portal page is detected, notify the desktop (`desk` notification **"Sign in to Wi-Fi network"**) whose click action opens the portal URL directly in the default browser.
  - *Verify:* `cargo test -p moolux-wifi -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-52] Built-in WireGuard VPN Support (Kernel Module, Netlink Config & Quick Settings Toggle) (`fetch-kernel.sh`, `moolux-net` & `moolux-desk`)**
  - Add `wireguard` kernel module to `WANTED` in `scripts/fetch-kernel.sh`.
  - Add pure-Rust WireGuard Netlink management (`wg up|down|status`) in `crates/moolux-net` reading standard `.conf` profiles stored in `/etc/wireguard/`, and expose **Import `.conf`** + **VPN On/Off** toggle in Settings → Network and the Quick Settings panel.
  - *Verify:* `cargo test -p moolux-net -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-53] Network Drives (`sftp://`) & Local Wi-Fi QR File Share in `desk files` (`moolux-desk`)**
  - Add **"Connect to Server" (`sftp://user@host[:port]/path`)** in the `desk files` sidebar (`crates/moolux-desk/src/files.rs`) reusing MooLux's pure-Rust SFTP client protocol to browse, download, upload, and bookmark remote Linux/NAS/NUC folders.
  - Add a right-click context menu action **"Share on Wi-Fi (QR Code)"** in `desk files` that starts an ephemeral local LAN HTTP server for the selected file/folder (with a random one-time path token) and renders a scannable pure-Rust QR code popup so phones (Android/iOS) can download files wirelessly.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-54] Lightweight Screen Recorder (`Ctrl+Alt+Shift+R`) & Auto Day/Night Theme + Night Light Schedule (`moolux-desk`)**
  - Add a lightweight built-in screen recorder (`Ctrl+Alt+Shift+R` to start/stop, saving into `~/Videos/recording-YYYYMMDD-HHMMSS.avi` or `.webm`/MJPEG with a blinking red recording dot + elapsed timer in the panel) directly from the compositor framebuffer.
  - Add configurable **Auto-Schedule** in Settings → Screen for both Night Light (custom start/end hours) and automatic **Light (day) ↔ Dark (night)** theme switching.
  - *Verify:* `cargo test -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-55] Universal USB & External Drive Support: `exFAT` and `NTFS` (`exfat` & `ntfs3`) (`fetch-kernel.sh` & `moolux-desk`)**
  - Add `exfat` and `ntfs3` kernel modules to `WANTED` in `scripts/fetch-kernel.sh`.
  - Extend USB auto-mount in `crates/moolux-desk/src/media.rs` (and `moolux-os/src/disk.rs`) to recognize and safely mount `exfat` and `ntfs3` volumes alongside `vfat`/`ext4` with proper UTF-8 filename handling and user ownership options so Windows/Mac flash drives, SD cards, and external HDDs work out of the box in `desk files`.
  - *Verify:* `KERNEL_FLAVOR=lts ./scripts/fetch-kernel.sh` and `cargo test -p moolux-desk -p moolux-os --target x86_64-unknown-linux-musl`.

- [ ] **[Q-56] Quiet Boot & Pure-Rust Framebuffer Boot Splash (`moolux-init`, `slots.rs` & `make-iso.sh`)**
  - Add `quiet loglevel=3` to default normal boot entries in `crates/moolux-os/src/slots.rs` and `scripts/make-iso.sh` (keeping full verbose kernel logs on `Advanced options` / `Rescue` / `text console` entries).
  - Draw a clean, minimalist pure-Rust **MooLux** boot splash (centered logo + subtle progress indicator directly on `/dev/fb0`) early in `crates/moolux-init/src/main.rs` during GUI boot until `desk` takes over DRM, gracefully no-oping on serial/headless boots.
  - *Verify:* `cargo test -p moolux-init -p moolux-os --target x86_64-unknown-linux-musl` and QEMU boot check.

- [ ] **[Q-57] Faster Boot & Smaller Images via `zstd` Initramfs Compression (`scripts/build-initramfs.sh`)**
  - Verify whether the Alpine `linux-lts` / `linux-virt` kernels support `CONFIG_RD_ZSTD=y`; if supported, switch `scripts/build-initramfs.sh` from `gzip -9` to `zstd` (falling back to `gzip -9` if `zstd` is unavailable or unsupported by the kernel) to shrink initramfs size by ~15–25% and speed up boot decompression by 3–4×.
  - *Verify:* QEMU boot test (`python3 tests/qemu.py`) confirming the compressed initramfs boots cleanly.

- [ ] **[Q-58] Default Official Update Channel & Background Auto-Update Notifier (`build-initramfs.sh`, `moolux-os` & `moolux-desk`)**
  - Pre-configure `/etc/update.conf` in release images to `source=https://github.com/moodjair/moolux/releases/download/latest` (editable anytime via `moolux update source ...` or Settings → Update).
  - Add a lightweight daily background update check (in `desk` or `svcd`, respecting offline state and zero-traffic when `source=off`) that posts a non-intrusive desktop notification **"MooLux Update Available"** with one-click navigation to Settings → Update.
  - *Verify:* `cargo test -p moolux-os -p moolux-desk --target x86_64-unknown-linux-musl`.

- [ ] **[Q-59] Optional Personal Data Disk Encryption for Laptops (`moolux install --encrypt` / `dm-crypt`) (`moolux-os`, `moolux-init` & `fetch-kernel.sh`)**
  - Add `dm_crypt`, `aes_generic`, `aesni_intel`, `xts`, and `sha256_generic` modules to `WANTED` in `scripts/fetch-kernel.sh` and support an opt-in **"Encrypt personal data"** mode in `moolux install --encrypt` (and Guided Installer) that encrypts `MOOPERSIST` (`dm-crypt` / LUKS2-compatible or pure-Rust Argon2id + AES-XTS keyslot) and prompts cleanly for the unlock passphrase during early boot in `moolux-init`.
  - *Verify:* `cargo test -p moolux-os -p moolux-init --target x86_64-unknown-linux-musl` and QEMU encrypted boot test.

- [ ] **[Q-60] Rebuild Clean MooLux 7.0 ISOs & Signed Update Bundle**
  - Once `[Q-01]`–`[Q-59]` are merged, rebuild all four `7.0.0` ISOs (`cli`/`gui` × `virt`/`lts`) and `build/moolux-7.0.0.bundle` without `/etc/ssh/authorized_keys` and refresh `build/SHA256SUMS-7.0.0`.

---

## Release Milestones (Execution Cut-Line)

Do not block early public releases on long-horizon items. Ship iteratively:

| Milestone | Scope (Must-Have) | Goal |
|---|---|---|
| **`v0.9.0-beta.1`** *(Public Preview)* | All **P0** security/correctness fixes (`sae.rs`, `crypt.rs`, `/bin/sound`, `.unwrap()` audit, TLS strategy), `LICENSE` + GPL compliance, `kernel.lock` + expanded LTS drivers, GRUB Rescue mode, `/etc/os-release`, concise `README.md` + screenshots, GitHub Releases (`ISO` + `.qcow2` + `SHA256SUMS.sig`), Ventoy & ≥2 physical PC tests. | Safe, legal, verifiable public beta ready for early adopters & hardware feedback. |
| **`v1.0.0`** *(First Stable)* | Runtime Theme engine + Wallpaper + TTF/HiDPI fonts + Multi-monitor + Audio mixer + Touchpad/USB automount + Video-call media readiness, Power management (suspend/backlight/watchdog), Signed remote `moolux pkg` v2 repo, Decoupled Debian base runtime, IPv6 + WireGuard, Headless provisioning, OOBE wizard, CI push checks + size guard + `cargo-fuzz` + `ARCHITECTURE.md` refresh. | Polished daily-driver desktop, server, and router OS ready for broad announcement (`r/linux`, HN, DistroWatch). |
| **`v1.1+` / Post-v1.0** | GPU/DMABUF compositing, LUKS2 `/data` encryption, rootless/seccomp `box` + OCI pull, UKI/Shim Secure Boot, custom hardened kernel option, Android MTP, dual-boot installer, `aarch64` (ARM64) port. | Advanced security, hardware acceleration, and ecosystem expansion. |

---

## P0 — Security, Cryptography & Correctness (Fix First)

### 0. Stop Auto-Bundling Host SSH Public Keys into Release Images (`scripts/build-initramfs.sh`)
- **Context:** `scripts/build-initramfs.sh` (lines 200–210) automatically bundles `$HOME/.ssh/*.pub` from the build host into `/etc/ssh/authorized_keys` whenever `AUTHORIZED_KEYS` is unset. Because `sshd` runs by default and `moolux install` (`keep_settings()` in `crates/moolux-os/src/install.rs`) copies `/etc/ssh` onto installed disks with port `22/tcp` open, distributing ISOs/bundles built this way leaves the builder's personal `ssh-ed25519` public key (and email comment) as an unintended `root` SSH backdoor on every user's machine. (Keep `/usr/lib/moolux/update.pub` intact — that Ed25519 public key is only for verifying signed updates and `pkg-index`.)
- **Tasks:**
  - [x] Make SSH key bundling **strictly opt-in** in `scripts/build-initramfs.sh`: only copy keys into `/etc/ssh/authorized_keys` when `AUTHORIZED_KEYS=/path/to/file` (or `AUTHORIZED_KEYS=host` for local dev convenience) is explicitly specified; default builds (`make-iso.sh`, `make-bundle.sh`) must produce images with **no** `/etc/ssh/authorized_keys` (note: `tests/` already generate ephemeral keys via `ssh-keygen` and do not depend on host `$HOME/.ssh/*.pub`).
  - [x] Add a build/release guard in `scripts/make-iso.sh` and `scripts/make-bundle.sh` (unless `ALLOW_BUNDLED_SSH_KEYS=1` is set) that fails or warns loudly if `build/rootfs/etc/ssh/authorized_keys` is present.
  - [ ] Rebuild clean `moolux-7.0.0*.iso` and `moolux-7.0.0.bundle` artifacts and refresh `build/SHA256SUMS-7.0.0` before publishing or sharing externally.

### 1. Replace / Audit Unaudited TLS Crypto Provider (`rustls-rustcrypto`)
- **Context:** `rustls-rustcrypto = "0.0.2-alpha"` is currently used in `crates/moolux-fetch` (HTTPS for `curl`, `wget`, `moolux pkg`, `moolux update`) and `crates/moolux-wifi` (EAP-TTLS). It is an unaudited alpha crate.
- **Tasks:**
  - [ ] Evaluate replacing `rustls-rustcrypto` with an audited `rustls` crypto provider compatible with static `x86_64-unknown-linux-musl` builds (e.g. `ring` or `aws-lc-rs` via musl C cross-toolchain, or pure-Rust audited alternative when available).
  - [ ] If C-backed crypto (`ring`/`aws-lc-rs`) is rejected on pure-Rust grounds, explicitly document the threat model in `README.md` / `ARCHITECTURE.md` and ensure **every** security-sensitive download (`pkg`, `update`, `addons`, `box pull`) relies on pinned Ed25519 signatures / SHA-256 hashes rather than TLS alone.

### 2. Fix Timing Side-Channel in WPA3 SAE (`crates/moolux-wifi/src/sae.rs`)
- **Context:** In `password_element()`, although `MIN_ROUNDS = 40` keeps the loop running for ≥40 iterations, `if found.is_none() && value[..] < p[..]` skips elliptic curve decompression (`AffinePoint::from_encoded_point`) on all iterations *after* a valid point is found — leaking the matching iteration via timing (Dragonblood-class side-channel).
- **Tasks:**
  - [ ] Refactor `password_element()` to perform constant-iteration candidate evaluation (execute the curve check even after `found` is set, and select the first valid point in constant time using `subtle` / conditional selection).
  - [ ] Consider implementing **SAE Hash-to-Element (H2E)** (RFC 9380 / IEEE 802.11-2020) so MooLux works with WPA3-only APs that disable hunting-and-pecking.
  - [ ] Add unit tests verifying H2E and hunting-and-pecking test vectors.

### 3. Hardening Fixes in Backup Crypto & Build Permissions
- **Tasks:**
  - [ ] **`crates/moolux-os/src/crypt.rs`**:
    - Loop `libc::getrandom` on `EINTR` and short reads (match the pattern already used in `crates/moolux-web/src/session.rs`).
    - Zeroize Argon2id derived key bytes on drop (use `zeroize` crate or explicit volatile zeroing).
  - [ ] **`scripts/build-initramfs.sh`**:
    - Add missing `chmod 0755 "$ROOTFS_DIR/bin/sound"` (currently inherits host umask, producing `0775` group-writable binary in initramfs).
  - [ ] **`crates/moolux-init/src/main.rs` (line 449)**:
    - Spawn `/bin/bt daemon` via `oom_score(&mut command("/bin/bt"), OOM_HELPER)` instead of raw `Command::new("/bin/bt")` so `bt daemon` does not inherit PID 1's `oom_score_adj = -1000`.
  - [ ] **`scripts/push-update.sh`**:
    - Derive the bundle and initramfs filename from `EDITION` (`gui` vs `cli`) and `KERNEL_FLAVOR` (`lts` vs `virt` `-vm`) instead of hardcoding `moolux-$(cat VERSION).bundle` and `build/lts/initramfs-gui.cpio.gz`.
  - [ ] **`tests/qemu.py` (`sound`, line 1245)**:
    - Increase `bt audio-test /tmp/buds.sbc 5` duration (e.g. to `7`–`8` seconds) so preceding serial commands do not consume ~4.74s of the 5s window and cause `the rest of the file came out of the speakers` (`seconds: 5.74` > `5.5`) to flake.
  - [ ] **Audit `.unwrap()` / `.expect()` in production daemon code:**
    - Release builds use `panic = "abort"`. Audit non-test `.unwrap()` calls across `moolux-sshd` (152), `moolux-os` (160), `moolux-bt` (120), `moolux-desk` (219), `moolux-web` (70), and `moolux-sh` (278), converting fallible runtime paths to explicit error handling.

### 4. Fuzzing & Security Testing Harness
- **Context:** MooLux implements many network/binary protocol parsers from scratch (RFB/VNC, IPP/CUPS, HTTP, Bluetooth L2CAP/AVDTP/SBC/ATT, WPA/EAP/SAE, SFTP, tar/zip, shell parser).
- **Tasks:**
  - [ ] Add `fuzz/` workspace (`cargo-fuzz` / libFuzzer targets) for:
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
  - [ ] Rewrite `ARCHITECTURE.md` to document the actual system:
    - Two editions (`MooLux CLI` vs `MooLux` GUI) and strict boundary between **Core OS (100% pure-Rust static musl)** and **Optional Add-ons (Debian overlay / Servo / Alpine runtime)**.
    - Full crate dependency map (all 18 crates).
    - **GUI & Theme Architecture** (compositor, IPC protocol, theming/token system, font & scaling pipeline, rendering backend).
    - **App & Package Architecture** (3-tier model: native static `pkg`, sandboxed desktop runtimes, OCI containers).
    - **Kernel, Driver, Firmware & A/B Update Architecture** (including watchdog & rollback contract).
  - [ ] Refresh `AGENTS.md` and bump `VERSION` / release tagging scheme cleanly.

### 2. Workspace Consolidation & CI Automation
- **Tasks:**
  - [ ] Centralize shared crate versions under `[workspace.dependencies]` in root `Cargo.toml` (eliminate duplicate major versions like `sha2 0.10` + `0.11`).
  - [ ] Evaluate `rsa 0.9` in `moolux-os` (`RUSTSEC-2023-0071`; document verification-only usage or track upgrade).
  - [ ] Split monolithic source files (>2,000 LOC) into cohesive submodules when touching them:
    - `crates/moolux-sh/src/applets/awk.rs` (3,392 LOC)
    - `crates/moolux-sh/src/shell.rs` (3,179 LOC)
    - `crates/moolux-desk/src/server.rs` (2,676 LOC)
    - `crates/moolux-desk/src/files.rs` (2,113 LOC)
  - [ ] Enable lightweight **automatic CI on push / PR** in `.github/workflows/ci.yml` (fast job: `cargo clippy`, `cargo test --workspace --target x86_64-unknown-linux-musl`, `cargo-deny` for license & RUSTSEC advisory checks), keeping heavy full QEMU/ISO runs as `workflow_dispatch` or nightly.
  - [ ] Add a **Binary & ISO Size Budget Guard** in CI (fail or warn if initramfs/ISO regresses significantly beyond the ~39 MB CLI / ~66 MB GUI footprint) and generate a release **SBOM** (`CycloneDX` / `SPDX`).

---

## P2 — GUI Experience, Design System & Theming (`moolux-desk`)

> **Goal:** Evolve MooLux Desktop from a functional minimalist Wayland shell into a cohesive, crisp, modern daily-driver desktop — while staying fast, lightweight, and pure-Rust.

### 1. Runtime Theme Engine & Design Tokens
- **Current gap:** `crates/moolux-desk/src/ui.rs` hardcodes `Mint-Y-Darker` hex constants (`BACK`, `FIELD`, `ACCENT`, etc.) and `settings.rs` only offers 5 flat background colors.
- **Tasks:**
  - [ ] Create `crates/moolux-desk/src/theme.rs` with a structured `Theme` / `Palette` + `Metrics` (spacing, corner radius, border width, titlebar height, font sizes, shadow/elevation tokens).
  - [ ] Ship built-in presets: **MooLux Dark** (default), **MooLux Light**, **Nord / Slate**, and **High Contrast** (accessibility), plus customizable **Accent Color**.
  - [ ] Persist user theme in `~/.config/moolux/theme.conf` (with system default in `/etc/desk.conf`), and support **live reload** via compositor IPC so panel, settings, files, editor, terminal, and store update immediately without restarting `desk`.
  - [ ] **Desktop Layout Mode Switcher (`layout=classic|modern` in `~/.desk.conf` & `/etc/desk.conf`, live-switchable in Settings):**
    - **Classic (Cinnamon) Mode** *(default)*: Bottom panel, 2-column bottom-left Start menu, horizontal window task list, and desktop icons.
    - **Modern (GNOME / COSMIC) Mode**: Slim Top Bar (`Activities / Apps` on left, **centered Clock & Calendar + Notifications**, WiFi/BT/Sound/Battery status on right), **Centered Floating Bottom Dock** (pinned favorites + running apps with active dots), and **Fullscreen App Grid (`Super` key)** with centered search box and large icon grid — delivering a GNOME/COSMIC experience inside the single 9.2 MB static pure-Rust `moolux-desk` binary without external `udev`/`dbus`/`logind`/`Mesa` bloat.
  - [ ] **Wallpaper Image Support (PNG/JPEG) + Default MooLux 7.0 Wallpaper:** Decode and scale PNG/JPEG images to screen resolution via `moolux-picture` (fill/fit/center modes, cached in `server.rs` `State`), ship a crisp built-in MooLux 7.0 default wallpaper alongside the 5 solid colors in `settings.rs`, and add **"Set as Background"** in Settings file picker as well as right-click context menu in `desk files` (`files.rs`) and `desk view` (`viewer.rs`).
  - [ ] Expose Theme + Accent + Layout + Wallpaper controls in **Settings → Appearance** (split out from `Screen` as `settings.rs` grows).

### 2. Typography, HiDPI & Rendering Performance
- **Current gap:** Fixed single-size monospace bitmap font (`noto-sans-mono-bitmap`, `Size16`, limited Unicode) and CPU-only DRM `DumbBuffer` blitting.
- **Tasks:**
  - [ ] Introduce a proportional UI font + monospace terminal/editor font rendered from embedded TTF/OTF via pure-Rust rasterizer (e.g., `fontdue` or `ab_glyph` + glyph LRU cache) so UI text scales crisply at 100% / 125% / 150% / 200% HiDPI and supports broader Unicode (box drawing, symbols, optional fallback font path in `/data/fonts` for CJK/emoji).
  - [ ] Support **multi-monitor** in `output.rs` and `server.rs`: detect multiple DRM connectors/CRTCs, hotplug events (HDMI/DP/USB-C), extend/mirror layout, per-monitor resolution & scale, and primary display selection in Settings.
  - [ ] Investigate **GPU-accelerated compositing** (optional path when DRM render node + GBM/EGL or Vulkan/wgpu is available, with automatic fallback to `DumbBuffer` software rendering for VM/headless/legacy GPUs) and Wayland `linux-dmabuf` zero-copy buffer sharing for smooth Chromium/video playback.

### 3. Desktop Ergonomics & Shell Polish
- **Tasks:**
  - [ ] **Window management:** Edge snapping / half-screen & quarter-screen tiling (`Super+Left/Right/Up/Down`), visual `Alt+Tab` switcher overlay with window list/previews, minimize/maximize animations or crisp state transitions.
  - [ ] **Notification Center:** Toast popups with action buttons, notification history drawer in panel, and Do Not Disturb toggle (unifying `warnings.rs` health alerts, battery, USB mount, update available, backup status).
  - [ ] **Icon system (`ui.rs` & `server/menu.rs`):** Lightweight vector/pixel icon set for panel, launcher categories, file types, and status indicators (WiFi signal bars, battery percentage/charging, volume level, Bluetooth state, keyboard layout). Add distinct, recognizable icons for every Software add-on (`vscode`, `onlyoffice`, `antigravity`, `artcraft`, `chrome`, `chromium`, `firefox`, `vlc`, `remmina`, `tn5250j` — fixing `server/menu.rs:88` where `vscode`, `onlyoffice`, `artcraft`, and `antigravity` currently fall back to generic `"edit"`), plus crisp scaling at 20px (menu), 32–40px (panel/dock/desktop), and 64px (App Grid).
  - [ ] **File Manager (`files.rs`) & Removable Media upgrades:** Trash / Recycle Bin (`~/.local/share/Trash`), image thumbnails via `moolux-picture`, archive extract/compress context menu, **USB/SD automount** (exFAT/NTFS3/FAT32/ext4 with proper user ownership, toast notification, and safe-eject in sidebar), **Android MTP** file transfer support, and MIME file associations (`Open With...`).
  - [ ] **Touchpad & Pointer Ergonomics (`input.rs` + Settings → Input):** Tap-to-click, natural scrolling, two-finger scroll & right-click, palm rejection, and mouse/touchpad speed & acceleration controls.
  - [ ] **Video Calls & Browser Media Readiness:** Clean `/dev/video*` webcam permissions, microphone routing (including Bluetooth HFP), and **Wayland screen sharing** (`wlr-screencopy` / minimal `xdg-desktop-portal` bridge) so Google Meet, Zoom, and Discord work smoothly in Chromium/Chrome.
  - [ ] **Desktop Accessibility (A11y):** Full keyboard navigation (`Tab`/`Shift+Tab`/`Enter`/`Space`/arrows) across all native `moolux-desk` apps & menus, independent **Large Text** toggle, and **Reduced Motion** option.
  - [ ] **Audio Mixing & Routing (`moolux-sound`):** Add a lightweight pure-Rust audio mixer/routing daemon (so multiple apps can play audio simultaneously without exclusive ALSA locking) with per-app volume and seamless output switching (Speakers / HDMI / USB DAC / Bluetooth A2DP + HFP mic). Ensure browser audio (Chromium, Chrome, Firefox) routes to local HDA/speaker output out of the box even when no Bluetooth headset is paired (extending the `snd-aloop` bridge or software mixer daemon so multiple apps + browser can play to speakers simultaneously).
  - [ ] **Polished Utilities:** Interactive region screenshot tool (`PrintScreen` / `Super+Shift+S` → save/copy to clipboard), Lock screen with clock + media/battery status, System Monitor GUI app (CPU/RAM/disk/network graphs + process kill).

---

## P3 — Core Linux OS Fundamentals (Server, Router & Desktop)

### 1. Hardware, Power Management & Laptop Essentials
- **Tasks:**
  - [ ] **Power management:** Suspend-to-RAM (`echo mem > /sys/power/state`), lid-switch handling (`/proc/acpi/button/lid`), idle auto-suspend policy, and lock-before-suspend.
  - [ ] **Display brightness:** Backlight control via `/sys/class/backlight/*` (keyboard brightness keys + panel slider + Settings → Power).
  - [ ] **Battery & Thermal:** Accurate multi-battery reporting, low-battery warning & safe auto-suspend/poweroff threshold, CPU governor / power profiles (`powersave` / `schedutil` / `performance` via `/sys/devices/system/cpu/cpu*/cpufreq`).
  - [ ] **Hardware Watchdog:** Open & pet `/dev/watchdog` during boot/runtime (when driver present) so A/B updates auto-reboot and roll back even if a new kernel/init hangs completely.
  - [ ] **GRUB Rescue / Recovery Mode (`moolux.rescue`):** Add a dedicated safe-mode boot entry that skips `desk`/router/user services and opens a guided recovery shell (`fsck` on `/data`, reset broken network/firewall/desk configs, restore encrypted backup from USB, or force A/B slot rollback).

### 2. Storage & Security at Rest
- **Tasks:**
  - [ ] **Encrypted `/data` partition (LUKS2 / `dm-crypt`):** Add optional disk encryption during `moolux install` with passphrase unlock prompt in `moolux-init` (console + graphical splash for GUI edition).
  - [ ] **Container Isolation (`moolux-box`):**
    - Add optional rootless / user-namespace mapping (`CLONE_NEWUSER`), private network namespace (`CLONE_NEWNET` + `veth` + NAT), read-only rootfs mode, and baseline seccomp profile so `box` becomes a real security boundary.
  - [ ] **Multi-user & Permissions Hygiene:**
    - Complete `/etc/group` + `groupadd`/`usermod`/`groups` support in `moolux-users` and `moolux-sh`.
    - Clean `sudo` rule granularity (timeout cache, optional per-command policy, audit logging).
  - [ ] **Centralized Log Rotation:** Add size- and age-based rotation + compression for `/var/log/*` inside `svcd` (prevent disk exhaustion on small SSDs/USB sticks).

### 3. Modern Linux Networking
- **Tasks:**
  - [ ] **IPv6 Support:** SLAAC / DHCPv6 client in `moolux-net`, `inet` family nftables rules in `firewall.rs` and `nft.rs`, dual-stack DNS forwarder, and dual-stack LAN router mode.
  - [ ] **WireGuard VPN:** Ship `wireguard.ko` module + pure-Rust Generic Netlink configuration (`wg` CLI in `moolux-net`) + VPN profile management in Settings & MooLux Web.
  - [ ] **Advanced Router / Server L2-L3:** VLANs (802.1Q), Linux bridges, PPPoE WAN client, DNS-over-HTTPS / DNS-over-TLS upstream option for `dnsfwd.rs`, and DHCPv4 lease persistence across reboot.
  - [ ] **System-wide mDNS (`.local`)** & **WiFi Captive Portal Detection** (probe endpoint on WiFi join and prompt to open browser).

### 4. Coreutils, Shell & Diagnostics Completeness
- **Tasks:**
  - [ ] Complete GNU/POSIX compatibility gap remediation driven by `tests/gnu_gaps.py` (coreutils flags, exit codes, UTF-8 handling, `sed`/`awk`/`grep`/`find`/`sort`/`tar` edge cases).
  - [ ] Add user-level timers/cron (non-root scheduled tasks), `moolux diag` (bundles sanitized hardware, dmesg, network, storage, service logs for bug reports), and expand built-in `man` pages.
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
  - [ ] **Server/Dev Containers (`moolux-box`):** Add OCI Registry pull (`box pull ghcr.io/...` / Docker Hub v2 manifest + layer unpacking) and simple declarative multi-container startup (`box compose` / service integration).

### 3. Kernel Upgrade Pipeline & Bare-Metal Hardware Readiness
- **Current gap:** `scripts/fetch-kernel.sh` floats on Alpine `latest-stable` without lockfile pinning, lacks major GPU/WiFi/crypto/VPN drivers, and has not been validated on physical `x86_64` machines.
- **Tasks:**
  - [ ] **Reproducible Kernel Pinning & Bump Workflow:**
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
  - [ ] Add an explicit root `LICENSE` file for MooLux userspace (e.g., MIT / Apache-2.0 or GPLv3).
  - [ ] Add `THIRD_PARTY_LICENSES.md` / `NOTICE` documenting licenses for bundled Linux kernel (GPLv2), GRUB (GPLv3), Alpine `linux-firmware-*`, embedded fonts, and Rust crate dependencies.
  - [ ] Ensure every public ISO release includes GPL-compliant corresponding source references (exact pinned kernel/GRUB package versions + upstream source URLs or mirrored source tarballs).

### 2. Release Pipeline, Trust Chain & VM/Cloud Images
- **Tasks:**
  - [ ] Create `.github/workflows/release.yml` triggered on version tags (`v*`) to build and publish official release artifacts on GitHub Releases:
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
  - [ ] **Standard `/etc/os-release`:** Populate freedesktop-compliant `/etc/os-release` (`NAME`, `PRETTY_NAME`, `ID=moolux`, `VERSION_ID`, `HOME_URL`, `DOCUMENTATION_URL`, `BUG_REPORT_URL`).
  - [ ] **First-Boot Welcome Wizard (OOBE):** On first live/installed desktop boot, guide new users through keyboard layout, WiFi, account creation, timezone, and "Install to Disk" vs "Try Live".
  - [ ] **Installer Safety & Clarity:** Show clear disk/partition preview before erasing any drive (highlighting existing OS partitions to prevent accidental data loss), and evaluate future dual-boot / custom-partition support.
  - [ ] **Release Cadence & `CHANGELOG.md`:** Move past static `0.8.0` to disciplined SemVer releases (`v0.9.0-beta.1` → `v1.0.0`) with user-facing release notes, breaking changes, and known limitations.
  - [ ] **Open-Source Governance Files:** Add `SECURITY.md` (vulnerability disclosure policy), `CONTRIBUTING.md`, and `.github/ISSUE_TEMPLATE/` (Bug Report requesting `moolux diag` output, and Hardware Compatibility Report).
  - [ ] **Pre-Launch Verification Gate:** Before public announcement (HN / `r/linux` / DistroWatch), verify boot + install + networking + rollback across ≥3 physical `x86_64` machines and major hypervisors (QEMU, VirtualBox, VMware, Proxmox), and publish an honest breakdown of beta limits and Core Pure-Rust vs Add-on boundaries.

---

## Post-v1.0 / Future Architecture

- [ ] **ARM64 (`aarch64-unknown-linux-musl`) Readiness:** Keep focus on `x86_64` through v1.0, while keeping architecture-specific code (seccomp BPF syscall/audit tables in `moolux-su`, GRUB EFI target, kernel fetch scripts) cleanly isolated behind `#[cfg(target_arch = "...")]` boundaries so future `aarch64` support (Raspberry Pi, ARM mini-routers, Apple Silicon VMs, cloud ARM servers) is straightforward.
