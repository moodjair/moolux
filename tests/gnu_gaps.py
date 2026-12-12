#!/usr/bin/env python3
"""Compare our sh applets with the GNU tools on the host.

Every case is a shell snippet run twice in a scratch directory with the same fixtures: once by
the host `bash` (GNU coreutils) and once by our `sh -c` with an empty PATH (so only applets and
builtins can answer). Output and exit status must match. A case starting with `~` only compares
the exit status (output depends on time, machine or hardware). Prints the gaps and exits 1 if
there are any, unless GAPS_OK=1.

Usage: gnu_gaps.py [PATH-TO-sh] [filter-substring]
Default sh: target/release/sh (or target/x86_64-unknown-linux-musl/release/sh).
"""
import os, subprocess, sys, tempfile, shutil

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SH = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else None
if not SH:
    for c in ('target/x86_64-unknown-linux-musl/release/sh', 'target/release/sh'):
        if os.path.exists(os.path.join(ROOT, c)):
            SH = os.path.join(ROOT, c)
            break
FILTER = sys.argv[2] if len(sys.argv) > 2 else ''

FIXTURE = r'''
printf 'hello world\nfoo bar\nbaz qux\nhello again\n' > a.txt
printf 'one\ntwo\nthree\nfour\nfive\nsix\n' > n.txt
printf 'b 2\na 1\nc 3\na 1\n' > s.txt
printf 'a:1\nb:2\nc:3\n' > j1
printf 'a:x\nb:y\nd:z\n' > j2
printf '10\n9\n100\n1\n' > num.txt
printf 'v1.10\nv1.2\nv1.9\n' > ver.txt
printf '1K\n2M\n512\n1G\n' > hum.txt
printf 'a\tb\tc\n1\t22\t333\n' > tab.txt
printf '\thello\n        world\n' > ind.txt
printf 'a  b   c\nlong line here to fold at some width ok\n' > fold.txt
printf 'line1\nline2\n' > l.txt
printf 'abc\ndef\n' > r.txt
printf 'x y\nz w\n' > sp.txt
printf 'Hello World\nfoo.bar\n(paren)\n' > g.txt
printf '\x00\x01\x02ABCDEFGHIJKLMNOPQRSTUVWXYZ\xff\n' > bin.dat
head -c 3000 /dev/zero | tr '\0' 'x' > big.dat
printf '1 2\n2 3\n3 4\n' > pairs.txt
printf 'old\nline\n' > old.txt; printf 'new\nline\nextra\n' > new.txt
mkdir -p d/sub d/other; echo 1 > d/f1.c; echo 22 > d/sub/f2.h; echo 333 > d/sub/f3.c; : > d/empty; chmod 755 d/sub/f3.c
touch -d '2020-01-02 03:04:05' d/f1.c; touch -d '2021-05-06 07:08:09' d/sub/f2.h
touch -d '2000-01-01' d/old; ln -s f1.c d/link
'''

