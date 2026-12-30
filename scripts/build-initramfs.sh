#!/usr/bin/env sh
set -eu

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BUILD_DIR="$ROOT_DIR/build"
ROOTFS_DIR="$BUILD_DIR/rootfs"
TARGET="x86_64-unknown-linux-musl"
BIN_DIR="$ROOT_DIR/target/$TARGET/release"
# EDITION=cli (default) is the text-only system; EDITION=gui adds the desktop.
EDITION="${EDITION:-cli}"
case "$EDITION" in cli | gui) ;; *) echo "EDITION must be cli or gui" >&2; exit 1 ;; esac
# For real hardware: KERNEL_FLAVOR=lts, the same switch make-bundle.sh takes. It picks the
# lts modules and the image make-bundle.sh packs (build/lts/initramfs[-gui].cpio.gz);
# before, only MODULES_DIR and OUTPUT did, and a bundle could carry an old image.
case "${KERNEL_FLAVOR:-virt}" in
    lts)
        [ "$EDITION" = gui ] && LTS_IMAGE=initramfs-gui.cpio.gz || LTS_IMAGE=initramfs.cpio.gz
        OUTPUT="${OUTPUT:-$BUILD_DIR/lts/$LTS_IMAGE}"
        MODULES_DIR="${MODULES_DIR:-$BUILD_DIR/lts/modules}"
        ;;
    virt) ;;
    *) echo "KERNEL_FLAVOR must be virt or lts" >&2; exit 1 ;;
esac
OUTPUT="${OUTPUT:-$BUILD_DIR/initramfs.cpio.gz}"
MODULES_DIR="${MODULES_DIR:-$BUILD_DIR/modules}"

if ! command -v cargo >/dev/null 2>&1; then
    if [ -f "$HOME/.cargo/env" ]; then
        . "$HOME/.cargo/env"
    fi
fi

echo "[build] Compiling MooLux workspace ($TARGET)..."
cargo build --manifest-path "$ROOT_DIR/Cargo.toml" --workspace --release --target "$TARGET"

echo "[build] Staging rootfs in $ROOTFS_DIR..."
rm -rf "$ROOTFS_DIR"
mkdir -p \
    "$ROOTFS_DIR/bin" \
    "$ROOTFS_DIR/usr/bin" \
    "$ROOTFS_DIR/data" \
    "$ROOTFS_DIR/var/log" \
    "$ROOTFS_DIR/dev/pts" \
    "$ROOTFS_DIR/etc/ssh" \
    "$ROOTFS_DIR/lib/modules" \
    "$ROOTFS_DIR/proc" \
    "$ROOTFS_DIR/root" \
    "$ROOTFS_DIR/run" \
    "$ROOTFS_DIR/sys" \
    "$ROOTFS_DIR/tmp"

# Homes live in /data/home (persistent); /home leads there, as programs expect.
ln -sfn /data/home "$ROOTFS_DIR/home"

cp "$BIN_DIR/init" "$ROOTFS_DIR/init"
cp "$BIN_DIR/sh" "$ROOTFS_DIR/bin/sh"
cp "$BIN_DIR/netctl" "$ROOTFS_DIR/bin/netctl"
cp "$BIN_DIR/sshd" "$ROOTFS_DIR/bin/sshd"
if [ "$EDITION" = gui ]; then
    cp "$BIN_DIR/desk" "$ROOTFS_DIR/bin/desk"
    chmod 0755 "$ROOTFS_DIR/bin/desk"
    # `print` is desk under another name (IPP printing needs desk's PDF reader).
    ln -sf desk "$ROOTFS_DIR/bin/print"
fi
cp "$BIN_DIR/svc" "$ROOTFS_DIR/bin/svc"
cp "$BIN_DIR/box" "$ROOTFS_DIR/bin/box"
cp "$BIN_DIR/moolux" "$ROOTFS_DIR/bin/moolux"
cp "$BIN_DIR/wifi" "$ROOTFS_DIR/bin/wifi"
# MooLux Web (off until `moolux-web on`): the admin panel in a browser, on 127.0.0.1 only.
cp "$BIN_DIR/moolux-web" "$ROOTFS_DIR/bin/moolux-web"
chmod 0755 "$ROOTFS_DIR/bin/moolux-web"

