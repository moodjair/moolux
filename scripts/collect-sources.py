#!/usr/bin/env python3
"""Fetch the complete corresponding source of the Alpine packages in kernel.lock (GPL).

    scripts/collect-sources.py [OUT-DIR] [PACKAGE...]     # default: dist-sources/, every package

For each pinned package: the apk is fetched and must have the SHA-256 in kernel.lock; its
.PKGINFO names the aports commit it was built from; that commit's package folder (APKBUILD,
patches, config) is saved, and every file the APKBUILD's sha512sums lists that is not in the
folder is fetched from Alpine's distfiles and must match. Nothing downloaded is executed.
Run it when a release is built: Alpine removes old packages from its mirror.
"""
import hashlib
import io
import os
import re
import sys
import tarfile
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CDN = 'https://dl-cdn.alpinelinux.org/alpine/latest-stable'
APORTS = 'https://gitlab.alpinelinux.org/alpine/aports/-/archive'
DISTFILES = 'https://distfiles.alpinelinux.org/distfiles'


def fetch(url):
    request = urllib.request.Request(url, headers={'User-Agent': 'collect-sources'})
    with urllib.request.urlopen(request, timeout=600) as answer:
        return answer.read()


def apk_info(data):
    """The .PKGINFO of an apk (concatenated gzip streams holding tar files)."""
    with tarfile.open(fileobj=io.BytesIO(data), mode='r:gz', ignore_zeros=True) as tar:
        for member in tar:
            if member.name == '.PKGINFO':
                text = tar.extractfile(member).read().decode()
                return dict(line.split(' = ', 1) for line in text.splitlines() if ' = ' in line)
    raise SystemExit('no .PKGINFO in the package')


def get_apk(name, version, sha256):
    for repository in ('main', 'community'):
        try:
            data = fetch('%s/%s/x86_64/%s-%s.apk' % (CDN, repository, name, version))
        except urllib.error.HTTPError as error:
            if error.code == 404:
                continue
            raise
        if hashlib.sha256(data).hexdigest() != sha256:
            raise SystemExit('%s: the apk on the mirror is not the one in kernel.lock' % name)
        return repository, data
    raise SystemExit('%s %s is no longer on the mirror' % (name, version))


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(ROOT, 'dist-sources')
    wanted = sys.argv[2:]
    with open(os.path.join(ROOT, 'kernel.lock')) as lock:
        packages = [line.split() for line in lock if line.strip() and not line.startswith('#')]
    release = re.search(r'alpine-minirootfs-(\d+\.\d+)', fetch(CDN + '/releases/x86_64/latest-releases.yaml').decode())
    release = 'v' + release.group(1)
    done = {}
    for name, version, sha256 in packages:
        if wanted and name not in wanted:
            continue
        repository, data = get_apk(name, version, sha256)
        info = apk_info(data)
        origin, commit = info['origin'], info['commit'].removesuffix('-dirty')
        if (origin, commit) in done:
            continue
        done[origin, commit] = True
        folder = os.path.join(out, '%s-%s' % (origin, version))
        os.makedirs(folder, exist_ok=True)
        archive = fetch('%s/%s/aports-%s.tar.gz?path=%s/%s' % (APORTS, commit, commit, repository, origin))
        with open(os.path.join(folder, 'aports.tar.gz'), 'wb') as f:
            f.write(archive)
        with tarfile.open(fileobj=io.BytesIO(archive), mode='r:gz') as tar:
            files = {os.path.basename(m.name): tar.extractfile(m).read() for m in tar if m.isfile()}
        sums = re.search(r'^sha512sums="(.*?)"', files['APKBUILD'].decode(), re.S | re.M)
        for line in sums.group(1).split('\n') if sums else []:
            if not line.strip():
                continue
            digest, filename = line.split()
            if filename in files:
                continue
            if os.path.basename(filename) != filename or filename.startswith('.'):
                raise SystemExit('%s: odd file name %r' % (origin, filename))
            source = fetch('%s/%s/%s' % (DISTFILES, release, filename))
            if hashlib.sha512(source).hexdigest() != digest:
                raise SystemExit('%s: %s does not match the APKBUILD' % (origin, filename))
            with open(os.path.join(folder, filename), 'wb') as f:
                f.write(source)
        print('%s %s (aports %s): %s' % (origin, version, commit[:10], folder))


if __name__ == '__main__':
    main()
