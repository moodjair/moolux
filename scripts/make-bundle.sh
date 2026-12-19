#!/usr/bin/env sh
# A signed update bundle for installed systems: build/moolux[-cli]-VERSION.bundle
#   KERNEL_FLAVOR=lts EDITION=gui ./scripts/make-bundle.sh      (build the ISO or image first)
#   KERNEL_FLAVOR=lts EDITION=gui DELTA=1 ./scripts/make-bundle.sh
#       the same update as a userspace-only bundle, build/NAME-VERSION.delta.bundle (about a tenth
#       of the size): it has the first layer of the initramfs and names, in its signed release
#       note, the kernel and the base layer (modules, firmware) it was made against. A system
#       whose slot has exactly those takes it; any other fetches the whole bundle.
# The private key is made on first use in ~/.config/moolux/update.key. Keep it safe and
# backed up: systems built with its public half only accept updates signed with it.
set -eu

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BUILD_DIR="$ROOT_DIR/build"
FLAVOR="${KERNEL_FLAVOR:-virt}"
EDITION="${EDITION:-cli}"
KEY="${UPDATE_KEY:-$HOME/.config/moolux/update.key}"
case "$FLAVOR" in lts) DIR="$BUILD_DIR/lts" ;; *) DIR="$BUILD_DIR" ;; esac
case "$EDITION" in gui) INITRD="$DIR/initramfs-gui.cpio.gz"; NAME=moolux ;; *) INITRD="$DIR/initramfs.cpio.gz"; NAME=moolux-cli ;; esac
[ "$FLAVOR" = lts ] || NAME="$NAME-vm"
OUT="$BUILD_DIR/$NAME-$(cat "$ROOT_DIR/VERSION").bundle"

if [ ! -f "$KEY" ]; then
    mkdir -p "$(dirname "$KEY")"
    (umask 077; openssl genpkey -algorithm ed25519 -out "$KEY")
    echo "[bundle] New signing key: $KEY (back it up; rebuild the image so it carries the public half)"
fi

if [ "${DELTA:-}" = 1 ]; then
    OUT="${OUT%.bundle}.delta.bundle"
    [ -f "$INITRD.user" ] && [ -f "$INITRD.layers" ] || { echo "[bundle] $INITRD.user/.layers are missing: build the image again with kernel modules (a build without them has one layer)" >&2; exit 1; }
fi
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
# Written by build-initramfs.sh next to the initramfs: the build the image says it is.
[ -f "$INITRD.release" ] || { echo "[bundle] $INITRD.release is missing: build the image again" >&2; exit 1; }
# An image from before the last change is not bundled by mistake: its version must be
# this one, and no program may be newer than it (STALE_OK=1 to bundle it all the same).
BUILT="$(sed -n 's/^version=//p' "$INITRD.release")"
if [ "$BUILT" != "$(cat "$ROOT_DIR/VERSION")" ] && [ "${STALE_OK:-}" != 1 ]; then
    echo "[bundle] $INITRD is version $BUILT, VERSION says $(cat "$ROOT_DIR/VERSION"): build it again (KERNEL_FLAVOR=$FLAVOR EDITION=$EDITION ./scripts/build-initramfs.sh)" >&2
    exit 1
fi
NEWER="$(find "$ROOT_DIR/target/x86_64-unknown-linux-musl/release" -maxdepth 1 -type f -perm -u+x -newer "$INITRD" 2>/dev/null | head -1)"
if [ -n "$NEWER" ] && [ "${STALE_OK:-}" != 1 ]; then
    echo "[bundle] $NEWER is newer than $INITRD: build the image again (KERNEL_FLAVOR=$FLAVOR EDITION=$EDITION ./scripts/build-initramfs.sh)" >&2
    exit 1
fi
if [ "${DELTA:-}" = 1 ]; then
    cp "$INITRD.user" "$STAGE/userspace"
    {
        cat "$INITRD.release"
        echo "kernel=$(sha256sum "$DIR/bzImage" | cut -d' ' -f1)"
        sed -n 's/^base_sha256=/base=/p;s/^base_size=/base_size=/p' "$INITRD.layers"
    } > "$STAGE/release"
    (cd "$STAGE" && sha256sum userspace release > SHA256SUMS)
    FILES="userspace release SHA256SUMS SHA256SUMS.sig"
else
    cp "$DIR/bzImage" "$STAGE/vmlinuz"
    cp "$INITRD" "$STAGE/initrd"
    cp "$INITRD.release" "$STAGE/release"
    (cd "$STAGE" && sha256sum vmlinuz initrd release > SHA256SUMS)
    FILES="vmlinuz initrd release SHA256SUMS SHA256SUMS.sig"
fi
openssl pkeyutl -sign -rawin -inkey "$KEY" -in "$STAGE/SHA256SUMS" -out "$STAGE/SHA256SUMS.sig"
# A fixed time and owner when the build is to be reproducible.
tar -C "$STAGE" ${SOURCE_DATE_EPOCH:+--mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner} -cf "$OUT" $FILES
echo "[bundle] Done: $OUT ($(du -h "$OUT" | cut -f1))"