chmod 0755 "$ROOTFS_DIR/init" "$ROOTFS_DIR/bin/sh" "$ROOTFS_DIR/bin/netctl" "$ROOTFS_DIR/bin/sshd" "$ROOTFS_DIR/bin/svc" \
    "$ROOTFS_DIR/bin/box" "$ROOTFS_DIR/bin/moolux" "$ROOTFS_DIR/bin/wifi"
chmod 0700 "$ROOTFS_DIR/etc/ssh"

# Multi-call applets handled by /bin/sh (list mirrors APPLETS in moolux-sh)
for applet in '[' basename cat chmod chown clear cp cut date df dirname dmesg \
    du echo edit env false find free grep halt head htop id insmod kill \
    killall less ln ls lsmod mc mkdir modprobe more mount mv nano neofetch poweroff printf ps \
    pwd readlink realpath reboot rm rmdir rmmod sed seq sha256sum sleep sort \
    cksum diff fbview gunzip gzip patch tar zcat timezone \
    locale \
    stat sync tail tee test top touch tr true umount uname uniq uptime wc \
    lsblk blkid lsusb lspci hwclock who w last logger man \
    which whoami xargs yes \
    zip unzip xz unxz xzcat bzip2 bunzip2 bzcat zstd unzstd zstdcat \
    awk expr bc mktemp timeout nohup pgrep pkill watch cmp comm file \
    vi vim \
    nproc lscpu groups getent base64 md5sum sha1sum sha512sum \
    hexdump xxd od strings tree tac rev nl fold paste join split dig xdg-open; do
    ln -sf sh "$ROOTFS_DIR/bin/$applet"
done
# Every other applet the shell knows (`sh --applets` lists APPLETS in moolux-sh), so a new
# command needs no second list here.
for applet in $("$BIN_DIR/sh" --applets); do
    [ -e "$ROOTFS_DIR/bin/$applet" ] || ln -sf sh "$ROOTFS_DIR/bin/$applet"
done

# Multi-call networking symlinks handled by /bin/netctl
for applet in ping dns nslookup http telnet nc wget traceroute hostname \
    ifconfig ip route arp netstat ss ifup ifdown dhclient ntpdate router firewall; do
    ln -sf netctl "$ROOTFS_DIR/bin/$applet"
done

# Service manager and time sync handled by /bin/svc
for applet in service svcd ntp; do
    ln -sf svc "$ROOTFS_DIR/bin/$applet"
done

cp "$ROOT_DIR/scripts/sysctl.conf" "$ROOTFS_DIR/etc/sysctl.conf"
mkdir -p "$ROOTFS_DIR/etc/moolux"
cp "$ROOT_DIR/scripts/swap.conf" "$ROOTFS_DIR/etc/moolux/swap.conf"
cp "$ROOT_DIR/scripts/motd" "$ROOTFS_DIR/etc/motd"
cp "$ROOT_DIR/scripts/motd.id" "$ROOTFS_DIR/etc/motd.id"
cp "$ROOT_DIR/scripts/profile" "$ROOTFS_DIR/etc/profile"

# Standard Linux paths expected by #!/usr/bin/env scripts and agents (e.g. agy, claude).
ln -sf sh "$ROOTFS_DIR/bin/bash"
ln -sf /bin/env "$ROOTFS_DIR/usr/bin/env"
ln -sf /bin/sh "$ROOTFS_DIR/usr/bin/sh"
ln -sf /bin "$ROOTFS_DIR/sbin"
ln -sf /bin "$ROOTFS_DIR/usr/sbin"

