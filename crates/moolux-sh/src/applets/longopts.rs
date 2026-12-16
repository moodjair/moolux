//! GNU long options (`--line-number`, `--max-count=N`) for applets that parse short flags
//! only: they are rewritten to the short form before the command sees them. A trailing
//! `:` in a spec means the option takes a value. Unambiguous prefixes are accepted.

const TABLE: &[(&str, &str)] = &[
    ("md5sum sha1sum sha224sum sha256sum sha384sum sha512sum",
     "check=c binary=b text=t quiet=q status=S warn=w ignore-missing=I tag=T zero=z"),
    ("base64 base32", "decode=d ignore-garbage=i wrap=w:"),
    ("grep", "line-number=n count=c ignore-case=i no-ignore-case=Y invert-match=v files-with-matches=l files-without-match=L \
        only-matching=o word-regexp=w line-regexp=x quiet=q silent=q no-messages=s with-filename=H no-filename=h \
        max-count=m: after-context=A: before-context=B: context=C: recursive=r dereference-recursive=R regexp=e: file=f: \
        extended-regexp=E fixed-strings=F basic-regexp=G perl-regexp=P null-data=z null=Z text=a byte-offset=b \
        include=1: exclude=2: exclude-dir=3: color=4?auto colour=4?auto binary-files=5: binary=U initial-tab=T line-buffered=6 \
        label=7: directories=d: devices=D: exclude-from=8: unix-byte-offsets=u"),
    ("sed", "quiet=n silent=n expression=e: file=f: regexp-extended=E in-place=i? separate=s null-data=z posix=p unbuffered=u \
        line-length=l: debug=D sandbox=S follow-symlinks=F binary=b"),
    ("wc", "lines=l words=w bytes=c chars=m max-line-length=L total=T: files0-from=F:"),
    ("cat", "number=n number-nonblank=b squeeze-blank=s show-ends=E show-tabs=T show-nonprinting=v show-all=A"),
    ("head", "lines=n: bytes=c: quiet=q silent=q verbose=v zero-terminated=z"),
    ("tail", "lines=n: bytes=c: quiet=q silent=q verbose=v follow=f?descriptor retry=r pid=P: sleep-interval=s: zero-terminated=z max-unchanged-stats=M:"),
    ("sort", "reverse=r numeric-sort=n general-numeric-sort=g human-numeric-sort=h version-sort=V month-sort=M random-sort=R \
        unique=u stable=s ignore-case=f ignore-leading-blanks=b dictionary-order=d ignore-nonprinting=i check=c: output=o: \
        field-separator=t: key=k: merge=m zero-terminated=z parallel=9: buffer-size=S: temporary-directory=T: compress-program=8:"),
    ("uniq", "count=c repeated=d unique=u ignore-case=i skip-fields=f: skip-chars=s: check-chars=w: zero-terminated=z all-repeated=D"),
    ("cut", "bytes=b: characters=c: fields=f: delimiter=d: only-delimited=s complement=C output-delimiter=O: zero-terminated=z"),
    ("tr", "delete=d squeeze-repeats=s complement=c truncate-set1=t"),
    ("tee", "append=a ignore-interrupts=i output-error=p"),
    ("xargs", "null=0 delimiter=d: max-args=n: max-lines=L: max-procs=P: max-chars=s: replace=I: arg-file=a: no-run-if-empty=r \
        verbose=t interactive=p exit=x eof=E: open-tty=o show-limits=l"),
    ("seq", "separator=s: format=f: equal-width=w"),
    ("env", "ignore-environment=i unset=u: null=0 chdir=C: split-string=S: debug=v"),
    ("id", "user=u group=g groups=G name=n real=r zero=z context=Z"),
    ("du", "summarize=s human-readable=h all=a total=c apparent-size=A bytes=b block-size=B: si=H max-depth=d: separate-dirs=S \
        one-file-system=x dereference=L count-links=l exclude=X: null=0 time=T inodes=I files0-from=F: threshold=t:"),
    ("df", "human-readable=h si=H all=a total=c local=l print-type=T type=t: exclude-type=x: inodes=i portability=P \
        block-size=B: output=O: sync=y no-sync=n"),
    ("ls", "all=a almost-all=A long=l human-readable=h si=H recursive=R directory=d reverse=r classify=F file-type=P inode=i \
        size=s numeric-uid-gid=n dereference=L dereference-command-line=D no-group=G ignore-backups=B color=@?always colour=@?always \
        time-style=#: sort=%: time=&: format=^: width=w: ignore=I: hide=~: indicator-style=*: block-size=(: full-time=) \
        literal=N quote-name=Q hide-control-chars=q show-control-chars=0 group-directories-first=j tabsize=T: author=Z \
        escape=b context=y quoting-style=_:"),
    ("cp", "archive=a force=f interactive=i link=l no-clobber=n no-dereference=P dereference=L recursive=r update=u verbose=v \
        preserve=p?mode,ownership,timestamps no-preserve=3: parents=4 target-directory=t: no-target-directory=T backup=b?existing suffix=S: one-file-system=x \
        symbolic-link=s remove-destination=5 reflink=6: sparse=7: attributes-only=8 copy-contents=9 strip-trailing-slashes=0"),
    ("mv", "force=f interactive=i no-clobber=n update=u verbose=v target-directory=t: no-target-directory=T backup=b?existing suffix=S: \
        strip-trailing-slashes=0 no-copy=3"),
    ("rm", "force=f interactive=i recursive=r verbose=v dir=d one-file-system=x preserve-root=P no-preserve-root=N \
        interactive=i"),
    ("ln", "symbolic=s force=f interactive=i no-dereference=n verbose=v target-directory=t: no-target-directory=T relative=r \
        backup=b?existing suffix=S: logical=L physical=P directory=d"),
    ("mkdir", "parents=p mode=m: verbose=v context=Z"),
    ("rmdir", "parents=p verbose=v ignore-fail-on-non-empty=I"),
    ("touch", "no-create=c date=d: reference=r: time=t: no-dereference=h"),
    ("chmod", "recursive=R verbose=v changes=c silent=f quiet=f reference=r: preserve-root=P no-preserve-root=N"),
    ("chown chgrp", "recursive=R verbose=v changes=c silent=f quiet=f reference=r: dereference=H no-dereference=h from=F: \
        preserve-root=P no-preserve-root=N"),
    ("readlink", "canonicalize=f canonicalize-existing=e canonicalize-missing=m no-newline=n verbose=v quiet=q silent=q zero=z"),
    ("realpath", "canonicalize-existing=e canonicalize-missing=m no-symlinks=s quiet=q relative-to=1: relative-base=2: zero=z logical=L physical=P"),
    ("basename", "multiple=a suffix=s: zero=z"),
    ("dirname", "zero=z"),
    ("uname", "all=a kernel-name=s nodename=n kernel-release=r kernel-version=v machine=m processor=p hardware-platform=i operating-system=o"),
    ("sleep", ""),
    ("timeout", "signal=s: kill-after=k: preserve-status=p foreground=f verbose=v"),
    ("date", "date=d: utc=u universal=u reference=r: rfc-2822=R rfc-email=R iso-8601=I?date set=s: file=f: rfc-3339=3:"),
    ("diff", "unified=U?3 context=C?3 brief=q report-identical-files=s recursive=r new-file=N ignore-case=i ignore-space-change=b \
        ignore-all-space=w ignore-blank-lines=B ignore-trailing-space=Z text=a ed=e side-by-side=y width=W: color=1?auto \
        label=L: exclude=x: exclude-from=X: expand-tabs=t initial-tab=T show-c-function=p show-function-line=F: minimal=d \
        ignore-matching-lines=I: strip-trailing-cr=2 suppress-common-lines=3 left-column=4 ifdef=D: normal=5 \
        unidirectional-new-file=6 from-file=7: to-file=8: speed-large-files=9 horizontal-lines=0: rcs=n paginate=l \
        line-format=A: changed-group-format=G: ignore-file-name-case=E no-ignore-file-name-case=O"),
    ("patch", "strip=p: reverse=R dry-run=C forward=N input=i: directory=d: output=o: backup=b fuzz=F: ignore-whitespace=l \
        remove-empty-files=E force=f silent=s quiet=s reject-file=r: version-control=V: suffix=z: prefix=B: unified=u \
        normal=n context=c ed=e binary=1 no-backup-if-mismatch=2 backup-if-mismatch=3 posix=4 set-time=5 verbose=6 \
        batch=t merge=m read-only=7:"),
    ("tar", "create=c extract=x get=x list=t file=f: verbose=v gzip=z gunzip=z ungzip=z bzip2=j xz=J zstd=1 auto-compress=a \
        directory=C: strip-components=2: exclude=3: exclude-from=X: preserve-permissions=p same-permissions=p to-stdout=O \
        keep-old-files=k overwrite=4 append=r update=u delete=5 compare=d diff=d dereference=h files-from=T: null=6 \
        no-recursion=7 one-file-system=l numeric-owner=8 owner=9: group=0: mtime=M: transform=Y: xform=Y: wildcards=W \
        no-same-owner=o same-owner=S touch=m one-top-level=Z: format=H: sort=Q: remove-files=R: newer=N: newer-mtime=V: \
        use-compress-program=I: concatenate=A catenate=A occurrence=F: anchored=B totals=U verify=w preserve=P no-anchored=E \
        no-overwrite-dir=D bzip=j"),
    ("nl", "body-numbering=b: header-numbering=h: footer-numbering=f: number-format=n: number-width=w: number-separator=s: \
        starting-line-number=v: line-increment=i: join-blank-lines=l: no-renumber=p section-delimiter=d:"),
    ("fold", "bytes=b spaces=s width=w:"),
    ("paste", "serial=s delimiters=d: zero-terminated=z"),
    ("join", "ignore-case=i field=t: separator=t: check-order=C nocheck-order=N header=H zero-terminated=z"),
    ("split", "lines=l: bytes=b: line-bytes=C: number=n: numeric-suffixes=d suffix-length=a: additional-suffix=1: verbose=2 elide-empty-files=e \
        filter=3: separator=t:"),
    ("tac", "before=b regex=r separator=s:"),
    ("shuf", "echo=e input-range=i: head-count=n: output=o: random-source=1: repeat=r zero-terminated=z"),
    ("expand", "tabs=t: initial=i"),
    ("unexpand", "tabs=t: all=a first-only=f"),
    ("column", "table=t separator=s: output-separator=o: columns=c: width=c: fillrows=x"),
    ("od", "address-radix=A: skip-bytes=j: read-bytes=N: format=t: output-duplicates=v width=w: traditional=T strings=S: endian=E:"),
    ("hexdump", ""),
    ("install", "directory=d mode=m: owner=o: group=g: create-leading=D verbose=v compare=C preserve-timestamps=p strip=s \
        target-directory=t: no-target-directory=T backup=b?existing suffix=S:"),
    ("truncate", "size=s: reference=r: no-create=c io-blocks=o"),
    ("fallocate", "length=l: offset=o: keep-size=n punch-hole=p"),
    ("nice", "adjustment=n:"),
    ("printenv", "null=0"),
    ("mkfifo", "mode=m: verbose=v"),
    ("mknod", "mode=m:"),
    ("hostname", "short=s fqdn=f domain=d ip-address=i"),
    ("stat", "format=c: printf=P: dereference=L file-system=f terse=t"),
    ("find", ""),
    ("which", "all=a"),
    ("nproc", "all=a ignore=i:"),
    ("numfmt", "to=1: from=2: suffix=3: padding=4: field=f: delimiter=d: header=5: round=6: grouping=7 invalid=8: format=9: to-unit=A: from-unit=B:"),
    ("getent", ""),
    ("free", "human=h wide=w total=t bytes=b kibi=k mebi=m gibi=g tebi=T si=S seconds=s: count=c: lohi=l"),
    ("dd", ""),
    ("cmp", "silent=s quiet=s verbose=l print-bytes=b ignore-initial=i: bytes=n:"),
    ("comm", "output-delimiter=O: check-order=C nocheck-order=N total=T zero-terminated=z"),
    ("file", "brief=b mime=i mime-type=I dereference=L no-dereference=h"),
    ("zcat gunzip gzip", "stdout=c decompress=d keep=k force=f recursive=r verbose=v best=9 fast=1 test=t"),
    ("unzip zip", ""),
    ("mktemp", "directory=d dry-run=u quiet=q suffix=s: tmpdir=p: "),
    ("ps", ""),
    ("kill", ""),
    ("pgrep pkill", ""),
    ("tsort", ""),
    ("factor", ""),
    ("stty", "all=a save=g file=F:"),
    ("lsof", ""),
    ("groups", ""),
    ("sync", "data=d file-system=f"),
    ("yes", ""),
    ("whoami", ""),
];

