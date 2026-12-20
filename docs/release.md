# Making a release

For the owner. Nothing here is run by the build machines on their own: a release stays a draft
until the owner reads it and presses Publish, and `scripts/publish-release.sh` is run by hand.

## Keys: development and production are different keys

| | Development key | Production key |
| --- | --- | --- |
| Where | `~/.config/moolux/update.key` on a build machine (made by `make-bundle.sh` on first use) | the repository secret `UPDATE_KEY` (PEM of an Ed25519 key), and an offline copy |
| Signs | test bundles for your own machines | the bundle, `SHA256SUMS`, `pkg.list` of a public release |
| Trusted by | images built on that machine | images built by the release workflow |

An image trusts the public key(s) it was built with (`/usr/lib/moolux/update.pub`, 32 bytes each,
one after another). A machine running an image built with the development key therefore refuses
a production update, and the other way round: this is the point. Never put the production key on
a build machine used for tests, and never build a public image with the development key (the
workflow has no development key: without the secret it makes no signed bundle and says so).

**Offline backup of the production key.** Print the PEM or keep it on an encrypted USB stick in
two places that are not the build machine. A lost key means installed systems can no longer be
updated from a source (they would need a reinstall); a leaked key means anybody can push an
update. Write down the SHA-256 of the public half (`openssl pkey -in KEY -pubout -outform DER |
tail -c 32 | sha256sum`) next to the backup.

## Rotating the production key

1. Make the next key: `openssl genpkey -algorithm ed25519 -out next.key`; keep it offline as above.
   Its public half: `openssl pkey -in next.key -pubout -out next.pub`.
2. Release N: build with the present key and `EXTRA_UPDATE_PUBKEYS="next.pub"`. Its image trusts
   both keys (`update.pub` is the two 32 byte keys in a row; `slots::signed_by` accepts a
   signature from either, and refuses a file whose length is not a multiple of 32).
3. Wait until the systems you care about run release N (`moolux status` shows the version).
4. Release N+1 and later: sign with `next.key` (replace the `UPDATE_KEY` secret). Build with
   `UPDATE_KEY=next.key` and drop `EXTRA_UPDATE_PUBKEYS` when the old key should stop being trusted.
5. A system that skipped N trusts only the old key and cannot take N+1 from a source: tell those
   owners to install N first, or reinstall.

The unit test `slots::tests::bundle_checksums` (two keys, a wrong key, a cut key) covers the verification.

## Channels

A channel is a GitHub release with a fixed tag. `CHANNEL=testing ./scripts/publish-release.sh`
puts a build where only machines that chose it look (`moolux update source
https://github.com/OWNER/REPO/releases/download/testing`); `stable` is what everybody gets;
`latest` is the default. Promote a tested build by publishing the same bundle again with
`CHANNEL=stable` (the serial inside the bundle does not change, so a machine on `testing` is
not moved backwards). `./scripts/publish-pkg-index.sh` does the same for the program list
(`pkg-index`), signed with the same key.

## The trial tag

1. `python3 scripts/check-release.py`: checks the workflow, its gates and its tag rule without
   building anything (it also runs in `fast.yml`).
2. `git tag v0.9.0-beta.0 && git push origin v0.9.0-beta.0`: a tag with a `-` suffix need not
   match `VERSION` and becomes a pre-release; the job makes a DRAFT with four ISOs, the
   bundle, `SHA256SUMS`, its signature and the source archives.
3. Read the draft, download the ISOs, check `sha256sum -c SHA256SUMS`, delete the draft and the
   tag if anything is wrong. This step needs GitHub and the secret: it has not been run yet.

## GPL: corresponding source

Every release carries, next to the images, `source-*.tar` (the Alpine kernel, firmware and
other GPL packages the images contain, taken by `scripts/collect-sources.py` from the versions
pinned in `kernel.lock`, and GRUB from the Ubuntu runner's `apt-get source grub2`) and
`SOURCES.sha256`. The GRUB tarball is the source of the version the runner installs, which is
the one `make-iso.sh` copies. Check after a release that the archives are attached and that
`kernel.lock` in the release matches the kernel in the ISO (`moolux status` on the booted image).

## Ventoy

The ISOs are hybrid BIOS/UEFI. To check one on a real stick (needs the stick and a machine; not
done by CI): copy the ISO to a Ventoy drive, boot it in BIOS mode and in UEFI mode (Secure Boot
off, see [secure-boot.md](secure-boot.md)), and in both pick "Boot in normal mode". Record the
result per machine in `docs/hardware.md`.

## Is the ISO the same every time?

`make-iso.sh` sets the dates it controls from `SOURCE_DATE_EPOCH` (files, volume date, the FAT
serial). `grub-mkrescue` still writes the clock into `.disk/TIME.uuid` and into the name the EFI
image looks for, so the script runs it under `faketime` when that is installed (`apt install
faketime`). To check, on a machine that has it:

```sh
export SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
KERNEL_FLAVOR=lts EDITION=gui ./scripts/make-iso.sh && sha256sum build/moolux-*.iso > /tmp/one
KERNEL_FLAVOR=lts EDITION=gui ./scripts/make-iso.sh && sha256sum build/moolux-*.iso | diff - /tmp/one && echo identical
```

Without `faketime` two builds differ in 3 bytes (measured on 2026-12-18); the initramfs and the
bundle are identical either way. The branch with `faketime` has not been run: no machine used so far
had it.