# Freedesktop os-release & default official update channel. `latest` is the channel
# publish-release.sh fills by default; an image pointed at a channel nobody publishes never
# gets an update (7.1.14 shipped pointing at `stable`, which did not exist).
VERSION_STR="$(cat "$ROOT_DIR/VERSION")"
printf 'NAME="MooLux"\nID=moolux\nVERSION="%s"\nVERSION_ID="%s"\nPRETTY_NAME="MooLux %s"\nHOME_URL="https://github.com/moodjair/moolux"\nBUG_REPORT_URL="https://github.com/moodjair/moolux/issues"\n' \
    "$VERSION_STR" "$VERSION_STR" "$VERSION_STR" > "$ROOTFS_DIR/etc/os-release"
printf 'source=https://github.com/moodjair/moolux/releases/download/%s\n' "${UPDATE_CHANNEL:-latest}" > "$ROOTFS_DIR/etc/update.conf"

# Installer support: bootloader images and an empty data filesystem (needs GRUB and
# e2fsprogs on the build host).
PATH="$PATH:/usr/sbin:/sbin"
if command -v grub-mkimage >/dev/null 2>&1 && [ -f /usr/lib/grub/i386-pc/boot.img ] &&
    [ -d /usr/lib/grub/x86_64-efi ] && command -v mkfs.ext4 >/dev/null 2>&1; then
    LIB="$ROOTFS_DIR/usr/lib/moolux"
    mkdir -p "$LIB"
    GRUB_MODULES="part_gpt fat normal linux serial terminal loadenv test echo configfile all_video"
    cp /usr/lib/grub/i386-pc/boot.img "$LIB/boot.img"
    grub-mkimage -O i386-pc -p '(,gpt2)/grub' -o "$LIB/core.img" biosdisk $GRUB_MODULES
    grub-mkimage -O x86_64-efi -p /grub -o "$LIB/BOOTX64.EFI" $GRUB_MODULES
    EMPTY="$(mktemp)"
    truncate -s 64M "$EMPTY"
    fixed=
    if [ -n "${SOURCE_DATE_EPOCH:-}" ]; then
        # No random identifiers and no clock in the empty file system.
        id="$(printf '%08x-0000-4000-8000-000000000000' "$SOURCE_DATE_EPOCH")"
        fixed="-U $id -E hash_seed=$id"
    fi
    E2FSPROGS_FAKE_TIME="${SOURCE_DATE_EPOCH:-}" mkfs.ext4 -q -F -b 4096 -O 64bit,metadata_csum -L MOOPERSIST $fixed "$EMPTY"
    gzip -9 -n -c "$EMPTY" > "$LIB/data.ext4.gz"
    rm -f "$EMPTY"
else
    echo "[build] Note: GRUB or e2fsprogs missing, 'moolux install' will not work in this image"
fi

# Optional boot-time network configuration
if [ -n "${NETWORK_CONF:-}" ]; then
    cp "$NETWORK_CONF" "$ROOTFS_DIR/etc/network.conf"
fi

# Multi-call SSH client & keygen symlinks handled by /bin/sshd
ln -sf sshd "$ROOTFS_DIR/bin/ssh"
ln -sf moolux "$ROOTFS_DIR/bin/curl"
ln -sf sshd "$ROOTFS_DIR/bin/ssh-keygen"
ln -sf sshd "$ROOTFS_DIR/bin/ssh-agent"
ln -sf sshd "$ROOTFS_DIR/bin/ssh-add"
ln -sf sshd "$ROOTFS_DIR/bin/passwd"
ln -sf sshd "$ROOTFS_DIR/bin/login"
ln -sf sshd "$ROOTFS_DIR/bin/adduser"
ln -sf sshd "$ROOTFS_DIR/bin/deluser"
for applet in useradd userdel chpasswd; do ln -sf sshd "$ROOTFS_DIR/bin/$applet"; done
ln -sf sshd "$ROOTFS_DIR/bin/groupadd"
ln -sf sshd "$ROOTFS_DIR/bin/groupdel"
ln -sf sshd "$ROOTFS_DIR/bin/gpasswd"
ln -sf sshd "$ROOTFS_DIR/bin/usermod"
# File copies: scp (client, and the far end of `scp -O` via -t/-f), sftp, the SFTP subsystem.
ln -sf sshd "$ROOTFS_DIR/bin/scp"
ln -sf sshd "$ROOTFS_DIR/bin/sftp"
ln -sf sshd "$ROOTFS_DIR/bin/sftp-server"

