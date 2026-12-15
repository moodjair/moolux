# Changelog

All notable changes to **MooLux OS** are documented in this file.

## [7.0.0] — MooLux OS (Desktop & CLI/Router)

### Added
- **Pure-Rust Wayland Desktop (`moolux-desk`):** DRM/KMS compositor, Classic (Cinnamon-like) & Modern (GNOME/COSMIC-like) layouts, hardware cursor plane, double-buffered page flip, DPMS power saving, File Manager, Multi-tab Terminal, Text Editor, Image Viewer, Settings, Software Store, and VNC remote screen.
- **Hardware & Laptop Support:** Master Alpine LTS driver & firmware matrix (Intel/AMD GPU, Intel/MediaTek/Qualcomm/Realtek Wi-Fi, SOF audio), `moolux suspend`, `moolux power`, `moolux battery limit`, `moolux kbd-backlight`, `KEY_POWER` & `SW_LID` handlers, and `/dev/watchdog` supervision in PID 1.
- **Networking & Storage:** System-wide mDNS (`.local`), WireGuard VPN (`netctl wg up|down|status|export-qr`), captive portal detection, Wake-on-LAN (`netctl wol`), 1-click firewall profiles (`home`/`public`), `exFAT`/`NTFS` external drive mount & `eject`, `moolux mount-smb`, pure-Rust USB MTP (`moolux mtp`), and two-way LAN HTTP/QR file share (`moolux share`).
- **Installer, OTA & Diagnostics:** `--alongside` GPT dual-boot installer, `--encrypt` `dm-crypt` AES-XTS `/data`, `zstd`-compressed initramfs, tidy GRUB menu with Rescue mode & Ventoy lookup, `moolux doctor`, `moolux sensors`, `moolux metrics`, `moolux bench`, `moolux print`, `moolux web`, and 100+ pure-Rust shell applets in `moolux-sh`.
- **First-boot Welcome wizard & i18n:** `desk welcome` (language ID/EN, keyboard, WiFi, layout, theme, Try or Install), shown once per user, with a `lang=id|en` string table in `moolux-desk`.
- **Daily update notifier:** the desktop runs `moolux update check --cache` daily and shows a "MooLux Update Available" notification and corner notice that opens Settings → Update.
- **NUC field-test fixes:** `/home` leads to `/data/home`; root's `~/Downloads` leads to where the browser saves; ArtCraft-installed programs show in the Start Menu of a root session and in Files' Open With; `nobody` is no longer a login account.
- **Panel clock tools & 3-finger swipe:** countdown timer and stopwatch in the clock popup; a three-finger swipe on the touchpad switches workspaces.
- **Files split view & properties:** `F3` dual pane with `F6` copy/move between panes, `Alt+Enter` Properties with item count, Copy Path, Make Executable, and used-space bars for drives.
- **Files safety & workflow:** Replace/Skip/Keep-both on name conflicts, undo/redo of rename, move and trash, batch rename (F2), archive listing in Quick Look, Recent place.
- **Hardware polish:** battery charge limit toggle and rfkill status in Settings → Power, Home/Public firewall preset in Settings → Network, camera/microphone-in-use indicator.
- **Startup apps & guest session:** Settings → Startup, and a password-less ephemeral guest at the login screen.
- **Laptop keys:** mic-mute key with LED, keyboard backlight keys and Settings buttons, Num Lock/mic/keyboard-light OSD, Files "Receive over Wi-Fi".
- **SMB & VPN QR:** `smb://` addresses in Files, QR export button for WireGuard profiles.
- **Custom shortcuts & recorder sound:** Settings → Shortcuts; screen recordings can include the microphone (AVI with a PCM stream).
- **Field-test fixes:** window sizes remembered by every resizable program and the GTK file chooser, seven-bar login clock, better Light theme contrast.
- **Web Apps manager:** `desk webapp`, Settings → Web Apps, Start Menu entries run as `chromium --app`.

## [0.8.0] — MooLux CLI (Server & Router Foundation)

### Added
- Pure-Rust PID 1 (`/init`), POSIX shell (`moolux-sh`) with `nano`/`vi`/`mc`/`top`, `sshd`/`ssh`/`scp`/`sftp`, `svcd` service supervisor, `box` containers, DHCP client/server, DNS forwarder, nftables NAT router, and A/B boot slots.
