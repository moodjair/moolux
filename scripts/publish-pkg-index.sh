#!/usr/bin/env sh
# Make, sign and publish the list `moolux pkg check` downloads, in one go: installed systems
# see the new versions as soon as this ends. `--dry-run` only makes and signs it.
# Publishes only what is in origin/main. The GitHub token (Contents: write on the repository)
# is GITHUB_TOKEN, or what git's credential helper holds for github.com.
set -eu
cd "$(dirname "$0")/.."
DRY="${1:-}"
case "$DRY" in "" | --dry-run) ;; *) echo "usage: $0 [--dry-run]" >&2; exit 1 ;; esac
if [ -z "$DRY" ]; then
    git fetch -q origin main
    { git diff --quiet HEAD -- crates scripts && [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ]; } ||
        { echo "[publish] commit, merge to main and pull first: only origin/main is published" >&2; exit 1; }
fi
./scripts/make-pkg-index.sh
[ -z "$DRY" ] || { echo "[publish] dry run: nothing uploaded"; exit 0; }
TOKEN="${GITHUB_TOKEN:-$(printf 'protocol=https\nhost=github.com\n\n' | GIT_TERMINAL_PROMPT=0 git credential fill 2>/dev/null | sed -n 's/^password=//p')}"
[ -n "$TOKEN" ] || { echo "[publish] no GitHub token (GITHUB_TOKEN or git credential)" >&2; exit 1; }
REPO="$(git remote get-url origin | sed -E 's#^(https://github\.com/|git@github\.com:)##; s#\.git$##')"
GITHUB_TOKEN="$TOKEN" REPO="$REPO" python3 -I - <<'PY'
import json, os, urllib.request

def call(url, data=None, method=None, ctype='application/json'):
    headers = {'Authorization': 'Bearer ' + os.environ['GITHUB_TOKEN'], 'Accept': 'application/vnd.github+json',
               'User-Agent': 'moolux-publish', 'Content-Type': ctype}
    with urllib.request.urlopen(urllib.request.Request(url, data=data, method=method, headers=headers), timeout=300) as r:
        body = r.read()
        return json.loads(body) if body else {}

release = call('https://api.github.com/repos/%s/releases/tags/pkg-index' % os.environ['REPO'])
upload = release['upload_url'].split('{')[0]
# Between the two files a check fails on the signature, and changes nothing. Run again if this stops.
for name in ('pkg.list', 'pkg.list.sig'):
    for old in release['assets']:
        if old['name'] == name:
            call(old['url'], method='DELETE')
    with open('build/pkg-index/' + name, 'rb') as f:
        call(upload + '?name=' + name, f.read(), 'POST', 'application/octet-stream')
    print('[publish] uploaded', name)
PY
echo "[publish] done: moolux pkg check now sees this list"
