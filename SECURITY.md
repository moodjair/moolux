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
