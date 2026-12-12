//! Manual pages for the GNU-compatible extras (see `help_pages`).

pub const PAGES: &[(&str, &str)] = &[
    ("md5sum sha1sum sha224sum sha384sum sha512sum", "md5sum [-bctzq] [--check --quiet --status --tag --ignore-missing] [FILE...]
Print or check checksums (sha1sum, sha224sum, sha256sum, sha384sum, sha512sum take the
  same).
  -c  read sums from FILE and check them   --quiet  only report failures   --status  no
  output
  --tag  BSD style lines   -z  end lines with NUL
Examples:
  sha256sum backup.tar > backup.sha256
  sha256sum -c backup.sha256"),
    ("base64 base32", "base64 [-d] [-w COLS] [FILE]
Encode FILE (or stdin) as base64 (base32); -d decodes, -w sets the line width (0 = no
  wrapping,
default 76), -i ignores garbage when decoding.
Example:
  echo hello | base64 | base64 -d"),
    ("dd", "dd [if=FILE] [of=FILE] [bs=N] [ibs=N] [obs=N] [count=N] [skip=N] [seek=N] [conv=LIST]
   [status=LEVEL]
Copy and convert. Sizes take c w b k M G suffixes (and 2x512). conv: notrunc sync noerror
ucase lcase swab fsync excl nocreat. status: none noxfer progress.
Examples:
  dd if=/dev/zero of=/tmp/test bs=1M count=100
  dd if=disk.img of=/dev/sdb bs=4M status=progress"),
    ("chgrp", "chgrp [-RhvcfH] GROUP FILE...   chgrp [-R] --reference=RFILE FILE...
Change the group of files (names from /etc/group or numbers)."),
    ("split", "split [-l N | -b SIZE | -C SIZE | -n CHUNKS] [-d] [-a LEN] [FILE [PREFIX]]
Cut a file into pieces named PREFIXaa, PREFIXab, ... (PREFIX defaults to x; -d numbers
  them).
Example:
  split -b 100M big.log part_       (then: cat part_* > big.log)"),
    ("paste", "paste [-s] [-d LIST] [FILE...]
Join the lines of files side by side (tab separated); -s puts each file on one line; with
'-' operands the standard input is shared.
Example:
  paste -d, names.txt ages.txt"),
    ("join", "join [-1 F] [-2 F] [-j F] [-t CHAR] [-a N] [-v N] [-e STR] [-o LIST] [-i] FILE1 FILE2
Join the lines of two sorted files on a common field.
Example:
  join -t: users.txt groups.txt"),
    ("nl", "nl [-b STYLE] [-n ln|rn|rz] [-w N] [-s SEP] [-v N] [-i N] [FILE...]
Number lines (-b a: all, t: non-empty (default), n: none, pREGEX: matching)."),
    ("fold", "fold [-bs] [-w WIDTH] [FILE...]
Wrap lines to WIDTH columns (default 80); -s breaks at spaces, -b counts bytes."),
    ("tac", "tac [-b] [-s SEP] [FILE...]
Print files with the last line first."),
    ("rev", "rev [FILE...]
Reverse every line character by character."),
    ("shuf", "shuf [-n N] [-r] [-z] [-o FILE] [FILE]   shuf -e ARG...   shuf -i LO-HI
Print the lines in random order."),
    ("od", "od [-A d|o|x|n] [-t TYPE] [-j SKIP] [-N LEN] [-w BYTES] [-v] [-abcdfloxs] [FILE...]
Dump a file in octal, hex, characters and so on. TYPE: a c d o u x f plus a size (x1 d2
  u4 f8)
and z for the text column.
Example:
  od -An -tx1 /bin/true | head -2"),
    ("hexdump", "hexdump [-C] [-v] [-n LEN] [-s SKIP] [-e FORMAT] [FILE...]
Dump a file in hex; -C is the canonical hex+ASCII view."),
    ("xxd", "xxd [-l LEN] [-s SEEK] [-c COLS] [-g BYTES] [-p] [-i] [-u] [FILE]   xxd -r [-p] [FILE]
Make a hex dump (-r turns a dump back into binary; -p plain; -i C array)."),
    ("stty", "stty [-F DEVICE] [-a | -g | SETTING...]
Show or change terminal settings: -a all, sane, raw, cooked, [-]echo, [-]icanon, [-]isig,
[-]ixon, [-]opost, rows N, cols N, size, speed, intr/quit/erase/kill/eof CHAR, min N,
  time N.
Examples:
  stty size        stty -echo; read pw; stty echo"),
    ("tty", "tty [-s]
Print the terminal on standard input (exit 1 when it is not a terminal; -s is silent)."),
    ("nice", "nice [-n ADJUST] [COMMAND [ARG...]]
Run COMMAND with a changed scheduling priority (default +10); without a command print the
current niceness."),
    ("renice", "renice [-n] PRIORITY [-p] PID...   renice -n N -g PGRP...   renice -n N -u USER...
Change the priority of running processes."),
    ("install", "install [-d] [-m MODE] [-o USER] [-g GROUP] [-D] [-p] [-v] [-t DIR] SOURCE... DEST
Copy files and set their mode (default 755); -d makes directories; -D creates parents.
Example:
  install -m 644 app.conf /etc/app/app.conf"),
    ("nproc", "nproc [--all] [--ignore=N]
Print the number of processing units available."),
    ("lsof", "lsof [-p PID,...] [-u USER] [-i [:PORT]] [-t] [FILE...]
List open files and sockets (all processes, or only those selected)."),
    ("groups", "groups [USER...]
Print the groups of the current user or of USER."),
    ("getent", "getent DATABASE [KEY...]
Look up entries in passwd, group, shadow, hosts, services or protocols.
Example:
  getent passwd root"),
    ("column", "column [-t] [-s SEPS] [-o SEP] [-c WIDTH] [-x] [FILE...]
Format input in columns; -t makes a table from the fields of each line."),
    ("expand unexpand", "expand [-i] [-t N | -t LIST] [FILE...]   unexpand [-a] [-t N] [FILE...]
Convert tabs to spaces (expand) or leading blanks back to tabs (unexpand; -a all
  blanks)."),
    ("printenv", "printenv [-0] [NAME...]
Print the environment, or the value of the named variables (exit 1 if one is unset)."),
    ("mkfifo mknod", "mkfifo [-m MODE] NAME...   mknod [-m MODE] NAME p|b|c MAJOR MINOR
Make named pipes or device nodes."),
    ("truncate fallocate", "truncate -s [+-<>/%]SIZE FILE...   truncate -r REF FILE...
fallocate -l LEN [-o OFF] FILE
Set the size of a file (extending with zeros) or preallocate space."),
    ("tsort", "tsort [FILE]
Topological sort of pairs 'before after' read from FILE or stdin."),
    ("factor", "factor [NUMBER...]
Print the prime factors of each NUMBER (or of the numbers read from stdin)."),
    ("numfmt", "numfmt [--from=UNIT] [--to=UNIT] [--suffix=S] [--padding=N] [--field=N] [NUMBER...]
Convert numbers to or from human readable form (UNIT: none si iec iec-i auto).
Example:
  numfmt --to=iec 1048576        (1.0M)"),
    ("logname hostid", "logname   hostid
Print the login name of the user, or the numeric identifier of the host."),
];