# (snippet) ; prefix ~ = only exit status
CASES = r'''
dd if=a.txt of=o bs=5 count=2 2>/dev/null; cat o
dd if=n.txt bs=1 skip=4 count=7 2>/dev/null
dd if=/dev/zero of=z bs=1k count=3 2>/dev/null; wc -c < z
dd if=a.txt of=o2 conv=notrunc seek=2 bs=1 2>/dev/null; echo x > o3; dd if=a.txt of=o3 conv=notrunc bs=3 count=1 2>/dev/null; cat o3
dd if=l.txt conv=ucase 2>/dev/null
dd if=a.txt of=/dev/null 2>&1 | head -1
md5sum a.txt n.txt
md5sum < a.txt
sha1sum a.txt
sha224sum a.txt
sha256sum a.txt n.txt
sha384sum a.txt
sha512sum a.txt
md5sum a.txt > sums; md5sum -c sums; echo rc=$?
sha256sum a.txt > sums; echo tamper >> a.txt; sha256sum -c sums; echo rc=$?
sha1sum a.txt > sums; sha1sum --check --quiet sums; echo rc=$?
md5sum -c nosuch 2>&1; echo rc=$?
md5sum --tag a.txt
base64 a.txt
base64 -w 10 a.txt
base64 -w0 a.txt; echo
base64 a.txt | base64 -d
echo aGVsbG8= | base64 --decode
base32 a.txt
base32 a.txt | base32 -d
chgrp 0 a.txt; echo rc=$?
~chgrp -R 0 d
split -l 2 n.txt p_; cat p_aa; echo --; cat p_ab; ls p_*
split -b 1000 big.dat chunk; ls chunk*; wc -c chunk*
split -n 3 n.txt q_; ls q_*
split -d -l 4 n.txt w; ls w*
split -a 3 -l 1 l.txt k; ls k*
paste l.txt r.txt
paste -d, l.txt r.txt
paste -s l.txt
paste -s -d ';' l.txt r.txt
paste - - < n.txt
join j1 j2
join -t: j1 j2
join -t: -a1 j1 j2
join -t: -v2 j1 j2
join -t: -1 1 -2 1 -o 1.1,2.2 j1 j2
nl a.txt
nl -ba -w3 -s: a.txt
nl -nrz -w4 l.txt
nl -v10 -i5 l.txt
fold -w 10 fold.txt
fold -s -w 12 fold.txt
fold -b -w 4 r.txt
tac n.txt
tac -s, j1
rev r.txt
printf 'ab\ncd' | rev
~shuf n.txt
shuf -n 2 n.txt | wc -l
shuf -i 1-5 | sort -n
shuf -e a b c | sort
shuf --random-source=/dev/zero n.txt | wc -l
od a.txt
od -c a.txt
od -An -tx1 l.txt
od -A x -t x1z -v bin.dat
od -tu2 l.txt
od -N 5 -c a.txt
od -j 3 -N 4 -c a.txt
od -x l.txt
od -An -td4 -w4 pairs.txt
hexdump -C bin.dat
hexdump -C l.txt
hexdump l.txt
hexdump -n 4 -C a.txt
hexdump -v -e '1/1 "%02x "' l.txt; echo
xxd l.txt
xxd -p l.txt
xxd -r -p < <(xxd -p l.txt)
xxd -l 4 a.txt
xxd -i l.txt
xxd -c 4 bin.dat
~stty -a < /dev/null
~stty size < /dev/null
~tty < /dev/null
tty -s < /dev/null; echo rc=$?
~nice true
nice -n 5 sh -c 'echo ok'
nice -n 5 true; echo rc=$?
~renice -n 0 -p $$
install -d idir/a/b; ls idir/a
install -m 600 a.txt inst.txt; stat -c %a inst.txt
install -m755 a.txt idir/; stat -c %a idir/a.txt
install -D a.txt deep/er/a.txt; ls deep/er
install -v a.txt iv.txt
~nproc
nproc --all | grep -c '^[0-9]'
~lsof -p $$
~lsof
~groups
~groups root
~getent passwd root
~getent group root
~getent hosts localhost
getent passwd nosuchuser; echo rc=$?
column -t sp.txt
column -t -s: j1
column -t -s: -o' | ' j1
column sp.txt | head -2
expand ind.txt
expand -t 4 ind.txt
unexpand -a ind.txt
unexpand --first-only -t 4 ind.txt
printenv HOME | grep -c .
printenv NOSUCHVARX; echo rc=$?
FOO=1 printenv FOO
mkfifo ff; test -p ff && echo fifo
mkfifo -m 600 ff2; stat -c %a ff2
~mknod nn p
mknod np p; test -p np && echo pipe
truncate -s 10 tr1; wc -c < tr1
truncate -s +5 tr1; wc -c < tr1
truncate -s 2K tr1; wc -c < tr1
truncate -c -s 1 nosuchf; echo rc=$?
truncate -r a.txt tr2; cmp a.txt tr2; echo rc=$?
fallocate -l 4K fa; wc -c < fa
tsort pairs.txt
echo 1 2 | tsort
factor 12 97 100
factor 600851475143
echo 30 | factor
factor 0 1; echo rc=$?
numfmt --to=si 1000 1500000
numfmt --to=iec 1024 1048576
numfmt --from=si 1K 2M
numfmt --to=iec-i 2048
numfmt --to=si --suffix=B 12345
numfmt --from=iec 1Ki
numfmt --to=iec --padding=6 1024
pr -h T -t l.txt
pr -2 -t n.txt
~logname
~hostname
hostname -s | grep -c .
~hostid
date -u -d @0
date -u -d '2021-03-04 05:06:07' +%Y/%m/%d-%H:%M:%S
date -u -d '2021-03-04 05:06:07' '+%a %A %b %B %j %U %w %y %e %p %I %Z'
date -u -d @86400 +%s
date -u -r a.txt +%Y | grep -c .
date -u -d '2021-03-04 +1 day' +%F
date -u -d 'yesterday' +%F | grep -c .
date -u -d '1 hour ago' +%F | grep -c .
date -u -d 'last monday' +%F | grep -c .
date -u -d 'next friday' +%F | grep -c .
date -u -d '2021-03-04T05:06:07Z' --iso-8601=seconds
date -u -d '2021-03-04' -I
date -u -d '2021-03-04 05:06:07' -R
date -u -d '2021-01-31 +1 month' +%F
date -d 'garbage' ; echo rc=$?
date -u -d '2021-03-04 05:06:07' +%N%%%n%t.
date -u -d '2021-03-04 05:06:07' +%s%3N
date -u -d '@1700000000' '+%D %T %H:%M %k %l %C %g %G %V %u'
date -u -d '2021-03-04 05:06:07' +%-d/%-m/%_H
date -u --date='2021-03-04 5pm' +%T
date -u -d 'Mar 4 2021' +%F
date -u -d '4 March 2021 12:00' +%F-%T
date -u -d 'tomorrow 00:00' +%T
sleep 0.1; echo rc=$?
sleep 0.01s 0.01s; echo rc=$?
sleep 1m & kill $!; echo started
sleep 0.001m; echo rc=$?
sleep; echo rc=$?
sleep abc 2>&1; echo rc=$?
seq 3
seq 2 5
seq 1 2 9
seq 5 -1 1
seq 0.5 0.5 2
seq -s, 1 4
seq -w 8 11
seq -f '%03g' 1 3
seq -f 'n=%.2f' 1 0.5 2
seq -s' ' -w 1 3
seq 1.5
seq -t 3 2>&1; echo rc=$?
seq 10 | tail -2
sort -V ver.txt
sort -h hum.txt
sort -n num.txt
sort -nr num.txt
sort -u s.txt
sort -k2 s.txt
sort -k2,2n s.txt
sort -k 2nr -k1,1 s.txt
sort -t: -k2 j1
sort -t: -k2,2r j2
sort -s -k1,1 s.txt
sort -m j1 j2
sort -c s.txt; echo rc=$?
sort -c n.txt; echo rc=$?
sort -o out.srt s.txt; cat out.srt
sort -f a.txt
sort -r s.txt
sort -b -k2 s.txt
sort -g num.txt
sort -M <<< $'Mar\nJan\nFeb'
sort -d a.txt
sort -z s.txt | tr '\0' '\n'
sort -k1.2 s.txt
sort -R n.txt | sort
sort -n -k1,1 -u num.txt
sort -s -n -k2 s.txt
sort --reverse --numeric-sort num.txt
sort --parallel=2 s.txt
head -c 5 a.txt; echo
head -n 2 a.txt
head -2 a.txt
head -n -2 n.txt
head -c -5 l.txt
head -n 1 a.txt n.txt
head -q -n 1 a.txt n.txt
head -v -n 1 a.txt
tail -c 5 a.txt
tail -n 2 a.txt
tail -2 a.txt
tail -n +3 n.txt
tail -c +3 l.txt
tail -n 1 a.txt n.txt
tail -q -n 1 a.txt n.txt
tail -v -n 1 a.txt
tail -f a.txt --pid=999999 2>&1 | head -2
~timeout 1 tail -f a.txt
~timeout 1 tail -F a.txt
~timeout 1 tail -n1 -f a.txt
cp -a d d2; diff -r d d2; echo rc=$?
cp -p a.txt cp1; stat -c %Y a.txt cp1 | uniq | wc -l
cp -u a.txt cp1; echo rc=$?
cp -n a.txt n.txt; cat n.txt | head -1
echo y | cp -i a.txt n.txt 2>&1 | head -2; echo
cp -v a.txt cpv
cp --backup a.txt cpb; cp --backup a.txt cpb; ls cpb*
cp -b a.txt cpb; ls cpb*
cp --preserve=mode a.txt cpm; echo rc=$?
cp -r d d3; ls d3
cp -R d d4; ls d4/sub
cp -l a.txt hl; stat -c %h a.txt
cp -s a.txt sl 2>&1; ls -l sl | cut -c1
cp -t d a.txt l.txt; ls d | head -3
cp -T a.txt cpT; ls cpT
cp -x a.txt cpx; echo rc=$?
cp --parents a.txt d/ 2>&1; echo rc=$?
cp -a d/link lnk; readlink lnk
cp -L d/link lnk2; test -L lnk2; echo rc=$?
cp -P d/link lnk3; test -L lnk3; echo rc=$?
cp -d d/link lnk4; readlink lnk4
cp -- a.txt cpd; echo rc=$?
cp nosuch x 2>&1; echo rc=$?
cp a.txt n.txt d/ ; ls d | head -3
cp --no-clobber a.txt cpn; cp --no-clobber l.txt cpn; cat cpn | head -1
cp --reflink=auto a.txt rf; echo rc=$?
mv -n a.txt n.txt; cat n.txt | head -1
mv -v l.txt mvl; ls mvl
mv -u l.txt r.txt 2>&1; echo rc=$?
mv -f l.txt r.txt; cat r.txt
mv -b l.txt r.txt; ls r.txt*
mv --backup=numbered l.txt r.txt; ls r.txt*
mv -t d l.txt r.txt; ls d | head -3
mv -T l.txt mvT; ls mvT
mv -i l.txt r.txt < /dev/null 2>&1 | head -1; echo
mv -S .bk -b l.txt r.txt; ls r.txt*
mv nosuch x 2>&1; echo rc=$?
mv d/sub d/other; ls d/other
rm -v l.txt
rm -d idir/a/b 2>&1; echo rc=$?
mkdir e1; rm -d e1; echo rc=$?
rm -r d 2>&1; ls d 2>&1; echo
rm -f nosuch; echo rc=$?
rm nosuch 2>&1; echo rc=$?
rm -i l.txt < /dev/null 2>&1 | head -1
rm -I l.txt r.txt < /dev/null 2>&1 | head -1
rm --one-file-system -rf d; echo rc=$?
rm -rv d 2>&1 | sort | head -3
rm -- -x 2>&1; echo rc=$?
rm -R -f d; ls d 2>&1
rm --no-preserve-root --help 2>&1 | head -1 | grep -c .
ls
ls -l d | tail -n +2 | cut -c1-10
ls -lh big.dat | awk '{print $5}'
ls -la d | tail -n +2 | awk '{print $NF}'
ls -lR d | grep -c .
ls -R d
ls -S d/sub
ls -St d
ls -t d
ls -tr d
ls -r d
ls -1 d
ls -d d d/sub
ls -i d | awk '{print $2}'
ls -F d
ls -p d
ls --color=auto d
ls --color=always d | od -c | head -3
ls -lh --time-style=long-iso d | awk '{print $6,$7,$8}'
ls -l --time-style=+%Y d | awk '{print $6,$7}'
ls -l --time-style=full-iso d/f1.c | awk '{print $6, $7, $8}'
ls -lt --time-style=iso d | awk '{print $6,$7,$8}'
ls -lu d | wc -l
ls -lc d | wc -l
ls -X d
ls -v d
ls -U d | wc -l
ls -x d
ls -C d
ls -m d
ls -q d
ls -b d
ls -s d
ls -g d | awk '{print $NF}' | head -3
ls -o d | awk '{print $NF}' | head -3
ls -G d
ls -h -s big.dat
ls -A d | head -2
ls -B d
ls -I '*.c' d
ls --ignore='*.h' d
ls --group-directories-first d
ls -L d
ls -H d
ls -k big.dat
ls --sort=size d
ls --sort=time d
ls --sort=none d | wc -l
ls --sort=extension d
ls --reverse d
ls --all d | head -2
ls --almost-all d | head -2
ls --human-readable -l big.dat | awk '{print $5}'
ls --recursive d
ls --directory d
ls --full-time d/f1.c | awk '{print $6,$7,$8}'
ls --classify d
ls --indicator-style=slash d
ls --file-type d
ls --literal d
ls --hide='*.c' d
ls -w 20 -C d
ls --width=20 d
ls --format=commas d
ls --inode d | wc -l
ls --size d | head -1
ls -T 4 d 2>&1 | head -1
ls nosuch 2>&1; echo rc=$?
ls --zzz 2>&1 | head -1; echo rc=$?
ls -n d | awk '{print $3}' | head -1
ls -N d | head -1
ls -Z d 2>&1 | head -1
ls --author -l d 2>&1 | head -1
ls --dereference-command-line d/link
ls --time=atime -lt d | wc -l
ls --quoting-style=shell 'x y' 2>&1 | head -1
~ls -l --block-size=K d
ls --si -l big.dat | awk '{print $5}'
find d
find d -type f
find d -name '*.c'
find d -iname 'F1*'
find d -path '*sub*'
find d -ipath '*SUB*'
find d -name '*.c' -print0 | tr '\0' '\n'
find d -type f -exec echo {} \;
find d -type f -exec echo {} +
find d -type f -exec sh -c 'echo $0' {} \;
find d -newer d/f1.c
find d -mtime +30 -type f
find d -mtime -1
find d -mmin +1000000 -type f
find d -size +0 -type f
find d -size -2c -type f
find d -size 2c -type f
find d -size +1k
find d -empty
find d -perm 755
find d -perm -u=x -type f
find d -perm /u+x -type f
find d -perm -100 -type f
find d -regex '.*\.c'
find d -regex '.*/f[0-9]\.c' -o -name '*.h'
find d -iregex '.*F1.*'
find d -maxdepth 1
find d -mindepth 1 -maxdepth 1
find d -mindepth 2
find d -depth
find d -prune
find d -name sub -prune -o -print
find d -path d/sub -prune -o -type f -print
find d -not -name '*.c'
find d ! -name '*.c' -type f
find d -type f -a -name '*.c'
find d \( -name '*.c' -o -name '*.h' \) -type f
find d -type l
find d -type d
find d -type f -name '*.c' -o -type d
find d -delete -type f 2>&1 | head -1
find d -name '*.c' -delete; ls d
find d -type f -ls | awk '{print $NF}'
find d -printf '%p %s %m\n'
find d -type f -printf '%f %h %P\n'
find d -type f -printf '%y %u %g\n' | head -1
find d -type f -printf '%TY-%Tm-%Td\n'
find d -type f -printf '%M %n %i\n' | cut -c1-12
find d -user root -type f
find d -uid 0 -type f
find d -group root -type f
find d -nogroup -type f
find d -links 1 -type f
find d -samefile d/f1.c
find d -readable -type f
find d -writable -type f
find d -executable -type f
find d -true -name f1.c
find d -false
find d -name f1.c -quit
find d -atime +1 -type f
find d -ctime +1 -type f
find d -anewer d/f1.c
find d -newermt '2021-01-01' -type f
find d -newerct '2000-01-01' -type f
find d -size +1M
find d -lname 'f*'
find d -type f -name '*.c' -exec grep -l 1 {} +
find d -type f -exec cat {} \; -exec echo done \;
find d -name '*.c' -fprint fp.out; cat fp.out
find d -name '*.c' -fprintf fp2.out '%f\n'; cat fp2.out
find d -print -quit
find d -name '*.c' -print -o -name '*.h' -print
find d -name '*.c' -ok echo {} \; < /dev/null
find d -L
find -L d -name link
find -H d -name link
find -P d -name link
find d -follow -name link
find d -xdev -type f
find d -daystart -mtime 0
find d -noleaf -type f
find d -name 'F1*' -o -iname 'f2*'
find d -name '*.c' -size -2c
find d -type f -empty
find d -type f -name f1.c -exec echo found {} ';'
find d -regextype posix-extended -regex '.*(c|h)'
find nosuch 2>&1; echo rc=$?
find d -name; echo rc=$?
find d -blah 2>&1; echo rc=$?
find d -type x 2>&1; echo rc=$?
find . -maxdepth 1 -name 'a*' -type f
find d -type f | sort
find d -exec false {} \; ; echo rc=$?
find d -maxdepth 0 -exec echo {} +
find d -type f -exec echo {} + -print | head -2
find d d -maxdepth 0
find d -type f -printf '%d\n'
find d -type f -printf '%l|%t\n' | head -0
grep hello a.txt
grep -E 'hel+o|foo' a.txt
grep -F 'foo.bar' g.txt
grep -F -x 'foo.bar' g.txt
grep -P '\d+' num.txt
grep -P '^(?=.*o)hello' a.txt
grep -P 'h\w+o\s\w+' a.txt
grep -P '(?i)HELLO' a.txt
grep -P '\bw\w+' a.txt
grep -oP 'o\K\w+' a.txt
grep -r hello d a.txt
grep -rn 1 d
grep -R 1 d
grep -rl 1 d | sort
grep -rL 1 d | sort
grep -ri HELLO .
grep -i HELLO a.txt
grep -v hello a.txt
grep -n o a.txt
grep -c o a.txt
grep -c o a.txt n.txt
grep -l o a.txt n.txt
grep -L hello a.txt n.txt
grep -o 'o[a-z]' a.txt
grep -ob 'o' l.txt
grep -w foo a.txt
grep -w fo a.txt; echo rc=$?
grep -x 'foo bar' a.txt
grep -x foo a.txt; echo rc=$?
grep -A1 foo a.txt
grep -B1 foo a.txt
grep -C1 foo a.txt
grep -A1 -n o a.txt
grep -C1 baz a.txt
grep -2 baz a.txt
grep -A1 -B1 'foo\|again' a.txt
grep -m1 o a.txt
grep -q hello a.txt; echo rc=$?
grep -q nothere a.txt; echo rc=$?
grep -s hello nosuch; echo rc=$?
grep hello nosuch 2>&1; echo rc=$?
grep -z hello a.txt | tr '\0' '|'
printf 'a\0b\0' | grep -z b | tr '\0' '|'
grep --include='*.c' 1 -r d | sort
grep --exclude='*.c' 1 -r d | sort
grep --exclude-dir=sub -r 1 d | sort
grep --include='*.h' -rl 2 d
grep -H hello a.txt
grep -h hello a.txt n.txt
grep -H -c o a.txt
grep -e foo -e baz a.txt
grep -f r.txt a.txt; echo rc=$?
printf 'foo\nbaz\n' > pats; grep -f pats a.txt
grep --color=always foo a.txt | od -c | head -3
grep --color=never foo a.txt
grep -e '' a.txt | wc -l
grep '^$' a.txt; echo rc=$?
grep 'a\{2\}' a.txt; echo rc=$?
grep -E 'o{2}|a{2}' a.txt
grep -E '(foo|baz) (bar|qux)' a.txt
grep -E '^(h|f)' a.txt
grep '[[:upper:]]' g.txt
grep '[[:digit:]]\+' num.txt
grep -E '\<hello\>' a.txt
grep '\bfoo\b' a.txt
grep -E 'a|' a.txt | wc -l
grep -E '\(paren\)' g.txt
grep '(paren)' g.txt
grep -E '(paren)' g.txt
grep -F '(paren)' g.txt
grep 'foo.bar' g.txt
grep -F -i 'HELLO' a.txt
grep -F -e hello -e foo a.txt
grep -F -w foo a.txt
grep -Fc o a.txt
grep -vc o a.txt
grep -vn o a.txt
grep -ov o a.txt; echo rc=$?
grep -on 'o' l.txt
grep --line-number hello a.txt
grep --count o a.txt
grep --ignore-case HELLO a.txt
grep --invert-match o a.txt
grep --files-with-matches o a.txt
grep --files-without-match o a.txt
grep --only-matching 'h[a-z]*' a.txt
grep --word-regexp foo a.txt
grep --line-regexp 'foo bar' a.txt
grep --quiet foo a.txt; echo rc=$?
grep --no-messages foo nosuch; echo rc=$?
grep --with-filename foo a.txt
grep --no-filename foo a.txt n.txt
grep --max-count=1 o a.txt
grep --after-context=1 foo a.txt
grep --before-context=1 foo a.txt
grep --context=1 foo a.txt
grep --recursive 1 d | sort
grep --regexp=foo a.txt
grep --extended-regexp 'foo|baz' a.txt
grep --fixed-strings 'foo.bar' g.txt
grep --perl-regexp 'o\w' a.txt
grep --basic-regexp 'foo' a.txt
grep -a foo bin.dat; echo rc=$?
grep -I foo bin.dat; echo rc=$?
grep -U 'AB' bin.dat; echo rc=$?
grep --binary-files=without-match AB bin.dat; echo rc=$?
grep AB bin.dat; echo rc=$?
grep -T foo a.txt | od -c | head -2
grep -u foo a.txt 2>&1 | head -1
grep -b foo a.txt
grep --label=LBL -H foo < a.txt
grep -y HELLO a.txt
grep -d skip foo d; echo rc=$?
grep -d recurse 1 d | sort
grep foo d 2>&1; echo rc=$?
grep -D skip foo a.txt
grep --null -l foo a.txt | tr '\0' '|'
grep -Z -l foo a.txt | tr '\0' '|'
grep --line-buffered foo a.txt
grep -E 'a{1' a.txt 2>&1 | head -1; echo rc=$?
grep -E '(' a.txt 2>&1 | head -1; echo rc=$?
grep '[' a.txt 2>&1 | head -1; echo rc=$?
grep -E '*foo' a.txt
grep -E 'fo+?' a.txt 2>&1 | head -1
grep -e foo -v -e baz a.txt
grep -i -e FOO -e BAZ -o a.txt
grep '\.' g.txt
grep -E '^\(' g.txt
grep '^\(h\)' g.txt 2>&1
grep -E '(h)\1' a.txt; echo rc=$?
grep '\(o\)\1' a.txt; echo rc=$?
grep -wo 'o\w*' a.txt
grep -c '' a.txt
grep -c '^' a.txt
grep -n '' l.txt
grep . a.txt | head -1
grep -sq hello a.txt; echo rc=$?
grep -Eo '[a-z]+' l.txt
grep -ho 'l.' a.txt l.txt
grep -rh 1 d | sort
grep -r 1 --exclude-dir=sub --exclude='*.c' d
grep -r nomatch d; echo rc=$?
grep -rc 1 d | sort
grep -nH o a.txt
grep -nb o l.txt
grep -ni HELLO a.txt
grep -inw HELLO a.txt
grep -iF 'FOO.BAR' g.txt
grep -E -i 'HELLO|FOO' a.txt
grep -ie hello a.txt
grep -A 0 foo a.txt
grep -A1 -B0 foo a.txt n.txt
grep -c -v o a.txt
sed 's/o/0/' a.txt
sed 's/o/0/g' a.txt
sed 's/o/0/2' a.txt
sed 's/\(h\)\(e\)/\2\1/' a.txt
sed -E 's/(h)(e)/\2\1/' a.txt
sed -E 's/(foo|baz) (.*)/\2 \1/' a.txt
sed 's/[aeiou]//g' a.txt
sed 's/hello/&&/' a.txt
sed 's/hello/[&]/' a.txt
sed 's/hello/\&/' a.txt
sed 's|o|/|' a.txt
sed 's,o,\,,' a.txt
sed 's/HELLO/x/I' a.txt
sed 's/o/0/gI' a.txt
sed 's/hello/X/w sed.out' a.txt > /dev/null; cat sed.out
sed 's/hello/X/p' a.txt
sed -n 's/hello/X/p' a.txt
sed 's/o/\n/' l.txt
sed 's/l/\t/' l.txt
sed 's/hello/\U&/' a.txt
sed 's/\(.\)/\u\1/' a.txt
sed 's/\w\+/\L\u&/g' g.txt
sed 's/hello/\Uhello\E world/' a.txt
sed -n '2p' n.txt
sed -n '2,4p' n.txt
sed -n '$p' n.txt
sed -n '2~2p' n.txt
sed -n '2,+2p' n.txt
sed -n '/two/,/four/p' n.txt
sed -n '/two/,+1p' n.txt
sed -n '/two/,~4p' n.txt
sed -n '0,/one/p' n.txt
sed -n '1,/one/p' n.txt
sed -n '/t/p' n.txt
sed -n '\,t,p' n.txt
sed -n '/T/Ip' n.txt
sed -n '/two/!p' n.txt
sed -n '2!p' n.txt
sed -n '2,3!p' n.txt
sed -n '$!p' n.txt
sed -n 'p;p' l.txt
sed '2d' n.txt
sed '2,3d' n.txt
sed '$d' n.txt
sed '/o/d' n.txt
sed '1d;$d' n.txt
sed '2q' n.txt
sed '2Q' n.txt
sed -n '3{p;q}' n.txt
sed '2q5' n.txt; echo rc=$?
sed 'y/abc/xyz/' r.txt
sed 'y/o/0/;s/l/L/' a.txt
sed 'y,a/b,x\,y,' r.txt
sed 'y/\n/ /' r.txt
sed '1a\appended' l.txt
sed '1a appended' l.txt
sed '1i\inserted' l.txt
sed '1i inserted' l.txt
sed '1c\changed' l.txt
sed '1c changed' l.txt
sed '1,2c\changed' l.txt
sed '$a end' l.txt
sed '/line1/c\X' l.txt
sed '1a\
multi\
line' l.txt
sed -e '1a\' -e 'text' l.txt
sed 'a x' l.txt
sed '2{s/o/0/;s/e/3/}' n.txt
sed '/two/{n;d}' n.txt
sed 'n;d' n.txt
sed '$!N;s/\n/ /' n.txt
sed 'N;N;s/\n/,/g' n.txt
sed -n '$!N;P;D' n.txt
sed '$!N;P;D' n.txt
sed -n 'N;P' n.txt
sed N n.txt
sed 'N;P;D' l.txt
sed ':a;N;$!ba;s/\n/,/g' n.txt
sed -e ':a' -e 'N' -e '$!ba' -e 's/\n/ /g' n.txt
sed -n 'H;${x;s/\n/,/g;p}' n.txt
sed 'G' l.txt
sed 'g' l.txt
sed -n 'h;n;G;p' n.txt
sed '1!G;h;$!d' n.txt
sed -n '1!G;h;$p' n.txt
sed 'x;$G' l.txt
sed 'x' l.txt
sed 'H;x' l.txt
sed '1h;1d;$G' n.txt
sed 'h;s/o/0/;H;x' l.txt
sed = l.txt
sed -n '$=' n.txt
sed -n l bin.dat
sed -n 'l 5' a.txt
sed -s -n '1p' a.txt n.txt
sed -n '1p' a.txt n.txt
sed -n '$p' a.txt n.txt
sed -s -n '$p' a.txt n.txt
sed -i 's/o/0/' a.txt; cat a.txt
sed -i.bak 's/o/0/' a.txt; cat a.txt.bak | head -1; cat a.txt | head -1
sed -i -e '1d' a.txt; cat a.txt
sed -i '1d' a.txt n.txt; cat a.txt n.txt | head -3
sed -n -i p a.txt; cat a.txt
sed --in-place=.orig 's/o/0/' a.txt; ls a.txt*
sed -E -i 's/(o)/<\1>/' a.txt; head -1 a.txt
sed -i '$a tail' a.txt; tail -1 a.txt
sed -ni '2p' a.txt; cat a.txt
sed -f script.sed a.txt 2>&1 | head -1
printf 's/o/0/\n2d\n' > scr.sed; sed -f scr.sed a.txt
printf '#n\n2p\n' > scr.sed; sed -f scr.sed a.txt
printf '1{\n  s/o/0/\n  p\n}\n' > scr.sed; sed -n -f scr.sed a.txt
sed -n -e '2p' -e '3p' n.txt
sed -e 's/o/0/' -e 's/e/3/' a.txt
sed --expression='s/o/0/' a.txt
sed --quiet '2p' n.txt
sed --regexp-extended 's/(o)/<\1>/' a.txt
sed -r 's/(o)/<\1>/' a.txt
sed --silent 2p n.txt
sed --separate -n 1p a.txt n.txt
sed -z 's/\n/,/g' n.txt; echo
sed --null-data 's/\n/,/g' n.txt | tr '\0' '|'
sed --posix 's/o/0/' a.txt
sed -u 's/o/0/' a.txt
sed -l 5 -n l a.txt
sed --debug 's/o/0/' a.txt 2>&1 | head -1
sed --version | head -1 | grep -c .
sed 's/a*/x/g' r.txt
sed 's/x*/-/g' r.txt
sed 's/b*/X/2' r.txt
sed 's/$/!/' r.txt
sed 's/^/> /' r.txt
sed 's/^\|$/|/g' r.txt
sed -E 's/^|$/|/g' r.txt
sed 's/[^a-c]/_/g' r.txt
sed 's/[[:alpha:]]\+/W/g' g.txt
sed 's/[[:space:]]/_/g' a.txt
sed 's/\s\+/ /g' a.txt
sed 's/\S\+/W/' a.txt
sed 's/\bhello\b/X/' a.txt
sed 's/\<h/H/' a.txt
sed 's/o\>/0/' a.txt
sed 's/\./DOT/' g.txt
sed 's/\//|/' g.txt
sed 's/a\|b/X/g' r.txt
sed -E 's/a|b/X/g' r.txt
sed -E 's/a+/X/' r.txt
sed 's/a\+/X/' r.txt
sed 's/a\?/X/' r.txt
sed -E 's/(a)?b/[\1]/' r.txt
sed -E 's/a{1}/X/' r.txt
sed 's/a\{1\}/X/' r.txt
sed -E 's/(.)(.)(.)/\3\2\1/' r.txt
sed 's/\(.*\)/<\1>/' r.txt
sed 's/.*/"&"/' r.txt
sed -E 's/[0-9]+/(&)/g' <<< 'a1b22c333'
sed -E 's/\b(.)/\u\1/g' <<< 'foo bar'
sed 's/a/b/;t;s/$/ no/' r.txt
sed 's/a/b/;T;s/$/ yes/' r.txt
sed ':a;s/^\(.\{1,5\}\)$/ \1/;ta' r.txt
sed -n '/abc/{p;p}' r.txt
sed -n '/abc/,/def/{/def/!p}' r.txt
sed '/abc/r l.txt' r.txt
sed '1r l.txt' r.txt
sed '$r l.txt' r.txt
sed '1R l.txt' r.txt
sed '/abc/w sed.w' r.txt >/dev/null; cat sed.w
sed '1e echo hi' l.txt 2>&1 | head -2
sed '1s/line/echo X/e' l.txt 2>&1 | head -2
sed 's/line/X/;1!s/$/!/' l.txt
sed '1~2d' n.txt
sed '0~3d' n.txt
sed '2,${/o/d}' n.txt
sed '/one/,/two/!d' n.txt
sed '/one/,/two/{//!d}' n.txt
sed -e '/two/{' -e 'p' -e '}' n.txt | head -3
sed '2{h;d};${G}' n.txt
sed 's/o/0/;s//1/' a.txt 2>&1 | head -2
sed '/o/s//0/' a.txt
sed '/l/s//L/g' a.txt
sed -n '/hello/{=;p}' a.txt
sed '/^$/d' a.txt
sed 's/^[ \t]*//' ind.txt
sed 's/[ \t]*$//' ind.txt
sed '1~3s/o/O/' n.txt
sed 'n;n;s/./X/' n.txt
sed '$!d' n.txt
sed -n '$!{h;d};x;G;p' n.txt
sed 's/o/0/3g' <<< 'oooooo'
sed 's/./&&/3' <<< 'abcdef'
sed 's/\n//' l.txt
sed '1!{x;p;x}' l.txt
sed -n '2{p;q}' n.txt
sed '5,$d' n.txt
sed '2,4{=;d}' n.txt
sed -n '/two/=' n.txt
sed -n -e '/o/{' -e 's//0/gp' -e '}' n.txt
sed 'bend;s/o/0/;:end' a.txt
sed '/o/b;s/^/X/' n.txt
sed '/o/!b;s/^/X/' n.txt
sed -n '/two/{:l;n;p;bl}' n.txt
sed 'F' l.txt
sed 'z' l.txt
sed '2{N;s/\n/+/}' n.txt
sed -e 'N;N;N;s/\n/ /g' -e 'P;D' n.txt
sed '$!N;$!D' n.txt
sed -n '$!{N;D};p' n.txt
sed 'a\' l.txt 2>&1 | head -1; echo
sed 'k' l.txt 2>&1 | head -1; echo rc=$?
sed 's/a/b' l.txt 2>&1 | head -1; echo rc=$?
sed '/a' l.txt 2>&1 | head -1; echo rc=$?
sed nosuch.sed 2>&1 | head -1
sed -n '/[/p' l.txt 2>&1 | head -1
sed p nosuch 2>&1; echo rc=$?
sed 's/a/b/' - < l.txt
cat l.txt | sed 's/1/X/'
awk '{print $1}' a.txt
awk '{print $NF}' a.txt
awk '{print NR": "$0}' l.txt
awk 'NR==2' n.txt
awk 'NR>=2 && NR<=3' n.txt
awk 'NR%2' n.txt
awk 'END{print NR}' n.txt
awk 'BEGIN{print 1+2}'
awk 'BEGIN{print 2^10, 2**3, 7%3, -7%3, 1/3}'
awk 'BEGIN{printf "%5.2f|%-5d|%05d|%x|%o|%c|%e|%s|%10s|%-10s|%%\n", 3.14159, 42, 42, 255, 8, 65, 1234.5, "s", "r", "l"}'
awk 'BEGIN{printf "%c%c", "hello", 256}' | od -c | head -1
awk 'BEGIN{printf "%d %i %5.1f %G %g\n", "12abc", 3.9, 2.25, 0.0001, 1e10}'
awk 'BEGIN{printf "%*d|%-*d|\n", 5, 42, 4, 7}'
awk 'BEGIN{printf "%s\n"}' 2>&1 | head -1
awk -F: '{print $2}' j1
awk -F: -v OFS=- '{print $1,$2}' j1
awk -F'[:,]' '{print $2}' j1
awk -F '\t' '{print $2}' tab.txt
awk -F '|' '{print $1}' <<< 'a|b'
awk -F'\\|' '{print $2}' <<< 'a|b'
awk -F. '{print $2}' <<< 'a.b.c'
awk -F, -f /dev/null 2>&1 | head -0
awk -v x=5 'BEGIN{print x+1}'
awk -v 'x=a\tb' 'BEGIN{print x}'
awk '{print x}' x=5 l.txt
awk -vx=2 'BEGIN{print x}'
awk 'BEGIN{FS=":"}{print $1}' j1
awk 'BEGIN{OFS="-"}{$1=$1; print}' sp.txt
awk '{$2=""; print}' sp.txt
awk '{$3="new"; print; print NF}' sp.txt
awk '{NF=1; print}' a.txt
awk '{print NF}' a.txt
awk '{$0="x y z"; print NF, $2}' l.txt
awk 'BEGIN{RS=""}{print NR": "$1}' <<< $'a b\nc\n\nd e'
awk 'BEGIN{RS=";"}{print NR, $0}' <<< 'a;b;c'
awk 'BEGIN{ORS="|"}{print $1}END{printf "\n"}' a.txt
awk 'BEGIN{RS="[0-9]+"}{print}' <<< 'a1b22c'
awk '/hello/' a.txt
awk '!/hello/' a.txt
awk '/foo/,/baz/' a.txt
awk '$1 ~ /^h/' a.txt
awk '$1 !~ /^h/' a.txt
awk '$2 == "world"' a.txt
awk '$1 > 5' num.txt
awk '$1 > "5"' num.txt
awk 'length($0) > 8' a.txt
awk 'length > 8' a.txt
awk '{print length}' a.txt
awk '{print length()}' a.txt
awk '{print length($1)}' a.txt
awk 'BEGIN{print length("héllo")}'
awk 'BEGIN{print substr("hello",2,3), substr("hello",0), substr("hello",-1,3), substr("hello",4,100), substr("hello",2)}'
awk 'BEGIN{print index("hello","ll"), index("hello","z")}'
awk 'BEGIN{print toupper("abc") tolower("DEF")}'
awk 'BEGIN{s="aaa"; n=gsub(/a/,"b",s); print n, s}'
awk 'BEGIN{s="hello"; sub(/l+/,"[&]",s); print s}'
awk 'BEGIN{s="hello"; sub(/l/,"\\&",s); print s}'
awk 'BEGIN{s="a.b.c"; gsub(".","-",s); print s}'
awk 'BEGIN{s="a.b.c"; gsub("\\.","-",s); print s}'
awk '{gsub(/o/,"0"); print}' a.txt
awk '{sub(/o/,"0"); print}' a.txt
awk '{gsub(/o/,"0",$1); print}' a.txt
awk 'BEGIN{print match("foobar", /o+/), RSTART, RLENGTH}'
awk 'BEGIN{print match("foobar", /z/), RSTART, RLENGTH}'
awk 'BEGIN{n=split("a:b:c",arr,":"); print n, arr[1], arr[3]}'
awk 'BEGIN{n=split("a b  c",arr); print n, arr[3]}'
awk 'BEGIN{n=split("abc",arr,""); print n, arr[2]}'
awk 'BEGIN{n=split("a1b2c",arr,/[0-9]/); print n, arr[3]}'
awk 'BEGIN{n=split("",arr); print n}'
awk 'BEGIN{print sprintf("%03d", 7)}'
awk 'BEGIN{print int(3.9), int(-3.9), int("12abc")}'
awk 'BEGIN{print sqrt(16), exp(0), log(1), sin(0), cos(0), atan2(0,-1)}'
awk 'BEGIN{srand(1); x=rand(); print (x>=0 && x<1)}'
awk 'BEGIN{srand(1); a=rand(); srand(1); b=rand(); print (a==b)}'
awk 'BEGIN{print srand(5), srand()}'
awk 'BEGIN{print length(12345), length()}' < /dev/null
awk 'BEGIN{a["x"]=1; a["y"]=2; for(k in a) s+=a[k]; print s}'
awk 'BEGIN{a[1]; if (1 in a) print "in"; if (!(2 in a)) print "not"}'
awk 'BEGIN{a[1]=1;a[2]=2; delete a[1]; print length(a)}'
awk 'BEGIN{a[1]=1;a[2]=2; delete a; print length(a)}'
awk 'BEGIN{a[1,2]=3; for(k in a){split(k,p,SUBSEP); print p[1], p[2]}}'
awk 'BEGIN{a[1,2]=3; if ((1,2) in a) print "yes"}'
awk '{c[$1]++} END{for(k in c) print k, c[k]}' s.txt | sort
awk '!seen[$0]++' s.txt
awk '{a[NR]=$0} END{for(i=NR;i>0;i--) print a[i]}' n.txt
awk '{s+=$1} END{print s, s/NR}' num.txt
awk 'BEGIN{max=0}{if($1>max)max=$1}END{print max}' num.txt
awk 'NR==1{min=$1}{if($1<min)min=$1}END{print min}' num.txt
awk 'function f(x){return x*2} BEGIN{print f(4)}'
awk 'function fact(n){return n<=1?1:n*fact(n-1)} BEGIN{print fact(10)}'
awk 'function g(a){a[1]=5} BEGIN{g(arr); print arr[1]}'
awk 'function h(x,  loc){loc=x; return loc} BEGIN{print h(3), loc}'
awk 'func f(x){return x+1} BEGIN{print f(1)}'
awk 'BEGIN{while(i<3){i++; print i}}'
awk 'BEGIN{do{i++}while(i<3); print i}'
awk 'BEGIN{for(i=0;i<5;i++){if(i==1)continue; if(i==3)break; print i}}'
awk 'BEGIN{for(;;){if(++i>2)break}; print i}'
awk 'BEGIN{if(1)print "a"; else print "b"}'
awk 'BEGIN{print 1==1, 1<2, "a"<"b", "10"<"9", 10<9}'
awk 'BEGIN{print (1,2) in a}'
awk 'BEGIN{x="5"; y=x+0; print (y==5), (x==5)}'
awk 'BEGIN{print 1e3, 0x10, 011, 1e-2, .5, 5.}'
awk 'BEGIN{print 100000*100000, 2^53, 2^53+1, 1e300*1e300, -1e300*1e300, log(-1)}'
awk 'BEGIN{print 0.1+0.2, 1e6, 1e-5, 123456789012, 0.000001, 100/3}'
awk 'BEGIN{OFMT="%.2f"; print 3.14159; x=3.14159; print x ""}'
awk 'BEGIN{CONVFMT="%.2g"; x=3.14159; y=x ""; print y}'
awk 'BEGIN{print substr("hello", 2, 0) "|"}'
awk 'BEGIN{print "a" "b" 1+1 "c"}'
awk 'BEGIN{print 1 " " 2, 1 -1, 2 " " -1}'
awk 'BEGIN{x=5; x+=2; x-=1; x*=3; x/=2; x%=5; x^=2; print x}'
awk 'BEGIN{print x++ + ++x, x--, --x}'
awk 'BEGIN{print !0, !1, !"", !"a", -"3"}'
awk 'BEGIN{print 1?2:3, 0?2:3}'
awk 'BEGIN{print "a" > "/dev/stderr"}' 2>&1
awk 'BEGIN{print "x" > "awk.out"; print "y" >> "awk.out"; close("awk.out"); while((getline l < "awk.out")>0) print "got", l}'
awk 'BEGIN{while((getline l < "n.txt")>0) n++; print n}'
awk 'BEGIN{getline; print "first:", $0}' n.txt
awk 'BEGIN{getline x < "l.txt"; print x}'
awk 'NR==1{getline; print "after:", $0}' n.txt
awk 'NR==1{getline x; print "x=" x, NR}' n.txt
awk 'BEGIN{"echo hi" | getline v; print v}'
awk 'BEGIN{"echo a b" | getline; print $2, NR}'
awk 'BEGIN{cmd="echo cmd"; cmd | getline r; close(cmd); print r}'
awk 'BEGIN{print "b\na" | "sort"; close("sort"); print "done"}'
awk 'BEGIN{print "x" | "cat 1>&2"}' 2>&1
awk 'BEGIN{system("echo sys")}'
awk 'BEGIN{r=system("exit 3"); print r}'
awk 'BEGIN{printf "a" ; system(""); print "b"}'
awk 'BEGIN{print ENVIRON["HOME"] != ""}'
awk 'BEGIN{print ARGC, ARGV[0], ARGV[1]}' x
awk 'BEGIN{ARGV[1]="l.txt"; ARGC=2}{print}' x
awk '{print FILENAME, FNR, NR}' l.txt r.txt
awk 'FNR==1{print FILENAME}' l.txt r.txt
awk 'END{print $0}' l.txt
awk 'END{print NF}' l.txt
awk 'BEGIN{print length(ENVIRON) > 0}'
awk 'BEGIN{print substr("x",1,1) > "/dev/stdout"}'
awk 'BEGIN { print index("abc", "c") } END { }' < /dev/null
awk 'BEGIN{print toupper(substr("hello",1,1)) substr("hello",2)}'
awk 'BEGIN{printf "%s %s %s\n", "a", "b"}' 2>&1 | head -1
awk '{ print > "/dev/stdout" }' l.txt
awk '{print $1 > ("awk_" NR ".out")} END{close("awk_1.out")}' l.txt; cat awk_1.out
awk '{printf "%s%s", sep, $1; sep=","} END{print ""}' n.txt
awk 'BEGIN{x["a"]=1; for (k in x) delete x[k]; print length(x)}'
awk 'BEGIN{n=asort(a)}' 2>&1 | head -1
awk 'BEGIN{print strftime("%Y", 0, 1)}' 2>&1 | head -1
awk 'BEGIN{print systime() > 0}' 2>&1 | head -1
awk 'BEGIN{print gensub(/a/,"b","g","aaa")}' 2>&1 | head -1
awk 'BEGIN{print tolower(substr("ABC", 2))}'
awk 'BEGIN{print length("a" "bc")}'
awk 'BEGIN { printf "%d\n", 2147483648; printf "%d\n", -2147483649; printf "%d\n", 1e18 }'
awk 'BEGIN{printf "%.3s|%5.1s|\n", "abcdef", "xyz"}'
awk 'BEGIN{printf "%+d % d %#x %#o\n", 5, 5, 255, 8}'
awk 'BEGIN{print substr("abc", 2, -1) "|"}'
awk 'BEGIN{print index("", "a"), index("a", "")}'
awk 'BEGIN{$0="a b c"; print NF; $5="e"; print; print NF}'
awk 'BEGIN{$3="x"; print; print NF}'
awk '{$1=$1}1' sp.txt
awk '1;1' l.txt
awk '{print;next}{print "no"}' l.txt
awk 'NR==2{exit 3}{print}END{print "end"}' n.txt; echo rc=$?
awk 'BEGIN{exit}END{print "e"}'; echo rc=$?
awk 'BEGIN{exit 2}'; echo rc=$?
awk '{print}' nosuch 2>&1; echo rc=$?
awk 'BEGIN{print 1' 2>&1 | head -1; echo rc=$?
awk 'BEGIN{print "a" "b"' 2>&1 | head -1
awk -f /dev/null l.txt; echo rc=$?
echo 'BEGIN{print "from file"}' > prog.awk; awk -f prog.awk
printf 'function f(x){return x+1}\n' > lib.awk; awk -f lib.awk -e 'BEGIN{print f(1)}' 2>&1 | head -1
awk --version 2>&1 | head -1 | grep -c .
awk -W version 2>&1 | head -0
awk 'BEGIN{IGNORECASE=1; print ("A"~/a/)}'
awk 'BEGIN { printf("%s\n", "paren") }'
awk 'BEGIN { print("a","b") }'
awk 'BEGIN { print("a")("b") }'
awk '{ print $(NF-1) }' a.txt
awk '{ print $NF-1 }' num.txt
awk '{ print $(1+1) }' a.txt
awk 'BEGIN{print substr("hello", 2, 3) > "/dev/stdout"}'
awk '/a/ {n++} END {print n+0}' l.txt
awk 'BEGIN { regex = "^h"; } $0 ~ regex' a.txt
awk '$0 ~ "o$"' a.txt
awk '/\//' g.txt
awk '/[[:upper:]]/' g.txt
awk '/o{2}/' a.txt
awk '/(foo|baz)/' a.txt
awk '/\(paren\)/' g.txt
awk '/^$/' a.txt
awk -v RS= '{print NF}' <<< $'a b\nc'
awk 'BEGIN{FS=","} {print $2}' <<< 'a,b,c'
awk 'BEGIN{FS=""} {print $2}' <<< 'abc'
awk '{FS=":"} {print $1}' j1
awk -F' ' '{print $2}' <<< 'a   b'
awk -F'  ' '{print $2}' <<< 'a  b'
awk -F'\t' -v OFS='\t' '{print $2,$1}' tab.txt
awk -Ft '{print $1}' <<< 'atb'
awk -F '' '{print $1}' <<< 'abc' 2>&1 | head -1
awk '{ x = $1 + 0; print x }' <<< '0x1A 3'
awk '{ print ($1 == 10) }' <<< '1e1'
awk '{ print ($1 == "abc") }' <<< 'abc'
awk '{ print ($1 < $2) }' <<< '10 9'
awk '{ print ($1 < $2) }' <<< 'a 9'
awk 'BEGIN{printf "%s", "no newline"}'; echo
awk 'BEGIN{printf("%d items\n", 3)}'
awk 'BEGIN{print length(sprintf("%c", 0))}'
awk 'BEGIN{print substr("hello",0,2)}'
awk 'BEGIN{print 1,2 > "/dev/stdout"}'
awk 'BEGIN{OFS=":"; print 1,2; $0="a b"; $1=$1; print}'
awk 'BEGIN{print -3 % 2, 3 % -2, 2 ^ 3 ^ 2, -2 ^ 2}'
awk 'BEGIN{print 1 > 2 ? "a" : "b"}' 2>&1 | head -1; rm -f 2
awk 'BEGIN{print (1 > 2) ? "a" : "b"}'
awk 'BEGIN{a = "x"; a = a a; print a}'
awk 'BEGIN{print substr("hello", length("hello"))}'
awk 'BEGIN{"date +%Y" | getline y; print (y > 2000)}'
awk 'BEGIN{while ("echo a; echo b" | getline l) print "l=" l}'
awk 'BEGIN{printf "%s\n", 1e6; print 1e6 ""; print 1234567.5 ""; print 0.1 ""}'
awk 'BEGIN{print 1e15, 1e16, 1e17, 123456789.123}'
awk 'BEGIN{print int(1e18), 2^63, 2^64}'
awk 'BEGIN{print substr("abc", 1.5, 1)}'
awk 'BEGIN{print length(1/3)}'
awk 'BEGIN { getline line < "nosuch"; print "r=" (getline line < "nosuch") }'
awk 'BEGIN { print toupper(1e3) }'
awk 'BEGIN { print tolower("ÀB") }'
awk 'BEGIN { print length("日本語"), substr("日本語", 2, 1), index("日本語", "語") }'
awk 'BEGIN { printf "%5s|%-5s|\n", "日本", "日本" }'
awk 'BEGIN { print toupper("é") }'
xargs < l.txt
xargs -n1 < n.txt
xargs -n 2 < n.txt
xargs -0 < <(printf 'a b\0c d\0')
xargs -0 -n1 < <(printf 'a b\0c d\0')
xargs -I{} echo [{}] < l.txt
xargs -I % echo [%] < l.txt
xargs -i echo [{}] < l.txt 2>&1
xargs -r echo x < /dev/null
xargs echo x < /dev/null
xargs -t echo hi < l.txt 2>&1
xargs -P2 -n1 echo < l.txt | sort
xargs -P 0 -n 1 echo < l.txt | sort
xargs -L1 echo < sp.txt
xargs -L 2 echo < n.txt
xargs -d '\n' echo < sp.txt
xargs -d, echo <<< 'a,b'
xargs -a l.txt echo
xargs -s 20 echo < n.txt
xargs -E two echo < n.txt
xargs -e two echo < n.txt 2>&1
xargs -x echo < l.txt
xargs --max-args=1 echo < l.txt
xargs --max-procs=1 echo < l.txt
xargs --null echo < <(printf 'a\0b\0')
xargs --no-run-if-empty echo < /dev/null
xargs --verbose echo < l.txt 2>&1
xargs --delimiter=, echo <<< 'a,b'
xargs --replace echo [{}] < l.txt
xargs --arg-file=l.txt echo
xargs --exit echo < l.txt
xargs sh -c 'echo "$@"' _ < l.txt
xargs -n1 sh -c 'echo "<$1>"' _ < l.txt
xargs false < l.txt; echo rc=$?
xargs sh -c 'exit 1' < l.txt; echo rc=$?
xargs sh -c 'exit 255' < l.txt; echo rc=$?
xargs nosuchcmd < l.txt 2>&1; echo rc=$?
xargs -I{} sh -c 'echo {} {}' < l.txt
xargs -I{} -n1 echo {} < l.txt
xargs <<< "'a b' \"c d\" e\ f"
xargs <<< 'a
b'
xargs -p echo < l.txt < /dev/null 2>&1 | head -1
xargs -o echo < /dev/null
xargs --process-slot-var=X echo < /dev/null
xargs --show-limits < /dev/null 2>&1 | head -1
xargs --version 2>&1 | head -1 | grep -c .
xargs -n 1 -P 4 sh -c 'echo $0' < n.txt | sort
xargs -r -0 rm -f < <(printf 'x1\0')
xargs -0 -I{} echo '{}' < <(printf 'a b\0')
xargs -r -I{} echo {} < /dev/null
xargs -n 2 -I{} echo {} < n.txt 2>&1
tee tee.out < l.txt; cat tee.out
tee -a tee.out < r.txt; cat tee.out
tee tee1 tee2 < l.txt >/dev/null; cat tee1 tee2
tee --append tee.out < r.txt >/dev/null; cat tee.out
tee -i tee3 < l.txt; cat tee3
tee -p tee4 < l.txt >/dev/null; cat tee4
tee --output-error=warn tee5 < l.txt > /dev/null; cat tee5
tee nosuchdir/x < l.txt 2>&1; echo rc=$?
tee < l.txt
tee - < l.txt
tee /dev/null < l.txt
wc a.txt
wc -l a.txt
wc -w a.txt
wc -c a.txt
wc -m a.txt
wc -L a.txt
wc -lw a.txt n.txt
wc a.txt n.txt
wc < a.txt
wc -l < a.txt
wc -L fold.txt
wc -L < ind.txt
wc -L <<< $'a\tb'
wc -L <<< '日本語'
wc -m <<< '日本語'
wc -c <<< '日本語'
wc -w <<< 'a  b	c'
wc --lines a.txt
wc --words a.txt
wc --bytes a.txt
wc --chars a.txt
wc --max-line-length a.txt
wc --total=always a.txt
wc --total=never a.txt n.txt
wc --total=only a.txt n.txt
wc --files0-from=<(printf 'a.txt\0n.txt\0')
wc -l nosuch 2>&1; echo rc=$?
wc -clmwL a.txt
wc -l -- a.txt
wc -l - < a.txt
wc -l a.txt - < n.txt
wc -c big.dat
wc -w bin.dat
wc -lc /dev/null
wc -L bin.dat
tar -cf t.tar d; tar -tf t.tar
tar -cvf t.tar d | sort
tar -czf t.tgz d; tar -tzf t.tgz
tar -czf t.tgz d; tar -xzf t.tgz -C idir; ls idir/d
tar -czf t.tgz d; mkdir x; tar -xzf t.tgz -C x; diff -r d x/d; echo rc=$?
tar -cjf t.tbz d; tar -tjf t.tbz
tar -cJf t.txz d; tar -tJf t.txz
tar --zstd -cf t.tzst d; tar --zstd -tf t.tzst
tar -I zstd -cf t.tzst2 d 2>&1 | head -1
tar -caf t.tar.gz d; tar -tf t.tar.gz
tar -caf t.tar.xz d; tar -tf t.tar.xz
tar -caf t.tar.bz2 d; tar -tf t.tar.bz2
tar -caf t.tar.zst d; tar -tf t.tar.zst
tar -cf t.tar d; tar -xf t.tar --strip-components=1 -C idir; ls idir
tar -cf t.tar d; tar -xf t.tar --strip-components=2 -C idir; ls idir
tar -cf t.tar --exclude='*.c' d; tar -tf t.tar
tar -cf t.tar --exclude=sub d; tar -tf t.tar
tar -cf t.tar --exclude-from=pats d; tar -tf t.tar | head -3
tar -cf t.tar -C d sub; tar -tf t.tar
tar -cf t.tar -C d .; tar -tf t.tar | sort
tar -cf t.tar d/f1.c d/sub; tar -tf t.tar
tar -cf t.tar d; tar -xf t.tar d/f1.c -C idir; ls idir/d
tar -cf t.tar d; tar -xf t.tar -C idir --wildcards '*.c'; find idir -type f | sort
tar -cf t.tar d; tar -tvf t.tar | awk '{print $1, $6}' | sort | head -3
tar -cpf t.tar d; tar -xpf t.tar -C idir; stat -c %a idir/d/sub/f3.c
tar -cf t.tar d; tar -xvf t.tar -C idir | sort | head -3
tar -cf t.tar d; tar -xf t.tar -C idir --no-same-owner; echo rc=$?
tar -cf t.tar d; tar -xf t.tar -C idir -k; echo rc=$?
tar -cf t.tar d; tar -xf t.tar -C idir --overwrite; echo rc=$?
tar -cf t.tar d; tar --list -f t.tar | head -2
tar --create --file=t.tar d; tar --extract --file=t.tar -C idir; ls idir
tar --create --gzip --file=t.tgz d; tar --list --gzip --file=t.tgz | head -1
tar -cf t.tar d; tar -rf t.tar a.txt; tar -tf t.tar | tail -1
tar -cf t.tar d; tar -uf t.tar d; tar -tf t.tar | head -1
tar -cf t.tar d; tar --delete -f t.tar d/f1.c; tar -tf t.tar | grep -c f1
tar -cf t.tar d; tar -df t.tar; echo rc=$?
tar -cf t.tar d; tar -Af t.tar t.tar 2>&1 | head -1
tar -cf t.tar --transform='s,^d,X,' d; tar -tf t.tar | head -1
tar -cf t.tar -T pats 2>&1 | head -1
tar -cf - d | tar -tf -
tar -cf - d | tar -xf - -C idir; ls idir
tar cf t.tar d; tar tf t.tar | head -1
tar cvzf t.tgz d | head -1
tar xzf nosuch.tgz 2>&1; echo rc=$?
tar -cf t.tar nosuch 2>&1; echo rc=$?
tar -tf nosuch 2>&1 | head -1; echo rc=$?
tar -cf t.tar --owner=0 --group=0 d; tar -tvf t.tar | awk '{print $2}' | head -1
tar -cf t.tar --mtime='2000-01-01' d; tar -tvf t.tar | awk '{print $4}' | head -1
tar -cf t.tar -h d; tar -tf t.tar | grep -c link
tar -cf t.tar --dereference d; tar -tvf t.tar | grep -c '^l'
tar -cf t.tar --one-file-system d; echo rc=$?
tar -cf t.tar --numeric-owner d; echo rc=$?
tar -cf t.tar --sort=name d; tar -tf t.tar | head -2
tar -cf t.tar -v d 2>&1 | head -1
tar -cf t.tar -W d 2>&1 | head -1
tar -cf t.tar --null -T <(printf 'a.txt\0'); tar -tf t.tar
tar -cf t.tar -z d 2>&1 | head -0; file t.tar | grep -c gzip
tar -xf t.tar -O 2>&1 | head -0
tar -cf t.tar d/f1.c; tar -xOf t.tar
tar -cf t.tar d/f1.c; tar -xf t.tar -m -C idir; echo rc=$?
tar -cf t.tar d/f1.c; tar --to-stdout -xf t.tar
tar -cf t.tar d; tar -xf t.tar --keep-old-files -C idir 2>&1; echo rc=$?
tar -cf t.tar d; tar -xf t.tar --one-top-level=top; ls top
tar -cf t.tar d; tar -xf t.tar --one-top-level; ls t
tar -cf t.tar d; tar -tf t.tar --occurrence d 2>&1 | head -1
tar -cf t.tar d; tar -tf t.tar --anchored 'f1' | head -1
tar -cf t.tar d; tar -tf t.tar --exclude='*/sub*' | wc -l
tar -cf t.tar --verbatim-files-from -T /dev/null 2>&1 | head -0
tar -cf t.tar --format=posix d; tar -tf t.tar | head -1
tar -cf t.tar --format=gnu d; tar -tf t.tar | head -1
tar -cf t.tar -H ustar d; tar -tf t.tar | head -1
tar -cf t.tar --no-recursion d; tar -tf t.tar
tar -cf t.tar -n d 2>&1 | head -1; tar -tf t.tar | wc -l
tar -cf t.tar --newer=2022-01-01 d 2>&1 | head -0; tar -tf t.tar | wc -l
tar -cf t.tar --newer-mtime=2021-01-01 d 2>&1 | head -0; tar -tf t.tar | sort
tar -cf t.tar --remove-files d/f1.c 2>&1 | head -0; ls d | head -2
tar --help | head -1 | grep -c .
tar --version | head -1 | grep -c .
tar -xf 2>&1 | head -1; echo rc=$?
diff a.txt a.txt; echo rc=$?
diff old.txt new.txt; echo rc=$?
diff -u old.txt new.txt | tail -n +3
diff -u0 old.txt new.txt | tail -n +3
diff -U1 old.txt new.txt | tail -n +3
diff -c old.txt new.txt | tail -n +3
diff -C1 old.txt new.txt | tail -n +3
diff -e old.txt new.txt
diff -f old.txt new.txt
diff --normal old.txt new.txt
diff -y old.txt new.txt
diff -y -W 40 old.txt new.txt
diff --side-by-side --suppress-common-lines old.txt new.txt
diff -q old.txt new.txt; echo rc=$?
diff -q a.txt a.txt; echo rc=$?
diff -s a.txt a.txt
diff --brief old.txt new.txt
diff -r d d; echo rc=$?
cp -a d d2; echo x >> d2/f1.c; diff -r d d2; echo rc=$?
cp -a d d2; echo x >> d2/f1.c; diff -ru d d2 | tail -n +3
cp -a d d2; echo x >> d2/f1.c; diff -rq d d2; echo rc=$?
cp -a d d2; rm d2/f1.c; diff -r d d2; echo rc=$?
cp -a d d2; rm d2/f1.c; diff -rN d d2; echo rc=$?
cp -a d d2; echo q > d2/new; diff -r d d2; echo rc=$?
cp -a d d2; echo q > d2/new; diff -rNu d d2 | tail -n +3
cp -a d d2; echo q > d2/new; diff -rq d d2 --exclude=new; echo rc=$?
cp -a d d2; echo q > d2/new; diff -rq -x new d d2; echo rc=$?
cp -a d d2; echo q > d2/new; diff -rq -X pats d d2; echo rc=$?
cp -a d d2; echo q > d2/new; diff -rq --ignore-file-name-case d d2 | head -1
diff -N old.txt nosuch; echo rc=$?
diff old.txt nosuch 2>&1; echo rc=$?
diff -u - old.txt < new.txt | tail -n +3
diff -i a.txt g.txt >/dev/null; echo rc=$?
diff -w old.txt new.txt >/dev/null; echo rc=$?
diff -b ind.txt ind.txt; echo rc=$?
diff -B old.txt new.txt | head -2
diff -E old.txt new.txt | head -1
diff -Z old.txt new.txt | head -1
diff -a old.txt new.txt | head -1
diff -t old.txt new.txt | head -1
diff -T old.txt new.txt | head -1
diff -d old.txt new.txt | head -1
diff --minimal old.txt new.txt | head -1
diff --speed-large-files old.txt new.txt | head -1
diff --strip-trailing-cr old.txt new.txt | head -1
diff -p old.txt new.txt | head -1
diff -F line old.txt new.txt | head -1
diff -I 'o' old.txt new.txt; echo rc=$?
diff --color=never -u old.txt new.txt | tail -n +3
diff --color=always -u old.txt new.txt | tail -n +3 | od -c | head -4
diff --label A --label B -u old.txt new.txt
diff -u --label=A --label=B old.txt new.txt | head -2
diff --unified=1 old.txt new.txt | tail -n +3
diff --context=1 old.txt new.txt | tail -n +3
diff --ed old.txt new.txt
diff --rcs old.txt new.txt
diff --ifdef=FOO old.txt new.txt
diff --line-format='%L' old.txt new.txt
diff --changed-group-format='<%<>%>' old.txt new.txt
diff --left-column old.txt new.txt | head -0
diff --expand-tabs -y old.txt new.txt | head -0
diff --initial-tab -u old.txt new.txt | tail -n +3
diff --report-identical-files a.txt a.txt
diff --recursive d d; echo rc=$?
diff --new-file old.txt nosuch | head -1
diff --unidirectional-new-file old.txt nosuch 2>&1 | head -1
diff --from-file=old.txt new.txt old.txt | head -3
diff --to-file=old.txt new.txt | head -3
diff --horizon-lines=2 old.txt new.txt | head -1
diff --show-c-function old.txt new.txt | head -1
diff --show-function-line=x old.txt new.txt | head -1
diff --paginate old.txt new.txt 2>&1 | head -1
diff --help | head -1 | grep -c .
diff --version | head -1 | grep -c .
diff d/f1.c d 2>&1; echo rc=$?
diff d d/f1.c 2>&1; echo rc=$?
diff -r d/sub d/other; echo rc=$?
diff <(echo a) <(echo b); echo rc=$?
diff -u <(echo a) <(echo b) | tail -n +3
echo a > pa; echo b > pb; diff pa pb --unified=0 | tail -n +3
printf 'a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n' > t1; printf 'a\nb\nX\nd\ne\nf\ng\nh\nY\nj\n' > t2; diff -u t1 t2 | tail -n +3
diff -U0 t1 t2 | tail -n +3
diff -c t1 t2 | tail -n +3
diff t1 t2
diff -y t1 t2 | head -3
diff -y --left-column t1 t2 | head -3
diff -y --suppress-common-lines t1 t2
printf 'a\nb' > nn1; printf 'a\nc\n' > nn2; diff nn1 nn2
diff -u nn1 nn2 | tail -n +3
printf 'x\n' > e1; : > e0; diff e0 e1; diff -u e0 e1 | tail -n +3
diff -u e1 e0 | tail -n +3
diff -u a.txt n.txt | head -3 | cut -c1-5
patch --help | head -1 | grep -c .
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch o2.txt p.diff; cmp o2.txt new.txt; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -p0 o2.txt < p.diff; cmp o2.txt new.txt; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch < p.diff 2>&1 | head -2
diff -u old.txt new.txt > p.diff; mkdir pp; cp old.txt pp/; (cd pp; patch -p0 < ../p.diff; cat old.txt)
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -R o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp new.txt o2.txt; patch -R o2.txt p.diff; cmp o2.txt old.txt; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --dry-run o2.txt p.diff; cmp o2.txt old.txt; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -b o2.txt p.diff; ls o2.txt*
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -b -V numbered o2.txt p.diff 2>&1 | head -1; ls o2.txt*
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -s o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -N o2.txt p.diff; patch -N o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch o2.txt p.diff; patch o2.txt p.diff < /dev/null 2>&1 | head -3; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -o o3.txt o2.txt p.diff; cmp o3.txt new.txt; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -i p.diff o2.txt; cmp o2.txt new.txt; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --input=p.diff o2.txt; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -d . -p0 -i p.diff o2.txt; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -F3 o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -l o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -E o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -f o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --force o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --reject-file=rj o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -r - o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --no-backup-if-mismatch o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -z .orig o2.txt p.diff; ls o2.txt*
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -B pre_ -b o2.txt p.diff; ls | grep pre_
diff -c old.txt new.txt > p.diff; cp old.txt o2.txt; patch o2.txt p.diff; cmp o2.txt new.txt; echo rc=$?
diff old.txt new.txt > p.diff; cp old.txt o2.txt; patch o2.txt p.diff; cmp o2.txt new.txt; echo rc=$?
diff -e old.txt new.txt > p.diff; cp old.txt o2.txt; patch -e o2.txt p.diff 2>&1 | head -0; cmp o2.txt new.txt; echo rc=$?
diff -ru d d2 > p.diff 2>&1; echo rc=$?
cp -a d d2; echo x >> d2/f1.c; echo q > d2/new; rm d2/old; diff -Nru d d2 > p.diff; patch -p0 -d . -R -i p.diff 2>&1 | head -0; echo rc=$?
cp -a d d2; echo x >> d2/f1.c; diff -Nru d d2 > p.diff; mv d d1; mv d2 d; patch -p1 -d d < p.diff 2>&1 | head -2
cp -a d d2; echo x >> d2/f1.c; diff -Nru d d2 > p.diff; patch -p1 -d d < p.diff 2>&1 | head -2; cat d/f1.c
diff -u old.txt new.txt | sed 's/old.txt/x\/old.txt/;s/new.txt/x\/new.txt/' > p.diff; mkdir x; cp old.txt x/; patch -p1 -d . < p.diff 2>&1 | head -2; cat x/old.txt
printf 'garbage\n' > p.diff; patch old.txt p.diff 2>&1 | head -2; echo rc=$?
diff -u old.txt new.txt > p.diff; patch nosuch p.diff 2>&1 | head -2; echo rc=$?
diff -u old.txt new.txt > p.diff; cp new.txt o2.txt; patch o2.txt p.diff 2>&1 | head -3; echo rc=$?; ls o2.txt*
diff -u old.txt new.txt > p.diff; patch --version | head -1 | grep -c .
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --verbose o2.txt p.diff 2>&1 | head -1
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --binary o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --posix o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --quiet o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --silent o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --unified o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -u o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -t o2.txt p.diff < /dev/null; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --backup-if-mismatch o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch -g0 o2.txt p.diff; echo rc=$?
diff -u old.txt new.txt > p.diff; cp old.txt o2.txt; patch --set-time o2.txt p.diff; echo rc=$?
cat a.txt n.txt | tail -n 1
uniq -c s.txt
uniq -d s.txt
uniq -u s.txt
uniq -i s.txt
uniq -f1 s.txt
uniq -s2 s.txt
uniq -w1 s.txt
uniq -D s.txt
uniq --all-repeated=separate s.txt
uniq -z s.txt | tr '\0' '|'
cut -d: -f1 j1
cut -d: -f1,3 <<< 'a:b:c'
cut -d: -f2- <<< 'a:b:c'
cut -d: -f-2 <<< 'a:b:c'
cut -c1-3 a.txt
cut -c2,4 a.txt
cut -b1-3 a.txt
cut -s -d: -f1 a.txt j1
cut --complement -d: -f1 j1
cut -d: -f1 --output-delimiter=, <<< 'a:b:c'
cut -d: -f1,3 --output-delimiter=, <<< 'a:b:c'
cut -z -c1 <<< abc | tr '\0' '|'
cut -c1-3 <<< '日本語テキスト'
cut -f2 tab.txt
cut -f2,1 tab.txt
cut -n -b1-3 a.txt
tr a-z A-Z < l.txt
tr -d 'l' < l.txt
tr -s ' ' < sp.txt
tr -c 'a-z\n' '_' < a.txt
tr -cd 'a-z\n' < a.txt
tr -dc '0-9' < <(echo a1b2)
tr '[:lower:]' '[:upper:]' < l.txt
tr -d '[:space:]' < sp.txt
tr -t abc x <<< abc
tr 'a-c' 'xy' <<< abc
tr -s 'a-z' <<< 'aabbcc'
tr -cs '[:alnum:]' '\n' <<< 'a b,c'
tr '\n' ' ' < n.txt; echo
tr '\0' '\n' < <(printf 'a\0b\0')
tr -d '\r' <<< $'a\r'
tr '\t' ' ' < tab.txt
tr -d 'a-c' <<< abcdef
tr 'abc' '\n' <<< abc
tr '[:upper:][:lower:]' '[:lower:][:upper:]' <<< 'aBc'
tr -s '\n' < <(printf 'a\n\n\nb\n')
tr '[a-z]' '[A-Z]' <<< abc
tr -d '\n' < l.txt; echo
tr --delete l <<< hello
tr --squeeze-repeats l <<< hello
tr --complement --delete 'a-z' <<< 'abC1'
tr --truncate-set1 abc x <<< abc
tr 'a-z' 'n-za-m' <<< hello
tr a-y b-z <<< abc
tr '[=a=]' x <<< abc
tr '[.a.]' x <<< abc 2>&1 | head -1
tr -d '[:punct:]' <<< 'a,b.c!'
tr '[:digit:]' '#' <<< 'a1b22'
tr '\141' x <<< abc
tr 'a\-c' 'xyz' <<< 'a-c'
tr '*' x <<< 'a*b'
tr 'a-' x <<< 'a-b'
tr '[x*3]' y <<< x 2>&1 | head -1
tr abc 'x[y*]' <<< abc 2>&1 | head -1
tr abc 2>&1 | head -1
tr 2>&1 | head -1
uname -s
uname -m
~uname -a
uname -o
uname -sr | wc -w
basename /a/b/c.txt
basename /a/b/c.txt .txt
basename -s .txt /a/b/c.txt
basename -a /a/b /c/d
basename -z a/b | tr '\0' '|'
basename /
basename a//
basename .txt .txt
dirname /a/b/c
dirname a
dirname /a/b/
dirname -z a/b | tr '\0' '|'
dirname a/b c/d
dirname /
dirname ''
realpath d/../a.txt | sed 's|.*/||'
realpath -s d/../a.txt | sed 's|.*/||'
realpath -m nosuch/x/../y | sed 's|.*/||'
realpath -e nosuch 2>&1; echo rc=$?
realpath --relative-to=d d/sub
realpath --relative-base=d d/sub | sed 's|.*/||'
realpath -q nosuch; echo rc=$?
readlink d/link
readlink -f d/link | sed 's|.*/||'
readlink -e d/link | sed 's|.*/||'
readlink -m d/zz | sed 's|.*/||'
readlink -n d/link; echo
readlink a.txt; echo rc=$?
readlink -v d/link
readlink -z d/link | tr '\0' '|'
ln -s a.txt sl1; readlink sl1
ln a.txt hl1; stat -c %h a.txt
ln -sf n.txt sl1; readlink sl1
ln -sfn d dl; readlink dl
ln -sn a.txt dl2; readlink dl2
ln -v a.txt hl2
ln -s a.txt d/; ls d | head -3
ln -t d a.txt n.txt; ls d | head -3
ln -T a.txt hlT; ls hlT
ln -r -s a.txt d/rel; readlink d/rel
ln -b -s n.txt sl1 2>&1; ls sl1*
ln -i a.txt sl1 < /dev/null 2>&1 | head -1
ln -L a.txt hl3 2>&1 | head -0; echo rc=$?
ln -P a.txt hl4; echo rc=$?
ln -d a.txt hl5 2>&1 | head -0
ln nosuch x 2>&1; echo rc=$?
ln a.txt a.txt 2>&1; echo rc=$?
ln -s 2>&1 | head -1
mkdir -p a/b/c; ls a/b
mkdir -m 700 mk; stat -c %a mk
mkdir -pm 750 mk2/x; stat -c %a mk2 mk2/x
mkdir -v mk3
mkdir -p mk4/a mk4/b; ls mk4
mkdir mk; echo rc=$?
mkdir -p mk; echo rc=$?
mkdir nosuch/x/y 2>&1; echo rc=$?
mkdir -m u=rwx,g=rx,o= mk5; stat -c %a mk5
mkdir --parents --mode=711 mk6/q; stat -c %a mk6/q
mkdir --verbose mk7
mkdir -Z mk8 2>&1 | head -0; echo rc=$?
rmdir idir/a/b; ls idir/a
rmdir -p idir/a/b; ls idir 2>&1
rmdir d 2>&1; echo rc=$?
rmdir -v mk
rmdir --ignore-fail-on-non-empty d; echo rc=$?
rmdir nosuch 2>&1; echo rc=$?
touch t1; ls t1
touch -t 202001020304 t1; stat -c %Y t1
touch -t 202001020304.05 t1; date -u -d @$(stat -c %Y t1) +%S
touch -d '2020-01-02 03:04:05' t1; stat -c %Y t1
touch -d '2 days ago' t1; echo rc=$?
touch -d @100 t1; stat -c %Y t1
touch -r a.txt t1; cmp <(stat -c %Y a.txt) <(stat -c %Y t1); echo rc=$?
touch -c nosuch; ls nosuch 2>&1 | head -1
touch -a -d @100 t1; stat -c '%X %Y' t1 | awk '{print ($1==100)}'
touch -m -d @200 t1; stat -c %Y t1
touch -h d/link; echo rc=$?
touch --no-create nosuch2; echo rc=$?
touch --date=@50 t1; stat -c %Y t1
touch --time=atime t1; echo rc=$?
touch -- -weird; ls -- -weird
touch t1 t2 t3; ls t?
touch nosuchdir/x 2>&1; echo rc=$?
stat -c %s a.txt
stat -c '%n %s %F' a.txt
stat -c '%a %A' a.txt | awk '{print $1}'
stat -c '%u %g' a.txt | awk '{print ($1>=0)}'
stat -c '%U' a.txt | grep -c .
stat -c '%h %i' a.txt | awk '{print $1}'
stat -c '%b %B %o' a.txt
stat -c '%x' a.txt | grep -c .
stat -c '%y' d/f1.c | cut -c1-19
stat -c '%Y' d/f1.c
stat -c '%z' a.txt | grep -c .
stat -c '%F' d d/link a.txt
stat -c '%N' d/link
stat -c '%d' a.txt | grep -c .
stat -c '%t %T' a.txt
stat -c '%f' a.txt
stat -c '%%' a.txt
stat -c '%s\n' a.txt
stat --printf='%s\n' a.txt
stat --printf='%n:%s\n' a.txt n.txt
stat -L d/link | head -1 | awk '{print $2}'
stat -f a.txt | head -1 | awk '{print $1}'
stat -f -c '%T' a.txt | grep -c .
stat -t a.txt | awk '{print $1,$2}'
stat a.txt | head -1 | awk '{print $2}'
stat a.txt | sed -n 2p | awk '{print $1,$2}'
stat a.txt | sed -n 3p | awk '{print $1}'
stat a.txt | sed -n 4p | awk '{print $1}'
stat --format=%s a.txt
stat --dereference -c %F d/link
stat -c %F nosuch 2>&1; echo rc=$?
stat nosuch 2>&1; echo rc=$?
stat -c '%w' a.txt | grep -c .
stat -c '%W' a.txt | grep -c .
stat -c '%C' a.txt 2>&1 | head -1 | grep -c .
stat -c '%m' a.txt | head -1
stat -c '%D' a.txt | grep -c .
stat -c '%e' a.txt 2>&1 | head -0
stat -c '%X' a.txt | grep -c .
stat -c '%Z' a.txt | grep -c .
stat -c '%G' a.txt | grep -c .
stat -c '%g' a.txt | grep -c .
stat -c '%i' a.txt | grep -c .
stat -c '%l' a.txt 2>&1 | head -0
chmod 600 a.txt; stat -c %a a.txt
chmod u+x a.txt; stat -c %a a.txt
chmod go-rwx a.txt; stat -c %a a.txt
chmod a+r a.txt; stat -c %a a.txt
chmod 0755 a.txt; stat -c %a a.txt
chmod u=rw,g=r,o= a.txt; stat -c %a a.txt
chmod +x a.txt; stat -c %a a.txt
chmod -x a.txt; stat -c %a a.txt
chmod a=rx a.txt; stat -c %a a.txt
chmod ug+w,o-w a.txt; stat -c %a a.txt
chmod g=u a.txt; stat -c %a a.txt
chmod u+s a.txt; stat -c %a a.txt
chmod +t a.txt; stat -c %a a.txt
chmod 4755 a.txt; stat -c %a a.txt
chmod 1777 mk 2>&1; stat -c %a mk 2>&1
chmod +X d; stat -c %a d
chmod -R go-w d; stat -c %a d d/sub d/f1.c
chmod -R u+X d; stat -c %a d d/sub d/f1.c
chmod -R a-x d; stat -c %a d d/sub d/f1.c 2>&1
chmod -v 600 a.txt
chmod -c 600 a.txt; chmod -c 600 a.txt
chmod --reference=n.txt a.txt; cmp <(stat -c %a a.txt) <(stat -c %a n.txt); echo rc=$?
chmod -f 600 nosuch; echo rc=$?
chmod 600 nosuch 2>&1; echo rc=$?
chmod 999 a.txt 2>&1; echo rc=$?
chmod u+q a.txt 2>&1; echo rc=$?
chmod --recursive 700 d/sub; stat -c %a d/sub
chmod -- 600 a.txt; echo rc=$?
chmod 600 -- a.txt n.txt; echo rc=$?
chmod -h 600 d/link 2>&1 | head -0
chmod o+rwx,u-r a.txt; stat -c %a a.txt
chmod a-r,a+w a.txt; stat -c %a a.txt
chmod 00 a.txt; stat -c %a a.txt
chmod =rw a.txt; stat -c %a a.txt
chmod -w,+x a.txt 2>&1; stat -c %a a.txt
chown 0 a.txt; echo rc=$?
chown root:root a.txt; echo rc=$?
chown :0 a.txt; echo rc=$?
chown -R 0:0 d; echo rc=$?
chown -v 0 a.txt
chown -c 0 a.txt
chown --reference=n.txt a.txt; echo rc=$?
chown -h 0 d/link; echo rc=$?
chown nosuchuser a.txt 2>&1; echo rc=$?
chown root. a.txt 2>&1; echo rc=$?
chown -f nosuchuser a.txt; echo rc=$?
chown --from=0:0 0 a.txt; echo rc=$?
chown -L 0 d/link 2>&1; echo rc=$?
chown -H -R 0 d/link; echo rc=$?
chown 0:nosuchgrp a.txt 2>&1; echo rc=$?
du -s d | awk '{print ($1>0)}'
du -sb d
du -sh d | awk '{print ($1!="")}'
du -a d | sort -k2
du -b d | sort -k2
du -ab d | sort -k2
du -c d | tail -1 | awk '{print $2}'
du -d 1 d | sort -k2 | awk '{print $2}'
du --max-depth=0 d | awk '{print $2}'
du -s --apparent-size d
du -k d | head -1 | awk '{print $2}'
du -m d | head -1 | awk '{print $2}'
du -x d | head -1 | awk '{print $2}'
du -L d | head -1 | awk '{print $2}'
du -h --apparent-size big.dat
du -h -b big.dat
du --block-size=1K --apparent-size big.dat
du -B 1K --apparent-size big.dat
du -BM --apparent-size big.dat
du --si --apparent-size big.dat
du --exclude='*.c' -ab d | sort -k2
du -S d | sort -k2 | awk '{print $2}'
du --time d | head -1 | awk '{print $3}' | grep -c .
du -0 d | tr '\0' '|' | grep -c .
du --total -s d d/sub | tail -1 | awk '{print $2}'
du -s nosuch 2>&1; echo rc=$?
du --files0-from=<(printf 'd\0') -s | awk '{print $2}'
du -t 1 d | head -0
du --inodes d | sort -k2
du -sk d/f1.c d/empty | awk '{print $2}'
du -P d | head -0
df | head -1 | awk '{print $1,$2,$3,$4,$5,$6}'
df -h | head -1 | awk '{print $1,$2,$3,$4,$5,$6}'
df -P | head -1 | awk '{print $1,$2,$3,$4,$5,$6}'
df -T | head -1 | awk '{print $1,$2,$3,$4,$5,$6,$7}'
df -h . | tail -1 | awk '{print NF}'
df -k . | head -1 | awk '{print $2}'
df -m . | head -1 | awk '{print $2}'
df -i . | head -1 | awk '{print $2,$3,$4,$5}'
df --output=source . | head -1
df --output=pcent . | head -1
df --output=target,size . | head -1
df -a | head -1 | awk '{print $1}'
df -x tmpfs | head -1 | awk '{print $1}'
df -t tmpfs | head -1 | awk '{print $1}'
df --total | tail -1 | awk '{print $1}'
df -l . | head -1 | awk '{print $1}'
df -H . | head -1 | awk '{print $2}'
df -B 1M . | head -1 | awk '{print $2}'
df --sync . | head -1 | awk '{print $1}'
df nosuch 2>&1; echo rc=$?
df a.txt | tail -1 | awk '{print NF}'
~df --local
~df -hT /
echo hi | cat
cat -n a.txt
cat -b a.txt
cat -s <<< $'a\n\n\nb'
cat -E l.txt
cat -T tab.txt
cat -v bin.dat
cat -A l.txt
cat -nE l.txt
cat -ET tab.txt
cat -vT bin.dat
cat -e l.txt
cat -t tab.txt
cat -u l.txt
cat - < l.txt
cat l.txt - r.txt < n.txt
cat nosuch 2>&1; echo rc=$?
cat l.txt nosuch r.txt 2>&1; echo rc=$?
cat d 2>&1; echo rc=$?
cat --number a.txt
cat --number-nonblank a.txt
cat --squeeze-blank <<< $'a\n\n\nb'
cat --show-ends l.txt
cat --show-tabs tab.txt
cat --show-nonprinting bin.dat
cat --show-all l.txt
cat -nb <<< $'a\n\nb'
cat -ns <<< $'a\n\n\nb'
printf 'a' | cat -n
printf 'a\n\n' | cat -b
cat -n n.txt a.txt | tail -2
cat /dev/null; echo rc=$?
cat < /dev/null
echo -n a; echo b
echo -e 'a\tb'
echo -e 'a\nb'
echo -e 'a\\b'
echo -e '\x41\0101\e[0m' | od -c | head -2
echo -E 'a\tb'
echo -ne 'a\n'
echo -en 'a\n'
echo -n
echo -e 'a\cb'
echo -e '\a\b\f\r\v' | od -c | head -1
echo -- a
echo -x a
echo -nn a; echo
echo -neE 'a\tb'; echo
echo '-n' a
echo
echo ''
echo a  b
echo "a  b"
echo $((1+1))
echo -e 'é'
echo -e '\U000000e9'
echo -e '\0'| od -c | head -1
echo -e '\08' | od -c | head -1
echo -e '\400' | od -c | head -1
echo -e '\xZ' | od -c | head -1
echo -e '\z' | od -c | head -1
echo --help 2>&1 | head -1
echo --version 2>&1 | head -1
printf '%s\n' a b
printf '%s %s\n' a b c
printf '%d\n' 42 0x10 010 -5 +3
printf '%d\n' abc 2>&1; echo rc=$?
printf '%d\n' 1.5 2>&1; echo rc=$?
printf '%d\n' "'a" 2>&1
printf '%d\n' '"a' 2>&1
printf '%5d|%-5d|%05d|%+d|% d\n' 1 2 3 4 5
printf '%x %X %o %#x %#o\n' 255 255 8 255 8
printf '%u\n' -1
printf '%i\n' 7
printf '%c\n' hello
printf '%c%c\n' a
printf '%5s|%-5s|%.2s\n' ab cd efg
printf '%*d|%-*d\n' 4 1 4 2
printf '%.*f\n' 2 3.14159
printf '%f %e %g %G %E\n' 3.14159 1234.5 0.0001 1e10 1e-10
printf '%10.3f|%-10.1e|\n' 3.14159 12345.678
printf '%5.2f%%\n' 99.5
printf '%b\n' 'a\tb\n'
printf '%b' 'a\\nb\n'
printf '%q\n' 'a b' "it's" '' 'x$y'
printf '%s\n'
printf '%d\n'
printf '\n'
printf 'a\tb\\n\n'
printf 'a\x41\101\n'
printf 'é\n'
printf '%s' 'a'; echo
printf '%%\n'
printf '%5%|\n' 2>&1
printf '%z\n' 1 2>&1; echo rc=$?
printf '%s %s\n' a
printf '%s\n' "a b" 'c d'
printf '%-10s|\n' abc
printf '%10s|\n' abc
printf '%.0f %.0f %.0f\n' 0.5 1.5 2.5
printf '%d\n' 9223372036854775807
printf '%d\n' 9223372036854775808 2>&1
printf '%d\n' -9223372036854775808
printf '%u\n' 18446744073709551615
printf '%x\n' -1
printf '%ld %lld %hd\n' 1 2 3 2>&1
printf '%s\n' $'a\tb'
printf '%(%Y)T\n' 0 2>&1 | head -1
printf -- '-%s\n' a
printf -v x '%s' a 2>&1 | head -1
printf '%3$s\n' a b c 2>&1 | head -1
printf '%s\0' a | od -c | head -1
printf '\0' | od -c | head -1
printf '\1\12\123\n' | od -c | head -1
printf '\c' ; echo
printf 'a\cb'; echo
printf '%b' 'a\cb'; echo
printf "%s\n" "é" | od -c | head -1
printf '%c' é | od -c | head -1
printf '%.1s' é | od -c | head -1
printf '%5s|' é; echo
printf '\e[1m' | od -c | head -1
printf '\a\b\f\r\v\\\"\?\n' | od -c | head -1
printf 'a\nb' | od -c | head -1
printf '%08.3f\n' 3.14159
printf '%+.2e\n' 12345.6789
printf '%#.3g\n' 1
printf '%g %g %g\n' 100000 1000000 0.00001
printf '%s\n' 1e3
printf '%d\n' 1e3 2>&1
printf '%f\n' abc 2>&1
printf '%f\n' 1/3 2>&1
printf '%.3f\n' 1e-1
printf '%a\n' 1 2>&1 | head -1
printf '%5c|\n' a
printf '%-5c|\n' a
printf '%.3d\n' 5
printf '%+5d|\n' 5
printf '%05s|\n' ab 2>&1
printf '% 5d|\n' 5
printf '%#5x|\n' 5
printf '%-#8o|\n' 8
printf '%s\n' '' | od -c | head -1
printf '' ; echo rc=$?
printf 2>&1 | head -1; echo rc=$?
printf --help 2>&1 | head -1
printf --version 2>&1 | head -1
expr 1 + 2
expr 5 - 7
expr 3 \* 4
expr 7 / 2
expr 7 % 3
expr 1 \< 2
expr 2 \<= 2
expr 2 \> 3
expr 3 \>= 3
expr 2 = 2
expr 2 != 2
expr a \| b
expr '' \| b
expr 0 \| 0
expr a \& b
expr 0 \& b
expr length hello
expr substr hello 2 3
expr index hello l
expr match hello 'h.*'
expr hello : 'h\(.*\)'
expr hello : '.*'
expr hello : 'x'; echo rc=$?
expr hello : 'h\(e\)\(l\)'
expr 'a b' : 'a b'
expr \( 1 + 2 \) \* 3
expr 1 + 2 + 3
expr 10 - 2 - 3
expr 2 + 3 \* 4
expr -5 + 3
expr 0; echo rc=$?
expr 1; echo rc=$?
expr ''; echo rc=$?
expr 1 / 0 2>&1; echo rc=$?
expr 1 + a 2>&1; echo rc=$?
expr 2>&1; echo rc=$?
expr 9223372036854775807 + 1 2>&1
expr 99999999999999999999 + 1 2>&1
expr abc \< abd
expr 10 \< 9
expr 10 \< 9a
expr + 1
expr -- -1 + 2
expr length ''
expr substr abc 0 1 | od -c | head -1
expr substr abc 4 1 | od -c | head -1
expr index abc z
expr quote a
expr 1 \| 2 \& 0
expr --version 2>&1 | head -1 | grep -c .
bc <<< '1+2'
bc <<< '2^10'
bc <<< 'scale=3; 1/3'
bc <<< '10/3'
bc <<< '-5 % 3'
bc <<< 'sqrt(16)'
bc -l <<< 'sqrt(2)'
bc -l <<< 'e(1)'
bc -l <<< 'a(1)*4'
bc -l <<< 'l(10)'
bc -l <<< 's(0)+c(0)'
bc <<< 'a=5; a*2'
bc <<< 'ibase=16; FF'
bc <<< 'obase=2; 10'
bc <<< 'obase=16; 255'
bc <<< 'define f(x){return x*2}; f(4)'
bc <<< 'for(i=0;i<3;i++) i'
bc <<< 'i=0; while(i<3){i; i+=1}'
bc <<< 'if (1) 5 else 6'
bc <<< 'scale=2; 5/2'
bc <<< 'length(12345)'
bc <<< 'scale(1.50)'
bc <<< '1 > 0'
bc <<< '2 == 2 && 1'
bc <<< '!0'
bc <<< 'x[1]=3; x[1]'
bc <<< '"hi"'
bc <<< 'print "a", 1, "\n"'
bc <<< '99999999999999999999*99999999999999999999'
bc <<< '2^100'
bc <<< '1/0' 2>&1
bc <<< 'quit'
bc <<< '1;2;3'
bc <<< 'a=1
b=2
a+b'
bc <<< '/* c */ 1 # c2'
bc <<< 'last'
bc <<< '3.14159*2'
bc <<< '.5+.5'
bc <<< 'scale=0; 7/2'
bc <<< '-2^2'
bc <<< '2^-1'
bc <<< 'scale=3; 2^-1'
bc <<< '10 % 3'
bc <<< 'scale=2; 10 % 3'
bc -q <<< '1'
bc --version 2>&1 | head -1 | grep -c .
echo 'print 5' | bc 2>&1 | head -1; echo
mktemp -d | grep -c '^/tmp/tmp'
mktemp mkXXXXXX | grep -c '^mk'
mktemp -u | grep -c .
mktemp --suffix=.x XXXX | grep -c '\.x$'
mktemp -p . | grep -c '^\./'
mktemp -d -p . | grep -c '^\./'
mktemp --tmpdir | grep -c .
mktemp --tmpdir=. | grep -c '^\./'
mktemp -t foo.XXXX | grep -c foo
mktemp -q nosuchdir/XXXX 2>&1; echo rc=$?
mktemp XX 2>&1; echo rc=$?
mktemp aXXXXXXXXXX | wc -c
timeout 1 true; echo rc=$?
timeout 1 false; echo rc=$?
timeout 0.1 sleep 2; echo rc=$?
timeout -s KILL 0.1 sleep 2; echo rc=$?
timeout -k 1 0.1 sleep 2; echo rc=$?
timeout --preserve-status 0.1 sleep 2; echo rc=$?
timeout 1s true; echo rc=$?
timeout 0.01m sleep 2; echo rc=$?
timeout 0 true; echo rc=$?
timeout 1 nosuchcmd 2>&1; echo rc=$?
timeout 2>&1 | head -1; echo rc=$?
timeout abc true 2>&1; echo rc=$?
timeout -f 1 true; echo rc=$?
timeout --foreground 1 true; echo rc=$?
timeout -v 0.1 sleep 2 2>&1; echo rc=$?
timeout 1 sh -c 'exit 7'; echo rc=$?
timeout 1 sh -c 'kill -9 $$'; echo rc=$?
nohup true 2>&1; echo rc=$?; rm -f nohup.out
nohup echo hi; rm -f nohup.out
nohup nosuchcmd 2>&1; echo rc=$?
nohup 2>&1 | head -1
nohup false; echo rc=$?; rm -f nohup.out
nohup sh -c 'echo out; echo err >&2' > nh.out 2> nh.err; cat nh.out nh.err
nohup sh -c 'echo out' > nh.out; cat nh.out
~pgrep -x sh
~pgrep -f nosuchprocessxyz
pgrep nosuchprocessxyz; echo rc=$?
pgrep -c nosuchprocessxyz
pgrep -l nosuchprocessxyz; echo rc=$?
pgrep -x nosuchprocessxyz -u root; echo rc=$?
pkill nosuchprocessxyz; echo rc=$?
pkill -SIGTERM nosuchprocessxyz; echo rc=$?
sleep 5 & p=$!; pkill -P $$ sleep; wait $p 2>/dev/null; echo rc=$?
sleep 5 & p=$!; kill $p; wait $p 2>/dev/null; echo rc=$?
sleep 5 & p=$!; kill -9 $p; wait $p 2>/dev/null; echo rc=$?
sleep 5 & p=$!; kill -s TERM $p; wait $p 2>/dev/null; echo rc=$?
sleep 5 & p=$!; kill -TERM $p; wait $p 2>/dev/null; echo rc=$?
sleep 5 & p=$!; kill -SIGKILL $p; wait $p 2>/dev/null; echo rc=$?
sleep 5 & p=$!; kill -0 $p; echo rc=$?; kill $p; wait $p 2>/dev/null
kill -l | head -1
kill -l 9
kill -l TERM
kill -L 2>&1 | head -1
kill 2>&1 | head -1; echo rc=$?
kill abc 2>&1; echo rc=$?
kill -n 0 $$; echo rc=$?
kill -NOSUCH $$ 2>&1; echo rc=$?
~ps
~ps aux
~ps -ef
~ps -p $$
~ps -o pid,comm
ps -o pid= -p $$ | awk '{print ($1>0)}'
ps -o comm= -p $$
ps -o args= -p $$ | grep -c .
ps -o user= -p $$
ps -o ppid= -p $$ | awk '{print ($1>0)}'
ps -o stat= -p $$ | grep -c .
ps -o etime= -p $$ | grep -c .
ps -o rss= -p $$ | grep -c .
ps -o vsz= -p $$ | grep -c .
ps -o pcpu= -p $$ | grep -c .
ps -o pmem= -p $$ | grep -c .
ps -o nlwp= -p $$ | grep -c .
ps -o tty= -p $$ | grep -c .
ps -o nice= -p $$ | grep -c .
ps -o pgid= -p $$ | grep -c .
ps -o sid= -p $$ | grep -c .
ps -o start= -p $$ | grep -c .
ps -o time= -p $$ | grep -c .
ps -o cmd= -p $$ | grep -c .
ps -o pid,ppid,comm -p $$ | head -1
ps -o %cpu,%mem -p $$ | head -1
ps -p 99999999; echo rc=$?
ps -e | head -1
ps -A | head -1
ps -a | head -1
ps -x | head -1
ps -u root | head -1
ps -U root | head -1
ps -C sh | head -1
ps --pid $$ | head -1
ps --ppid 1 | head -1
ps --no-headers -p $$ | grep -c .
ps -ww -p $$ | head -1
ps -H -p $$ | head -1
ps -f -p $$ | head -1
ps -l -p $$ | head -1
ps -j -p $$ | head -1
ps -L -p $$ | head -1
ps -T -p $$ | head -1
ps --sort=-pcpu -p $$ | head -1
ps --sort=pid -e | head -1
ps -Ao pid | head -1
ps axo pid,comm | head -1
ps -eo pid,comm --sort=pid | head -1
ps -e --forest | head -1
ps f | head -1
ps -N -p $$ | head -1
ps --version 2>&1 | head -1 | grep -c .
sleep 0
sleep 1e-3; echo rc=$?
sleep 0.5s 0; echo rc=$?
sleep 1d & kill $!; echo ok
sleep 0.001h; echo rc=$?
sleep 1 2 3 & kill $!; echo ok
sleep -1 2>&1; echo rc=$?
sleep 1x 2>&1; echo rc=$?
sleep 0x1 2>&1; echo rc=$?
sleep inf & kill $!; echo ok
sleep infinity & kill $!; echo ok
sleep .1; echo rc=$?
sleep 0.1e1 & kill $!; echo ok
sleep --help 2>&1 | head -1
sleep --version 2>&1 | head -1 | grep -c .
true; echo rc=$?
false; echo rc=$?
true --help 2>&1 | head -1
false --version 2>&1 | head -1 | grep -c .
env | grep -c .
env -i; echo rc=$?
env -i FOO=1 printenv
env FOO=1 printenv FOO
env -u HOME printenv HOME; echo rc=$?
env -0 -i FOO=1 | tr '\0' '|'
env -i FOO=1 sh -c 'echo $FOO'
env -C d pwd | sed 's|.*/||'
env -S 'echo a b' 2>&1
env --ignore-environment FOO=1 printenv
env --unset=HOME printenv HOME; echo rc=$?
env --null -i FOO=1 | tr '\0' '|'
env nosuchcmd 2>&1; echo rc=$?
env -x 2>&1 | head -1; echo rc=$?
env - FOO=2 printenv
env FOO=1 BAR=2 sh -c 'echo $FOO$BAR'
env echo hi
env A=1 env | grep -c '^A='
env -v FOO=1 true 2>&1
env --debug FOO=1 true 2>&1 | head -1
env 'A=b c' sh -c 'echo "$A"'
env =x 2>&1 | head -1
id -u
id -g
id -un
id -gn
id -G
id -Gn | wc -w
id -r -u
id -nu
id -ng
id -u root
id -un 0
id root | awk '{print $1}'
id nosuchuser 2>&1; echo rc=$?
id -z 2>&1 | head -1; echo rc=$?
id -a | head -0
id -Z 2>&1 | head -1; echo rc=$?
id --user
id --group
id --groups | wc -w
id --name -u
id --real -g
id --zero -u | tr '\0' '|'
id -G -z | tr '\0' '|' | grep -c .
whoami
whoami --help 2>&1 | head -1
who -q 2>&1 | tail -1 | grep -c .
~who -b
~who -u
~who am i
~who -H
~w -h
~w -s
~last -n 1
~last -x
~uptime
~uptime -p
~uptime -s
~free
free -h | head -1 | awk '{print $1,$2,$3}'
free -m | head -1 | awk '{print $1}'
free -b | head -1 | awk '{print $1}'
free -k | head -1 | awk '{print $1}'
free -g | head -1 | awk '{print $1}'
free -t | tail -1 | awk '{print $1}'
free -w | head -1 | awk '{print $1,$2}'
free -s 1 -c 1 | head -1 | awk '{print $1}'
free --si | head -1 | awk '{print $1}'
free -l | head -1 | awk '{print $1}'
free -v 2>&1 | head -1
free --human | head -1 | awk '{print $1}'
free --wide | head -1 | awk '{print $1}'
sync; echo rc=$?
sync -f a.txt; echo rc=$?
sync -d a.txt; echo rc=$?
sync a.txt; echo rc=$?
sync nosuch 2>&1; echo rc=$?
sync --help 2>&1 | head -1
yes | head -2
yes a b | head -2
yes -- -n | head -1
yes '' | head -1 | od -c | head -1
yes --help 2>&1 | head -1
yes --version 2>&1 | head -1 | grep -c .
yes x | head -1000 | wc -l
cmp a.txt a.txt; echo rc=$?
cmp a.txt n.txt; echo rc=$?
cmp -s a.txt n.txt; echo rc=$?
cmp -l old.txt new.txt
cmp -b old.txt new.txt
cmp -n 2 old.txt new.txt; echo rc=$?
cmp -i 2 old.txt new.txt
cmp old.txt nosuch 2>&1; echo rc=$?
cmp old.txt e0; echo rc=$?
cmp --silent old.txt new.txt; echo rc=$?
cmp --verbose old.txt new.txt
cmp --print-bytes old.txt new.txt
cmp --bytes=2 old.txt new.txt; echo rc=$?
cmp --ignore-initial=2 old.txt new.txt
cmp - old.txt < old.txt; echo rc=$?
cmp old.txt new.txt 2>&1 | head -1
comm j1 j2
comm -12 j1 j2
comm -13 j1 j2
comm -23 j1 j2
comm -1 j1 j2
comm -2 j1 j2
comm -3 j1 j2
comm --output-delimiter=, j1 j2
comm -i j1 j2
comm --nocheck-order j1 j2
comm --check-order j1 j2
comm --total j1 j2
comm -z j1 j2 2>&1 | head -1
comm - j2 < j1
comm j1 nosuch 2>&1; echo rc=$?
printf 'b\na\n' > unsorted; comm unsorted j1 2>&1; echo rc=$?
comm --help 2>&1 | head -1
file a.txt
file -b a.txt
file -i a.txt
file -b -i a.txt
file --mime-type a.txt
file -L d/link
file d
file d/link
file d/empty
file bin.dat
file /bin/sh | grep -c ELF
file nosuch 2>&1
file -s a.txt 2>&1 | head -1
file -z a.txt 2>&1 | head -1
file - < a.txt
file t.tar 2>&1 | head -1
file --brief a.txt
file --mime a.txt
file -E nosuch 2>&1; echo rc=$?
file -N a.txt n.txt
file -f /dev/null; echo rc=$?
file --help 2>&1 | head -1
vi --version 2>&1 | head -0
~which sh
which nosuchcmdxyz; echo rc=$?
which -a sh | head -1 | grep -c .
which -s sh; echo rc=$?
which echo ls cat | wc -l
which --help 2>&1 | head -1
which ./a.txt; echo rc=$?
which -a nosuchcmdxyz; echo rc=$?
type -a echo | head -1
command -v echo
command -v nosuchcmdxyz; echo rc=$?
command -V echo | head -1
type echo
type nosuchcmdxyz 2>&1; echo rc=$?
type -t echo
type -t if
type -t ls
type -t nosuchcmdxyz; echo rc=$?
type -p ls | grep -c .
type -P ls | grep -c .
hash -r; echo rc=$?
hash ls 2>&1; echo rc=$?
hash nosuchcmdxyz 2>&1; echo rc=$?
hash -t ls 2>&1 | head -1
hash -p /bin/ls ls 2>&1; echo rc=$?
hash -d ls 2>&1; echo rc=$?
umask
umask 022; umask
umask -S
umask u=rwx,g=rx,o=rx; umask
umask 077; touch um; stat -c %a um
umask -p
umask 0022; umask
umask 22; umask
umask 0777; umask
umask 9999 2>&1; echo rc=$?
umask abc 2>&1; echo rc=$?
ulimit -n | grep -c .
ulimit -a | head -1 | grep -c .
ulimit -s | grep -c .
ulimit -c | grep -c .
ulimit -f | grep -c .
ulimit -t | grep -c .
ulimit -v | grep -c .
ulimit -u | grep -c .
ulimit -H -n | grep -c .
ulimit -S -n | grep -c .
ulimit -n 100; ulimit -n
ulimit -c 0; ulimit -c
ulimit -s unlimited 2>&1; echo rc=$?
ulimit -Hn | grep -c .
ulimit -Sn | grep -c .
ulimit -l | grep -c .
ulimit -m | grep -c .
ulimit -d | grep -c .
ulimit -p 2>&1 | head -1 | grep -c .
ulimit -q 2>&1 | head -1 | grep -c .
ulimit -e 2>&1 | head -1 | grep -c .
ulimit -r 2>&1 | head -1 | grep -c .
ulimit -i 2>&1 | head -1 | grep -c .
ulimit -x 2>&1 | head -1 | grep -c .
ulimit -z 2>&1; echo rc=$?
ulimit abc 2>&1; echo rc=$?
~ulimit -a
times | wc -l
~times
'''


