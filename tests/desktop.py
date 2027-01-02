#!/usr/bin/env python3
"""The desktop edition in QEMU, driven by keyboard and mouse and checked from the serial shell.

Needs build/lts (KERNEL_FLAVOR=lts EDITION=gui scripts/make-iso.sh). The browser steps run
only when build/moolux-browser.tar.gz is there. DESK_SHOTS=DIR keeps the screenshots.
"""
import functools
import http.server
import io
import math
import os
import shutil
import struct
import subprocess
import tempfile
import threading
import time
import wave
import zlib

from common import ROOT, check, finish
from qemu import monitor
from vm import VM, initrd_with

KERNEL = ROOT + '/build/lts/bzImage'
INITRD = ROOT + '/build/lts/initramfs-gui.cpio.gz'
BUNDLE = ROOT + '/build/moolux-browser.tar.gz'
WORK = tempfile.mkdtemp(prefix='moolux-desktop-')
SHOTS = os.environ.get('DESK_SHOTS', WORK)
SOCKET = WORK + '/monitor.sock'
KEYS = {' ': 'spc', '.': 'dot', '/': 'slash', '\n': 'ret', '-': 'minus', '>': 'shift-dot',
        ':': 'shift-semicolon', '@': 'shift-2', '_': 'shift-minus', '&': 'shift-7', '=': 'equal', '"': 'shift-apostrophe',
        '$': 'shift-4', '!': 'shift-1', '(': 'shift-9', ')': 'shift-0', '[': 'bracket_left', ']': 'bracket_right', '*': 'shift-8', '\\': 'backslash'}


def png(width, height, rgb):
    def chunk(kind, data):
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))
    rows = (b'\x00' + bytes(rgb) * width) * height
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(rows)) + chunk(b'IEND', b''))


def key(*names, wait=1.0):
    for name in names:
        monitor(SOCKET, 'sendkey ' + name)
    time.sleep(wait)


def type_text(text, wait=1.5):
    key(*[KEYS.get(c, 'shift-' + c.lower() if c.isupper() else c) for c in text], wait=wait)


def click(x, y, wait=1.5, button=1):
    # Relative mouse: into the corner, then out to the place.
    monitor(SOCKET, *['mouse_move -120 -120'] * 14)
    time.sleep(0.3)
    while x or y:
        dx, dy = min(x, 60), min(y, 60)
        monitor(SOCKET, 'mouse_move %d %d' % (dx, dy))
        x, y = x - dx, y - dy
    time.sleep(0.5)
    monitor(SOCKET, 'mouse_button %d' % button, 'mouse_button 0')
    time.sleep(wait)


def screen(name):
    """A screenshot, as (width, height, raw RGB)."""
    path = '%s/%s.ppm' % (SHOTS, name)
    monitor(SOCKET, 'screendump ' + path)
    time.sleep(1.5)
    with open(path, 'rb') as f:
        data = f.read()
    _, size, _, pixels = data.split(b'\n', 3)
    width, height = map(int, size.split())
    return width, height, pixels


def count(shot, rgb):
    pixels, wanted = shot[2], bytes(rgb)
    return sum(pixels[i:i + 3] == wanted for i in range(0, len(pixels), 3))


def tone_wav(seconds=4, rate=22050, hz=1000):
    """A loud tone as WAV bytes, mono: 1000 Hz, apart from the 440 Hz of `sound test`."""
    out = io.BytesIO()
    with wave.open(out, 'wb') as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(b''.join(struct.pack('<h', int(20000 * math.sin(i * hz * 2 * math.pi / rate))) for i in range(seconds * rate)))
    return out.getvalue()


def red_pdf():
    """One page with a big red square and a line of text."""
    body = '1 0 0 rg 60 200 300 300 re f 0 g BT /F1 28 Tf 60 120 Td (MooLux PDF) Tj ET'
    objects = ['<< /Type /Catalog /Pages 2 0 R >>', '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
               '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 595] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>',
               '<< /Length %d >>\nstream\n%s\nendstream' % (len(body), body),
               '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>']
    out, offsets = b'%PDF-1.4\n', []
    for i, o in enumerate(objects):
        offsets.append(len(out))
        out += ('%d 0 obj\n%s\nendobj\n' % (i + 1, o)).encode()
    xref = len(out)
    out += ('xref\n0 %d\n0000000000 65535 f \n' % (len(objects) + 1)).encode()
    out += b''.join(('%010d 00000 n \n' % o).encode() for o in offsets)
    out += ('trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n' % (len(objects) + 1, xref)).encode()
    return out


