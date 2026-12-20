# Where secrets live

A decision, so that the next change does not have to guess (it settles the open question of the
session keyring, Q-78).

**Two kinds of secret, two places.**

| Kind | Read when | Lives in | Protected by |
| --- | --- | --- | --- |
| **System secrets**: saved Wi-Fi networks (`/etc/wifi.conf`), the backup passphrase (`/etc/backup.key`), the SFTP backup key and its pinned host (`/etc/backup.d`), the S3 key (`/etc/backup.d/s3.conf`), the update key's public half | at boot or by a timer, **before or without any login** | files owned by root, mode 0600 (the S3 file is refused if others can read it) | file permissions; backups of them are sealed with the backup passphrase before they leave the machine |
| **Per-user secrets**: browser passwords and sync, a user's SFTP/SMB logins, tokens of the programs the user runs | only while the user is logged in | the **session keyring** (`~/.keyring`, `moolux keyring`): a random key sealed with the login password, the unlocked key in `/run/moolux/keyring/UID` (0600) for the session, removed at logout | the login password (Argon2id + ChaCha20-Poly1305, `moolux-vault`) |

**Why not one keyring for everything.** A server must come back from a power cut and join its
Wi-Fi, and run its backup at 02:00, with nobody typing a password. A keyring that opens only at
login would make those fail; a keyring that opens at boot needs a secret on the disk, which is the
file again. So the boot-time secrets stay files that only root can read, and nothing per-user is put
in them.

**The rule for new code.**
- If a timer, a service or `init` needs it: a root-only file (0600), checked for its mode when read,
  never on a command line, never in an environment that other programs can see (`/proc/PID/environ`
  of a long-lived program). An environment variable is fine for a one-off command you type yourself.
- If only a logged-in person's program needs it: the session keyring (`moolux keyring set/get`),
  and the program must cope with the keyring being closed (ask for the password, do not fail silently).
- Never both: a secret copied to a second place is a second place to lose.

**Not done**: the Password Vault and Sync screens of the browser (a Servo crate that needs glibc and
cannot be built here), and an unlock prompt for programs started before the keyring is open.
