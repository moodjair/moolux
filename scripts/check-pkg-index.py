#!/usr/bin/env python3
"""Make the signed program list with a throw-away key and check what comes out, the way a
system would: `python3 scripts/check-pkg-index.py` (needs openssl; used by fast.yml).

It runs scripts/make-pkg-index.sh, verifies pkg.list.sig with the public half of the key (raw
Ed25519 over the file, as `moolux pkg check` does), and then reads every line like pkg.rs does:
five or more fields, a 64 digit SHA-256, an https address, a unique name, a known kind of file.
Nothing is downloaded; the key is deleted afterwards.
"""
import os, re, subprocess, sys, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
errors = []

def need(ok, what):
    if not ok:
        errors.append(what)

with tempfile.TemporaryDirectory() as tmp:
    key, pub = os.path.join(tmp, 'k.pem'), os.path.join(tmp, 'k.pub')
    subprocess.run(['openssl', 'genpkey', '-algorithm', 'ed25519', '-out', key], check=True, capture_output=True)
    subprocess.run(['openssl', 'pkey', '-in', key, '-pubout', '-out', pub], check=True, capture_output=True)
    env = dict(os.environ, UPDATE_KEY=key)
    r = subprocess.run(['sh', os.path.join(ROOT, 'scripts/make-pkg-index.sh')], env=env, capture_output=True, text=True)
    need(r.returncode == 0, 'make-pkg-index.sh failed: ' + r.stderr.strip())
    out = os.path.join(ROOT, 'build/pkg-index')
    lst, sig = os.path.join(out, 'pkg.list'), os.path.join(out, 'pkg.list.sig')
    if r.returncode == 0:
        v = subprocess.run(['openssl', 'pkeyutl', '-verify', '-rawin', '-pubin', '-inkey', pub, '-in', lst, '-sigfile', sig], capture_output=True, text=True)
        need(v.returncode == 0, 'the signature does not verify with the key that made it')
        # A changed list must not verify.
        tampered = os.path.join(tmp, 'tampered.list')
        open(tampered, 'wb').write(open(lst, 'rb').read() + b'x 1 0 x https://example.org/x.tar.gz evil\n')
        t = subprocess.run(['openssl', 'pkeyutl', '-verify', '-rawin', '-pubin', '-inkey', pub, '-in', tampered, '-sigfile', sig], capture_output=True, text=True)
        need(t.returncode != 0, 'a list with a line added still verifies')
        lines = open(lst).read().splitlines()
        need(re.fullmatch(r'moolux-pkg 1 \d{14}', lines[0] or '') is not None, 'first line is "moolux-pkg 1 SERIAL" (UTC time, 14 digits): %r' % lines[0])
        names = set()
        for n, line in enumerate(lines[1:], 2):
            f = line.split(None, 5)
            need(len(f) >= 5, 'line %d has fewer than five fields: %r' % (n, line))
            if len(f) < 5:
                continue
            name, version, sha, member, url = f[:5]
            need(re.fullmatch(r'[0-9a-f]{64}', sha) is not None, 'line %d (%s): the SHA-256 is not 64 hex digits' % (n, name))
            need(url.startswith('https://'), 'line %d (%s): not https' % (n, name))
            need(name not in names, 'line %d: %s appears twice' % (n, name))
            names.add(name)
            need('/' not in name and not name.startswith('.'), 'line %d: unsafe name %r' % (n, name))
            need(member == '@app' or url.endswith(('.tar.gz', '.tgz', '.zip')) or '/' not in member, 'line %d (%s): odd entry' % (n, name))
        need(len(names) >= 20, 'only %d programs in the list' % len(names))
        for must in ('rg', 'fd', 'jq', 'fzf', 'zellij', 'miniserve', 'gix', 'btm'):
            need(must in names, '%s is missing from the list' % must)

if errors:
    print('\n'.join('FAIL: ' + e for e in errors), file=sys.stderr)
    sys.exit(1)
print('[pkg-index] ok: %d programs, signature verifies, a tampered list does not' % len(names))
