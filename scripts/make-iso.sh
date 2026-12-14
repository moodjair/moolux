#!/usr/bin/env sh
# Build a hybrid ISO that boots on BIOS and UEFI, from CD or written to a USB stick.
# Needs: grub-mkrescue (grub-pc-bin, grub-efi-amd64-bin), xorriso, mtools.
#
# Two editions: EDITION=cli (default) builds "MooLux CLI", EDITION=gui builds "MooLux"
# with the desktop.
#
# For real hardware (add EDITION=gui to the second command for the desktop):
#   KERNEL_FLAVOR=lts ./scripts/fetch-kernel.sh
#   KERNEL_FLAVOR=lts ./scripts/make-iso.sh
#   sudo dd if=build/moolux-cli-$(cat VERSION).iso of=/dev/sdX bs=4M oflag=sync   # ERASES /dev/sdX
set -eu

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
FLAVOR="${KERNEL_FLAVOR:-virt}"
case "$FLAVOR" in
    virt) SRC="$ROOT_DIR/build" ;;
    lts) SRC="$ROOT_DIR/build/lts" ;;
    *) echo "KERNEL_FLAVOR must be virt or lts" >&2; exit 1 ;;
esac
VERSION="$(cat "$ROOT_DIR/VERSION")"
# moolux-cli-VERSION.iso is for real hardware (lts kernel); -vm is for QEMU and other virtual machines.
EDITION="${EDITION:-cli}"
case "$EDITION" in
    cli) BASE=moolux-cli TITLE="MooLux CLI" INITRD="initramfs.cpio.gz" ;;
    gui) BASE=moolux TITLE="MooLux" INITRD="initramfs-gui.cpio.gz" ;;
    *) echo "EDITION must be cli or gui" >&2; exit 1 ;;
esac
case "$FLAVOR" in lts) NAME="$BASE-$VERSION" ;; *) NAME="$BASE-$VERSION-vm" ;; esac
ISO="${ISO:-$ROOT_DIR/build/$NAME.iso}"

[ -f "$SRC/bzImage" ] || { echo "Run KERNEL_FLAVOR=$FLAVOR ./scripts/fetch-kernel.sh first" >&2; exit 1; }
for tool in grub-mkrescue xorriso mformat; do
    command -v "$tool" >/dev/null 2>&1 || { echo "Missing tool: $tool" >&2; exit 1; }
done

EDITION="$EDITION" MODULES_DIR="$SRC/modules" OUTPUT="$SRC/$INITRD" "$ROOT_DIR/scripts/build-initramfs.sh"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/boot/grub"
cp "$SRC/bzImage" "$STAGE/boot/"
cp "$SRC/$INITRD" "$STAGE/boot/initramfs.cpio.gz"

# The last console= is the one that gets the shell.
cat > "$STAGE/boot/grub/grub.cfg" <<CFG
set timeout=3
set default=0
insmod all_video
# BIOS starts in text mode: ask for a picture, or a card without a driver has no desktop.
if [ "\$grub_platform" = pc ]; then
    set gfxpayload=1024x768x32,auto
else
    set gfxpayload=keep
fi
# Show the menu on the serial port too, if there is one.
if serial --unit=0 --speed=115200; then
    terminal_input console serial
    terminal_output console serial
fi

menuentry "$TITLE $VERSION" {
    linux /boot/bzImage quiet loglevel=3 console=ttyS0,115200 console=tty0 moolux.wait=5
    initrd /boot/initramfs.cpio.gz
}
submenu "Advanced options" {
    menuentry "$TITLE $VERSION (safe graphics, no video driver)" {
        linux /boot/bzImage console=ttyS0,115200 console=tty0 nomodeset moolux.wait=5
        initrd /boot/initramfs.cpio.gz
    }
    menuentry "$TITLE $VERSION (ignore the persistent disk)" {
        linux /boot/bzImage console=ttyS0,115200 console=tty0 moolux.nopersist
        initrd /boot/initramfs.cpio.gz
    }
    menuentry "$TITLE $VERSION (MooLux Rescue, recovery shell)" {
        linux /boot/bzImage console=ttyS0,115200 console=tty0 moolux.rescue moolux.wait=5
        initrd /boot/initramfs.cpio.gz
    }
    menuentry "$TITLE $VERSION (serial console, 115200)" {
        linux /boot/bzImage console=tty0 console=ttyS0,115200 moolux.wait=5
        initrd /boot/initramfs.cpio.gz
    }
    menuentry "$TITLE $VERSION (serial console, ignore the persistent disk)" {
        linux /boot/bzImage console=tty0 console=ttyS0,115200 moolux.nopersist
        initrd /boot/initramfs.cpio.gz
    }
CFG

if [ "$EDITION" = gui ]; then
    cat >> "$STAGE/boot/grub/grub.cfg" <<CFG
    menuentry "$TITLE $VERSION (text console, no desktop)" {
        linux /boot/bzImage console=ttyS0,115200 console=tty0 moolux.text moolux.wait=5
        initrd /boot/initramfs.cpio.gz
    }
CFG
fi

echo "}" >> "$STAGE/boot/grub/grub.cfg"

grub-mkrescue -o "$ISO" "$STAGE" >/dev/null 2>&1 || { echo "grub-mkrescue failed" >&2; exit 1; }
echo "[iso] Done: $ISO ($(du -h "$ISO" | cut -f1))"