def heard_tone(path, hz):
    """Whether a recording has a tenth of a second of a loud tone near `hz`."""
    with wave.open(path) as w:
        rate, channels, data = w.getframerate(), w.getnchannels(), w.readframes(w.getnframes())
    left = [int.from_bytes(data[i:i + 2], 'little', signed=True) for i in range(0, len(data), 2 * channels)]
    size = rate // 10
    for start in range(0, len(left) - size, size):
        part = left[start:start + size]
        crossings = sum((a < 0) != (b < 0) for a, b in zip(part, part[1:]))
        if max(map(abs, part)) > 1000 and abs(crossings * 5 - hz) < hz * 0.05:
            return True
    return False


def machine(initrd, console, extra=(), vga='std'):
    # No vmport: the guest would take QEMU's mouse for VMware's absolute one, which the
    # monitor's mouse_move does not drive.
    return VM(nics=[], extra=['-machine', 'vmport=off'] + list(extra), boot=[
        '-kernel', KERNEL, '-initrd', initrd, '-m', '3G', '-smp', '4', '-append', console + ' panic=10',
        '-vga', vga, '-display', 'none', '-monitor', 'unix:%s,server,nowait' % SOCKET,
        '-netdev', 'user,id=n', '-device', 'virtio-net-pci,netdev=n'])


def quiet_initrd():
    """The image without the first-boot wizard, which would cover what the tests look at."""
    return initrd_with(WORK, {'etc/desk.conf': b'welcome=done\n'}, base=INITRD)


def until(vm, command, wanted, seconds=20):
    """Repeat a command in the serial shell until it prints what is wanted."""
    end = time.time() + seconds
    while True:
        out = vm.run(command)
        if wanted in out or time.time() > end:
            return out
        time.sleep(1)


def expect(vm, name, command, wanted, seconds=20):
    out = until(vm, command, wanted, seconds)
    return check(name, wanted in out, out)


