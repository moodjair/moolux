#!/usr/bin/env sh
# Turn a signed bundle into an update source: a folder to put on a web server or on a USB
# stick, with the manifest that `moolux update check` and Settings > Update read.
#   KERNEL_FLAVOR=lts EDITION=gui ./scripts/make-bundle.sh
#   ./scripts/make-release.sh build/moolux-0.8.0.bundle build/release
# Serve build/release at the address in Settings > Update (or `moolux update source URL`),
# or copy it to a stick as the folder `moolux-update` (source `usb`).
#
# Signing scheme: one Ed25519 key. The private half (~/.config/moolux/update.key, made by
# make-bundle.sh) stays here; the public half is built into every image as
# /usr/lib/moolux/update.pub. The key signs (1) the bundle's SHA256SUMS, which cover the
# kernel, the initramfs and the `release` note, and (2) this manifest, which names the
# bundle with its size and SHA-256. An image only installs what both signatures and all
# checksums confirm, and only if its build number is higher than the running one.
set -eu

BUNDLE="${1:?usage: make-release.sh BUNDLE OUTDIR}"
OUT="${2:?usage: make-release.sh BUNDLE OUTDIR}"
KEY="${UPDATE_KEY:-$HOME/.config/moolux/update.key}"
[ -f "$KEY" ] || { echo "[release] no signing key at $KEY (scripts/make-bundle.sh makes it)" >&2; exit 1; }
[ -f "$BUNDLE" ] || { echo "[release] $BUNDLE does not exist" >&2; exit 1; }

NAME="$(basename "$BUNDLE")"
case "$NAME" in *[!A-Za-z0-9._-]* | .*) echo "[release] the bundle's file name may only have letters, digits . _ -" >&2; exit 1 ;; esac
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
tar -C "$TMP" -xf "$BUNDLE" release
VERSION="$(sed -n 's/^version=//p' "$TMP/release")"
SERIAL="$(sed -n 's/^serial=//p' "$TMP/release")"
[ -n "$VERSION" ] && [ -n "$SERIAL" ] || { echo "[release] the bundle has no release note: make it with scripts/make-bundle.sh" >&2; exit 1; }

mkdir -p "$OUT"
cp "$BUNDLE" "$OUT/$NAME"
SIZE="$(wc -c < "$BUNDLE" | tr -d ' ')"
SUM="$(sha256sum "$BUNDLE" | cut -d' ' -f1)"
printf 'moolux-manifest 1\nversion=%s\nserial=%s\nbundle=%s\nsize=%s\nsha256=%s\n' "$VERSION" "$SERIAL" "$NAME" "$SIZE" "$SUM" > "$OUT/manifest"
# A userspace-only bundle made from the same build (make-bundle.sh with DELTA=1), if there is one
# beside it, is offered too; systems that cannot use it, and older ones, take the whole bundle.
DELTA="${BUNDLE%.bundle}.delta.bundle"
if [ -f "$DELTA" ]; then
    DNAME="$(basename "$DELTA")"
    tar -C "$TMP" -xf "$DELTA" release
    [ "$(sed -n 's/^serial=//p' "$TMP/release")" = "$SERIAL" ] || { echo "[release] $DNAME is not of the same build as $NAME" >&2; exit 1; }
    cp "$DELTA" "$OUT/$DNAME"
    printf 'delta=%s\ndelta_size=%s\ndelta_sha256=%s\n' "$DNAME" "$(wc -c < "$DELTA" | tr -d ' ')" "$(sha256sum "$DELTA" | cut -d' ' -f1)" >> "$OUT/manifest"
fi
openssl pkeyutl -sign -rawin -inkey "$KEY" -in "$OUT/manifest" -out "$OUT/manifest.sig"
echo "[release] $OUT: manifest, manifest.sig, $NAME (version $VERSION, build $SERIAL)"