#[derive(Clone, Copy)]
enum Val {
    No,
    Required,
    Optional(&'static str),
}

/// Rewrite the long options of `cmd` in `args` to short flags.
pub fn expand(cmd: &str, args: &[String]) -> Vec<String> {
    let specs: Vec<(&str, char, Val)> = TABLE
        .iter()
        .filter(|(names, _)| names.split(' ').any(|n| n == cmd))
        .flat_map(|(_, spec)| spec.split_whitespace())
        .filter_map(|s| {
            let (long, short) = s.split_once('=')?;
            let (short, val) = if let Some(x) = short.strip_suffix(':') {
                (x, Val::Required)
            } else if let Some((x, d)) = short.split_once('?') {
                (x, Val::Optional(d))
            } else {
                (short, Val::No)
            };
            Some((long, short.chars().next()?, val))
        })
        .collect();
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.push(a.clone());
            out.extend(it.by_ref().cloned());
            break;
        }
        let Some(body) = a.strip_prefix("--") else {
            out.push(a.clone());
            continue;
        };
        let (name, value) = match body.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (body, None),
        };
        let exact = specs.iter().find(|s| s.0 == name);
        let found = exact.or_else(|| {
            let mut m = specs.iter().filter(|s| s.0.starts_with(name));
            match (m.next(), m.next()) {
                (Some(x), None) => Some(x),
                _ => None,
            }
        });
        match found {
            Some(&(_, short, Val::Optional(default))) => {
                out.push(format!("-{}", short));
                out.push(value.unwrap_or_else(|| default.to_string()));
            }
            Some(&(_, short, Val::Required)) => {
                out.push(format!("-{}", short));
                match value {
                    Some(v) => out.push(v),
                    None => {
                        if let Some(v) = it.next() {
                            out.push(v.clone())
                        }
                    }
                }
            }
            Some(&(_, short, Val::No)) => out.push(format!("-{}", short)),
            None => out.push(a.clone()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn long_options_become_short() {
        assert_eq!(expand("grep", &v(&["--line-number", "--max-count=2", "x", "f"])), v(&["-n", "-m", "2", "x", "f"]));
        assert_eq!(expand("grep", &v(&["--ignore", "x"])), v(&["-i", "x"]));
        assert_eq!(expand("wc", &v(&["--lines", "--", "--lines"])), v(&["-l", "--", "--lines"]));
        assert_eq!(expand("sed", &v(&["--expression", "p"])), v(&["-e", "p"]));
        assert_eq!(expand("grep", &v(&["--nosuch"])), v(&["--nosuch"]));
    }
}
