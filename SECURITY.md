# Security Policy

## Reporting a Vulnerability

If you discover a security vulnerability in MooLux OS (such as privilege escalation, cryptographic/OTA verification flaws, firewall bypasses, or remote code execution), please report it responsibly:

- Open a **Private Security Advisory** on GitHub (`Security → Advisories → Report a vulnerability`) rather than posting exploit details in a public issue.
- Include steps to reproduce, affected crate(s) or version (`VERSION`), and any suggested patch if available.

## Security Architecture Highlights

- **Signed OTA & Packages:** System update bundles and package indexes are verified against pinned Ed25519 public keys (`/usr/lib/moolux/update.pub`) before staging.
- **Key-Only SSH & No Default Credentials:** Official images ship with no default password and no pre-installed SSH keys.
- **Hardened Privilege Escalation (`moolux-su`):** Seccomp BPF filter blocks `TIOCSTI`/`TIOCLINUX` terminal injection across descendants.
- **Optional Full Personal Encryption (`dm-crypt`):** `moolux install --encrypt` protects `/data` with AES-XTS and an Argon2-derived passphrase.

## TLS: pure Rust, not audited

MooLux keeps its core userspace pure Rust, so TLS (`curl`, `wget`, `moolux update`, `moolux pkg`,
Wi-Fi EAP-TTLS) uses `rustls` with the `rustls-rustcrypto` provider. That provider is an **alpha
and has not been audited**. Do not rely on HTTPS alone to authenticate what you download:

- `moolux update` accepts only a manifest signed with the Ed25519 key built into the image, and
  checks the bundle against the SHA-256 in that manifest.
- `moolux pkg` accepts only a signed package index and checks each download against its SHA-256.
- A file fetched with `curl` or `wget` has no such check: verify its checksum or signature.