def desktop():
    initrd = initrd_with(WORK, {'etc/desk.conf': b'welcome=done\n', 'usr/share/test/red.png': png(200, 120, (220, 20, 30)),
                                'usr/share/test/tone.wav': tone_wav(), 'usr/share/test/doc.pdf': red_pdf()}, base=INITRD)
    web = WORK + '/web'
    os.makedirs(web)
    with open(web + '/hello.zip', 'wb') as f:
        f.write(b'unduhan-berhasil\n')
    with open(web + '/page.html', 'w') as f:
        f.write('<title>Halaman uji</title><p>uji<script>setTimeout(()=>location="hello.zip",8000)</script>')
    if os.path.exists(BUNDLE):
        os.symlink(BUNDLE, web + '/browser.tar.gz')

    class Quiet(http.server.SimpleHTTPRequestHandler):
        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Quiet, directory=web))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    host = 'http://10.0.2.2:%d' % server.server_port

    # A USB stick, and a sound card that records what it is given into a file.
    stick, heard = WORK + '/stick.img', WORK + '/heard.wav'
    with open(stick, 'wb') as f:
        f.truncate(64 << 20)
    subprocess.run([shutil.which('mkfs.vfat') or '/usr/sbin/mkfs.vfat', stick], check=True, capture_output=True)
    vm = machine(initrd, 'console=tty0 console=ttyS0', [
        '-device', 'qemu-xhci', '-drive', 'file=%s,if=none,id=stick,format=raw' % stick,
        '-device', 'usb-storage,drive=stick,removable=on',
        '-audiodev', 'wav,id=snd,path=' + heard, '-device', 'intel-hda', '-device', 'hda-output,audiodev=snd'])
    try:
        vm.term.read(90, until=r'# ', idle=6)
        vm.send('\r')
        vm.run('adduser --admin budi')
        vm.send('passwd budi\r', until=r'New password')
        vm.send('rahasia123\r', until=r'Retype')
        out = vm.send('rahasia123\r')
        check('account with a password', 'password updated' in out, out)
        # The clicks below are counted in pixels: no pointer acceleration.
        vm.run('echo pointer_accel=off >> /etc/desk.conf')
        vm.send('desk --boot 2>/tmp/desk.log &\r')
        # The login screen is up once the desktop has listed the screen's modes.
        until(vm, 'ls /run/desk', 'modes', 60)
        time.sleep(3)

        type_text('salah\n', 4)
        out = vm.run('ls /run/user 2>/dev/null | wc -l')
        check('wrong password stays on the login screen', out.split()[:1] == ['0'], out)
        type_text('rahasia123\n', 4)
        expect(vm, 'login opens a session', 'ls /run/user/1000', 'desk.sock')

        key('ctrl-alt-t', wait=5)  # a terminal: window 0
        screen('first-terminal')
        type_text('id -u > /tmp/who\n')
        expect(vm, 'programs run as the user', 'cat /tmp/who', '1000')
        # The on-screen keyboard, opened from its panel icon (the fifth quick icon). On this
        # 1280x800 screen its keys are where server/osk.rs's keys_at_points test says.
        type_text('touch /tmp/osk-', 0.5)
        click(72 + 4 * 38, 783, 2)
        screen('osk')
        click(829, 650, 0.5)               # l
        click(298, 650, 0.5)               # s
        click(1180, 650, 2)                # Enter
        expect(vm, 'on-screen keyboard types into the terminal', 'ls /tmp', 'osk-ls')
        click(1180, 732, 2)                # Hide
        type_text('sudo id -u > /tmp/sudo\n', 3)
        type_text('rahasia123\n', 4)
        expect(vm, 'sudo works for an administrator', 'cat /tmp/sudo', '0')
        # The keypad: digits with Num Lock (on from the start), nothing for 5 without it.
        type_text('echo ', 0.5)
        key('kp_1', 'kp_2', wait=0.5)
        type_text(' > /tmp/kp\n')
        expect(vm, 'num lock: the keypad types digits', 'cat /tmp/kp', '12')
        key('num_lock')
        type_text('echo ', 0.5)
        key('kp_5', wait=0.5)
        type_text('b > /tmp/kp2\n')
        key('num_lock')
        out = vm.run('cat /tmp/kp2')
        check('num lock: off turns the digits into keys', out.split()[-1:] == ['b'], out)
        # Workspaces: the second one is empty, and coming back gives the terminal the keyboard.
        one = screen('workspace-1')
        key('ctrl-alt-right', wait=2)
        two = screen('workspace-2')
        check('workspaces: the terminal is not on the second one', one[2] != two[2])
        key('ctrl-alt-left', wait=2)
        type_text('touch /tmp/back-on-1\n')
        expect(vm, 'workspaces: back on the first, the terminal has the keyboard', 'ls /tmp', 'back-on-1')
        # A second tab with a shell of its own, then back to the first.
        key('ctrl-shift-t', wait=3)
        type_text('echo $$ > /tmp/tab-two\n', 3)
        screen('term-tabs')
        key('ctrl-shift-w', wait=2)
        type_text('[ "$(cat /tmp/tab-two)" != $$ ] && touch /tmp/tabs-differ\n', 3)
        expect(vm, 'terminal: a new tab runs a second shell and closes again', 'ls /tmp', 'tabs-differ')
        # Clipboard history: Super+V opens it over everything, Esc closes it.
        key('meta_l-v', wait=1.5)
        screen('clipboard-history')
        key('esc')
        type_text('cat /etc/ssh/password.budi > /tmp/secret\n')
        out = vm.run('wc -c < /tmp/secret')
        check('password files stay private', out.split()[:1] == ['0'], out)

        home = '/data/home/budi'
        expect(vm, 'USB stick is mounted', 'grep -c " /media/sda " /proc/mounts', '1')
        type_text('echo isi > /media/sda/catatan\n')
        expect(vm, 'the user can write to the stick', 'cat /media/sda/catatan', 'isi')
        type_text('sound volume > /tmp/volume\nsound test\n', 4)
        expect(vm, 'sound: volume set at login', 'cat /tmp/volume', '70%')
        type_text('echo satu > a.txt\necho dua > b.txt\n')
        type_text('desk files &\n', 4)  # window 1
        type_text('a', 1)
        key('f2')
        key(*['backspace'] * 5)
        type_text('c.txt\n')
        expect(vm, 'files: rename', 'ls ' + home, 'c.txt')
        type_text('b', 1)
        key('delete', wait=2)
        expect(vm, 'files: delete goes to the trash', 'ls %s/.Trash; ls %s' % (home, home), 'b.txt')
        out = vm.run('test -e %s/b.txt && echo ada || echo hilang' % home)
        check('files: the original is gone', 'hilang' in out, out)
        type_text('c', 1)
        key('ctrl-c', 'ctrl-v', wait=2)
        expect(vm, 'files: copy and paste', 'ls ' + home, 'c (2).txt')
        screen('files')
        click(290, 479, 4)                # the eject mark beside the stick (Devices row)
        out = vm.run('grep -c " /media/sda " /proc/mounts')
        check('files: eject unmounts the stick', out.split()[:1] == ['0'], out)
        key('alt-f4')

        type_text('desk view /usr/share/test/red.png &\n', 4)  # window 2
        shot = screen('viewer')
        check('image viewer shows the picture', count(shot, (220, 20, 30)) > 20000)
        key('alt-f4')

        type_text('desk settings &\n', 4)  # window 3, its content at (156, 144)
        click(220, 312)                    # Users
        click(556, 252, 0.5)
        type_text('siti')
        click(556, 282, 0.5)
        type_text('sandibaru1')
        click(556, 564, 0.5)
        type_text('rahasia123')
        screen('users')
        click(696, 312, 6)                 # Add user
        expect(vm, 'settings: add a user', 'grep -c ^siti: /etc/passwd; ls /etc/ssh', 'password.siti')
        click(220, 334)                    # Timers
        click(556, 404, 0.5)
        type_text('gui')
        click(556, 434, 0.5)
        type_text('every 1h')
        click(556, 464, 0.5)
        type_text('id -un > /tmp/from-gui')
        click(556, 564, 0.5)
        type_text('rahasia123')
        click(518, 494, 6)                 # Add timer
        expect(vm, 'settings: add a timer, as the user', 'cat /etc/services/gui.conf', 'user budi')
        click(352, 348, 6)                 # Run now
        expect(vm, 'settings: run a timer now', 'cat /tmp/from-gui', 'budi')
        screen('timers')
        key('alt-f4')

        type_text('desk store &\n', 4)  # window 4
        screen('store')
        key('alt-f4')

        type_text('desk edit &\n', 4)  # window 5
        type_text('isi dialog', 1)
        key('ctrl-shift-s', wait=2)
        key(*['backspace'] * 12)
        type_text('dialog.txt', 1)
        screen('save-dialog')
        key('ret', wait=2)
        expect(vm, 'editor: Save as through the dialog', 'cat %s/dialog.txt' % home, 'isi dialog')
        key('alt-f4')

        type_text('desk disks &\n', 5)  # window 6, its content at (252, 228)
        screen('disks')
        out = vm.run('ls /sys/block')
        check('disks: the stick is listed', 'sda' in out, out)
        click(252 + 428, 228 + 482, 1)     # Format...
        type_text('MOOTEST', 0.5)
        key('tab')
        type_text('sda', 0.5)
        key('tab')
        type_text('rahasia123', 0.5)
        screen('disks-format')
        key('ret', wait=12)
        out = until(vm, 'grep " /media/sda1 " /proc/mounts', 'vfat', 30)
        check('disks: the stick is formatted and mounted again', 'vfat' in out, out)
        out = vm.run('ls -a /media/sda1; cat /sys/block/sda/sda1/uevent | grep PARTNAME')
        check('disks: nothing old is left on it', 'catatan' not in out and 'PARTNAME=data' in out, out)
        screen('disks-done')
        key('alt-f4')

        key('print', wait=4)
        expect(vm, 'screenshot is saved', 'ls %s/Pictures' % home, 'screenshot-')
        key('meta_l-l', wait=2)
        screen('locked')
        type_text('touch /tmp/while-locked\n', 4)  # a wrong password, to the lock
        out = vm.run('test -e /tmp/while-locked && echo ada || echo tidak')
        check('lock: nothing reaches the applications', 'tidak' in out, out)
        type_text('rahasia123\n', 4)
        type_text('touch /tmp/unlocked\n')
        expect(vm, 'lock: the password opens it', 'ls /tmp', 'unlocked')

        type_text('echo mode=1024x768 > .desk.conf\n', 8)
        check('resolution changes', screen('small')[0] == 1024)
        type_text('rm .desk.conf\n', 8)
        check('and changes back', screen('large')[0] == 1280)

        def corner(name):
            width, _, pixels = screen(name)
            at = (20 * width + width - 20) * 3
            return tuple(pixels[at:at + 3])

        built_in = corner('wallpaper-default')
        type_text('echo background=/usr/share/test/red.png > .desk.conf\n', 10)
        shown = corner('wallpaper-picture')
        check('a picture of the user becomes the background', shown == (220, 20, 30), '%s' % (shown,))
        type_text('rm .desk.conf\n', 8)
        shown = corner('wallpaper-again')
        check('and the built-in one comes back', shown == built_in, '%s, was %s' % (shown, built_in))

        # Turned upside down and half as large again: the panel is at the top of the glass.
        def glass(name, x, y):
            width, _, pixels = screen(name)
            at = (y * width + x) * 3
            return tuple(pixels[at:at + 3])

        panel = glass('upright', 640, 785)
        type_text('printf "rotate=180\\nscale=150\\n" > .desk.conf\n', 10)
        turned = glass('turned', 560, 14)
        check('a turned and enlarged screen has the panel at the top', max(abs(a - b) for a, b in zip(turned, panel)) <= 12, '%s, was %s' % (turned, panel))
        type_text('rm .desk.conf\n', 10)
        check('and upright again', glass('upright-again', 560, 14) != turned)

        # The modern layout: a bar at the top, a dock below, a grid of applications on Super.
        def top_bar(name):
            width, _, pixels = screen(name)
            at = (10 * width + width // 4) * 3
            return tuple(pixels[at:at + 3])

        type_text('echo layout=modern > .desk.conf\n', 10)
        # The bar is frosted glass: its dark grey with a little of the wallpaper in it.
        dark_bar = lambda shade: all(abs(v - 30) <= 9 for v in shade)
        check('modern layout: the bar moves to the top', dark_bar(top_bar('modern')), '%s' % (top_bar('modern'),))
        type_text('rm -f /tmp/grid-ran\n', 2)
        key('meta_l', wait=3)
        screen('modern-grid')
        type_text('calc\n', 6)
        # The quotes keep the words searched for out of the command's own echo.
        expect(vm, 'modern layout: a program starts from the grid',
               "cat /proc/[0-9]*/cmdline | tr '\\0' ' ' | grep -q 'exe cal[c]' && echo grid-\"\"ok", 'grid-ok')
        screen('modern-calc')
        key('alt-f4')
        type_text('desk settings Screen &\n', 5)
        screen('modern-settings')
        key('alt-f4')
        type_text('desk tasks &\n', 7)
        screen('tasks-graphs')
        key('alt-f4')
        type_text('desk settings Power &\n', 5)
        screen('power-settings')
        key('alt-f4')
        # The machine's power button: the desktop asks what to do.
        def middle_of(name):
            width, height, pixels = screen(name)
            return pixels[width * 3 * (height // 2 - 60):width * 3 * (height // 2 + 60)]

        before = middle_of('power-before')
        monitor(SOCKET, 'system_powerdown')
        time.sleep(3)
        asked = middle_of('power-button')
        check('the power button asks what to do', before != asked)
        key('esc', wait=2)
        check('and Esc puts the question away', middle_of('power-gone') != asked)
        # Full screen, all windows at once, quick settings and a window's own menu.
        before = glass('windowed', 640, 14)
        key('f11', wait=3)
        check('F11 fills the screen with the terminal', glass('fullscreen', 640, 14) != before)
        key('f11', wait=3)
        check('and gives it back', glass('windowed-again', 640, 14) == before)
        key('meta_l-tab', wait=2)
        screen('overview')
        key('esc', wait=2)
        key('meta_l-a', wait=2)
        screen('quick-settings')
        key('esc', wait=2)
        click(820, 766, 2, button=2)
        screen('window-menu')
        key('esc', wait=2)
        # The search box: a sum, then a program started by typing part of its name.
        key('meta_l-spc', wait=2)
        type_text('6*7', 2)
        screen('search-sum')
        key('esc', wait=2)
        key('meta_l-spc', wait=2)
        type_text('calcul\n', 6)
        expect(vm, 'the search box starts a program',
               "cat /proc/[0-9]*/cmdline | tr '\\0' ' ' | grep -q 'exe cal[c]' && echo found-\"\"ok", 'found-ok')
        screen('search-calc')
        key('alt-f4', wait=2)
        key('meta_l-dot', wait=2)
        screen('symbols')
        key('esc', wait=2)
        # Choosing a part of the screen dims the rest; a recording makes a video file.
        key('shift-print', wait=2)
        screen('choose-part')
        key('esc', wait=2)
        key('ctrl-alt-shift-r', wait=4)
        screen('recording')
        key('ctrl-alt-shift-r', wait=8)
        expect(vm, 'a recording of the screen is saved, with its index',
               'ls -l /data/home/budi/Videos; grep -c idx1 /data/home/budi/Videos/*.avi && echo finished-""ok', 'finished-ok')
        # The editor's tabs, and a Quick Look at a picture in the file explorer.
        type_text('desk edit /etc/os-release &\n', 5)
        key('ctrl-t', wait=2)
        type_text('dua', 2)
        screen('editor-tabs')
        key('ctrl-w', wait=1)
        key('ctrl-w', wait=2)
        screen('editor-one')
        key('alt-f4', wait=2)
        type_text('desk files /usr/share/test &\n', 5)
        key('r', wait=1)
        key('spc', wait=3)
        screen('quick-look')
        key('esc', wait=1)
        # An sftp:// address in the location bar opens the program for it in a terminal.
        key('ctrl-l', wait=1)
        for _ in '/usr/share/test':
            key('backspace', wait=0.3)
        type_text('sftp://a@localhost:2/\n', 6)
        screen('sftp')
        expect(vm, 'an sftp address starts the client',
               "cat /proc/[0-9]*/cmdline | tr '\\0' ' ' | grep -q 'sftp -[P] 2' && echo found-\"\"ok", 'found-ok')
        key('alt-f4', wait=2)
        key('alt-f4', wait=2)
        # The notice for a network that wants a sign-in, and the VPN rows of Settings.
        vm.run('echo http://192.0.2.1/login > /run/wifi.portal; mkdir -p /etc/wireguard; echo [Interface] > /etc/wireguard/kantor.conf')
        time.sleep(4)
        screen('portal')
        vm.run('rm /run/wifi.portal')
        type_text('desk settings Network &\n', 6)
        screen('network-vpn')
        key('alt-f4', wait=2)
        vm.run('rm /etc/wireguard/kantor.conf')
        type_text('desk settings Touchpad &\n', 5)
        screen('touchpad-settings')
        key('alt-f4')
        type_text('echo theme=light >> .desk.conf\n', 10)
        light = top_bar('modern-light')
        check('the light theme turns the bar pale', min(light) > 180, '%s' % (light,))
        type_text('desk settings Screen &\n', 5)
        screen('light-settings')
        key('alt-f4')
        type_text('sed -i s/light/nord/ .desk.conf\n', 10)
        nord = top_bar('nord')
        check('the Nord theme tints the greys blue', nord[2] > nord[0] + 6, '%s' % (nord,))
        type_text('desk settings Appearance &\n', 5)
        screen('appearance')
        key('alt-f4')
        type_text('rm .desk.conf\n', 10)
        check('and the classic layout comes back', not dark_bar(top_bar('classic')), '%s' % (top_bar('classic'),))
        def middle(name):
            width, _, pixels = screen(name)
            return pixels[width * 200 * 3:width * 440 * 3]
        shown = middle('windows-shown')
        key('meta_l-d', wait=3)
        away = middle('windows-away')
        key('meta_l-d', wait=3)
        check('Super+D puts the windows away and brings them back', away != shown and middle('windows-back') == shown)

        for name in ('tasks', 'network', 'logs'):
            type_text('desk %s &\n' % name, 5)
            screen(name)
            key('alt-f4')
        type_text('desk settings Sound &\n', 5)
        screen('sound')
        key('alt-f4')

        if os.path.exists(BUNDLE):
            out = vm.run('desk browser install %s/browser.tar.gz' % host, 600)
            check('browser installs', 'installed' in out, out)
            type_text('desk browser %s/page.html &\n' % host, 6)
            expect(vm, 'browser: download into the user folder', 'cat %s/Downloads/hello.zip' % home,
                   'unduhan-berhasil', 120)
            expect(vm, 'browser: history', 'cat /data/browser-profile/budi/history', 'page.html')
            key('ctrl-d', wait=2)
            expect(vm, 'browser: bookmark', 'cat /data/browser-profile/budi/bookmarks', 'page.html')
            out = vm.run('for p in /proc/[0-9]*; do grep -q "^Name:.moo-browser" $p/status && grep ^Uid $p/status; done')
            check('browser does not run as root', '1000' in out, out)
            screen('browser')
            key('alt-f4', wait=3)

        # After the clicked windows, so that their places stay as they were.
        type_text('desk pdf /usr/share/test/doc.pdf &\n', 8)
        shot = screen('pdf')
        check('document viewer shows the page', count(shot, (255, 0, 0)) > 20000, 'red pixels %d' % count(shot, (255, 0, 0)))
        key('alt-f4')
        type_text('desk play /usr/share/test/tone.wav &\n', 6)  # four seconds of 1000 Hz, checked below
        screen('player')
        key('alt-f4', wait=2)

        # The menu finds an entry by another name (Indonesian here) and Enter starts it.
        key('meta_l', wait=1)
        type_text('konsol', 1)
        screen('menu-search')
        key('ret', wait=4)
        type_text('mkdir -p dalam/lebih && echo x > dalam/lebih/cari-saya.txt\n')
        type_text('echo menu-ok > /tmp/menu\n')
        expect(vm, 'menu: typing filters, Enter starts the first', 'cat /tmp/menu', 'menu-ok')
        # Files: Ctrl+F searches below the folder; Enter takes the first hit, Enter opens it.
        type_text('desk files &\n', 4)
        key('ctrl-f')
        type_text('cari-saya', 3)
        screen('files-search')
        key('ret', wait=1)
        key('ret', wait=4)
        expect(vm, 'files: search finds a file two folders down', 'ps | grep " [e]dit /"', 'dalam/lebih/cari-saya.txt')
        key('alt-f4', wait=2)               # the editor, the files, the terminal from the menu
        key('alt-f4', wait=2)
        key('alt-f4', wait=2)

        click(40, 783)                      # menu
        click(60, 800 - 42 - 28 * 2 - 28 // 2, 4)    # third from the end: log out
        out = vm.run('ps | grep -c "[d]esk term"')
        check('logging out closes the applications', out.split()[:1] == ['0'], out)
        screen('logout')
        out = vm.run('moolux backup /data/b.tar.gz; rm %s/c.txt; moolux restore /data/b.tar.gz; ls %s' % (home, home), 60)
        check('backup and restore bring a file back', 'c.txt' in out.split('restored')[-1], out)
        out = vm.run('cat /tmp/desk.log')
        check('the desktop reported no errors', 'rror' not in out and 'panic' not in out, out)
        vm.poweroff()
    finally:
        vm.kill()
        server.shutdown()
    with wave.open(heard) as w:
        data = w.readframes(w.getnframes())
    loud = max((abs(int.from_bytes(data[i:i + 2], 'little', signed=True)) for i in range(0, len(data), 2)), default=0)
    check('sound reaches the card', loud > 1000, 'loudest sample %d' % loud)
    check('media player: its tone reaches the card', heard_tone(heard, 1000))


def dragging():
    """Files dragged out of the file manager onto the desktop."""
    def goto(x, y):
        monitor(SOCKET, *['mouse_move -120 -120'] * 14)
        time.sleep(0.3)
        while x or y:
            dx, dy = min(x, 60), min(y, 60)
            monitor(SOCKET, 'mouse_move %d %d' % (dx, dy))
            x, y = x - dx, y - dy
        time.sleep(0.5)

    def drag(x0, y0, x1, y1, shot):
        goto(x0, y0)
        monitor(SOCKET, 'mouse_button 1')
        time.sleep(0.5)
        dx, dy = x1 - x0, y1 - y0
        while dx or dy:
            a, b = max(-60, min(dx, 60)), max(-60, min(dy, 60))
            monitor(SOCKET, 'mouse_move %d %d' % (a, b))
            dx, dy = dx - a, dy - b
            time.sleep(0.2)
        time.sleep(1.5)
        screen(shot)
        monitor(SOCKET, 'mouse_button 0')
        time.sleep(4)

    # virtio has a cursor plane, so the pointer is the display controller's here; the
    # other tests run on a screen without one.
    vm = machine(quiet_initrd(), 'console=tty0 console=ttyS0', vga='virtio')
    try:
        vm.term.read(90, until=r'# ', idle=6)
        vm.send('\r')
        vm.run('adduser --admin budi')
        vm.send('passwd budi\r', until=r'New password')
        vm.send('rahasia123\r', until=r'Retype')
        vm.send('rahasia123\r')
        home = '/data/home/budi'
        vm.run('mkdir -p %s; echo isi > %s/seret.txt; chown -R 1000:1000 %s' % (home, home, home))
        # The clicks below are counted in pixels: no pointer acceleration.
        vm.run('echo pointer_accel=off >> /etc/desk.conf')
        vm.send('desk --boot 2>/tmp/desk.log &\r')
        until(vm, 'ls /run/desk', 'modes', 60)
        time.sleep(3)
        type_text('rahasia123\n', 8)
        click(72, 783, 8)  # files on the panel
        # From empty space up over the folders and the file, then a click to let them go.
        drag(900, 400, 250, 110, 'lasso')
        goto(700, 400)
        monitor(SOCKET, 'mouse_button 1', 'mouse_button 0')
        time.sleep(1)
        drag(287, 228, 1150, 400, 'drag-to-desktop')  # seret.txt, the seventh item
        expect(vm, 'a file dragged onto the desktop is copied there', 'ls %s/Desktop' % home, 'seret.txt')
        out = vm.run('ls %s; cat /tmp/desk.log' % home)
        check('the original stays and nothing went wrong', 'seret.txt' in out and 'rror' not in out and 'desk: seret' not in out, out)
        check('the pointer is on the cursor plane', 'by the display controller' in out, out)
        screen('desktop-icon')

        def at(name, x, y):
            width, _, pixels = screen(name)
            return tuple(pixels[(y * width + x) * 3:][:3])

        # The keyboard's window placing, on the file manager's window.
        inside, outside = at('tile-before', 600, 350), at('tile-wall', 300, 720)
        key('meta_l-d', wait=3)
        check('Super+D shows the desktop', at('tile-hidden', 600, 350) != inside)
        key('meta_l-d', wait=3)
        check('and brings the windows back', at('tile-back', 600, 350) == inside)
        key('meta_l-left', wait=4)
        check('Super+Left fills the left half', at('tile-left', 300, 720) != outside)
        key('meta_l-down', wait=4)
        check('Super+Down puts it back to its size', at('tile-restored', 300, 720) == outside)
        # A second window, then Alt held over the switcher.
        click(72 + 2 * 38, 783, 6)
        # QEMU waits the hold time after each key of a chord: Alt goes down at once, Tab
        # after three seconds, and Alt is let go after about nine.
        monitor(SOCKET, 'sendkey alt-tab 3000')
        time.sleep(4.5)
        shown = at('alt-tab', 505, 450)
        check('Alt+Tab shows the windows while Alt is held', shown == (47, 47, 47), '%s' % (shown,))
        time.sleep(10)
        title = at('alt-tab-done', 150, 46)
        check('letting go brings up the window used before', title == (43, 43, 43), '%s' % (title,))
        # Two minutes after the lock the monitor is powered down; a key wakes it.
        key('meta_l-l', wait=3)
        out = until(vm, 'cat /tmp/desk.log', 'desk: screen off', 170)
        check('the screen goes dark after the lock', 'desk: screen off' in out, out)
        key('shift', wait=4)
        out = vm.run('cat /tmp/desk.log')
        check('and a key wakes it', 'desk: screen on' in out and 'rror' not in out, out)
        screen('woken')
        key('caps_lock', wait=3)
        screen('lock-caps')
        key('caps_lock', wait=2)
        type_text('rahasia123\n', 5)
        # Unsaved work holds up logging out, once.
        def running(what):
            # Started by the desktop, a program shows as "/proc/self/exe term".
            return vm.run("cat /proc/[0-9]*/cmdline | tr '\\0' ' ' | grep -qE '(exe|desk) %s[%s]' && echo ada-\"\"ya; echo selesai" % (what[:-1], what[-1]))

        key('ctrl-alt-t', wait=6)
        out = running('term')
        check('Ctrl+Alt+T opens a terminal', 'ada-ya' in out, out)
        click(72 + 3 * 38, 783, 6)  # the editor on the panel
        type_text('belum disimpan', 2)

        def log_out():
            key('meta_l', wait=3)
            click(26, 638, 9)  # the icon rail: Lock, Log out, Restart, Power off

        log_out()
        out = running('edit')
        check('unsaved work stops logging out', 'ada-ya' in out, out)
        check('but the terminal was closed', 'ada-ya' not in running('term'))
        screen('logout-stopped')
        log_out()
        out = running('edit')
        check('asked again, it logs out', 'ada-ya' not in out and 'selesai' in out, out)
    finally:
        vm.kill()


def autostart():
    """With only an open root account the desktop edition boots straight into the desktop."""
    vm = machine(quiet_initrd(), 'console=ttyS0 console=tty0')
    try:
        end = time.time() + 120
        while True:
            time.sleep(5)
            width, _, pixels = screen('autostart')
            r, g, b = pixels[(10 * width + width // 2) * 3:][:3]
            # The console is black; any wallpaper is not.
            if r + g + b > 50 or time.time() > end:
                break
        check('the desktop starts at boot', r + g + b > 50, 'pixel %s' % ((r, g, b),))
    finally:
        vm.kill()


if __name__ == '__main__':
    try:
        autostart()
        dragging()
        desktop()
    finally:
        shutil.rmtree(WORK, ignore_errors=True)
    finish()
