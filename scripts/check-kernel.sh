#!/usr/bin/env sh
# Is the Alpine kernel in kernel.lock still the newest one of the stable repository?
#   scripts/check-kernel.sh          exit 0: up to date; exit 1: a newer linux-lts exists (move it
#                                    with scripts/bump-kernel.sh); exit 2: the check could not run
# Run weekly by .github/workflows/audit.yml, so that a kernel security fix is noticed.
set -eu
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
MIRROR="${MIRROR:-https://dl-cdn.alpinelinux.org/alpine/latest-stable/main/x86_64}"
HAVE="$(awk '$1 == "linux-lts" { print $2 }' "$ROOT_DIR/kernel.lock")"
[ -n "$HAVE" ] || { echo "[kernel] kernel.lock has no linux-lts" >&2; exit 2; }
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
curl -fsSL --max-time 120 "$MIRROR/APKINDEX.tar.gz" -o "$TMP/index.tgz" || { echo "[kernel] cannot fetch $MIRROR/APKINDEX.tar.gz" >&2; exit 2; }
tar -xzOf "$TMP/index.tgz" APKINDEX 2>/dev/null > "$TMP/index" || { echo "[kernel] cannot read the package index" >&2; exit 2; }
# Records are separated by empty lines; P: is the name and V: the version.
LATEST="$(awk 'BEGIN { RS = ""; FS = "\n" } { name = ""; ver = ""; for (i = 1; i <= NF; i++) { if ($i ~ /^P:/) name = substr($i, 3); if ($i ~ /^V:/) ver = substr($i, 3) } if (name == "linux-lts") print ver }' "$TMP/index" | head -n 1)"
[ -n "$LATEST" ] || { echo "[kernel] linux-lts is not in the index" >&2; exit 2; }
if [ "$HAVE" = "$LATEST" ]; then
    echo "[kernel] up to date: linux-lts $HAVE"
else
    echo "[kernel] a newer kernel exists: linux-lts $LATEST (kernel.lock has $HAVE). Move it with scripts/bump-kernel.sh"
    exit 1
fi
