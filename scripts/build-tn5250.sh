#!/usr/bin/env sh
# Build build/tn5250: the 5250 terminal emulator (LGPL-2.1, github.com/tn5250/tn5250) as one
# static binary for `moorust pkg`. MooRust has no terminfo database, so the terminals it
# uses are compiled into ncurses. Needs Docker.
set -eu
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$ROOT_DIR/build"
docker run --rm --cpus="${CPUS:-4}" --memory="${MEMORY:-2g}" -v "$ROOT_DIR/build":/out -e OWNER="$(id -u):$(id -g)" alpine:3.24 sh -c '
    set -eu
    apk add -q build-base linux-headers openssl-dev openssl-libs-static ncurses ncurses-terminfo file
    cd /tmp
    wget -qO tn5250.tar.gz https://github.com/tn5250/tn5250/releases/download/v0.18.0/tn5250-0.18.0.tar.gz
    wget -qO ncurses.tar.gz https://ftp.gnu.org/gnu/ncurses/ncurses-6.5.tar.gz
    sha256sum -c - <<SUMS
b936d39d5210fe447245cf08778655a48876ae2dfcb67373910163602128a919  tn5250.tar.gz
136d91bc269a9a5785e5f9e980bc76ab57428f604ce3e5a5a90cebc767971cc6  ncurses.tar.gz
SUMS
    tar -xzf ncurses.tar.gz && tar -xzf tn5250.tar.gz
    cd ncurses-6.5
    ./configure --prefix=/opt/nc --without-shared --without-debug --disable-widec --without-ada --without-cxx-binding \
        --without-tests --without-progs --without-manpages --disable-db-install \
        --with-fallbacks=linux,xterm,xterm-256color,vt100,vt220,screen --with-terminfo-dirs=/usr/share/terminfo >/dev/null
    make -j4 >/dev/null && make install >/dev/null
    cd ../tn5250-0.18.0
    CFLAGS="-O2 -std=gnu17" CPPFLAGS="-I/opt/nc/include -I/opt/nc/include/ncurses" LDFLAGS="-L/opt/nc/lib" \
        ./configure --disable-shared --enable-static --with-ssl=/usr >/dev/null
    make -j4 LDFLAGS="-L/opt/nc/lib -all-static" >/dev/null
    bin=curses/tn5250
    strip $bin
    file $bin
    cp $bin /out/tn5250
    cp ../tn5250.tar.gz /out/tn5250-0.18.0-source.tar.gz
    chown $OWNER /out/tn5250 /out/tn5250-0.18.0-source.tar.gz
'
sha256sum "$ROOT_DIR/build/tn5250"
