# MooLux OS

Minimalist `x86_64` Linux operating system / network appliance with a **100% pure-Rust userspace** built from scratch.

> **Current Status:** MooLux (the version is in the `VERSION` file) comes as a text-only CLI edition and a graphical edition, plain "MooLux". The CLI edition works as a small server (service manager, containers, logs, time sync) and NAT router with DHCP and DNS, persistent storage, bootable BIOS/UEFI ISO, key-only SSH by default, POSIX-style shell with core commands, Linux-style networking tools, and `nano` / `mc` / `top` work-alikes, plus `sshd` and an `ssh` client. All userspace is static `musl` Rust and boot-tested in QEMU. See [ARCHITECTURE.md](./ARCHITECTURE.md) for the design and [AGENTS.md](./AGENTS.md) / [CLAUDE.md](./CLAUDE.md) for AI assistant handoff instructions.

---

## Vision & Goals

MooLux OS pairs a minimal mainline Linux kernel (`bzImage`) with a static, pure-Rust userspace (`initramfs.cpio.gz`).

- **Pure-Rust Userspace:** No BusyBox, no GNU Coreutils, no glibc, no systemd, no `iproute2` or `iptables` C binaries. Every userspace component—from PID 1 (`/init`) to networking, service supervision, interactive shell, and network services—is written in Rust and statically compiled against `x86_64-unknown-linux-musl`.
- **Two-File Boot Architecture:** Only `bzImage` (Linux kernel) and `initramfs.cpio.gz` (compressed rootfs containing Rust binaries) are needed to boot in QEMU or on bare-metal `x86_64` hardware via GRUB/Limine/Syslinux.
- **Direct Kernel Interfaces:** Userspace talks directly to the Linux kernel via syscalls (`mount`, `reboot`, `sethostname`, `ioctl`, `/proc/sys/*`) and Netlink (`rtnetlink`, `nfnetlink`/nftables) instead of spawning external C CLI tools.
- **Fast Iteration:** Boot and test changes in seconds using `qemu-system-x86_64` without disk images.

---

## Shell and core commands

Interactive shells have an Ubuntu-like coloured prompt and the aliases `ll`, `la`, `..` (`/etc/profile`; your own go in `/root/.shrc`). Login shells (console and SSH) show `/etc/motd` with the address, storage state and common commands.

`/bin/sh` is a POSIX-style shell written for this project: pipelines, redirections, here-documents, `&&`/`||`, `$VAR`/`${VAR:-x}`, `$(...)`, `$((...))`, globs, `if`/`for`/`while`/`case`, functions, aliases, background jobs, scripts and `Ctrl+C`.

Core commands (`ls`, `cp`, `find`, `grep`, `sed`, `sort`, `ps`, `kill`, `mount`, ...) are applets inside the same binary, linked into `/bin`. Run `help` for the list. They cover the common options, not the full GNU set.

---

## Tests

```bash
./tests/run.sh               # unit tests, build, host terminal tests, QEMU boot tests
python3 tests/qemu.py basic  # one QEMU group only
```

GitHub Actions can run the same script on demand (Actions tab → CI → Run workflow); it does not run on push.

---

## Desktop test
`python3 tests/desktop.py` boots the GUI edition in QEMU and drives it with keyboard and mouse (needs `EDITION=gui KERNEL_FLAVOR=lts ./scripts/make-iso.sh`; the browser steps need `build/moolux-browser.tar.gz`). `python3 tests/chromium.py` does the same for the Chromium and Google Chrome add-ons (needs `scripts/build-chromium.sh`; Chrome is downloaded from Google inside the VM). `DESK_SHOTS=DIR` keeps screenshots.

## Console login

The console is open until a password is set with `passwd`; after that it asks for it. `passwd -d` removes it again. A forgotten password can be bypassed with the `moolux.nopersist` boot option.

---

## SSH and passwords

There is no default password and no built-in SSH key. The console is open until you set a password with `passwd`; do that first, then SSH accepts it. Or add your public key to `/etc/ssh/authorized_keys` (or `~/.ssh/authorized_keys`). A developer can bake a key into their own image with `AUTHORIZED_KEYS=host` or `AUTHORIZED_KEYS=/path/to/file`.

## Booting on real hardware

```bash
KERNEL_FLAVOR=lts ./scripts/fetch-kernel.sh   # kernel with PC network and disk drivers
KERNEL_FLAVOR=lts ./scripts/make-iso.sh       # build/moolux-cli-0.8.0.iso (BIOS + UEFI)
sudo dd if=build/moolux-cli-0.8.0.iso of=/dev/sdX bs=4M oflag=sync   # this ERASES /dev/sdX
```

Needs `grub-pc-bin`, `grub-efi-amd64-bin`, `xorriso` and `mtools` on the build host. Secure Boot must be off. Only `eth0` is configured by DHCP at boot; use `netctl set-dhcp ethN` for another port. The ISO is tested in QEMU (BIOS and UEFI, USB, NVMe, SATA, Intel NICs), not yet on physical hardware. Network cards that need firmware files may not work.

Graphics: `i915` (Intel) and `nouveau` (NVIDIA, shipped without firmware files) set the screen's own resolution; other cards draw into the picture the bootloader set up (on BIOS 1024x768). If the screen stays black after the menu, choose **safe graphics** (the `nomodeset` boot option).