# su and sudo are their own small program: it alone runs with root's rights for others.
cp "$BIN_DIR/su" "$ROOTFS_DIR/bin/su"
chmod 4755 "$ROOTFS_DIR/bin/su"
ln -sf su "$ROOTFS_DIR/bin/sudo"
ln -sf su "$ROOTFS_DIR/bin/mypasswd"
cp "$BIN_DIR/sound" "$ROOTFS_DIR/bin/sound"
chmod 0755 "$ROOTFS_DIR/bin/sound"
# Bluetooth keyboards, mice and game controllers (`bt daemon` runs while /etc/bluetooth exists).
cp "$BIN_DIR/bt" "$ROOTFS_DIR/bin/bt"
chmod 0755 "$ROOTFS_DIR/bin/bt"
ln -sf bt "$ROOTFS_DIR/bin/bluetooth"

# Alpine's musl loader (for musl programs such as Claude Code and the packages of
# `moolux dev`) and the CA certificates, both checked against Alpine's signing key.
ALPINE_DIR="$BUILD_DIR/alpine"
ALPINE_MIRROR="${ALPINE_MIRROR:-https://dl-cdn.alpinelinux.org/alpine/latest-stable/main/x86_64}"
mkdir -p "$ALPINE_DIR"
if [ ! -f "$ALPINE_DIR/musl.apk" ] || [ ! -f "$ALPINE_DIR/ca.apk" ]; then
    curl -fsSL "$ALPINE_MIRROR/APKINDEX.tar.gz" -o "$ALPINE_DIR/APKINDEX.tar.gz"
    for pair in musl:musl ca:ca-certificates-bundle; do
        file="${pair%%:*}"; pkg="${pair#*:}"
        ver="$(python3 "$ROOT_DIR/scripts/verify-apk.py" index "$ALPINE_DIR/APKINDEX.tar.gz" "$pkg")"
        curl -fsSL "$ALPINE_MIRROR/$pkg-$ver.apk" -o "$ALPINE_DIR/$file.apk.part"
        python3 "$ROOT_DIR/scripts/verify-apk.py" package "$ALPINE_DIR/APKINDEX.tar.gz" "$pkg" "$ALPINE_DIR/$file.apk.part"
        mv "$ALPINE_DIR/$file.apk.part" "$ALPINE_DIR/$file.apk"
    done
fi
mkdir -p "$ROOTFS_DIR/lib" "$ROOTFS_DIR/etc/ssl/certs"
tar -xizf "$ALPINE_DIR/musl.apk" -C "$ROOTFS_DIR" lib/ld-musl-x86_64.so.1 2>/dev/null
ln -sf ld-musl-x86_64.so.1 "$ROOTFS_DIR/lib/libc.musl-x86_64.so.1"
tar -xizf "$ALPINE_DIR/ca.apk" -C "$ROOTFS_DIR" etc/ssl/certs/ca-certificates.crt 2>/dev/null
ln -sf certs/ca-certificates.crt "$ROOTFS_DIR/etc/ssl/cert.pem"

# Which build this is: updates are compared by `serial` (UTC build time), so that an older
# image is never installed over a newer one. The same file goes beside the initramfs for
# scripts/make-bundle.sh, which puts it in the signed bundle (copied after packing).
mkdir -p "$ROOTFS_DIR/usr/lib/moolux"
# With SOURCE_DATE_EPOCH (for example `git log -1 --format=%ct`) the same sources give the
# same image, byte for byte; without it the build is stamped with the time now.
printf 'version=%s\nserial=%s\n' "$(cat "$ROOT_DIR/VERSION")" "$(date -u ${SOURCE_DATE_EPOCH:+-d "@$SOURCE_DATE_EPOCH"} +%Y%m%d%H%M%S)" > "$ROOTFS_DIR/usr/lib/moolux/release"

