# Changelog

All notable changes to **MooLux OS** are documented in this file.

## [Unreleased]

## [7.2.0] - 2027-01-02

### Highlights
- **Share your screen in a video call** from Chromium: choose *Entire Screen*, then answer MooLux's own question. A red notice ends it at any time, and a locked screen is never shown. Single windows and the computer's sound cannot be shared yet.
- **Windows move:** they grow in when opened, go into their button when minimized, glide when maximized or snapped, and workspaces slide. Settings → Appearance turns it off.
- **New themes:** Nord, Slate and Kopi, on a Settings page of their own (Appearance) with a small picture of each.
- **Share on Wi-Fi** has its own window with the QR code. The address now holds a secret, files sent from a phone never replace one that is there, and large files no longer fill the memory.
- **Go back to the version before** from Settings → Update.

### Added
- `ps --sort`, `-o`, `-p`, `-u`, `-C` and the `%CPU` column; `umask`, `ulimit`, `times`, and `type`, `command` and `hash` as bash has them; process substitution `<(command)` and `>(command)`.
- `sysctl`, `useradd`, `userdel`, `chpasswd`, `mkswap`, `swapon`, `swapoff`, `cal`, `ethtool`, `fdisk -l`, `blockdev`, `losetup -a`; names from other systems that MooLux does not have (`iptables`, `mkfs`, `iw`, `crontab`) say what to use instead.
- `printf` with every number format, and many common options of `kill`, `tr`, `xargs`, `chmod`, `chown`, `free`, `cut`, `realpath`, `file`, `ls`, `uniq`, `basename` and `tar`.
- `moolux status` shows the version in the other slot.

### Fixed
- **Wi-Fi:** an access point that lets the computer in but carries nothing is left after 45 seconds instead of three minutes, and another one of the same network is tried first.
- `moolux rollback` during a trial went to the new version instead of the one before; a version that failed its trial is no longer taken without `--force`.
- A command longer than the terminal is wide no longer repeats the prompt at every key.
- Labels on coloured buttons are readable with every theme and accent.
- Empty card reader slots no longer raise "the system disk reported errors".
- Two quick `netctl dhcp renew` no longer leave two processes renewing the same address.
- `tar` refuses `--transform`, `--mode` and `--exclude-vcs` instead of ignoring them.

### Changed
- The desktop toolkit is its own crate (`moolux-ui`); the compositor, Files and the shell are split into smaller files.

