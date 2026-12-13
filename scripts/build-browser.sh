#!/usr/bin/env sh
# Build the browser bundle build/moolux-browser.tar.gz (Servo plus the libraries it needs).
# Needs Docker. On MooLux: tar -xzf moolux-browser.tar.gz -C /data, then run `desk`.
set -eu
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
docker build -q -t moolux-browser-build -f "$ROOT_DIR/scripts/browser.Dockerfile" --target build "$ROOT_DIR/scripts"
docker build -q -t moolux-browser-runtime -f "$ROOT_DIR/scripts/browser.Dockerfile" --target runtime "$ROOT_DIR/scripts"
OUT="$ROOT_DIR/build/browser"
mkdir -p "$OUT/target"
docker run --rm --cpus=8 --memory=14g -v "$ROOT_DIR":/src:ro -v "$OUT/target":/target -v servo-cargo:/root/.cargo/registry \
    -w /src/crates/moolux-browser -e CARGO_TARGET_DIR=/target moolux-browser-build cargo build --release --locked --target x86_64-unknown-linux-gnu -j8
rm -rf "$OUT/stage" 2>/dev/null || true
CONTAINER="$(docker create moolux-browser-runtime true)"
trap 'docker rm -f "$CONTAINER" >/dev/null' EXIT
# Add the program to the runtime file system and pack it as data/browser (here: browser/).
docker run --rm -v "$OUT":/out moolux-browser-runtime sh -c '
    set -e
    mkdir -p /tmp/s/browser
    cd /
    tar -cf - --exclude=./proc --exclude=./sys --exclude=./dev --exclude=./out --exclude=./tmp \
        --exclude=./usr/share/doc --exclude=./usr/share/man --exclude=./usr/share/locale --exclude=./var/lib/apt --exclude=./var/cache/apt . |
        tar -xf - -C /tmp/s/browser
    mkdir -p /tmp/s/browser/proc /tmp/s/browser/dev /tmp/s/browser/run /tmp/s/browser/tmp /tmp/s/browser/profile
    cp /out/target/x86_64-unknown-linux-gnu/release/moo-browser /tmp/s/browser/usr/bin/moo-browser
    tar -C /tmp/s -czf /out/moolux-browser.tar.gz browser'
mv "$OUT/moolux-browser.tar.gz" "$ROOT_DIR/build/moolux-browser.tar.gz"
ls -lh "$ROOT_DIR/build/moolux-browser.tar.gz"
