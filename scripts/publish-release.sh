#!/usr/bin/env sh
# Publish a signed bundle as the update source that installed systems read:
#   KERNEL_FLAVOR=lts EDITION=gui ./scripts/make-bundle.sh
#   ./scripts/publish-release.sh build/moolux-7.0.0.bundle [--dry-run]
# The channel is the name of the GitHub release (its tag): `latest` by default; CHANNEL=testing
# or CHANNEL=stable keep a test build apart from the one everybody gets.
# It makes manifest, manifest.sig and the bundle (scripts/make-release.sh) and uploads them to
# the GitHub release tagged `latest` (made if missing). On a MooLux machine, once:
#   moolux update source https://github.com/OWNER/REPO/releases/download/latest
# then `moolux update check` / `moolux update apply --reboot`, or Settings > Update.
# The bundle goes first and the manifest last: a system that reads the manifest always finds
# the bundle it names. The GitHub token (Contents: write) is GITHUB_TOKEN, or what git's
# credential helper holds for github.com.
set -eu
cd "$(dirname "$0")/.."
BUNDLE="${1:?usage: $0 BUNDLE [--dry-run]}"
DRY="${2:-}"
case "$DRY" in "" | --dry-run) ;; *) echo "usage: $0 BUNDLE [--dry-run]" >&2; exit 1 ;; esac
CHANNEL="${CHANNEL:-latest}"
case "$CHANNEL" in "" | *[!a-z0-9._-]*) echo "usage: CHANNEL is lower case letters, digits, . _ -" >&2; exit 1 ;; esac
OUT=build/release
rm -rf "$OUT"
./scripts/make-release.sh "$BUNDLE" "$OUT"
[ -z "$DRY" ] || { echo "[publish] dry run: nothing uploaded (files are in $OUT)"; exit 0; }
if [ -f VERSION ]; then
    OLD_VER="$(cat VERSION | tr -d '[:space:]')"
    NEW_VER="$(echo "$OLD_VER" | awk -F. 'NF==3{print $1"."$2"."($3+1)}')"
    if [ -n "$NEW_VER" ]; then
        printf '%s\n' "$NEW_VER" > VERSION
        git add VERSION
        git commit -m "release: bump VERSION to $NEW_VER"
        git push origin main
        echo "[publish] bumped VERSION $OLD_VER -> $NEW_VER"
    fi
fi
git fetch -q origin main
{ git diff --quiet HEAD -- crates scripts && [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ]; } ||
    { echo "[publish] commit, merge to main and pull first: only what is in origin/main is published" >&2; exit 1; }
TOKEN="${GITHUB_TOKEN:-$(printf 'protocol=https\nhost=github.com\n\n' | GIT_TERMINAL_PROMPT=0 git credential fill 2>/dev/null | sed -n 's/^password=//p')}"
[ -n "$TOKEN" ] || { echo "[publish] no GitHub token (GITHUB_TOKEN or git credential)" >&2; exit 1; }
REPO="$(git remote get-url origin | sed -E 's#^(https://github\.com/|git@github\.com:)##; s#\.git$##')"
BUNDLE_NAME="$(basename "$BUNDLE")"
GITHUB_TOKEN="$TOKEN" REPO="$REPO" BUNDLE_NAME="$BUNDLE_NAME" CHANNEL="$CHANNEL" python3 -I - <<'PY'
import json, os, urllib.error, urllib.request

repo = os.environ['REPO']
channel = os.environ['CHANNEL']
api = 'https://api.github.com/repos/%s' % repo


def call(url, data=None, method=None, ctype='application/json'):
    headers = {'Authorization': 'Bearer ' + os.environ['GITHUB_TOKEN'], 'Accept': 'application/vnd.github+json',
               'User-Agent': 'moolux-publish', 'Content-Type': ctype}
    with urllib.request.urlopen(urllib.request.Request(url, data=data, method=method, headers=headers), timeout=900) as r:
        body = r.read()
        return json.loads(body) if body else {}


try:
    release = call(api + '/releases/tags/' + channel)
except urllib.error.HTTPError as e:
    if e.code != 404:
        raise
    release = call(api + '/releases', json.dumps({'tag_name': channel, 'name': 'MooLux update channel: ' + channel,
                   'body': 'Signed update source for `moolux update`. Not a download for people: use the ISO.',
                   'target_commitish': 'main', 'prerelease': channel == 'testing'}).encode())
upload = release['upload_url'].split('{')[0]
names = [os.environ['BUNDLE_NAME'], 'manifest', 'manifest.sig']
delta = os.environ['BUNDLE_NAME'][:-len('.bundle')] + '.delta.bundle'
if os.path.exists('build/release/' + delta):
    names.insert(1, delta)
for name in names:
    for old in release.get('assets', []):
        if old['name'] == name:
            call(old['url'], method='DELETE')
    with open('build/release/' + name, 'rb') as f:
        call(upload + '?name=' + name, f.read(), 'POST', 'application/octet-stream')
    print('[publish] uploaded', name)
PY
echo "[publish] done. On a MooLux system: moolux update source https://github.com/$REPO/releases/download/$CHANNEL"
