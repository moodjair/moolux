#!/usr/bin/env python3
"""Ready-to-run disk images: MooLux installed on a virtual disk, as .qcow2 and .vmdk.

    scripts/make-vm-image.py            # CLI image from build/ (scripts/build-initramfs.sh first)
    scripts/make-vm-image.py gui        # desktop image from build/lts
    SIZE=8G scripts/make-vm-image.py    # size of the virtual disk (sparse)

The installer runs inside QEMU, from the ISO, on an empty disk; the result is then booted from that disk
alone to check that it starts, and only then converted. The images have no SSH keys and no
password set: they are for trying MooLux, not for a server on a network.
"""
import os
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT + '/tests')
from vm import VM  # noqa: E402


def main():
    gui = sys.argv[1:] == ['gui']
    base = ROOT + ('/build/lts' if gui else '/build')
    initrd = base + ('/initramfs-gui.cpio.gz' if gui else '/initramfs.cpio.gz')
    version = open(ROOT + '/VERSION').read().strip()
    name = '%s/build/moolux%s-%s' % (ROOT, '' if gui else '-cli', version)
    # The installer copies the system from install media: the ISO of the same edition.
    iso = os.environ.get('ISO', name + ('' if gui else '-vm') + '.iso')
    if not os.path.exists(iso):
        sys.exit('no %s: build it first (scripts/make-iso.sh)' % iso)
    work = tempfile.mkdtemp(prefix='moolux-vm-')
    raw = work + '/disk.raw'
    subprocess.run(['truncate', '-s', os.environ.get('SIZE', '4G'), raw], check=True)
    os.environ.setdefault('MEM', '3G')
    disk = ['-drive', 'file=%s,if=virtio,format=raw' % raw]

    vm = VM(boot=['-kernel', base + '/bzImage', '-initrd', initrd, '-append', 'console=ttyS0'], extra=disk + ['-cdrom', iso])
    try:
        vm.term.read(120, until=r'# ', idle=4)
        out = vm.run('moolux install /dev/vda --yes; echo install=$?', 600)
        if 'install=0' not in out:
            sys.exit('install failed:\n' + out)
        vm.run('sync')
        vm.poweroff()
    finally:
        vm.kill()

    # From the disk alone, as a user will start it. The boot menu is on the screen and on
    # the serial port; the kernel's messages are on the screen, so look for the screen text.
    check = VM(boot=['-drive', 'file=%s,if=virtio,format=raw' % raw, '-serial', 'mon:stdio'])
    try:
        seen = check.term.read(60, until=r'MooLux', idle=10)
        if 'MooLux' not in seen:
            sys.exit('the installed disk shows no boot menu:\n' + seen[-800:])
    finally:
        check.kill()

    os.makedirs(os.path.dirname(name), exist_ok=True)
    for fmt, extra in (('qcow2', ['-c']), ('vmdk', ['-o', 'subformat=streamOptimized'])):
        out = '%s.%s' % (name, fmt)
        subprocess.run(['qemu-img', 'convert', '-f', 'raw', '-O', fmt] + extra + [raw, out], check=True)
        print('%s  %.0f MiB' % (out, os.path.getsize(out) / 1048576))
    os.remove(raw)


if __name__ == '__main__':
    main()
