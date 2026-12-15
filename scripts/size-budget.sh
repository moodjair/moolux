#!/usr/bin/env sh
# Fails when an image has grown past its budget (the sizes of 7.0 with the lts kernel's firmware, plus room).
#   scripts/size-budget.sh            checks what is in build/
# Budgets are in MiB and can be set from outside: CLI_MAX, GUI_MAX, ISO_MAX.
set -eu
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
CLI_MAX="${CLI_MAX:-45}"
GUI_MAX="${GUI_MAX:-160}"
ISO_MAX="${ISO_MAX:-400}"
fail=0
check() {
    [ -f "$1" ] || return 0
    size=$(( $(wc -c < "$1") / 1048576 ))
    if [ "$size" -gt "$3" ]; then
        echo "[size] $2: $size MiB is over the budget of $3 MiB ($1)" >&2
        fail=1
    else
        echo "[size] $2: $size MiB (budget $3)"
    fi
}
for f in "$ROOT_DIR"/build/initramfs.cpio.gz "$ROOT_DIR"/build/lts/initramfs.cpio.gz; do check "$f" "CLI initramfs" "$CLI_MAX"; done
for f in "$ROOT_DIR"/build/initramfs-gui.cpio.gz "$ROOT_DIR"/build/lts/initramfs-gui.cpio.gz; do check "$f" "GUI initramfs" "$GUI_MAX"; done
for f in "$ROOT_DIR"/build/*.iso; do [ -f "$f" ] && check "$f" "ISO $(basename "$f")" "$ISO_MAX"; done
exit "$fail"
