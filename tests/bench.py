#!/usr/bin/env python3
"""Numbers for the README: image size, time to a shell and memory in use, measured in QEMU.

    python3 tests/bench.py                  # the CLI image in build/
    python3 tests/bench.py lts-gui          # the desktop image in build/lts, plus a screenshot

MAX_BOOT_S and MAX_USED_MIB, when set, make it fail beyond them (CI guards against
regressions that way).

SHOT=FILE.png keeps the desktop screenshot (needs Pillow). RUNS=N takes the median of N boots.
"""
import os
import re
import statistics
import subprocess
import sys
import tempfile
import time

from common import ROOT
from qemu import monitor
from vm import VM

SETTLE = 20


def used_mib(vm):
    text = vm.run("grep -E '^(MemTotal|MemAvailable):' /proc/meminfo")
    kib = {line.split(':')[0]: int(line.split()[1]) for line in text.splitlines() if ':' in line}
    return (kib['MemTotal'] - kib['MemAvailable']) // 1024


def stage_marks(vm):
    """Seconds since the kernel started, for each `moolux: ...` line init and desk write to dmesg."""
    marks = {}
    for line in vm.run("dmesg | grep 'moolux: '").splitlines():
        m = re.match(r'\[\s*([0-9.]+)\] moolux: (.+)', line.strip())
        if m:
            marks[m.group(2).strip()] = float(m.group(1))
    return marks


def measure(kernel, initrd, memory, desktop, shot=None):
    sock = tempfile.mkdtemp(prefix='moolux-bench-') + '/monitor.sock'
    boot = ['-kernel', kernel, '-initrd', initrd, '-m', memory, '-smp', '2', '-append',
            ('console=tty0 ' if desktop else '') + 'console=ttyS0 panic=10',
            '-monitor', 'unix:%s,server,nowait' % sock]
    boot += ['-vga', 'std', '-display', 'none'] if desktop else []
    start = time.monotonic()
    vm = VM(boot=boot)
    try:
        vm.term.read(120, until=r'# ', idle=0.05)
        booted = time.monotonic() - start
        if desktop:
            # Start the desktop as the boot does and wait for its socket.
            vm.send('desk --boot 2>/tmp/desk.log &\r')
            for _ in range(60):
                if 'sock' in vm.run('ls /run/desk* /run/user/0 2>/dev/null'):
                    break
                time.sleep(1)
        time.sleep(SETTLE)
        vm.send('\r')
        used = used_mib(vm)
        marks = stage_marks(vm)
        if shot:
            ppm = sock + '.ppm'
            monitor(sock, 'screendump ' + ppm)
            time.sleep(2)
            from PIL import Image
            Image.open(ppm).save(shot)
        return booted, used, marks
    finally:
        vm.kill()


def main():
    desktop = sys.argv[1:] == ['lts-gui']
    base = ROOT + ('/build/lts' if desktop else '/build')
    kernel = base + '/bzImage'
    initrd = base + ('/initramfs-gui.cpio.gz' if desktop else '/initramfs.cpio.gz')
    memory = os.environ.get('MEM', '2G' if desktop else '512M')
    runs = [measure(kernel, initrd, memory, desktop, os.environ.get('SHOT') if i == 0 else None)
            for i in range(int(os.environ.get('RUNS', '3')))]
    print('edition          %s' % ('desktop (lts)' if desktop else 'CLI'))
    print('kernel           %.1f MiB' % (os.path.getsize(kernel) / 1048576))
    print('initramfs        %.1f MiB' % (os.path.getsize(initrd) / 1048576))
    booted, used = statistics.median(r[0] for r in runs), statistics.median(r[1] for r in runs)
    print('boot to shell    %.1f s (median of %d, QEMU/KVM, %s RAM)' % (booted, len(runs), memory))
    print('memory in use    %d MiB (%d s after boot)' % (used, SETTLE))
    for stage in ('init started', 'drivers settled', 'persistent storage mounted', 'login screen drawn'):
        seen = [r[2][stage] for r in runs if stage in r[2]]
        if seen:
            print('  %-28s %.1f s after the kernel started (median of %d)' % (stage, statistics.median(seen), len(seen)))
    over = [what for what, value, limit in (('boot time', booted, 'MAX_BOOT_S'), ('memory in use', used, 'MAX_USED_MIB'))
            if limit in os.environ and value > float(os.environ[limit])]
    if over:
        print('over budget: %s' % ', '.join(over))
    return 1 if over else 0


if __name__ == '__main__':
    sys.exit(main())