# With a signing key on this machine (scripts/make-bundle.sh makes it), the image only
# accepts updates signed with it.
UPDATE_KEY="${UPDATE_KEY:-$HOME/.config/moolux/update.key}"
if [ -f "$UPDATE_KEY" ]; then
    mkdir -p "$ROOTFS_DIR/usr/lib/moolux"
    # The last 32 bytes of the DER form are the key itself.
    openssl pkey -in "$UPDATE_KEY" -pubout -outform DER | tail -c 32 > "$ROOTFS_DIR/usr/lib/moolux/update.pub"
    # Changing keys: EXTRA_UPDATE_PUBKEYS lists public keys (PEM) that are trusted too.
    for extra in ${EXTRA_UPDATE_PUBKEYS:-}; do
        openssl pkey -pubin -in "$extra" -pubout -outform DER | tail -c 32 >> "$ROOTFS_DIR/usr/lib/moolux/update.pub"
    done
fi

# Optional extra tools: EXTRA_BIN=dir copies static x86_64 binaries into /bin
if [ -n "${EXTRA_BIN:-}" ]; then
    [ -d "$EXTRA_BIN" ] || { echo "[build] EXTRA_BIN is not a directory: $EXTRA_BIN" >&2; exit 1; }
    for tool in "$EXTRA_BIN"/*; do
        [ -f "$tool" ] || continue
        name="$(basename "$tool")"
        if [ -e "$ROOTFS_DIR/bin/$name" ] || [ -L "$ROOTFS_DIR/bin/$name" ]; then
            echo "[build] EXTRA_BIN: '$name' would replace a built-in command" >&2
            exit 1
        fi
        case "$(file -Lb "$tool")" in
            ELF*x86-64*static*) ;;
            *) echo "[build] EXTRA_BIN: '$name' is not a static x86_64 binary" >&2; exit 1 ;;
        esac
        cp "$tool" "$ROOTFS_DIR/bin/$name"
        chmod 0755 "$ROOTFS_DIR/bin/$name"
        echo "[build] Added extra tool: $name"
    done
fi

# Nobody can log in over SSH to a released image until its owner adds a key or a password.
# Only when asked: AUTHORIZED_KEYS=/path/to/file, or AUTHORIZED_KEYS=host for this machine's
# ~/.ssh/*.pub (development). Whoever holds such a key is root on every machine built from it.
AUTH_DST="$ROOTFS_DIR/etc/ssh/authorized_keys"
if [ -n "${AUTHORIZED_KEYS:-}" ]; then
    if [ "$AUTHORIZED_KEYS" = host ]; then
        cat "$HOME/.ssh"/*.pub > "$AUTH_DST"
    else
        cp "$AUTHORIZED_KEYS" "$AUTH_DST"
    fi
    chmod 0600 "$AUTH_DST"
    echo "[build] WARNING: bundled $(grep -cve '^[[:space:]]*$' "$AUTH_DST" || true) SSH public key(s): do not give this image to others"
fi

if [ -d "$MODULES_DIR" ]; then
    if [ ! -f "$MODULES_DIR/modules.dep" ]; then
        echo "[build] $MODULES_DIR is from an older version: run scripts/fetch-kernel.sh again" >&2
        exit 1
    fi
    cp "$MODULES_DIR"/*.ko.gz "$MODULES_DIR/modules.dep" "$MODULES_DIR/modules.alias" "$ROOTFS_DIR/lib/modules/"
    FIRMWARE_DIR="$(dirname "$MODULES_DIR")/firmware"
    if [ -d "$FIRMWARE_DIR" ]; then
        mkdir -p "$ROOTFS_DIR/lib/firmware"
        cp -a "$FIRMWARE_DIR/." "$ROOTFS_DIR/lib/firmware/"
    fi
    if [ "$EDITION" = gui ]; then
        if [ -d "$FIRMWARE_DIR-desktop" ]; then
            mkdir -p "$ROOTFS_DIR/lib/firmware"
            cp -a "$FIRMWARE_DIR-desktop/." "$ROOTFS_DIR/lib/firmware/"
        fi
    elif [ -f "$MODULES_DIR/desktop.list" ]; then
        # The desktop's own drivers, and their lines in the lists, stay out of the text-only image.
        M="$ROOTFS_DIR/lib/modules"
        while read -r name; do rm -f "$M/$name.ko.gz"; done < "$MODULES_DIR/desktop.list"
        awk 'FILENAME == ARGV[1] { out[$1 ":"] = 1; out[$1] = 1; next } !($1 in out)' "$MODULES_DIR/desktop.list" "$MODULES_DIR/modules.dep" > "$M/modules.dep"
        awk 'FILENAME == ARGV[1] { out[$1] = 1; next } !($NF in out)' "$MODULES_DIR/desktop.list" "$MODULES_DIR/modules.alias" > "$M/modules.alias"
    fi
fi

mkdir -p "$(dirname "$OUTPUT")"
OUTPUT="$(cd "$(dirname "$OUTPUT")" && pwd)/$(basename "$OUTPUT")"
echo "[build] Packing $OUTPUT..."
(
    cd "$ROOTFS_DIR"
    reproducible=
    if [ -n "${SOURCE_DATE_EPOCH:-}" ]; then
        # One time for every file, and no inode numbers of this machine.
        find . -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
        reproducible=--reproducible
    fi
    squeeze() { if [ "${INITRAMFS_COMP:-zstd}" = zstd ] && command -v zstd >/dev/null 2>&1; then zstd -T0 -19 -q; else gzip -9 -n; fi; }
    pack() { LC_ALL=C sort -z | cpio --null -o --format=newc -R 0:0 $reproducible 2>/dev/null; }
    # The base is always packed the same way, with one fixed time (not the build's, not
    # SOURCE_DATE_EPOCH) and no inode numbers: the same modules and firmware then give the
    # same bytes in every build, which is what a delta update (make-bundle.sh DELTA=1)
    # checks the running slot against. Without this every build had another base and the
    # delta was never taken.
    BASE_TIME=1767225600 # 2026-01-01 00:00 UTC
    pack_base() { LC_ALL=C sort -z | cpio --null -o --format=newc -R 0:0 --reproducible 2>/dev/null; }
    rm -f "$OUTPUT.user" "$OUTPUT.layers"
    if [ -d lib/modules ] && [ -n "$(ls lib/modules 2>/dev/null)" ]; then
        # Two layers, one after the other (the kernel unpacks concatenated archives): first the
        # userspace with every directory, then the base, the kernel modules and the firmware.
        # An update that leaves the kernel alone can then carry only the first (make-bundle.sh
        # DELTA=1), about a tenth of the size.
        find . \( -path './lib/modules/*' -o -path './lib/firmware/*' \) -prune -o -print0 | pack | squeeze > "$OUTPUT.user"
        # (|| true: an image without firmware, such as the QEMU one, has no such folder.)
        find ./lib/modules ./lib/firmware -mindepth 1 -exec touch -h -d "@$BASE_TIME" {} + 2>/dev/null || true
        find ./lib/modules ./lib/firmware -mindepth 1 -print0 2>/dev/null | pack_base | squeeze > "$OUTPUT.base"
        cat "$OUTPUT.user" "$OUTPUT.base" > "$OUTPUT"
        printf 'base_size=%s\nbase_sha256=%s\n' "$(wc -c < "$OUTPUT.base" | tr -d ' ')" "$(sha256sum "$OUTPUT.base" | cut -d' ' -f1)" > "$OUTPUT.layers"
        rm -f "$OUTPUT.base"
    else
        find . -print0 | pack | squeeze > "$OUTPUT"
    fi
)

echo "[build] Done: $OUTPUT ($(du -h "$OUTPUT" | cut -f1))"
cp "$ROOTFS_DIR/usr/lib/moolux/release" "$OUTPUT.release"
