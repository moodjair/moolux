# Where MooLux downloads live: GitHub Releases

Updates, add-ons and ISOs are plain files over HTTPS. GitHub Releases serves them, so there
is no server of our own to run. (A first try with a self-hosted S3 bucket behind Cloudflare
was dropped on 2026-12-18: it gave about 180 KB/s for big files because Cloudflare does not
cache `.bundle`; GitHub gave 9.5 MB/s from the same machine.)

## Channels are releases

A channel is the GitHub release (tag) that holds `manifest`, `manifest.sig` and the bundle:

| Channel   | Source address (`moolux update source ...`)                      |
|-----------|-------------------------------------------------------------------|
| `latest`  | `https://github.com/moodjair/moolux/releases/download/latest`    |
| `testing` | `https://github.com/moodjair/moolux/releases/download/testing`   |
| `stable`  | `https://github.com/moodjair/moolux/releases/download/stable`    |

Images read `latest` unless they were built with `UPDATE_CHANNEL=testing|stable`
(`scripts/build-initramfs.sh` writes it into `/etc/update.conf`). 7.1.14's ISOs read
`stable`; systems installed from them only get updates once `stable` is published, or after
`moolux update source https://github.com/moodjair/moolux/releases/download/latest`.

Publish a build (the owner runs this, with a GitHub token; the bundle first, the manifest
last, only what is in `origin/main`):

    KERNEL_FLAVOR=lts EDITION=gui ./scripts/make-bundle.sh
    CHANNEL=testing ./scripts/publish-release.sh build/moolux-X.Y.Z.bundle [--dry-run]

Then try it on a machine that is older than the build (a newer image refuses it: *"older
than this system"*; an image only takes updates signed with the key it carries):

    moolux update source https://github.com/moodjair/moolux/releases/download/testing
    moolux update check
    moolux update apply --reboot

When that works, publish the same bundle to `stable` (or `latest`).

## Smaller updates (userspace only)

`KERNEL_FLAVOR=lts EDITION=gui DELTA=1 ./scripts/make-bundle.sh` writes a second bundle,
`moolux-X.Y.Z.delta.bundle`, about a tenth of the size: only the userspace layer. Put it beside
the whole bundle before `publish-release.sh`; the manifest then offers both. A system whose
kernel and base layer (modules, firmware) are the ones the delta was made against takes the
small one; any other system, and older systems, take the whole bundle.

## Other downloads

- **Chromium add-on** (`moolux-chromium.tar.gz`, 306 MB, `scripts/build-chromium.sh`): upload
  it as an asset of a release such as `addons`; `desk addon install chromium URL` takes the
  address of the asset. GitHub allows 2 GB a file.
- **ISOs and `SHA256SUMS`**: the release workflow.
- **`moolux pkg` list**: `scripts/publish-pkg-index.sh` (already GitHub).

## Notes

- The Ed25519 signing key stays with the owner; only the public key is in the images
  (`/usr/lib/moolux/update.pub`).
- A new image keeps reading the address it was built with, so an address in use must stay
  alive; moving to a domain of our own later needs the old address to keep answering.
