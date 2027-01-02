#!/usr/bin/env python3
"""Sharing the screen from a page in Chromium, in QEMU: the desktop's question, the picture the
page gets before and after the answer, the notice that ends it, and the lock.

Needs build/lts (as tests/desktop.py) and scripts/build-chromium.sh. DESK_SHOTS=DIR keeps the
screenshots.
"""
import functools
import http.server
import json
import os
import shutil
import threading
import time
import urllib.parse

from chromium import BUNDLE, SLOW
from common import check, finish
from desktop import INITRD, WORK, click, key, machine, screen, type_text, until

PAGE = '''<!doctype html><meta charset=utf-8><title>Uji berbagi layar</title>
<body style="background:#fff"><button style="position:fixed;inset:0;font:60px sans-serif" onclick="go()">Bagikan</button>
<script>
const tell = o => fetch('HOST/report?' + encodeURIComponent(JSON.stringify(o)), {mode: 'no-cors'})
async function go() {
  try {
    const s = await navigator.mediaDevices.getDisplayMedia({video: true})
    const v = document.createElement('video')
    v.srcObject = s; v.muted = true; await v.play()
    const c = document.createElement('canvas'), g = c.getContext('2d', {willReadFrequently: true})
    setInterval(() => {
      c.width = v.videoWidth; c.height = v.videoHeight; g.drawImage(v, 0, 0)
      const d = g.getImageData(0, 0, c.width, c.height).data
      let sum = 0
      for (let i = 0; i < d.length; i += 4000) sum += d[i] + d[i + 1] + d[i + 2]
      // The red notice at the top: are the colours the right way round?
      const top = [...g.getImageData(c.width / 2 - 165, 3, 1, 1).data].slice(0, 3)
      tell({w: c.width, h: c.height, light: Math.round(sum / (d.length / 4000) / 3), top, frames: v.getVideoPlaybackQuality().totalVideoFrames})
    }, 1000)
  } catch (e) { tell({error: e.name + ': ' + e.message}) }
}
tell({loaded: 1})
</script>'''
reports = []


class Site(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        path, _, query = self.path.partition('?')
        if path != '/report':
            return super().do_GET()
        reports.append(json.loads(urllib.parse.unquote(query)))
        self.send_response(204)
        self.end_headers()


def wait(test, seconds=20):
    """The first report from now on that passes `test`."""
    at, end = len(reports), time.time() + seconds * SLOW
    while time.time() < end:
        for r in reports[at:]:
            if test(r):
                return r
        time.sleep(0.2)
    return None


def main():
    web = WORK + '/web'
    os.makedirs(web)
    os.symlink(BUNDLE, web + '/chromium.tar.gz')
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Site, directory=web))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    host = 'http://10.0.2.2:%d' % server.server_port
    with open(web + '/share.html', 'w') as f:
        f.write(PAGE.replace('HOST', host))
    vm = machine(INITRD, 'console=tty0 console=ttyS0', ['-m', '5G', '-cpu', 'max'])
    try:
        vm.term.read(90, until=r'# ', idle=6)
        vm.send('\r')
        vm.run('adduser --admin budi')
        vm.send('passwd budi\r', until=r'New password')
        vm.send('rahasia123\r', until=r'Retype')
        vm.send('rahasia123\r')
        vm.run('echo pointer_accel=off >> /etc/desk.conf; echo welcome=done >> /etc/desk.conf')
        out = vm.run('cd /data && wget -q -O - %s/chromium.tar.gz | tar -xzf - && cat /data/chromium/moolux-version' % host, 300)
        check('Chromium is there', 'deb' in out, out)
        vm.send('desk --boot 2>/tmp/desk.log &\r')
        until(vm, 'ls /run/desk', 'modes', 60)
        time.sleep(3)
        type_text('rahasia123\n', 4)
        out = until(vm, 'ls -l /run/desk', 'screen-1000', 20)
        check('the session has its screen socket, for its user alone', 'srw-------' in out and 'screen-1000' in out, out)
        key('ctrl-alt-t', wait=3)
        vm.run('mkdir -p /data/home/budi/Documents; wget -q -O /data/home/budi/Documents/share.html %s/share.html; '
               'chown -R budi /data/home/budi/Documents' % host)
        loaded = len(reports)
        type_text('desk chromium file:///data/home/budi/Documents/share.html &\n', 2)
        end = time.time() + 60 * SLOW
        while len(reports) == loaded and time.time() < end:
            time.sleep(0.5)
        check('the page loads', len(reports) > loaded, vm.run('tail -20 /tmp/desk.log'))
        time.sleep(4 * SLOW)
        screen('share-page')
        click(640, 500, 5 * SLOW)
        screen('share-picker')
        click(801, 205, 3 * SLOW)          # Entire Screen
        screen('share-entire')
        click(490, 330, 1 * SLOW)          # the one screen there is
        click(860, 606, 3 * SLOW)          # Share
        screen('share-asks')
        before = wait(lambda r: 'w' in r)
        check('before the answer the page gets a card, not the screen', before is not None and before['light'] < 80, str(before))
        click(783, 141, 2 * SLOW)          # Allow
        screen('share-on')
        first = wait(lambda r: r.get('light', 0) > 120)
        check('allowed, it gets the screen, at its size', first is not None and (first['w'], first['h']) == (1280, 800), str(reports[-2:]))
        check('in its own colours', first is not None and first['top'][0] > 150 and first['top'][2] < 90, str(first))
        time.sleep(4)
        last = reports[-1]
        rate = (last['frames'] - first['frames']) / max(1, reports.index(last) - reports.index(first))
        check('as a film (%.0f pictures a second)' % rate, rate >= 8)
        key('meta_l-l', wait=3 * SLOW)
        screen('share-locked')
        dark = wait(lambda r: 'light' in r and r['light'] < 3)
        check('a locked screen is black to the page', dark is not None, str(reports[-2:]))
        type_text('rahasia123\n', 3 * SLOW)
        again = wait(lambda r: r.get('light', 0) > 120)
        check('unlocked, it is seen again', again is not None, str(reports[-2:]))
        click(640, 10, 2 * SLOW)           # the red notice
        screen('share-stopped')
        off = wait(lambda r: 'light' in r and r['light'] < 3)
        check('a click on the notice ends it', off is not None, str(reports[-2:]))
        time.sleep(3)
        check('and it stays ended while the page goes on asking', reports[-1]['light'] < 3, str(reports[-1]))
        out = vm.run('cat /tmp/desk.log | grep -ci panicked')
        check('the desktop is well', out == '0', vm.run('tail -5 /tmp/desk.log'))
    finally:
        vm.kill()


if __name__ == '__main__':
    try:
        main()
    finally:
        shutil.rmtree(WORK, ignore_errors=True)
    finish()
