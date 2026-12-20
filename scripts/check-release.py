#!/usr/bin/env python3
"""Dry run of the release workflow, without GitHub: `python3 scripts/check-release.py`.

Checks that .github/workflows/release.yml parses, runs on version tags, only makes a DRAFT,
refers to scripts that exist, keeps the size and bench gates and the GPL source step, and that
its tag rule (the shell `case` of the "tag must be the version" step) behaves for a trial tag
(v0.9.0-beta.0 becomes a pre-release and need not match VERSION), the real tag (must match
VERSION) and a wrong one. It does not build anything and never touches the network.
"""
import os, re, subprocess, sys
import yaml

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
errors = []

def need(ok, what):
    if not ok:
        errors.append(what)

wf = yaml.safe_load(open(os.path.join(ROOT, '.github/workflows/release.yml')))
on = wf.get(True, wf.get('on'))  # YAML 1.1 reads the key `on` as True
need(on and on['push']['tags'] == ['v*'], 'runs on version tags (v*) only')
need(wf['permissions'] == {'contents': 'write'}, 'permissions are contents: write and nothing more')
steps = wf['jobs']['release']['steps']
text = '\n'.join(str(s.get('run', '')) for s in steps)
need('--draft' in text, 'the release is made as a draft (nothing is public until the owner presses Publish)')
need('gh release edit' not in text and '--draft=false' not in text, 'the workflow never publishes its own draft')
need('size-budget.sh' in text, 'the size budget gate is there')
need('tests/bench.py' in text, 'the boot time / idle memory gate is there')
need('collect-sources.py' in text and 'SOURCES.sha256' in text, 'the corresponding GPL source is collected and checksummed')
need('SHA256SUMS.sig' in text or 'SHA256SUMS' in text and 'pkeyutl -sign' in text, 'SHA256SUMS is signed')
need('secrets.UPDATE_KEY' in open(os.path.join(ROOT, '.github/workflows/release.yml')).read(), 'the key comes from a repository secret, not from the tree')
for path in sorted(set(re.findall(r'(?:\./)?((?:scripts|tests)/[\w./-]+\.(?:sh|py))', text))):
    need(os.path.isfile(os.path.join(ROOT, path)), 'refers to %s, which does not exist' % path)
need(os.path.isfile(os.path.join(ROOT, 'kernel.lock')), 'kernel.lock (the pinned kernel and firmware) is in the tree')
need(not os.path.exists(os.path.join(ROOT, 'update.key')) and not any(
    f.endswith('update.key') for _, _, fs in os.walk(os.path.join(ROOT, 'scripts')) for f in fs), 'no private update key in the tree')

# The tag rule, run as the workflow runs it.
step = next(s for s in steps if 'tag must be the version' in s.get('name', ''))
version = open(os.path.join(ROOT, 'VERSION')).read().strip()
def tag(ref):
    env = dict(os.environ, GITHUB_REF_NAME=ref, GITHUB_ENV='/dev/null')
    r = subprocess.run(['sh', '-c', step['run']], cwd=ROOT, env=env, capture_output=True, text=True)
    return r.returncode, r.stdout + r.stderr
code, out = tag('v0.9.0-beta.0')
need(code == 0 and 'pre-release' in out, 'v0.9.0-beta.0 is accepted as a pre-release (got %s: %s)' % (code, out.strip()))
code, _ = tag('v' + version)
need(code == 0, 'v%s (the VERSION file) is accepted' % version)
code, out = tag('v0.0.1')
need(code != 0 and 'VERSION' in out, 'a tag that is not VERSION is refused')

if errors:
    print('\n'.join('FAIL: ' + e for e in errors), file=sys.stderr)
    sys.exit(1)
print('[release] dry run ok: %d steps, tag rule behaves for v0.9.0-beta.0, v%s and a wrong tag' % (len(steps), version))