### Added
- Graphics programs (ArtCraft, PDFCraft, Chromium) are told which graphics card to draw on (`linux-dmabuf` version 4), so they no longer fall back to drawing with the processor.
- `moolux update apply` no longer holds the whole download in memory: it goes to a file on the data disk (the checksum is counted as it arrives) and is read from there, so a 150 MiB update needs about half the memory; without a data disk, or when it is full, it is held in memory as before.
- Google Chrome and Chromium draw and decode video on the graphics card (Mesa drivers and VA-API are in the Chromium add-on again; they had been left out to save a quarter of the size, which made the browser fall back to the processor). The add-on is about 80 MB larger to download (306 MB).
- Touch screens: more than one finger reaches programs that ask for touches (zoom with two fingers in Chrome and PDF viewers); the first finger still moves the pointer.
- Windows are told when they are the active one (`xdg_toplevel` state `activated`), so GTK dialogs (Chrome's Save As, Firefox) are no longer drawn washed out as if in the background.
- Panel popups (Quick Settings, calendar, volume, network, notifications) fade in like the start menu; `animations=off` in `~/.desk.conf` turns it off.
- The start menu fades in smoothly (`animations=off` in `~/.desk.conf` turns it off).
- Resizing a window asks the program for a new size once per frame instead of for every pointer movement, and no longer fills the desktop log.
- Heat protection: when the processor stays very hot, its speed is lowered by itself and restored once it is cool (`thermal-guard=off` in `/etc/health.conf` turns it off).
- Settings → Appearance: the accent colour can follow the wallpaper.
- The computer no longer waits for the network while starting: an unplugged cable or Wi-Fi that is not joined yet cost several seconds each.
- Memory tuning at boot: multi-generation LRU and huge pages only on request.
- The drawing code is built for speed: blending about 10x, shadows 3x and blur 1.6x faster, for about 1 MB more image.
- Text editor: word wrap, replace (Ctrl+H), go to line (Ctrl+G; find-next moved to F3), auto-indent, line count and unsaved mark in the status bar.
- Touch screens: programs that listen for touches (Chromium and others) get the finger itself (`wl_touch`), so drawing and signing work; a stylus is no longer read as a swipe.
- Chrome and Chromium: the Save and Open dialogs show the user’s own home, follow the light or dark theme, and remember their size.
- `box pull` takes images from Docker Hub and other registries, not only the Alpine base.
- `print scanners` and `print scan FILE.jpg|.pdf` read network scanners (eSCL/AirScan).
- Every parser of network, Bluetooth and Wi-Fi input is fed damaged packets in its tests.
- Pin programs to the taskbar, reorder and unpin them, and put shortcuts on the desktop (right-click).
- Taller classic taskbar with the MooLux mark on the menu button; Lock, Log out, Restart and Power off have their own shapes and colours and are named on hover; add-on programs may use the graphics card.
- The initramfs can be built reproducibly (`SOURCE_DATE_EPOCH`); a weekly dependency audit runs on GitHub.
- Crash records in `/var/log/crash/`, included by `moolux diag`.
- **Changed:** `/metrics` answers only the machine itself; put an address in `/etc/metrics.listen` to monitor from elsewhere.
- Real encryption (Argon2id, ChaCha20-Poly1305) for the browser's password vault and sync bundle, which are not offered in the interface yet.
- Certificates of your own in `/etc/ssl/local/` are trusted by downloads and Wi-Fi.
- `moolux pkg search` and `pkg upgrade`; the programs of `moolux pkg` can be installed and removed from MooLux Web, also on a server without a desktop.
- **Folder install with updates:** `moolux frugal setup` puts the system in a folder of another Linux's ext4 partition with two slots, trial boot and rollback.
- **Setup without a screen:** `moolux-init.conf` on a FAT stick, the ESP or a CD gives a new machine its name, SSH keys, network, Wi-Fi, firewall and time zone at first boot.
- **Updates:** a broken download goes on where it stopped, also after a restart; images can trust the next update key beside the present one (`EXTRA_UPDATE_PUBKEYS`).
- **Less memory on installed systems:** drivers and firmware are used from the data disk (about 80 MiB less on the desktop).
- **Browser:** `!g`, `!gh`, `!yt`, `!w`, `!id` searches; view page source; save a picture of the page; import bookmarks from Downloads.
- **WPA3 hash-to-element (H2E):** `wifi` now joins access points that accept only H2E, and uses it wherever it is offered.
- **`sort`, `head`, `tail`, `seq`** follow GNU more closely: version, human-size and month order, several keys, `head -n -N`, `tail -c +N`, `seq -w` and decimals.
- `du` rewritten with GNU's options (`-b -c -S -x -L -B --si --exclude --time --inodes --files0-from` and more).
- **Browser:** tab search from the address bar, and a QR code of the page to open it on a phone; `netctl qr TEXT`.

### Fixed
- **Installer: no Windows warning** for a disk whose Windows partitions were not mounted (the normal case). The file system is now read from the partition.
- **Mouse in virtual machines:** an absolute mouse (VMware, QEMU) was taken for a touchscreen.
- **Security: `tar -x` could write outside the destination** through a symlink in the archive. It now refuses.
- `tar` hard links are found under the destination, so installing the browser bundle works again.
- **QR for phone (WireGuard):** long profiles produced codes no phone could read; the code is now black on white in every terminal.

## [7.1.0] - 2026-12-16

### Added
- **IPv6 in the network tools:** `ping -6` (ICMPv6), `nslookup` asks for A and AAAA (`-type=`, optional server), `nc -6`, and `telnet`/`http` take IPv6 addresses (`[::1]:80`).
- **`sudo` log:** `/var/log/sudo.log` records each `sudo` and `su`, also the refused ones.
- **Groups:** `groupadd`, `groupdel`, `gpasswd`, `usermod -aG`; members get the group's rights at their next login (console, SSH, `su`, desktop, services).
- **init:** dead programs in a process group of their own are collected now (they stayed zombies before).
- **DHCP renewal:** leases are renewed (T1), rebound (T2) and taken again when lost, instead of being asked for once.
- **DHCPv6:** `netctl dhcp6 [-S] [IF]`.
- **`box --net private`:** a network of its own per container (veth pair, 10.77.0.0/16, NAT); `ip link add ... type veth`, `ip link del` and `netctl boxnat` for it.
- **`box`:** a seccomp filter for every container (`--no-seccomp` to turn it off), `--read-only`, `--tmpfs`, `--net none`.
- **Battery:** a warning when it runs low, sleep or shut down when nearly empty, and sleep when left alone on the battery (Settings → Battery).
- **Log rotation:** `svcd` compresses every `/var/log/*.log` over 1 MiB into `NAME.log.1.gz` (4 copies, deleted after 30 days).
- `moolux diag`: one text file for a bug report, with MAC and public IP addresses, passwords, Wi-Fi names and the computer's name removed.
- `kernel.lock` pins the Alpine kernel and firmware; `scripts/bump-kernel.sh` moves it after the tests.
- `.github/workflows/release.yml` (draft releases from tags), `fast.yml` (unit tests, clippy, cargo-deny), SBOM and size-budget scripts.

### Fixed
- `awk` did not start on a small machine (it asked for a 256 MiB stack and said "Resource temporarily unavailable").
- `nc -l` started without a terminal closed the connection at once, so a client that quit on that lost what it was sending (the TCP `nc` test failed because of it).
- A huge `{1..99999999999}` in the shell no longer fills the memory.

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
