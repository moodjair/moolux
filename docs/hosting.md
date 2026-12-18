# Hosting MooLux downloads on the moolux server (SeaweedFS S3)

What has to be served, so that installed systems can update and the welcome wizard can
fetch Chromium. The code already knows how to read all of it; only the place is missing
(R-09, R-12). Everything is static files over HTTPS, nothing runs on the server.

## What the server must hold

| Path (under one public base URL)         | What it is                                        | Made by |
|------------------------------------------|---------------------------------------------------|---------|
| `stable/manifest`, `stable/manifest.sig` | signed pointer to the newest release              | `scripts/make-release.sh` |
| `stable/moolux-X.Y.Z.bundle`             | the release the manifest names                    | `scripts/make-bundle.sh` |
| `testing/...`                            | the same three files for the test channel         | same |
| `chromium/moolux-chromium.tar.gz`        | the Chromium add-on bundle (`desk addon install chromium URL`) | `scripts/build-chromium.sh` (needs Docker) |
| `pkg/index` (+ signature)                | list for `moolux pkg check`                       | `scripts/publish-pkg-index.sh` |
| `iso/moolux-X.Y.Z-*.iso`, `SHA256SUMS`   | downloads for people                              | release workflow |

## Steps on the moolux server

1. **Bucket.** In SeaweedFS create a bucket, for example `dl`, and enable anonymous read
   (`s3.configure`, or a filer path with public read). Writing stays behind an access key.
2. **Public HTTPS address.** Put a domain in front of it (for example `dl.moolux.org`,
   through the nginx or Cloudflare tunnel you already use) that serves the bucket as
   plain files: `https://dl.moolux.org/stable/manifest` must return the file, not a listing.
3. **Right headers.** `Content-Type` does not matter; `Accept-Ranges: bytes` must work
   (updates resume with HTTP Range). Check: `curl -r 0-99 -I https://dl.moolux.org/...`
   answers `206`. A cache in front must not keep `manifest` for long (60 seconds at most);
   the bundles can be cached for good, their names carry the version.
4. **Write access for me.** Make one S3 access key limited to that bucket and give it to
   the build server (environment `AWS_ACCESS_KEY_ID`/`AWS_SECRET_ACCESS_KEY` and the
   endpoint). Never commit it. Tell me the endpoint and bucket name.
5. **Reachability.** The moolux server (172.16.2.36) answers "No route to host" from the
   GPU server. Either open that path, or run the upload from a machine that can reach it
   (the build artefacts are plain files).
6. **Upload order.** Bundle first, `manifest.sig` and `manifest` last, so a system that
   reads the manifest always finds the bundle it names (this is what
   `scripts/publish-release.sh` does for GitHub; the S3 variant is to be written once the
   endpoint is known).
7. **Point systems at it.** On a machine: `moolux update source https://dl.moolux.org/stable`.
   For release ISOs the same address is preset (R-12). The Ed25519 public key stays in
   the image (`/usr/lib/moolux/update.pub`); the private key never goes on the server.
8. **Check.** `moolux update check` shows the version; `desk addon install chromium
   https://dl.moolux.org/chromium/moolux-chromium.tar.gz` installs the browser.

## Decisions needed from the owner

- The domain name, and whether it is `dl.moolux.org` or something else.
- Whether the Chromium bundle may be Debian's `chromium` (redistributable) only; Google
  Chrome is installed on the machine itself from Google, never hosted by us.
- Who keeps the Ed25519 signing key, and where its backup is.