def run(shell_cmd, snippet, workdir, env):
    try:
        p = subprocess.run(shell_cmd + [snippet], cwd=workdir, env=env, capture_output=True,
                           timeout=20, stdin=subprocess.DEVNULL)
        return p.stdout.decode('latin-1'), p.returncode
    except subprocess.TimeoutExpired as e:
        return 'TIMEOUT', 124


def main():
    if not SH or not os.path.exists(SH):
        print('no sh binary; build it first (cargo build --release -p moorust-sh)')
        sys.exit(2)
    sh_dir = tempfile.mkdtemp(prefix='gaps-bin-')
    # Like /bin on the image: one symlink per applet, all pointing at the multi-call binary.
    names = subprocess.run([SH, '--applets'], capture_output=True, text=True).stdout.split()
    for n in names + ['sh']:
        os.symlink(SH, os.path.join(sh_dir, n))
    base = tempfile.mkdtemp(prefix='gaps-')
    cases = [l for l in CASES.strip('\n').split('\n')]
    # Join continuation lines (multi-line sed snippets): a case line continues while quotes are open.
    merged, buf = [], None
    for l in cases:
        buf = l if buf is None else buf + '\n' + l
        if buf.count("'") % 2 == 0:
            merged.append(buf)
            buf = None
    if buf:
        merged.append(buf)
    gaps, total = [], 0
    for raw in merged:
        if not raw.strip():
            continue
        status_only = raw.startswith('~')
        snippet = raw[1:] if status_only else raw
        if FILTER and FILTER not in snippet:
            continue
        total += 1
        res = []
        for shell_cmd, penv in (
                (['bash', '-c'], {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C.UTF-8', 'TZ': 'UTC'}),
                ([SH, '-c'], {'PATH': sh_dir, 'LC_ALL': 'C.UTF-8', 'TZ': 'UTC'})):
            wd = tempfile.mkdtemp(dir=base)
            env = dict(penv, HOME=wd)
            subprocess.run(['bash', '-c', FIXTURE], cwd=wd, env={'PATH': '/usr/bin:/bin'})
            res.append(run(shell_cmd, snippet, wd, env))
            shutil.rmtree(wd, ignore_errors=True)
        (go, gr), (oo, orr) = res
        if snippet.startswith(('find ', 'grep -r', 'grep -R', 'du ', 'ls -U', 'ls --sort=none')) or ' find ' in snippet:
            go, oo = '\n'.join(sorted(go.split('\n'))), '\n'.join(sorted(oo.split('\n')))
        ok = (gr == orr) if status_only else (go == oo)
        if not ok:
            gaps.append((snippet, go, gr, oo, orr, status_only))
    for snippet, go, gr, oo, orr, so in gaps:
        print('GAP: %s' % snippet.replace('\n', '\\n'))
        if so:
            print('     rc: gnu=%d ours=%d' % (gr, orr))
        elif os.environ.get('VERBOSE'):
            print('     gnu : %r (rc %d)' % (go[:200], gr))
            print('     ours: %r (rc %d)' % (oo[:200], orr))
    print('%d cases, %d gaps' % (total, len(gaps)))
    shutil.rmtree(base, ignore_errors=True)
    shutil.rmtree(sh_dir, ignore_errors=True)
    if gaps and not os.environ.get('GAPS_OK'):
        sys.exit(1)


if __name__ == '__main__':
    main()
