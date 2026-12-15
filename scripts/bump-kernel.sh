#!/usr/bin/env sh
# Move kernel.lock to the newest Alpine kernel and firmware, and keep the move only if the
# tests still pass. Nothing is committed; look at `git diff kernel.lock` afterwards.
#   ./scripts/bump-kernel.sh              (both kernels, then the `basic` and `storage` QEMU groups)
#   BUMP_TESTS="basic wifi desktop" ./scripts/bump-kernel.sh
#   BUMP_TESTS= ./scripts/bump-kernel.sh  (no tests: for a machine that cannot run QEMU)
set -eu

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"
TESTS="${BUMP_TESTS-basic storage}"
BEFORE="$(mktemp)"
trap 'rm -f "$BEFORE"' EXIT
if [ -f kernel.lock ]; then cp kernel.lock "$BEFORE"; else : > "$BEFORE"; fi

restore() {
    if [ -s "$BEFORE" ]; then cp "$BEFORE" kernel.lock; else rm -f kernel.lock; fi
    echo "[bump] kernel.lock put back as it was" >&2
}

for flavor in virt lts; do
    echo "[bump] fetching the newest linux-$flavor"
    KERNEL_BUMP=1 KERNEL_FLAVOR="$flavor" ./scripts/fetch-kernel.sh || { restore; exit 1; }
done

if [ -n "$TESTS" ]; then
    echo "[bump] building the virt CLI image and running: $TESTS"
    { KERNEL_FLAVOR=virt ./scripts/make-iso.sh && python3 tests/qemu.py $TESTS; } || { restore; echo "[bump] tests failed, the old lock stays" >&2; exit 1; }
fi

if cmp -s "$BEFORE" kernel.lock; then
    echo "[bump] Alpine has nothing newer than kernel.lock"
else
    echo "[bump] done; review and commit:"
    git --no-pager diff --stat -- kernel.lock 2>/dev/null || true
fi