The **desktop edition** on the `lts` kernel also carries the newer drivers with their firmware: AMD (`amdgpu`) and recent Intel (`i915`, `xe`) graphics, Intel/MediaTek/Qualcomm/Realtek PCIe WiFi (AX210, BE200, MT7921/7925, QCA6174, WCN6855/7850, RTL8852xE), Intel SOF sound and laptop platform drivers. The text-only edition leaves these out so that it still starts in little memory (its image stays near 40 MB; the desktop's is about 145 MB). Both have USB Ethernet and phone tethering, SD card readers, disk encryption and WireGuard modules. None of the new drivers has been tried on the hardware itself yet.

---

## Drivers and memory

Only the drivers for hardware that is present are loaded, at boot and when something is
plugged in later (`modprobe --watch`). The kernel asks `modprobe` for the rest (file
systems, firewall, encryption) when first used. Module files stay compressed in RAM. A
module that nothing asks for can be named in `/etc/modules`. In a 1 GiB VM an idle system
uses about 160 MiB with the `lts` kernel.

**Low memory.** Swap is compressed RAM (zram, zstd or lz4) by default: half the memory, at
most 8 GB, so a program that grows too big slows the machine down instead of getting
something killed. `moolux swap` shows it (with the compression ratio); `moolux swap zram
25%|2G|off` changes it and `moolux swap file 2G` / `moolux swap file off` adds or removes a
swap file on the persistent disk (`/data/swapfile`, used after zram). Settings live in
`/etc/moolux/swap.conf`. If memory still runs out, the kernel spares init, `sshd`, `svcd`
and the desktop, so the machine stays reachable over SSH.

## Webcam

Webcam USB (UVC) didukung driver `uvcvideo`. Chromium, Google Chrome dan program di Software mendapat akses ke `/dev/video*` saat dijalankan.

### Video calls, sound and sharing (Chromium and Google Chrome)

What was checked on the Intel NUC with Chromium (2026-12-20; the NUC has no webcam):

- **Sound.** A page's sound goes through the loopback card to our mixer (`sound daemon`) and shows there as the stream "Browser" (`sound streams`), so it mixes with everything else and follows the chosen output, Bluetooth earbuds included. The microphone is listed too (`audioinput`). If a call is silent: `sound streams` (is "Browser" there and not muted?), `sound output` (the right device?), `bt status` for earbuds. If `/run/bluetooth.bridge` is missing, the browser falls back to the card you chose, directly (ALSA `dmix`): that works, but the browser and our own sound then compete for the card instead of being mixed.
- **Delay.** A call adds about 0.5 to 0.8 s of sound delay at the moment (browser buffer, bridge and mixer queue). That is fine for listening and for meetings where people take turns; it is noticeable in a conversation that overlaps. It is a known limit, not a fault of your machine.
- **Camera.** A USB webcam (`uvcvideo`) is given to the browser's own account when it starts, and the panel shows when the camera or the microphone is in use. Without a camera the page sees no `videoinput` and asks fail with `NotFoundError`. Not yet tried with a real camera.
- **Sharing.** Sharing **a browser tab** works (Chromium's own picker lists the open tabs and a "Sharing this tab" bar shows). Sharing **the whole screen or another window does not exist yet**: the picker lists tabs only, because that needs a screen-capture portal and a PipeWire server that MooLux does not have. Meanwhile: put what you want to show in a browser tab (a document, a page, a web app), or use `desk remote` (a VNC view of the screen, off by default, over `ssh -L`) when somebody should see the desktop itself.

## WiFi

Run `wifi` for a full-screen list of networks: choose one, type the password, done. The
choice is saved in `/etc/wifi.conf` (root only) and reconnected at every boot; on a live
USB it persists once `moolux usb-data` has been run. Everything is written in Rust: no
wpa_supplicant.

```
wifi                      interactive screen
wifi scan | status
wifi connect "Name"       WPA2 or WPA3 password network
wifi connect "Name" --identity user@example.com --domain example.com [--ca file.pem]
wifi forget "Name"
wifi prefer "Name"        join a saved network now (it is tried first from then on)
```

- **Supported:** open, WPA2-Personal (also with protected management frames),
  WPA3-Personal (SAE, hunt-and-peck; a network offering both is used as WPA2) and
  WPA2-Enterprise with EAP-TTLS + MSCHAPv2.
- **Your own certificate authority** (company proxy, home server, campus Wi-Fi): put its PEM file in `/etc/ssl/local/` (name ending `.pem` or `.crt`). `curl`, `wget`, `moolux pkg`, the updater and Wi-Fi without `--ca` then trust it beside the built-in ones; add-on programs such as Chromium keep their own list.
- **Not supported:** WEP, WPA3-Enterprise, PEAP, certificate logins (EAP-TLS), captive portals, and
  WPA3 access points that accept only hash-to-element (set them to WPA2/WPA3 mixed mode).
- **Enterprise server check:** the login server's certificate is always verified, by CA
  and domain or by a SHA-256 fingerprint you confirm. A server that fails the check never
  receives the password.
- **Stored secrets:** WPA2 keeps the derived key, WPA3 the password itself (it cannot be pre-derived; the
  file is root-only) and Enterprise the NT hash, not the
  password. Either is still enough to join the network, so protect the file.
- **Adapters:** Realtek USB `rtw89` (8851B, 8852A, 8852B; includes the D-Link 2001:3321)
  and Intel `iwlwifi` (3168, 7265D, 8260, 8265, 9000, 9260, AX200, AX201) on the `lts`
  image. When no adapter is recognised, `wifi` lists the device IDs it sees. Other chips need their module and firmware added to
  `scripts/fetch-kernel.sh`.
- **Limits:** tested against hostapd on a simulated radio, not yet on a physical adapter.
  The TLS cryptography (`rustls-rustcrypto`) is an alpha release without an audit. With a
  LAN cable also connected, traffic keeps using the cable.

## MooLux Web (admin panel in a browser)

Like LuCI on OpenWrt: Status, Network (WiFi), Services, Software, Update, Backup, Logs and Power in a page that works on a phone. **Off by default**, and it listens on `127.0.0.1` only: you reach it with an SSH tunnel.

```bash
sudo moolux-web on        # also: Settings -> Web on the desktop; remembered across reboots
moolux-web status         # shows the address and the tunnel command
sudo moolux-web off
# on your own computer:
ssh -L 8080:127.0.0.1:8080 USER@ADDRESS-OF-THE-MACHINE      # then open http://127.0.0.1:8080
```

Log in with an administrator account (the same accounts and passwords as `sudo`). The port can be changed with `port=NNNN` (1024 or more) in `/etc/moolux/web.conf`.

- **Two processes.** `moolux-web serve` (a service, `/etc/services/moolux-web`) starts a *helper* with root's rights and a *front* that speaks HTTP. The front runs as the number 65100 in an empty jail (`/run/web/jail`), without any rights (`no_new_privs`); it parses HTTP and keeps the sessions. It asks the helper for things over a Unix socket, and the helper only knows the fixed list of actions in `crates/moolux-web/src/proto.rs` (never a command line), checks every argument again, runs the system's own tools (`service`, `wifi`, `desk addon`, `moolux`) without a shell, and writes `/var/log/web.log`. A new action means a new line in that list and its test.
- **Login.** Argon2 passwords of `moolux-users`, administrators only. Failed tries are limited per account, per address and for everybody together, with a wait that doubles (in the front and again in the helper). Session cookie: 256 random bits, `HttpOnly`, `SameSite=Strict`, 30 minutes idle (12 hours at most), a new id at login. Every form carries a CSRF token; `Origin` and `Host` are checked (a name that is not 127.0.0.1/localhost is refused). Answers carry CSP (`default-src 'self'`), `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`. No script from outside; one small script of ours refreshes Status and job output.
- **Dangerous actions** (restart, shut down, remove a WiFi network, remove software) ask for your password again.
- **HTTP parser.** Strict: lines 8 KB, head 16 KB, 32 headers, body 1 MB, 16 connections, 15 s for a whole request; one request per connection; repeated or odd `Content-Length`, any `Transfer-Encoding` (chunked), folded headers, bare line feeds and control characters are refused.
- **WiFi.** Saved networks are listed (names and type only) and removed; a network is added by typing its password in the form (it travels to `wifi connect NAME --password-stdin` on standard input, never on a command line). WPA2-Enterprise stays with the `wifi` command.
- **Software** works on the desktop edition (`desk addon list|install|remove|check`); jobs run in the background and the page follows the output. Chromium comes from a file: install it in Settings.
- **Update and Backup** pages only show the state for now.
- **TLS** is not used (loopback, behind SSH). The code is ready for it: `server::serve_connection` takes any stream and `Front::secure` adds `Secure` to the cookie.
- The SSH server accepts `ssh -L` to loopback addresses only.
- Tests: `cargo test -p moolux-web` (parser with hostile input, sessions, CSRF, rate limits, the action whitelist, the commands the helper runs) and `python3 tests/web.py` (QEMU: on, tunnel, login, every page, refusals, the log, off; needs `cargo build --release -p moolux-web -p moolux-sshd` and an image).

## Running a server

Attach a persistent disk (below): programs go in `/data`, logs in `/var/log`.

```bash
service add api --dir /data/api --env PORT=8080 -- /data/bin/api   # starts now and at every boot
service list                      # also: status, start, stop, restart, enable, disable, remove
service logs -f api
```

A service that exits is restarted (`--restart always|on-failure|never`), with a growing delay. Definitions are in `/etc/services/`. The clock is set by SNTP from `pool.ntp.org`; `/etc/ntp.conf` holds `server NAME` lines (`server none` turns it off), and `ntp status` shows the result. Logs in `/var/log` that pass 1 MiB are compressed into `NAME.log.1.gz` (the four newest copies are kept, and any older than 30 days go; `svc disk` does it at once). SSH logins are recorded in `/var/log/sshd.log`, together with file transfers (who wrote, removed or renamed which file). Files are copied with any SFTP or scp client (OpenSSH `sftp`/`scp`, also `scp -O`, WinSCP, FileZilla): the SFTP subsystem and the legacy `scp -t`/`-f` run as the logged-in user, in their home directory. From MooLux itself: `scp [-rpq] [-P port] [-i key] src... dst` and `sftp [-P port] [-i key] [-b file] [user@]host`. Limits and TCP settings (65536 open files, BBR) come from `/etc/sysctl.conf`.

### Timers (cron)

```bash
service add backup  --every 1h            -- /data/bin/backup.sh
service add laporan --at 02:00,14:30      -- python3 /data/laporan.py
service add bersih  --cron '*/5 * * * *'  -- /data/bin/bersih.sh
service add catat   --user budi --cron '0 9 * * mon-fri' -- /data/home/budi/catat.sh
service timers                            # schedule, next run, last run and its result
service start backup                      # run it once now; stop ends a run in progress
```

A service with a schedule runs at those times (local time, see `timezone`) instead of all the time; its output goes to `/var/log/NAME.log`. Crontab lines take `*`, `*/n`, ranges, lists, names and `@hourly`/`@daily`/`@weekly`/`@monthly`. A run missed while the machine was off comes once at boot (the last run is kept in `/var/log/timers/`), and a run still going when the next is due makes it skip that one. `--user` runs it as that account, in its home. Settings → Timers on the desktop shows, adds, runs, turns off and removes them.

### Containers

Programs that need a normal distribution run in `box`, from a root filesystem tarball:

```bash
# on the server (needs the data disk and a network): downloads Alpine once, checked by a pinned SHA-256
box pull alpine web
# or from another machine, with any root filesystem tarball
ssh root@server box import web - < alpine-minirootfs-x86_64.tar.gz
box run web apk add --no-cache nginx
service add web -- box run --memory 256M --cpus 2 --pids 100 web nginx -g 'daemon off;'
```

`--env K=V`, `--volume /data/site:/srv` and `--dir` are also accepted. `box run -d NAME ...` runs in the background (output in `box logs NAME`); `box ps` lists what is running and `box stop NAME` stops it. `--read-only` makes the root filesystem unwritable (`/tmp` and `/run` stay writable memory directories; `--tmpfs PATH` adds more), and `--net none` gives the container nothing but its own loopback; `--net private` gives it a network of its own (`eth0`, an address 10.77.x.2/30, the host as its gateway) and the host masquerades what it sends out (this turns IP forwarding on). The container's `/etc/resolv.conf` is the host's, so a host whose only resolver is `127.0.0.1` leaves names unresolved there. `box` separates files and processes, limits resources, drops most capabilities and refuses a list of dangerous system calls with a seccomp filter (loading modules, mount, reboot, the clock, bpf, new namespaces and more; `--no-seccomp` for a program that needs one of them). It is still **not a security boundary against hostile code**: containers run as root with the host's user numbers (no user namespace), share the kernel, and by default the host network. `box pull nginx:alpine` (or `ghcr.io/owner/name:tag`) fetches a public image from a registry over TLS, checks every layer against its SHA-256, and `box run` then starts what the image says, with its environment and working folder; images that need a login or are compressed with zstd are not read, and the user the image names is ignored (it runs as root). `box` does not run Docker Compose.

---

### Setting up without a screen

Put a file `moolux-init.conf` on a FAT partition (a second stick, or the ESP of the boot disk) or on a CD, and start the machine. It is read only while the system has **no password and no SSH key**, so a stick plugged into a configured machine changes nothing. Anyone who can plug a stick into a machine that was never set up can set it up: set it up before leaving it alone.

```
hostname=gudang
ssh_key=ssh-ed25519 AAAA... you@pc
# ip=INTERFACE dhcp, or ip=INTERFACE ADDRESS/PREFIX [GATEWAY]
ip=eth0 192.168.1.20/24 192.168.1.1
dns=1.1.1.1 9.9.9.9
wifi_ssid=Office
wifi_password=the password
firewall=on
allow=80
timezone=Asia/Jakarta
```

Lines that are not understood are shown on the console and skipped. The settings survive a restart only with persistent storage (installed system, or a data disk). The file holds the Wi-Fi password in plain text: remove the stick afterwards. `moolux seed FILE` applies a file by hand.

## Reproducible builds

`SOURCE_DATE_EPOCH="$(git log -1 --format=%ct)" ./scripts/build-initramfs.sh` gives the same image, byte for byte, from the same sources and tools on the same path; the build number is then the time of the commit. The ISO is not reproducible yet.

## Install to a disk, update, roll back

Boot the ISO, then:

```bash
moolux install /dev/sda          # ERASES the disk; asks you to type its name
moolux install /dev/sda --data /dev/sdb              # files and settings on a second disk
moolux install /dev/sda [--data /dev/sdb] --keep-data  # reinstall, keep files and accounts
reboot                            # remove the ISO or USB stick
```

**Update notice (desktop edition, installed system):** a few minutes after the desktop starts, and then once a day, the desktop runs `moolux update check --cache`. When it finds a newer signed version (`/run/moolux.update` holds the line), the notifications say "MooLux Update Available" once, and a small notice stays in the top right corner: a click opens Settings → Update (Check / Install / Restart), the cross puts it away until a different update is found. Nothing is downloaded or installed by itself. Not shown in the live session.

**Welcome wizard (desktop edition):** after the first login of each user, `desk welcome` opens once: language (Bahasa Indonesia or English, the `lang=id|en` setting, texts in `crates/moolux-desk/src/i18n.rs`), keyboard layout, WiFi (opens Network), desktop layout (Classic or Modern) and theme (Dark or Light), then "Try MooLux" or, in the live session, "Install MooLux" (opens the guided installer). Every answer is an ordinary setting in `~/.desk.conf`; `welcome=done` there (or in `/etc/desk.conf`, for every user) means it was shown, and closing the window counts as finished. Open it again with `desk welcome`. Only the wizard's own screens are translated so far.

**Guided installer (desktop edition, live session):** menu *System → Install MooLux* (only shown while running from the install media, as root). Pages: the disk (disks in use, too small or the installation media itself are greyed out with the reason; what is on the chosen disk is listed by name, and "EVERYTHING ... will be ERASED" is shown on the disk page and again on the last one), the computer name and the first user with password (an administrator, no other account, no root password), optional WiFi (opens the Network window; a network joined during the install is remembered on the new system), and a confirm page where the disk's name must be typed and the red button pressed twice. Only then `moolux install DISK --yes --hostname NAME --user NAME --password-stdin` runs (the password goes through standard input, never the command line) and the page shows its progress, then "Restart now". The text installer is unchanged and has the same options: `moolux install /dev/sda --hostname kantor --user budi --password-stdin --yes` (password on the first line of stdin). The name and account are checked before the disk is touched.

The disk gets a bootloader for BIOS and UEFI, two system slots and a data partition (`/data`, logs, settings). SSH keys, network settings and services of the running system are copied over, and the **firewall is on (SSH only)**. Add `--serial` for a headless machine with a serial console.

Update from your own machine:

```bash
./scripts/make-update.sh          # or KERNEL_FLAVOR=lts ./scripts/make-update.sh
ssh root@server moolux update - --reboot < build/moolux-cli-0.8.0-vm.update.tar
```

The new version goes into the unused slot and is tried **once**. It becomes the default only after SSH and the network have worked for a few seconds; otherwise the machine returns to the previous version by itself (unloadable kernel, panic, or unreachable after 3 minutes). `moolux status` shows the slots and `moolux rollback` switches back by hand. To go back yourself: Settings → Update → "Go back to ...", or `moolux rollback` and restart; files and settings stay, and the newer version stays in its slot. A version that failed its trial is not offered (`--force` boots it anyway).

Limits: a system that freezes completely before `/init` runs still needs a power cycle (no hardware watchdog). Secure Boot must be off. The bootloader itself is not updated by `moolux update`. Tested in QEMU only.

---

### In a folder beside another Linux (nothing partitioned)

Start MooLux from the ISO or a live stick on the machine, then:

```
moolux frugal setup /dev/nvme0n1p2        # the ext4 partition of the other Linux
```

It writes only the folder `/moolux` there (`--dir` picks another) and prints a GRUB entry. In the other Linux, add that entry to `/etc/grub.d/40_custom` and run `sudo update-grub`. The system then has two slots like an installed disk: `moolux update`, the trial boot, `moolux confirm` and `moolux rollback` work the same, and files and settings are kept in the same folder. Only ext4 is supported (not NTFS, btrfs, LVM or encrypted volumes). Secure Boot must be off unless the other boot loader accepts the unsigned kernel. A new version is confirmed only when SSH answers and the router answers, as on an installed disk.

A folder install made by hand with `moolux.persist=` alone has no slots; run `moolux frugal setup` with the same folder to get them, then change the boot entry to the printed one.

## Live USB with persistent data

Write the ISO to a USB stick as a disk image (`dd`, balenaEtcher, or Rufus in **DD Image mode**), boot from it, then:

```bash
moolux usb-data      # asks you to type the disk name
reboot
```

The free space becomes the data partition (`/data`, `/etc`, `/root`, `/var/log`); settings made before this are kept. The system itself still runs from RAM. To upgrade, write the new ISO to the same stick and run `moolux usb-data` again: the old data is found and reattached without formatting. Keep a backup anyway. Live mode has no firewall until `firewall on` and no console password until `passwd`.

---

## Firewall

On an installed server the firewall is on. Elsewhere, turn it on with `firewall on`; SSH stays open.

```bash
firewall allow 80          # also 53/udp
firewall deny 80
firewall status            # and: firewall off
```

It filters incoming traffic only. `svcd` serves `/metrics` on port 9100 without authentication, and only to the machine itself. For a monitoring server elsewhere, put the address in `/etc/metrics.listen` (for example `0.0.0.0:9100`), restart, and allow the port in the firewall.

---

## Router

With two network ports MooLux is a small NAT router with DHCP and DNS for the LAN, written in Rust (nftables rules are sent over netlink; no `nft`, `iptables` or `dnsmasq`).

```bash
router setup eth0 eth1                  # WAN, LAN; LAN becomes 192.168.10.1/24
router setup eth0 eth1 10.1.0.1/24      # another subnet
router status                           # settings and DHCP leases
router stop                             # and: router start
```

- New connections from the WAN side are refused, **including SSH**. Add `--ssh-from-wan` only if you need it. Running `router setup` through a WAN-side SSH session cuts that session.
- Settings are in `/etc/router.conf`; with a persistent disk the router starts by itself at boot.
- IPv4 only. Not yet: IPv6, VLAN, PPPoE.
- Port forwarding (`router forward add tcp 8080 192.168.10.50:80`), static DHCP leases (`router lease add <mac> <ip>`), in-memory DNS caching, and a Prometheus metrics endpoint (`127.0.0.1:9100/metrics` and `/health` via `svcd`, see `/etc/metrics.listen`, or `svc metrics`) are built in. A program that stops on a bug leaves a record in `/var/log/crash/` (`desk`, `svcd`, `init`), which `moolux diag` includes.

---

## Persistent storage

Without a disk everything lives in RAM. Give MooLux an ext4 filesystem labelled `MOOPERSIST` and changes under `/etc` and `/root` (network settings, services, SSH keys and password, host key, your files) survive reboots, as do `/data` and `/var/log`.

```bash
./scripts/make-disk.sh                       # build/persist.img, picked up by run-qemu.sh
sudo mkfs.ext4 -L MOOPERSIST /dev/sdXN       # a real partition: this ERASES it
```

With a data disk, drivers and firmware are copied to it after boot, compared with the copy in memory at every boot, used from there, and the memory is freed. Removing that disk while the system runs also removes the drivers for hardware plugged in later.

Boot options: `moolux.wait=N` waits N seconds for a slow USB disk, `moolux.nopersist` ignores the disk (useful if a bad setting locks you out), `moolux.ramdrivers` keeps drivers and firmware in memory. Always use `poweroff` or `reboot`.

**Power cuts and damage.** Before mounting, init reads the disk's ext4 superblock: an unclean
shutdown is only noted (the kernel replays the journal), but errors the kernel has recorded
put a warning on the console and on the desktop at login. What was found is in
`/var/log/boot-fs.log`; `moolux fsck [DEVICE]` shows the same on demand (read-only; a full
repair needs `e2fsck -f` from another system). At shutdown swap files are switched off and
disks are unmounted, or made read-only if something still holds them.

**Full disks.** svcd looks at `/persist` (with `/data`, `/var/log`) and `/` every minute: at
90 % it writes `/var/log/disk.log` and the desktop shows a notice; at 97 % the biggest logs are
cut to their last 256 KB. Logs are kept to about 1 MB with one `.1` copy. `svc disk` checks now.

---

## Extra tools

Other static Rust tools can be baked into the image without changing the source:

```bash
. ~/.cargo/env
cargo install sd hexyl --locked --target x86_64-unknown-linux-musl --root /tmp/extra
EXTRA_BIN=/tmp/extra/bin ./scripts/build-initramfs.sh
```

Only static x86_64 binaries are accepted, and they may not replace a built-in command. Tools that bundle C code (for example `ripgrep`, via `jemalloc`) also need a musl C toolchain on the build host.

---

## Full-screen programs

| Program | Main keys |
|---|---|
| `nano [-l] [-S] [+LINE] file` | syntax colours (`M-Y`), soft wrap (`M-S`), `^O` save, `^X` exit, `^W` search, `^\` replace, `^K`/`^U` cut/paste, `M-U`/`M-E` undo/redo, `^G` help |
| `vi` / `vim [-R] [+N\|+/pat] file` | vim-compatible subset: normal/insert/replace/visual (`v` `V`) modes, motions with counts (`w b e` `0 ^ $` `gg G` `H M L` `f t ; ,` `%` `{ }` `/ ? n N * #`), operators `d y c > < g~ gu gU` with motions and text objects (`iw aw i" a" i( a{ ip`...), `p P J ~ r R x .`, multi-level `u` / `Ctrl+R`, registers `"a`-`"z`, `:w :q :wq :x ZZ ZQ :e :r`, `:s///gc`, `:g/pat/cmd`, `:d :m :t :j :norm`, `:{range}!filter`, `:!cmd`, `:set nu ic scs ai et hls list ts= sw=`. Saves atomically (temp file + rename, mode/owner kept, symlinks followed), keeps CRLF, missing final newline and non-UTF-8 bytes; long lines scroll sideways. `nano` stays the default editor |
| `mc [dir [dir2]]` | `F3` view (read-only `nano -v`; hex viewer for binaries) / `F4` edit in `nano`, `F5`-`F8` copy/move/mkdir/delete, `F9` pull-down menus, `Ctrl+O` a real shell that keeps running (on a remote panel: a login on that machine), `Insert` tag, `F1` help (`Esc` + digit replaces F-keys). **SSH panels:** `Alt+L` or `cd ssh://user@host[:port]/path` opens a remote directory in the active panel (key auth, or a password prompt); browse, view/edit (downloaded, saved back when changed), copy/move files to or from the other panel, mkdir, delete. Done with plain `ls`/`cat`/`rm` over `ssh`, so any SSH server works. Directories cannot be copied yet; `..` at `/` or `cd local` closes the link |
| `top` / `htop` | `/` search, `\` filter, `t` tree, `<` sort, `Space` tag, `F2` setup, `k` signal, `h` help; `top -b -n 1` for scripts |
| `less file` | `/` search, `q` quit |

`nano` is coloured (UI and syntax for Rust, C-like, Go, JS, shell, Python, YAML, TOML, JSON, Markdown, HTML/XML, SQL, Makefile, Dockerfile, diff, systemd units) and has a read-only view mode (`nano -v`).

Not implemented yet: `.nanorc` and custom syntax rules, mouse support, ProxyJump and other advanced options of `~/.ssh/config`, and the `mc` archive virtual filesystems.

---

## Networking

Linux-style tools, all provided by `/bin/netctl` (`netctl help` lists everything):
`ifconfig`, `ip`, `route`, `arp`, `netstat`, `ss`, `hostname`, `ifup`, `ifdown`, `dhclient`, `ping` (`-4`/`-6`; IPv6 uses ICMPv6), `traceroute`, `nslookup` (`-type=A|AAAA`, an optional server, IPv4 or IPv6), `wget` (HTTP and HTTPS, redirects; `--no-check-certificate`), `telnet`, `nc` (connect, `-l` listen, `-u` UDP, `-z` port scan with ranges, `-k`, `-4`/`-6`).

IPv6: the kernel configures itself from router advertisements (a `fe80::` link-local address, a global or `fec0::` address, the default route); `ip -6 addr` and `ip -6 route` show them. The firewall (`inet` tables) filters IPv6 like IPv4. `netctl dhcp6 [-S] [IF]` asks a DHCPv6 server for an address (and name servers); `-S` asks only for the settings (name servers, search domains). It runs once, by hand: no renewal and nothing at boot yet. Not yet: the DNS server of a router advertisement (`/etc/resolv.conf` is written from DHCP, IPv4 only, but may list IPv6 servers by hand), IPv6 NAT/routing in router mode, a link-local address with a zone (`fe80::1%eth0`).

The `ssh` client reads `~/.ssh/config` (`Host` patterns, `HostName`, `User`, `Port`, `IdentityFile`; the file `mc` SSH panels use too), and checks server keys against `~/.ssh/known_hosts`: a new host is asked about, a changed key is refused. Programs set `MOOLUX_SSH_BATCH=1` (never ask) and `MOOLUX_SSH_ACCEPT_NEW=1` (trust new hosts).

```bash
netctl set-ip eth1 192.168.50.1/24      # static address, applied now and written to /etc/network.conf
netctl set-dhcp eth0                    # back to DHCP
netctl set-dns 1.1.1.1
netctl save                             # write the live state to /etc/network.conf
```

The root filesystem lives in RAM, so edits to `/etc/network.conf` are lost on reboot. To make them permanent, bake the file into the image:

```bash
NETWORK_CONF=./network.conf ./scripts/build-initramfs.sh
```

---

## Target Architecture (Planned)

```text
+-------------------------------------------------------+
|                   QEMU / x86_64 Host                  |
+-------------------------------------------------------+
|  1. Linux Kernel (bzImage)                            |
|     - Minimal config: virtio, e1000/r8169, nvme,      |
|       Netfilter/nftables, initramfs, serial console   |
+-------------------------------------------------------+
|  2. Root Filesystem (initramfs.cpio.gz)               |
|     - /init (PID 1, static Rust musl binary)          |
|       ├── Mount /proc, /sys, /dev, /run, /tmp         |
|       ├── Configure sysctl (ip_forward, etc.)         |
|       ├── Configure interfaces & routes (Netlink)     |
|       ├── Apply NAT/firewall rules (nftables/Netlink) |
|       ├── Supervise services (DHCP, DNS, SSH/Web)     |
|       └── Spawn interactive Rust shell on ttyS0/tty0  |
+-------------------------------------------------------+
```

---

## Planned Repository Layout

```text
moolux/
├── README.md              # Project overview & roadmap
├── ARCHITECTURE.md        # Detailed system & crate design
├── AGENTS.md              # Cross-agent instructions for AI coding assistants
├── CLAUDE.md              # Claude Code specific context & conventions
├── .gitignore
├── Cargo.toml             # (Planned) Rust workspace root
├── crates/
│   ├── moolux-init/      # (Planned) PID 1 init & process supervisor
│   ├── moolux-net/       # (Planned) Netlink interface/route & nftables NAT manager
│   ├── moolux-sh/        # (Planned) Minimal interactive diagnostic shell
│   ├── moolux-dhcp/      # (Planned) Pure-Rust DHCP client/server
│   └── moolux-dns/       # (Planned) Lightweight DNS forwarder
├── kernel/                # (Planned) Minimal x86_64 kernel config fragments & build script
└── scripts/               # (Planned) initramfs packaging & QEMU runner scripts
```

---

## Roadmap

- [x] **Phase 0: Design & Documentation** — Define architecture, invariants, and AI handoff docs.
- [x] **Phase 1: Toolchain & Minimal Boot** — Installed `rustup` + `x86_64-unknown-linux-musl`, built static `moolux-init` (`/init`), fetched `bzImage` (`linux-virt`), and verified boot + clean `poweroff` in `qemu-system-x86_64`.
- [x] **Phase 2: Interactive Shell, Core CLI & TUI Apps** — Built `crates/moolux-sh` (`/bin/sh` with arrow-key history, `Tab` completion, `ls -la`, `mkdir`, `rm`, `cp`, `mv`, `touch`, `grep`, `df`, `dmesg`, `ps`, `free`, `uptime`) plus multi-call TUI apps `/bin/nano` (editor), `/bin/mc` (dual-pane file manager), and `/bin/top` (live CPU/RAM/NIC/process monitor).
- [x] **Phase 3: Pure-Rust Networking, DHCPv4, Diagnostics & SSH Server/Client** — Built `crates/moolux-net` (`/bin/netctl` via `rtnetlink` + DHCPv4 client + multi-call `/bin/ping`, `/bin/dns`, `/bin/http`, `/bin/telnet`, `/bin/nc`) and `crates/moolux-sshd` (`/bin/sshd` + multi-call outbound `/bin/ssh` client & `/bin/ssh-keygen` via pure-Rust `nordisk-russh`).
- [x] **Phase 4: Router** — nftables NAT and firewall over netlink, DHCPv4 server and DNS forwarder (`router`), persistent storage and bootable ISO.
- [ ] **Phase 5: Bare-Metal Deployment** — the GRUB ISO (`scripts/make-iso.sh`) is done and tested in QEMU; verification on physical `x86_64` hardware is still open.

---

## Host Environment Notes

Checked on initial setup:
- **Available on host:** `qemu-system-x86_64`, `cpio`, `gzip`
- **To be installed before Phase 1:** `rustup`, `cargo`, `rustc`, and target `x86_64-unknown-linux-musl`

## Extra programs: `moolux pkg`
One static binary per program, downloaded from its official release and **checked against a SHA-256** built into MooLux (a file that has changed is refused).
`moolux pkg list` · `search WORD...` · `install NAME...` · `remove NAME` · `info NAME` · `check` · `update [NAME...]` (or `upgrade`). `check` and `update` fetch the newest list (`pkg.list` + `pkg.list.sig`, the `pkg-index` release on GitHub) and use it only if it is signed with the update key built into the image; an older list is refused. To publish a new version: change the version and SHA-256, merge to `main`, then run `scripts/publish-pkg-index.sh` (signs and uploads; `--dry-run` only builds). A list applies only to images built before the list was made. The list is made by `scripts/make-pkg-index.sh`, and also carries the newest tn5250j and Antigravity versions for **Check for updates** in Software. Programs are installed into `/data/bin` (which is on the PATH). They are also listed in **Software** on the desktop and on the Software page of MooLux Web.
Included: rg, fd, dust, procs, tokei, hyperfine, zoxide, just, gping, bat, eza (`.tar.gz` or `.zip` archives), plus cloudflared and tn5250 (plain binaries). tn5250 (a 5250 terminal for IBM i/AS400, LGPL-2.1) is built with `scripts/build-tn5250.sh`: `tn5250 HOST`, or `tn5250 ssl:HOST`. Cloudflare Tunnel: keep the token in `/etc/cloudflared.token` (mode 600), then `service add cloudflared -- /data/bin/cloudflared tunnel --no-autoupdate run --token-file /etc/cloudflared.token`. Your own additions go in `/etc/pkg.list`: `NAME VERSION SHA256 FILE-IN-ARCHIVE URL description`.
Also built in: `tar`, `gzip`, `gunzip`, `zcat`, `diff -u`, `patch`, `cksum`, `curl` (HTTPS).

Archives (all pure Rust): `zip` (`-r -q -0..-9 -j -D -y -x`), `unzip` (`-l -v -t -p -o -n -q -j -d DIR`, refuses absolute names, `..` and paths through symlinks), `xz`/`unxz`/`xzcat`, `bzip2`/`bunzip2`/`bzcat`, `zstd`/`unzstd`/`zstdcat` (options `-d -c -k -f -z -t -1..-9`; zstd compression has only the fastest level). `tar` recognises gzip/xz/bzip2/zstd from the file's content with `-x`/`-t`, and with `-c` uses `-z`/`-J`/`-j`/`--zstd` or the name's ending (`.tar.xz`, `.tbz2`, ...).

## Developer tools: `moolux dev`

Python, git, Node.js, Claude Code and Antigravity CLI, kept in `/data/dev` (permanent when there is a data disk):

- `moolux dev install [PACKAGE...]`: Python 3 + pip, git, bash, Node.js + npm (± 140 MB) from Alpine Linux latest-stable. Alpine's index is verified with Alpine's signing keys (`scripts/keys`), then every package is matched against the index (SHA-1 of the control part, SHA-256 of the content). Other Alpine packages can be added as arguments.
- `moolux dev claude` / `moolux dev agy`: downloads the official Claude Code binary (musl, SHA-256 from the manifest) and Antigravity CLI (static musl, SHA-512 from the manifest) into `/data/dev/bin`. To sign in, run `claude` or `agy` and open the link it shows on another device. Claude Code needs a processor with AVX2.
- `moolux dev status`, `moolux dev remove`.
- `moolux toolchain install go|rust` (`toolchain list`): Go (± 400 MB, Alpine's `go` pulls in gcc and binutils; `CGO_ENABLED=0 go build` makes static programs) or Rust (`rust`, `cargo`, `gcc`, `musl-dev`; needs 2 GB free on the data disk and 2 GB RAM). Same signed Alpine packages and the same `/data/dev` tree as `dev install`; refused up front when the disk or RAM is too small. Not part of the ISO.

How it works: `/data/dev/usr` appears at `/usr` through a read-only overlay (mounted by init at boot), so the paths built into the packages (`/usr/bin/python3`, `/usr/libexec/git-core`) are right while the core system stays Rust. Alpine's musl loader (`/lib/ld-musl-x86_64.so.1`) and the CA certificates (`/etc/ssl/certs/ca-certificates.crt`) are in the base image. PATH in `/etc/profile`: `/bin:/data/bin:/data/dev/bin:/usr/bin` (MooLux's commands win); `SHELL=/usr/bin/bash` when bash is installed. System-wide `pip install` does not work (`/usr` is read-only): use `python3 -m venv` or `pip install --user`.

## Clock and time zone
The clock is set automatically by SNTP (`ntp status`, `ntp sync`; `ntpdate [-q] [SERVER...]` uses the same client (crate `moolux-ntp`) and, with no server named, the list in `/etc/ntp.conf`). `/etc/TZ` and `/etc/ntp.conf` live in `/etc`, which is permanent when there is a data disk. By hand: `date -s '2026-12-09 14:30'`. Time zone: `timezone list`, `timezone Asia/Jakarta` (saved in `/etc/TZ`; an unknown name may be a POSIX rule such as `WIB-7`).

## Images on the console
`fbview PICTURE.png|PICTURE.jpg` shows a picture on the console screen (framebuffer, scaled to fit); any key exits. In `mc`, F3 on a PNG/JPEG file uses the same viewer. Physical/VGA console only, not over SSH.
`curl` also takes `-w '%{http_code}'`, `-v`, `-D`, `-T`, `-m`, `--retry`, `-b`, `-e` (see `curl -h`).

## Multi-user
`adduser [--admin] NAME` (root) creates an account in `/etc/passwd` (uid from 1000, home `/data/home/NAME` with mode 0700, permanent when there is a MOOPERSIST disk), `passwd NAME` sets its password (`/etc/ssh/password.NAME`), `deluser [--remove-home] NAME` removes it. With more than one account, the console `login` asks for the name; non-root accounts always need a password. SSH accepts `user@host` with a password or the user's `~/.ssh/authorized_keys`, and the shell runs with that user's uid/gid. The prompt is `$` for non-root users.

- `sudo COMMAND`: administrators only (created with `--admin`, listed in `/etc/sudo.users`); asks for your own password.
- `su [USER] [-c COMMAND]`: switches account, asking for the target account's password (an account without a password cannot be entered).
- `mypasswd`: changes your own password.

The three are one small setuid-root program (`crates/moolux-su`); the caller's environment is discarded.

## Desktop: `desk` (GUI edition)
The GUI edition boots straight into the desktop. When there is only root without a password (the live session, a fresh system) there is no login screen. As soon as there is an account of its own (an installed system) root without a password is **locked**: the login screen, the console and `su` skip it, and nobody can enter it without a password; set one with `passwd root` from an administrator account if you want it back. A login screen appears (pick an account, password; Restart, Shut down, Text console). The GRUB entry "text console, no desktop" (`moolux.text`) skips it. You can also type `desk` on the root console.

MooLux has its own Wayland compositor (`crates/moolux-desk`, Rust, no libwayland/xkbcommon, CPU rendering through DRM). The compositor runs as root; **applications run as the user who is signed in** (the browser in a root session runs as `nobody`).

- Panel: Menu (or the Super key), Files/Browser/Terminal shortcuts, window list, clock. Desktop icons (double-click). Notifications at the top right.
- Windows: move, resize, minimise, close (Alt+F4), Alt+Tab; drag to the left/right edge for half the screen, to the top edge for full screen.
- A window that opens larger than the screen (VS Code or OnlyOffice on a small screen) is asked to shrink to the space available (screen minus panel and title bar) and moved so its right edge shows; the size restored after "maximize" is limited too. You can still resize it by hand. There is only one title bar: the desktop offers `xdg-decoration` and KDE's server-decoration protocol (which GTK 3 looks for: Remmina, Chromium's Save File dialog), so applications do not draw their own.
- Four workspaces: Ctrl+Alt+Left/Right switches, with Shift the active window comes along, Super+1..4 jumps directly; the boxes on the panel can be clicked. The panel's window list and Alt+Tab show the current workspace only.
- Clipboard history: Super+V shows the last 20 copied texts (kept in memory only, skipped when marked as a password, erased at log out); pick one, then Ctrl+V. "Clear history" empties it.
- Drag and drop of files: from Files to a folder, a place in the sidebar, another Files window or a browser (text/uri-list); dropping copies, with Shift it moves, onto Trash it throws away.
- **File explorer** (`desk files`): places panel (Home, Documents, Downloads, Pictures, Data, Computer, Trash), icon/list view, multiple selection (Ctrl/Shift+click, Ctrl+A), right-click menu, copy/cut/paste, rename (F2), Trash (Delete) and Restore, permanent delete (Shift+Delete), Properties, extract tar/tar.gz/tar.xz/tar.bz2/tar.zst/zip (recognised from the content), compress to .tar.gz or .zip ("Compress as .zip"), open by file type.
- **Image viewer** (`desk view`): PNG/JPEG, previous/next, zoom, pan.
- **Media player** (`desk play [FILE]`): MP3, OGG/Vorbis, FLAC, WAV (symphonia, pure Rust); play/pause (Space), seek (left/right arrows, click the bar), volume (up/down arrows), next/previous (N/P), a folder as playlist, plays on automatically. No video yet.
- **Taskbar shortcuts** (classic layout): right-click a program in the menu to **Pin to taskbar** or **Add to desktop**; right-click a shortcut to move or unpin it; a window’s button also offers to pin its program. They are kept in `~/.desk.conf` (`pinned=`).
- **Document viewer** (`desk pdf [FILE]`): PDF (hayro, pure Rust); pages (left/right arrows, PageUp/PageDown, scrolling past the page edge), zoom and "Fit width", text search (Ctrl+F, Enter, F3).
- Text editor (`desk edit`: Ctrl+O open, Ctrl+S save, Ctrl+Shift+S save as, Ctrl+F find and F3 next, Ctrl+H replace, Ctrl+G go to line, Alt+Z or the Wrap button wraps long lines, Enter keeps the indentation), terminal, calculator. The editor and image viewer share the **Open/Save dialog** (`moolux_desk::dialog`): places (Home, Documents, Downloads, USB stick, Computer), new folder, file type filter, confirmation before overwriting.
- **Text fields and cursor**: the cursor blinks (an unfocused terminal shows an empty box); one-line fields support arrows/Home/End, click to place the cursor, Ctrl+A and Ctrl+Backspace. In the editor: Ctrl+Left/Right jumps by word, Ctrl+Y or Ctrl+Shift+Z redoes, double-click selects a word, triple-click a line.
- **Disks** (`desk disks`): disks and partitions (size, filesystem, where mounted, free space), Mount/Unmount USB sticks, format a partition or a whole disk (one new GPT partition) as **ext4** or **FAT32**. Formatting is done by `moolux disk format` as root (an administrator enters their password) and must be confirmed by typing the disk's name; MooLux's own disks (ISO media, mounted boot partition, persistent data) are always refused. exFAT cannot be created yet.
- **Software** (`desk store`): install/remove `moolux pkg` packages.
- **Settings**: About, time zone, wallpaper (per user), network (DHCP/static IP, DNS, WiFi), users (add, remove, change password), restart/shut down. System changes by non-root users ask for an administrator's password.
- Leaving the session: the "Log out" menu entry; in an emergency Ctrl+Alt+Backspace.
- **Screen lock**: Super+L, the "Lock screen" menu entry, or automatically (Settings → Screen: never/5/10/30 minutes). Only the session owner's password unlocks it; an account without a password cannot be locked.
- **Screenshots**: PrintScreen (whole screen), Shift+PrintScreen (choose an area); saved in `~/Pictures`.
- **Task manager** (`desk tasks`): CPU, memory, disk, process list; End / Force quit (another account's processes ask for an administrator's password).
- **USB sticks**: mounted automatically at `/media/NAME` (FAT, exFAT, NTFS, ext4; no execute permission), shown in the File explorer, removed with the eject mark.
- **Network**: an indicator on the panel (WiFi with signal bars, LAN, yellow when the router does not answer, offline). Clicking opens a popup: `wifi` status, signal, each interface's address, networks found (scanned in the background); click a saved network to switch (`wifi prefer`); a new network or "Other network..." opens the Network window (`desk network`: scan, join, forget; WPA2/WPA3/PEAP); "Network settings" opens Settings → Network.
- **Sound**: the speaker icon on the panel (click: a popup with a 0–100 slider for mouse or finger, and Mute; mouse wheel over the icon: ±5), keyboard volume keys, Settings → Sound. On the console: `sound volume [N|+N|-N]`, `sound mute|unmute`, `sound play FILE.wav`. **Web pages have no sound yet.** Intel machines use the ordinary HDA driver; audio over HDMI is missing (it needs the `i915` graphics driver).
- **Bluetooth headphones/earbuds** (A2DP for listening, HFP for the microphone): Settings → Bluetooth → Turn on, put the earbuds in pairing mode, Search, pick the `audio` row of type `bredr`, Pair. On the console: `bt on; bt scan; bt pair ADDRESS`. While connected, all MooLux sound (music player, `sound play`, volume keys) goes to the earbuds; when they disconnect it returns to the speaker, even mid-song. Earbud volume is separate from speaker volume. The SBC codec is our own, without BlueZ/PulseAudio. **Chromium/Google Chrome** follow too: whenever a headset has been paired, `bt daemon` loads the kernel's loopback card (`snd-aloop`) and browser sound is routed through it to the earbuds, or to the speaker when the earbuds are not connected (a browser that is open when earbuds are first paired has to be closed and reopened). No new browser bundle is needed. Tested in a VM with `tests/btaudio.py`. Other third-party programs that open `/dev/snd` directly still use the speaker. **Earbud microphone**: while something records (a web page using the microphone, or `sound record FILE.wav [SECONDS]`), the earbuds switch to call mode (HFP, CVSD 8 kHz mono, so what you hear is telephone quality meanwhile) and return to A2DP about 2 seconds after recording ends. If the earbuds have no HFP or the voice path fails, the sound card's microphone is used. The mSBC codec (16 kHz) is not there yet. Not yet tried with real earbuds. **Earbud touch buttons** (AVRCP): volume sets the earbuds' own volume (if they support "absolute volume", the panel volume and earbud volume become one); play/pause, next, previous and stop become media keys like a keyboard's: they go to the Media player window (even when another window is active), except when a browser is active, which receives them itself (whether that works depends on the web page). Log: `/var/log/bluetooth.log`. Without a radio (VM), `bt audio-test FILE.sbc [SECONDS [AFTER]]` runs the whole path into a file, with a 1 kHz tone as a stand-in microphone.
- **Screen** (Settings → Screen): resolution, 200% scale (wide screens), keyboard layout US/Dvorak/Colemak.
- **Files, split view:** `F3` puts a second pane beside the first (each with its own tabs, folder and search; the window is maximised if narrow). `F6` copies the selection to the other pane's folder, `Shift+F6` moves it; `F3` again returns to one pane. Also: `Alt+Enter` Properties (now with a folder's item count), "Copy Path", "Make Executable" in the right-click menu, and a used-space bar under each USB drive name and File System in the sidebar.
- **Files, safety:** pasting into a folder that already has the same name asks **R** replace / **S** skip / **K** keep both (Esc cancels). `Ctrl+Z` / `Ctrl+Y` undoes/redoes rename, move and Trash. `F2` on several files takes a name pattern (`#` = number, `##` = two digits; extensions are kept). Space on an archive (`.zip`, `.tar.*`) shows its contents. The **Recent** place in the sidebar holds the 50 most recently opened files.
- **Settings:** Power → "Conserve: stop at 80%" limits battery charging, and shows radios that are switched off (rfkill). Network → "Firewall: Home / Public Wi-Fi" in one click. A red dot at the top right shows while a program is using the microphone or camera.
- **Startup and Guest:** Settings → Startup chooses the programs opened at login (Terminal, Files, Browser and so on). The login screen has a **guest** account: no password, an empty home in `/run/guest` (memory; cleared at each new sign-in and lost at shutdown). UI text size: Settings → Screen → "Size of everything" (100–200%). Trash: `~/.Trash` with Restore and Empty Trash; `Shift+Delete` deletes for good.
- **Laptop keys:** the microphone key (KEY_MICMUTE) mutes the microphone and lights its LED (`sound mic mute|unmute|toggle`); the keyboard light keys raise/lower the backlight; Caps Lock, Num Lock, microphone and keyboard light show as an on-screen pill. Settings → Power has a Keyboard light button. In Files, right-click in a folder → "Receive over Wi-Fi (QR Code)" accepts files sent over the network.
- **SMB and VPN QR:** in Files, press `Ctrl+L` and type `smb://host/share` (or `smb://user:password@host/share`) to mount an SMB share at `/media/smb-host-share` and open it. Settings → Network: the "QR for phone: NAME" button shows a WireGuard profile as a QR code for the phone app.
- **Your own shortcuts:** Settings → Shortcuts: enter the keys (`Super+B`, `Ctrl+Alt+K`) and a program (`files`, `browser`...) or a command (run in a terminal), then Add; click an entry to remove it. They apply from the next login and override built-in shortcuts. **Screen recording with microphone:** Settings → Sound.
- **Window sizes are remembered** for Files, Text Editor, PDF, Logs, Viewer and others (`size-NAME=WxH` in `~/.desk.conf`), also Chromium's Save As window. The Light theme and the login screen clock are easier to read.
- **Web Apps:** Settings → Web Apps (or `desk webapp add NAME https://address`) turns a website into a Start Menu program that opens in its own window without tabs (needs Chromium from Software).
- **Timer and stopwatch** (click the clock on the panel, below the calendar): a 1–180 minute countdown (- and + buttons, then Start/Pause; when done: a "Timer finished" notification), and a stopwatch with Start/Stop and Reset. A **three-finger swipe** left/right on the touchpad switches workspace (left: next), like Ctrl+Alt+Left/Right.
- **Desktop layout** (Settings → Appearance, or `layout=classic|modern` in `~/.desk.conf` / `/etc/desk.conf`; applies within a few seconds): `classic` (default) has a bottom panel with menu, window list and desktop icons; `modern` has a thin top bar (Activities, clock in the middle, status on the right), a floating dock at the bottom and a full-screen application grid (Super key or Activities).
- **Wallpaper** (Settings → Appearance, or `background=` in `~/.desk.conf` / `/etc/desk.conf`): the built-in `MooLux` wallpaper, the colours `Mint`/`Blue`/`Purple`/`Grey`/`Red`, or the path of a PNG/JPEG file. File explorer and Image viewer offer "Set as Background". The picture is read with the signed-in user's rights, so the login screen shows the built-in wallpaper.
- **Accent colour** (Settings → Appearance → Accent): five fixed colours, or **Wallpaper**, which takes the colour that most of the wallpaper has (`accent=auto:RRGGBB` in `~/.desk.conf`, kept up to date by the desktop), made light or dark enough for readable text; a grey wallpaper gives Mint.
- **Themes** (Settings → Appearance, or `theme=` in `~/.desk.conf`): `dark` (default), `light`, `auto` (light by day, see `daylight=`), `contrast`, and the tinted `nord`, `slate` and `kopi`. Each comes with an accent of its own, used until you choose one.
- **Animations** (Settings → Appearance): windows grow in when they open, go into their button on the panel when minimized, glide when maximized or snapped, and workspaces slide; menus and panel popups fade in. Only the picture moves: clicks and keys work at once. A computer that cannot draw the frames in time skips the rest of a movement. `animations=off` in `~/.desk.conf` (or `/etc/desk.conf` for everybody) turns all of it off.
- **Share on Wi-Fi** (right click in Files): a window with a QR code. A phone on the same network scans it to fetch the file or folder; "Receive over Wi-Fi" takes files from the phone into the folder shown. The address holds a secret, so nobody else on the network can use it, but the transfer is plain HTTP: do not use it on a network you do not trust. It stops with the window, or after 10 minutes without use. In a terminal: `moolux share FILE` and `moolux share --receive DIR`. If the firewall is on, allow the port shown.
- **Share your screen in a call** (Chromium and Chrome): in the site's "Share screen" window choose *Entire Screen*, then answer MooLux's own question with Allow. While it lasts a red notice at the top says so; click it to stop. The login screen and a locked screen are never shown. Single windows cannot be picked (the *Window* tab is empty); a browser tab can. How it works: `server/screencast.rs` is a tiny X server that offers the picture of the screen to the browser's sandbox and nothing else.
- **Drag and drop on the desktop**: files and folders in `~/Desktop` appear as desktop icons. A file dragged from the File explorer to the desktop is copied to `~/Desktop` (Shift moves it), onto the Trash icon it is thrown away, onto the Editor icon it is opened; drop it on the Editor, Terminal (its path is typed), music player, PDF or Image viewer to use it there. In the File explorer, drag from empty space to select with a box (lasso).
- **Scrollbars, snapping, tooltips**: Editor, Terminal and File explorer have scrollbars that can be clicked and dragged. Dragging a window to the left/right/top edge shows a shadow where it will land. Rest the pointer on a panel/dock icon to see the application name, WiFi, volume or battery.
- **Screen power saving**: two minutes after the screen is locked (or two minutes after the `lock=` time for an account without a password) the monitor is switched off through DPMS; a key, the mouse or a touch turns it on again.
- **Window keys**: Alt+Tab shows a row of windows (most recently used first; Shift goes backwards, release Alt to choose). Super+←/→ snaps to half the screen, Super+↑ maximises, Super+↓ restores or minimises, Super+D shows the desktop and brings the windows back.
- **File operations in the background**: copying, moving, extracting and compressing in the File explorer do not freeze the window; the status bar shows percentage, speed and a Cancel button (a half-copied file is removed, the source is kept).
- **Screenshots and mouse**: PrintScreen saves to `Pictures` and also puts the PNG on the clipboard (Ctrl+V in the browser). Smooth wheel, touchpad and horizontal scroll are passed to applications; side mouse buttons are Back/Forward in the File explorer and browser.
- **Lock screen and leaving**: date and time on the login/lock screen, a Caps Lock warning, a Show button for the password. Ctrl+Alt+T opens a terminal, Super+E the File explorer, Ctrl+Shift+Esc the Task manager. Log out/Restart/Shut down close windows first; if there is unsaved work it is cancelled with a notice (choose again to leave anyway).
- **Browser and add-on programs**: Chromium and Chrome see the Downloads, Documents, Pictures and Desktop folders and USB sticks (`/media`, including ones plugged in later). VLC, OnlyOffice and tn5250j share the clipboard with the desktop and follow the window size; ones already installed need to be reinstalled from Software (they need the `xclip` package), as does ArtCraft Launcher (`ca-certificates`).
- **Sound devices**: choose the output device and microphone in Settings → Sound or with `sound output [N|auto]` / `sound input [N|auto]`. Volume and brightness keys show one indicator at the bottom of the screen. Volume for an output without its own control (HDMI) is done in software and applies to MooLux programs only, not the browser.
- **On-screen keyboard** (for touch screens without a keyboard): the keyboard icon on the panel (and at the bottom right of the login/lock screen). It is drawn by the compositor itself and sends keys like a physical keyboard, so it works in the terminal, desk applications, the login and lock screens. The layout follows Settings; Shift applies once (tap twice = caps lock), a `?123` page for symbols, Ctrl/Alt apply once, Tab, Esc, arrows, Backspace and arrows repeat when held. It appears by itself when a finger taps a text field: on the login screen, in Terminal/Editor/Network, and in applications that use `zwp_text_input_v3` (GTK, Chromium); a window covered by the keyboard is moved up meanwhile.
- **Remote screen** (VNC/RFB, `crates/moolux-desk/src/rfb.rs` and `server/remote.rs`): see and control the screen from another computer with an ordinary VNC viewer (TigerVNC, RealVNC, Remmina, macOS Screen Sharing). **Off by default.** Turn it on in Settings → Remote or with `sudo desk remote on`; `off`, `status`, `password [new]` (a random 8-character VNC password, made the first time it is switched on, kept in `/etc/desk-remote.conf` with mode 0600 and carried over by backups and installation), `disconnect`. The setting survives reboots. It listens on **127.0.0.1:5900** only (no firewall rule; sshd forwards `-L` to loopback only), so from another computer: `ssh -L 5900:127.0.0.1:5900 root@HOST`, then point the viewer at `localhost:5900`. The VNC password is always asked for (the VNC protocol uses only the first 8 characters); three wrong passwords delay the next attempt by 10 seconds, doubling after each failure (at most 15 minutes). One viewer at a time. The picture is the same as on the physical screen, **including the login and lock screens**: the viewer has to type the account password there, and the clipboard is not shared while those screens show. While a viewer is connected, a red bar at the top of the physical screen ("Remote viewer connected - click here to disconnect") disconnects it when clicked. Raw and ZRLE encodings with changed rectangles only; two-way text clipboard (Latin-1); changing the screen size disconnects the viewer (connect again). Ctrl+Alt+Backspace from the viewer is ignored. Test: `python3 tests/remote.py` (QEMU, a Python viewer through `ssh -L`).

## Backup and update
- From the developer's machine to an installed system: `EDITION=gui KERNEL_FLAVOR=lts ./scripts/make-iso.sh && ./scripts/push-update.sh root@ADDRESS` (data is kept; the old version returns by itself if the new one does not reach the network).
- **Session keyring** (`moolux keyring status|list|get NAME|set NAME|rm NAME|init|unlock|lock`): small secrets of the logged-in user (Wi-Fi, SFTP and SMB passwords, tokens) in `~/.keyring/`, sealed with a random key that the login password seals (Argon2id + ChaCha20-Poly1305, `moolux-vault`). The desktop makes it at the first login with a password, opens it at each login and closes it at logout; programs of the session read and write it without asking again (the key sits in `/run/moolux/keyring/UID`, readable by that user only, in memory). `passwd` seals the same key with the new password. A password reset by an administrator while the user is logged out cannot re-seal it: the keyring then still opens with the old password.
- `moolux backup FILE.tar.gz` / `moolux restore FILE.tar.gz` (or Settings → Backup): accounts, settings, keys, `/root`, `/data/home`, browser profiles. The file contains password hashes and keys; keep it safe.
- **Health warnings on the desktop** (notifications): disk nearly full (svcd, every minute), out of memory (less than 5% of RAM + swap left for 2 minutes), temperature too high (hottest sensor ≥ 90 °C for 1 minute), system disk reporting errors (ext4 error count and SCSI/SATA/USB disk I/O errors since boot), WiFi down for long (a network saved in `/etc/wifi.conf` but no connection at all for 10 minutes). All thresholds are in one place, `/etc/health.conf` (`disk-full=90`, `disk-critical=97`, `memory-free=5`, `memory-seconds=120`, `temperature=90`, `temperature-seconds=60`, `wifi-minutes=10`, `warnings=off` to silence them all; svcd reads the file when it starts, the desktop at login). The defaults are quiet: each warning appears once when its condition has lasted the holding time, and is not repeated until the condition has clearly recovered (with a margin so that a value wavering around the limit does not repeat); warnings raised while nobody is signed in wait until login. Log: `/var/log/health.log`.
- **Heat protection** (svcd, no setting needed): when the processor stays at 85 °C or more for 10 seconds, the highest speed it may use drops to 70 % and its energy preference to `power`; at 92 °C it drops to 50 % and turbo is switched off. Held back and below 72 °C for 30 seconds, it gives one step back (85 % speed), and below 68 °C for 30 seconds everything is put back as it was; under steady heavy load it settles at the highest speed that stays below 85 °C. It looks at the processor's own sensor (not the disk or Wi-Fi card), writes `[thermal]` lines to `/var/log/svcd.log`, and does nothing on a machine that never gets that hot. `thermal-guard=off` in `/etc/health.conf` turns it off.
- **Automatic backup** (Settings → Backup, or `moolux autobackup`): daily/weekly, with the same content as `moolux backup` (accounts, settings in `/etc` including WiFi passwords and SSH keys, `/root`, `/data/home`, browser profiles; **not** the large add-on programs). **Every backup is encrypted on this machine before it goes anywhere** (ChaCha20-Poly1305 per 64 KiB chunk, key derived from a passphrase with Argon2id, format `MOOBAK01`; there is never a plain-text file, and swapped, cut or altered chunks are detected). The passphrase is in `/etc/backup.key` (root only; not included in backups): **Make a key** creates one (20 letters/digits, about 100 bits), `moolux autobackup key set` uses your own. **A lost key means lost backups; there is no other way in**; Settings says so plainly, and no backup is made without a key. On a new machine: `moolux restore FILE --passphrase-stdin`. The destination (`target=`) is a replaceable **Target**: `usb` (the first USB stick), a folder, or `sftp://user@host[:port]/folder` on your own server: it uses our `sftp`, a dedicated SSH key (`moolux autobackup sftp-key` prints the public half for the server's `authorized_keys`) and its own `known_hosts` in `/etc/backup.d`, so the **host key is pinned**: an unknown or changed key is refused; `sftp-trust` (the Trust server button) shows its fingerprint to compare with the server's, and pins it only with `--yes` or a second press. WebDAV, S3 and Google Drive are not there yet: each needs one `Target` implementation (`put`, `list`, `fetch`, `remove`); encryption, verification, rotation and restore are shared. Files are named `moolux-backup-DATE-TIME-HOST.tar.gz.enc` (UTC) + `.sha256`; after writing, each is decrypted and read back and checked, and from a server also downloaded again and compared; one that fails is removed and older ones are not touched. Rotation: only the newest `keep` (default 7) of this computer. The schedule is an ordinary timer (`service timers`, name `autobackup`); one missed while the machine was off runs once at boot. Configuration `/etc/backup.conf`, log `/var/log/backup.log`, last result `/var/log/backup.last`. **Never silently to the same disk** as the data: refused (recorded as failed, with a notification) unless `same-disk=yes`; if accepted, every log line and notification says so. An unplugged USB stick never turns into a folder in RAM. Restore: `moolux autobackup restore [FILE]` (the newest without an argument; checksum and the whole archive are read first; a wrong key or damaged file changes nothing), `verify`, `list`, `status`. `moolux backup FILE` is encrypted too once a key exists. **Incremental backup with deduplication:** `moolux backup --store FOLDER_OR_URL [--name NAME]` cuts the kept files into chunks by content (a change in one place moves no other cut), compresses and seals each chunk (ChaCha20-Poly1305, named by a keyed hash, so nobody without the key can tell what is inside or compare stores) and sends only the chunks the store does not have yet: the second backup of mostly the same files is small and quick. `FOLDER_OR_URL` is a folder (a USB stick, a mounted share) or a WebDAV collection (`https://…/`, `MOOLUX_BACKUP_AUTH` is the Authorization header), or an S3-compatible bucket (`s3://BUCKET/FOLDER`: Amazon S3, MinIO, Backblaze B2, Cloudflare R2; the access key and secret are in the environment as `MOOLUX_S3_KEY` and `MOOLUX_S3_SECRET`, `MOOLUX_S3_REGION` defaults to `us-east-1` and `MOOLUX_S3_ENDPOINT` to Amazon's address; requests are signed with AWS Signature V4, and the bucket is addressed by path). As a scheduled target: `chunks:s3://BUCKET/FOLDER`. `moolux backup --list PLACE` lists the snapshots; `moolux restore --store PLACE [--name SNAPSHOT] [--passphrase-stdin]` brings the newest (or the named) one back, after every chunk has been read and checked (a damaged or missing chunk or a wrong key changes nothing). Old chunks are never deleted by this (there is no pruning yet).
- `KERNEL_FLAVOR=lts EDITION=gui ./scripts/make-bundle.sh` makes an ed25519-signed `build/moolux-VERSION.bundle`. The private key is created once in `~/.config/moolux/update.key` (**back it up**). Images built after the key exists accept signed bundles only: `moolux update FILE|URL [--reboot]`; `--unsigned` skips this on purpose.
- **Updating from Settings → Update** (or `moolux update check|apply`): the source is set in Settings (a web address, or `usb`; saved in `/etc/update.conf`, `moolux update source ...`). A source is three files: `manifest`, `manifest.sig` and the bundle the manifest names; `scripts/make-release.sh build/moolux-VERSION.bundle build/release` creates them (put the folder on a web server, or on a USB stick as the folder `moolux-update`). **Signing scheme:** one Ed25519 key. The private key `~/.config/moolux/update.key` (made by `make-bundle.sh`; back it up, because if it is lost, installed images can no longer be updated from a source) stays on the build machine; its public half (32 bytes) is put into every image at `/usr/lib/moolux/update.pub` by `build-initramfs.sh`. The key signs (1) the `SHA256SUMS` inside the bundle (kernel, initrd and the `release` record) and (2) the `manifest` (bundle name, size, SHA-256). The system verifies the manifest's signature, downloads the bundle (progress shows in Settings), matches size and SHA-256, verifies the bundle's signature, and makes sure the bundle's `release` record is the one the manifest promised. **An older version is refused** even when correctly signed (and the same build is refused unless `--reinstall` is given to `moolux update FILE`): what is compared is the `serial` (UTC build time, `YYYYMMDDhhmmss`) in `/usr/lib/moolux/release`, not the version number. Without a key in the image, no update source is trusted at all. After writing to the other slot, the "Restart now" button tries the new version once; the trial boot and `moolux confirm` (which falls back by itself if network/SSH do not appear) are unchanged. Signed updates by file/SSH (`push-update.sh`) use the same version check. **A download that stops** goes on where it was (HTTP `Range`); the part is kept in `/data/.moolux-update`, so running the update again, also after a restart, only fetches the rest. **Changing the key:** build images with `EXTRA_UPDATE_PUBKEYS="next.pub"` (PEM public keys) and keep signing with the present key; once the systems run such an image, sign with the next key. Systems that never installed such an image trust only the old key.


## Browser (Servo)
Menu "Web browser" (or `desk browser [URL]`). Installed separately: `sudo desk browser install URL|FILE` (a bundle from `scripts/build-browser.sh`). Looks and shortcuts follow Chrome, in Mint-Y-Darker colours.

- **Tabs**: Ctrl+T (new tab page: search box and most visited sites), Ctrl+W, Ctrl+Tab / Ctrl+Shift+Tab, Ctrl+1..8, Ctrl+9 (last tab), Ctrl+Shift+T (reopen a closed tab). Middle click closes a tab; right-click a tab: reload, duplicate, close other tabs. Site icons and a spinner while loading.
- **Address bar** (Ctrl+L, F6, Alt+D): an address or words to search (DuckDuckGo, Google, Bing, Startpage; choose in Settings), suggestions from bookmarks and history (up/down arrows), a padlock for https and "Not secure" for http, Alt+Enter opens in a new tab.
- **Navigation**: Back/Forward (Alt+left/right), Reload (F5, Ctrl+R), which becomes Stop while loading (Esc), Home (Alt+Home; start page in Settings).
- **Bookmarks**: the star in the address bar or Ctrl+D; bookmarks bar below (Ctrl+Shift+B), Ctrl+Shift+O for the list.
- **Built-in pages**: `about:newtab`, `about:history` (Ctrl+H), `about:downloads` (Ctrl+J), `about:bookmarks`, `about:settings` (search engine, start page, bookmarks bar, clear history).
- **Find in page** (Ctrl+F, Enter/F3 next, Shift+Enter previous), **zoom** (Ctrl+plus/minus/0, Ctrl+scroll; the percentage shows in the address bar), **full screen** F11, the ⋮ menu on the right.
- **Right-click on a page**: open a link in a new tab, copy/save a link, open/save/copy an image, cut/copy/paste in text fields, back/forward/reload, save, bookmark. Ctrl+click or middle click opens a link in a background tab. The link's address shows at the bottom left.
- **Downloads** go to `~/Downloads` (root session: `/data/downloads`): automatic for archive/installer/document links (recognised by extension), Ctrl+S for the address now open; a download bar at the bottom like Chrome's ("Show all", click to open).
- `<select>` drop-downs and a page's `alert`/`confirm` dialogs are shown by the browser.
- Cookies, bookmarks, history and settings are kept per user in `/data/browser-profile/NAME`.

## Chromium and Google Chrome (optional add-ons)
**Chromium** from Debian's packages. The bundle is made on the build computer with `scripts/build-chromium.sh` (Docker) → `build/moolux-chromium.tar.gz` (±240 MB, ±580 MB installed). Install it through **Software** (menu): put the file in `~/Downloads` or on a USB stick, type your password, click Install on the Chromium row. It can also come from an address: `chromium_url=http://...` in `/etc/moolux/addons.conf`. From a terminal:

```bash
sudo desk addon install chromium moolux-chromium.tar.gz   # or: sudo tar -xzf moolux-chromium.tar.gz -C /data
```

**Google Chrome** is Google's software under Google's terms (google.com/chrome/terms) and is **not included** in the ISO, the bundle or the repository. Click Install in Software (twice: the first click shows the terms) or run `sudo desk addon install chrome`: the stable `.deb` is downloaded on that machine from `dl.google.com`, the OpenPGP signature of Google's package list is verified (`sqv`, key in `scripts/keys/google-linux.asc`) along with its SHA-256, then it is unpacked into `/data/google-chrome`. Chromium must be installed (its libraries are used) and the clock must be right. Google adds a signing subkey about once a year; after that the key file needs updating.

- The "Chromium" / "Google Chrome" menu entries appear once installed; or `desk chromium [URL]`, `desk chrome [URL]`.
- Updating: the Reinstall button in Software (Chrome fetches the newest version; Chromium comes from a new bundle). There are no automatic updates. Removing: Remove, or `sudo desk addon remove chromium|chrome`. Profiles and downloads are not deleted.
- Runs as the signed-in user (root session: `nobody`), with the **sandbox still on** (user namespace + seccomp). The bundle becomes `/` in its own mount namespace rather than a mere chroot, because the kernel refuses user namespaces inside a chroot.
- Draws with the CPU through `wl_shm` (`--disable-gpu`; no Mesa drivers are included).
- Profiles in `/data/chromium-profile/NAME` and `/data/chrome-profile/NAME` (included in `moolux backup`), downloads in `~/Downloads` (root session: `/data/downloads`). Inside, only the user's own folders are visible, so put files to upload there.
- RAM: have at least 2 GB free. Without a permanent disk, `/data` is in RAM.
- **Network scanners**: `print scanners` lists scanners that speak eSCL (AirScan/Mopria); `print scan page.pdf` (or `.jpg`, with `--gray`, `--dpi 150`, `-s NAME|ADDRESS`) reads an A4 page from the glass. Over `https` the scanner's own certificate is not checked. No feeder, no window in Settings yet; not tried with a physical scanner.
- **Settings → Print & Scan**: *Printers* lists what the network answered (press **Add** to save one at once, or pick it to change the name first); *Scanners* finds eSCL/AirScan scanners (**Search**) and scans one page into `~/Scans` as PDF or JPG, in colour or grey at 150, 300 or 600 dpi.
- **Printing**: the browser (and OnlyOffice) uses libcups and finds MooLux's own CUPS server on the socket `/run/cups/cups.sock` inside its filesystem (`CUPS_SERVER`; run by `desk` while the program lives, as the same user, code in `crates/moolux-desk/src/print/cups.rs`). Every printer saved with `print add` (or Printers in Settings) appears as a queue of the same name; PDF documents from the print dialog go through MooLux's own print path (the PDF as is, or redrawn for printers that do not read PDF). An extra **Save-as-PDF** queue saves the document to Downloads (useful without a printer). Only the IPP operations libcups uses exist; no login, no PPD, no queue management. Printers found on the network but not saved are not offered. Tested with a fake printer (`tests/ipp_printer.py`), `lp` and real libcups; not yet with a physical printer.

### Other programs in Software

Software also offers, only when asked, directly from their publishers and verified by
signature or checksum:

- **Python, Git, Node.js**, **Claude Code**, **Antigravity CLI (agy)**: through `moolux dev`,
  kept in `/data/dev`.
- **ArtCraft Launcher**, **VS Code**, **Remmina**, **VLC**, **OnlyOffice**, **Firefox** (ESR), **tn5250j** (5250 terminal for IBM i/AS400, needs Java), **Antigravity** (Google's agent application): installed into a separate
  Debian in `/data/apps` (an overlay on the Chromium bundle, so Chromium must be there first).

VLC and OnlyOffice can only show through X11, so they run in Xwayland (one window). The window manager inside (openbox) draws no frames and fills the Xwayland screen with the program's window, so there is no black border or second title bar; the window title is the program's name (`MOOLUX_TITLE`), not "Xwayland on :10". Programs
installed by ArtCraft Launcher appear in the Office group of the start menu.

From the command line: `sudo desk addon install|remove NAME`. The **Check for updates** button (or
`sudo desk addon check`) asks each publisher for its newest version; a row that is behind
gets an **Update** button. The Chromium bundle comes from a file, so it is updated by
installing a new bundle. No logins or credentials are copied: you sign in yourself.

## Two ISO editions
| Edition | Command | Result (`build/`) |
|---|---|---|
| MooLux CLI (text only) | `KERNEL_FLAVOR=lts ./scripts/make-iso.sh` | `moolux-cli-VERSION.iso` |
| MooLux (with the `desk` desktop) | `EDITION=gui KERNEL_FLAVOR=lts ./scripts/make-iso.sh` | `moolux-VERSION.iso` |

Without `KERNEL_FLAVOR=lts` the result is an ISO for VMs (`-vm.iso`).

## Bug reports

`moolux diag` writes `/tmp/moolux-diag-TIME.txt` (or the file you name; `--stdout` prints it): version, CPU, memory, `moolux doctor`, devices, disks, addresses, routes, kernel messages and logs. MAC addresses keep only the maker's part (also inside IPv6 addresses made from them), public IPs are cut, the computer's name and user names are replaced, and any line that looks like a password, key or Wi-Fi name is dropped. Read the file before you attach it to an issue.

## Battery

Settings → Battery: sleep after 10, 20 or 30 minutes left alone while on the battery (never by default; it counts keyboard, mouse and touch, so a film played without touching anything would sleep), the level that warns (10–30 %, 15 % by default), and what happens at 5 % unless the charger is plugged in within 30 seconds: sleep (default), shut down, or only warn. Sleeping locks the screen first. A computer without a battery, or on the mains, is left alone.

## Groups

`groupadd [-g GID] NAME`, `groupdel NAME`, `gpasswd -a|-d USER GROUP` and `usermod -aG GROUP[,GROUP] USER` (root) edit `/etc/group`. A member has the group's rights in files and devices from the next login, on the console, over SSH, with `su` and `sudo`, on the desktop and in services started `--user`. `groups [USER]` and `id` show them. The groups of the system (root, audio, nobody) and any account's main group cannot be removed; removing an account takes it out of its groups.

`sudo` and `su` record every try in `/var/log/sudo.log` (readable by root only): when, who, the command (the first 160 characters) and `ok` or why it was refused. `sudo` asks for the password every time.

## DHCP leases

A lease from a DHCP server ends, so a small process (`netctl dhcp-keep IFACE`, started by `netctl dhcp`) keeps it: it asks the server to extend it half way through, asks anyone at seven eighths, and when the lease ends or the server refuses it gives the address up and asks again until a server answers. What it does is in `/var/log/dhcp.log`. `netctl dhcp release` and a static address stop it. A lease that never ends is not renewed.
