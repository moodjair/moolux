#!/usr/bin/env python3
"""Takes the pictures in docs/img (desktop, start menu, files) from the desktop edition in QEMU.

Needs build/lts (see tests/desktop.py). Writes docs/img/desktop.png, menu.png and files.png,
or into DIR when SHOTS_OUT=DIR is set. Run it again whenever the look of the desktop changes.
"""
import os
import shutil
import time

import desktop as d
from common import ROOT
from vm import initrd_with

OUT = os.environ.get('SHOTS_OUT', ROOT + '/docs/img')


def save(name):
    from PIL import Image
    d.screen(name)
    Image.open('%s/%s.ppm' % (d.SHOTS, name)).save('%s/%s.png' % (OUT, name), optimize=True)


def main():
    os.makedirs(OUT, exist_ok=True)
    vm = d.machine(initrd_with(d.WORK, {'etc/desk.conf': b'welcome=done\n'}, base=d.INITRD), 'console=tty0 console=ttyS0')
    try:
        vm.term.read(90, until=r'# ', idle=6)
        vm.send('\r')
        vm.run('adduser --admin budi')
        vm.send('passwd budi\r', until=r'New password')
        vm.send('rahasia123\r', until=r'Retype')
        vm.send('rahasia123\r')
        vm.run('echo pointer_accel=off >> /etc/desk.conf')
        vm.send('desk --boot 2>/tmp/desk.log &\r')
        d.until(vm, 'ls /run/desk', 'modes', 60)
        time.sleep(3)
        d.type_text('rahasia123\n', 5)
        d.until(vm, 'ls /run/user/1000', 'desk.sock', 30)
        time.sleep(3)
        # Something to look at in the files, then the terminal goes away.
        d.key('ctrl-alt-t', wait=5)
        for line in ['mkdir Documents Music Pictures Videos Downloads', 'echo Rapat > Catatan.txt', 'echo ok > Daftar.md']:
            d.type_text(line + '\n', 1.5)
        d.type_text('exit\n', 3)
        d.click(72, 780, 6)   # the file explorer in the panel
        save('files')
        d.key('alt-f4', wait=3)
        save('desktop')
        d.click(40, 783, 3)   # the menu button
        save('menu')
    finally:
        vm.kill()


if __name__ == '__main__':
    try:
        main()
    finally:
        shutil.rmtree(d.WORK, ignore_errors=True)
