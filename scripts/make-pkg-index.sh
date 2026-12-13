#!/usr/bin/env sh
# The list `moorust pkg check` downloads: build/pkg-index/pkg.list and pkg.list.sig, from
# crates/moorust-os/src/pkg_index.rs and the pinned programs of crates/moorust-desk/src/apps.rs, signed with the update key (see make-bundle.sh). Put both
# files in the GitHub release `pkg-index`. Only systems built with the same key accept them.
set -eu
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
KEY="${UPDATE_KEY:-$HOME/.config/moorust/update.key}"
OUT="$ROOT_DIR/build/pkg-index"
[ -f "$KEY" ] || { echo "[pkg-index] no signing key at $KEY" >&2; exit 1; }
mkdir -p "$OUT"
{
    echo "moorust-pkg 1 $(date -u +%Y%m%d%H%M%S)"
    # The versions of Software's pinned programs, from their entries in apps.rs.
    awk -F'"' '/^        id: "/ { id = $2 } /^            version: "/ { v = $2 } /^            url: "/ { u = $2 }
        /^            sha256: "/ { print id, v, $2, "@app", u, "Software" }' "$ROOT_DIR/crates/moorust-desk/src/apps.rs"
    sed -n '/^const INDEX: &str = "\\$/,/^";$/p' "$ROOT_DIR/crates/moorust-os/src/pkg_index.rs" | sed '1d;$d;s/\\n\\$//'
} > "$OUT/pkg.list"
openssl pkeyutl -sign -rawin -inkey "$KEY" -in "$OUT/pkg.list" -out "$OUT/pkg.list.sig"
echo "[pkg-index] $OUT: pkg.list ($(($(wc -l < "$OUT/pkg.list") - 1)) programs), pkg.list.sig"
