#!/usr/bin/env python3
"""Run the built shell, nano, mc and top on the build host. Needs build/rootfs."""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

from common import *

WORK = tempfile.mkdtemp(prefix='moolux-host-')
BIN = WORK + '/bin'


def setup():
    source = ROOT + '/build/rootfs/bin'
    os.makedirs(BIN)
    shutil.copy(source + '/sh', BIN + '/sh')
    for name in os.listdir(source):
        # Never offer the power commands on the build host.
        if name not in ('reboot', 'poweroff', 'halt') and os.path.islink(source + '/' + name) \
                and os.readlink(source + '/' + name) == 'sh':
            os.symlink('sh', BIN + '/' + name)


def link_ssh_tools():
    """sshd and the names it answers to (the agent tests need them)."""
    source = ROOT + '/build/rootfs/bin'
    if not os.path.exists(source + '/sshd'):
        return False
    shutil.copy(source + '/sshd', BIN + '/sshd')
    for name in ('ssh', 'ssh-keygen', 'ssh-agent', 'ssh-add'):
        os.symlink('sshd', BIN + '/' + name)
    return True


def start(argv, cwd, cols=90, rows=24):
    env = {'PATH': BIN, 'TERM': 'xterm', 'HOME': cwd}
    app = Terminal([BIN + '/' + argv[0]] + argv[1:], cwd=cwd, env=env, cols=cols, rows=rows)
    app.read(0.8)
    return app


def folder(*parts):
    path = os.path.join(WORK, *parts)
    os.makedirs(path, exist_ok=True)
    return path


def write(path, text):
    with open(path, 'w') as f:
        f.write(text)


def read(path):
    with open(path) as f:
        return f.read()


def shell():
    print('shell')
    r = subprocess.run([BIN + '/sh', ROOT + '/tests/shell.sh'], cwd=folder('shell', 'work'),
                       env={'PATH': BIN, 'HOME': WORK}, capture_output=True, text=True, timeout=60)
    check('shell behaviour (%s)' % r.stdout.strip().split('\n')[-1], r.returncode == 0, r.stdout + r.stderr)


def pty_session(home, keys, extra_env=None):
    """Run `sh -i` on a pty with HOME=home, type `keys` one by one, return what it showed."""
    import pty
    import select
    env = {'PATH': BIN, 'HOME': home, 'TERM': 'xterm'}
    env.update(extra_env or {})
    pid, fd = pty.fork()
    if pid == 0:
        os.execve(BIN + '/sh', [BIN + '/sh', '-i'], env)
    out = b''

    def drain(t):
        nonlocal out
        end = time.time() + t
        while time.time() < end:
            if select.select([fd], [], [], 0.1)[0]:
                try:
                    out += os.read(fd, 4096)
                except OSError:
                    return
    drain(1.0)
    for k in keys:
        os.write(fd, k)
        drain(0.5)
    try:
        os.close(fd)
    except OSError:
        pass
    os.waitpid(pid, 0)
    return out.decode(errors='replace')


def history():
    print('history')
    home = folder('history', 'home')
    pty_session(home, [b'echo first-cmd\r', b' echo secret-cmd\r', b'echo second-cmd\r', b'exit\r'])
    saved = read(home + '/.sh_history')
    check('commands are saved to ~/.sh_history', 'echo first-cmd' in saved and 'echo second-cmd' in saved, saved)
    check('a line that starts with a space is not saved', 'secret-cmd' not in saved, saved)
    check('the history file is private', os.stat(home + '/.sh_history').st_mode & 0o777 == 0o600)
    # A new terminal starts with the history of the one before (the reported bug).
    shown = pty_session(home, [b'\x1b[A', b'\x1b[A', b'\x15', b'exit\r'])
    check('a new shell: Up brings back the earlier command', 'echo second-cmd' in shown, shown)
    shown = pty_session(home, [b'\x12first', b'\x1b', b'exit\r'])
    check('Ctrl+R searches back', 'reverse-i-search' in shown and 'echo first-cmd' in shown, shown)
    shown = pty_session(home, [b'alias\r', b'exit\r'])
    check('ll, la and l are aliases', all(a in shown for a in ("ll=", "la=", "l=")), shown)
    shown = pty_session(home, [b'echo viaenv\r', b'exit\r'], {'HISTFILE': home + '/other_history'})
    check('HISTFILE chooses the file', 'echo viaenv' in read(home + '/other_history'))


def archives():
    """What `desk files` runs to list an archive and to take some members out of it."""
    print('archives')
    work = folder('archives', 'work')
    for d in ('src/d', 'src/e'):
        os.makedirs(work + '/' + d, exist_ok=True)
    for name, text in (('src/d/x', 'x'), ('src/d/y', 'y'), ('src/e/z', 'z'), ('src/top', 't')):
        write(work + '/' + name, text)
    env = {'PATH': BIN, 'HOME': WORK}

    def run(*argv, cwd=work):
        return subprocess.run([BIN + '/' + argv[0]] + list(argv[1:]), cwd=cwd, env=env, capture_output=True, text=True, timeout=60)

    run('zip', '-qr', '../a.zip', '.', cwd=work + '/src')
    run('tar', '-czf', work + '/a.tgz', '-C', work + '/src', '.')
    names = run('unzip', '-Z1', 'a.zip').stdout.split()
    check('unzip -Z1 lists the names', 'd/x' in names and 'top' in names, names)
    check('unzip -Z1 lists only the wanted names', run('unzip', '-Z1', 'a.zip', 'top').stdout.split() == ['top'])
    listed = run('tar', '-tf', 'a.tgz').stdout.split()
    check('tar -tf lists the names', './d/x' in listed, listed)
    os.makedirs(work + '/o1', exist_ok=True)
    os.makedirs(work + '/o2', exist_ok=True)
    # A folder chosen in the list is "d/" and "d/*" for zip, "./d" for tar.
    r = run('unzip', '-q', '-n', 'a.zip', '-d', 'o1', 'd/', 'd/*', 'top')
    got = sorted(os.listdir(work + '/o1'))
    check('unzip takes out only the chosen members', r.returncode == 0 and got == ['d', 'top'] and not os.path.exists(work + '/o1/e'), (got, r.stderr))
    check('a chosen folder brings what is under it', sorted(os.listdir(work + '/o1/d')) == ['x', 'y'])
    r = run('tar', '-xf', 'a.tgz', '-C', 'o2', './e', './top')
    got = sorted(os.listdir(work + '/o2'))
    check('tar takes out only the chosen members', r.returncode == 0 and got == ['e', 'top'] and os.path.exists(work + '/o2/e/z'), (got, r.stderr))


def open_door():
    print('open door')
    import socket
    desk = ROOT + '/target/x86_64-unknown-linux-musl/debug/desk'
    if not os.path.exists(desk):
        print('  (no debug desk build: skipped)')
        return
    shutil.copy(desk, BIN + '/desk')
    sock_path = WORK + '/door.sock'
    listener = socket.socket(socket.AF_UNIX); listener.bind(sock_path); listener.listen(8)
    server = subprocess.Popen([BIN + '/desk', 'open-serve'], stdin=listener.fileno(), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    listener.close()
    link = WORK + '/xdg-open'
    os.symlink(BIN + '/desk', link)
    env = {'PATH': BIN, 'MOOLUX_OPEN_SOCKET': sock_path}
    try:
        r = subprocess.run([link, 'file:///etc/shadow'], env=env, capture_output=True, text=True, timeout=20)
        check('xdg-open in the sandbox: a file address is refused', r.returncode != 0 and 'not opened' in r.stderr, r.stdout + r.stderr)
        r = subprocess.run([link, 'javascript:alert(1)'], env=env, capture_output=True, text=True, timeout=20)
        check('a script address is refused', r.returncode != 0, r.stderr)
        r = subprocess.run([link], env=env, capture_output=True, text=True, timeout=20)
        check('no address: usage', r.returncode != 0 and 'usage' in r.stderr, r.stderr)
        raw = socket.socket(socket.AF_UNIX); raw.connect(sock_path); raw.sendall(b'exec /bin/sh\n')
        check('anything but open/browser is refused', raw.recv(100).startswith(b'error:'))
        raw = socket.socket(socket.AF_UNIX); raw.connect(sock_path); raw.sendall(b'browser firefox https://x/\n')
        check('only chromium and chrome can be asked for', raw.recv(100).startswith(b'error:'))
        r = subprocess.run([link, 'https://example.com/'], env={'PATH': BIN}, capture_output=True, text=True, timeout=20)
        check('without the door it says so', r.returncode != 0 and 'no way to ask' in r.stderr, r.stderr)
    finally:
        server.kill()


def user_services():
    """An account's own `svcd`: services of its own, run as itself, restarted, in its folders."""
    print('user services')
    source = ROOT + '/build/rootfs/bin/svc'
    if not os.path.exists(source):
        print('  (no svc in the rootfs: skipped)')
        return
    shutil.copy(source, BIN + '/svc')
    for name in ('svcd', 'service'):
        os.symlink('svc', BIN + '/' + name)
    home = folder('svc', 'home')
    runtime = folder('svc', 'run')
    os.chmod(runtime, 0o700)
    env = {'PATH': BIN, 'HOME': home, 'USER': 'tester', 'XDG_RUNTIME_DIR': runtime}

    def service(*argv):
        return subprocess.run([BIN + '/service'] + list(argv), env=env, capture_output=True, text=True, timeout=30)

    daemon = subprocess.Popen([BIN + '/svcd'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        r = service('add', 'ticker', '--restart', 'always', '--', 'echo tick-$USER-$HOME; sleep 30')
        check('service add works for an ordinary account', r.returncode == 0 and os.path.exists(home + '/.config/services/ticker.conf'), r.stdout + r.stderr)
        deadline = time.time() + 10
        while time.time() < deadline and 'running' not in service('status', 'ticker').stdout:
            time.sleep(0.2)
        status = service('status', 'ticker').stdout
        check('the service is running as that account', 'running' in status, status)
        pid = re.search(r'pid (\d+)', status)
        check('it runs as the current user', pid is not None and os.stat('/proc/%s' % pid.group(1)).st_uid == os.getuid())
        time.sleep(0.5)
        logged = service('logs', 'ticker').stdout
        check('its log is in the account\'s own folder', 'tick-tester-' + home in logged and os.path.exists(home + '/.local/state/services/ticker.log'), logged)
        # Killed, it comes back (restart always).
        os.kill(int(pid.group(1)), 9)
        deadline = time.time() + 15
        again = None
        while time.time() < deadline:
            m = re.search(r'pid (\d+)', service('status', 'ticker').stdout)
            if m and m.group(1) != pid.group(1):
                again = m.group(1)
                break
            time.sleep(0.3)
        check('a killed service is started again', again is not None)
        r = service('add', 'bad', '--user', 'root', '--', 'true')
        check('--user is refused for an account', r.returncode != 0 and not os.path.exists(home + '/.config/services/bad.conf'), r.stderr)
        # A login shell's `svcd -d` leaves the running supervisor alone (one per account).
        before = re.search(r'pid (\d+)', service('status', 'ticker').stdout)
        r = subprocess.run([BIN + '/svcd', '-d'], env=env, capture_output=True, text=True, timeout=30)
        time.sleep(1.0)
        after = re.search(r'pid (\d+)', service('status', 'ticker').stdout)
        check('svcd -d does not start a second supervisor', r.returncode == 0 and before and after and before.group(1) == after.group(1), r.stderr)
        service('stop', 'ticker')
        check('stop stops it', 'running' not in service('status', 'ticker').stdout)
        check('remove deletes the definition', service('remove', 'ticker').returncode == 0 and not os.path.exists(home + '/.config/services/ticker.conf'))
    finally:
        daemon.terminate()
        try:
            daemon.wait(timeout=10)
        except subprocess.TimeoutExpired:
            daemon.kill()
    check('the system folders were not touched', not os.path.exists('/etc/services/ticker.conf'))


def agent():
    print('ssh-agent')
    if not link_ssh_tools():
        return print('  (no sshd in build/rootfs: skipped)')
    ssh = folder('agent', 'home', '.ssh')
    home = os.path.dirname(ssh)
    env = {'PATH': BIN, 'HOME': home}
    run = lambda argv, **kw: subprocess.run(argv, env=env, capture_output=True, text=True, timeout=30, **kw)
    run([BIN + '/ssh-keygen', ssh + '/id_ed25519'])
    shutil.copy(ssh + '/id_ed25519.pub', ssh + '/authorized_keys')
    sock = WORK + '/agent.sock'
    r = run([BIN + '/ssh-agent', '-a', sock])
    check('ssh-agent prints SSH_AUTH_SOCK and leaves the shell', 'SSH_AUTH_SOCK=' + sock in r.stdout and r.returncode == 0, r.stdout + r.stderr)
    pid = int(re.search(r'SSH_AGENT_PID=(\d+)', r.stdout).group(1)) if 'SSH_AGENT_PID' in r.stdout else 0
    env['SSH_AUTH_SOCK'] = sock
    check('the socket is private', os.stat(sock).st_mode & 0o777 == 0o600)
    r = run([BIN + '/ssh-add', '-l'])
    check('a new agent has no keys', r.returncode == 1 and 'no identities' in r.stdout, r.stdout + r.stderr)
    r = run([BIN + '/ssh-add', ssh + '/id_ed25519'])
    check('ssh-add adds a key', 'Identity added' in r.stdout, r.stdout + r.stderr)
    r = run([BIN + '/ssh-add', '-l'])
    check('and it is listed', 'SHA256:' in r.stdout and 'ssh-ed25519' in r.stdout, r.stdout + r.stderr)
    # A login shell asks for the account's agent: the one that answers is used, none is started.
    runtime = folder('agent', 'run')
    os.chmod(runtime, 0o700)
    renv = {'PATH': BIN, 'HOME': home, 'XDG_RUNTIME_DIR': runtime}
    first = subprocess.run([BIN + '/ssh-agent', '-R'], env=renv, capture_output=True, text=True, timeout=30)
    again = subprocess.run([BIN + '/ssh-agent', '-R'], env=renv, capture_output=True, text=True, timeout=30)
    check('ssh-agent -R starts the account\'s agent once', 'SSH_AGENT_PID' in first.stdout and 'SSH_AGENT_PID' not in again.stdout and 'SSH_AUTH_SOCK=' + runtime + '/ssh-agent.sock' in again.stdout, first.stdout + again.stdout + again.stderr)
    first_pid = re.search(r'SSH_AGENT_PID=(\d+)', first.stdout)
    if first_pid:
        os.kill(int(first_pid.group(1)), 15)
    # A private sshd (as this user): `ssh` logs in with the key file gone, through the agent.
    write(WORK + '/passwd', 'u:x:%d:%d::%s:/bin/sh\n' % (os.getuid(), os.getgid(), home))
    server = subprocess.Popen([BIN + '/sshd', '-p', '2297', '-b', '127.0.0.1', '-h', WORK + '/hostkey', '--passwd', WORK + '/passwd', '--log', WORK + '/sshd.log'],
                              env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        time.sleep(1.5)
        import base64
        import struct
        raw = base64.b64decode(''.join(l for l in open(WORK + '/hostkey') if not l.startswith('-----')))

        def string(o):
            n = struct.unpack('>I', raw[o:o + 4])[0]
            return raw[o + 4:o + 4 + n], o + 4 + n
        o = len(b'openssh-key-v1\0')
        for _ in range(3):
            _, o = string(o)
        blob, _ = string(o + 4)
        write(ssh + '/known_hosts', '[127.0.0.1]:2297 ssh-ed25519 %s\n' % base64.b64encode(blob).decode())
        os.rename(ssh + '/id_ed25519', WORK + '/moved-key')
        batch = {**env, 'MOOLUX_SSH_BATCH': '1'}
        r = subprocess.run([BIN + '/ssh', '-p', '2297', 'u@127.0.0.1', 'echo', 'via-agent'], env=batch, capture_output=True, text=True, timeout=30)
        check('ssh signs through the agent (the key file is gone)', 'via-agent' in r.stdout, r.stdout + r.stderr)
        run([BIN + '/ssh-add', '-D'])
        r = subprocess.run([BIN + '/ssh', '-p', '2297', 'u@127.0.0.1', 'echo', 'again'], env=batch, capture_output=True, text=True, timeout=30)
        check('after ssh-add -D the agent no longer logs in', 'again' not in r.stdout, r.stdout + r.stderr)
    finally:
        server.kill()
        if pid:
            try:
                os.kill(pid, 15)
            except OSError:
                pass


def nano():
    print('nano')
    d = folder('nano')
    long = 'START ' + 'abcdefghij' * 12 + ' FINISH'
    write(d + '/p.rs', 'fn main() {\n}\n' + long + '\nlast\n')
    a = start(['nano', '-l', 'p.rs'], d, 60, 16)
    check('long line is cut without wrapping', 'FINISH' not in a.screen())
    a.key('\x1bs')
    check('soft wrap shows the whole line', 'FINISH' in a.screen(), a.screen())
    a.key(DOWN, DOWN, DOWN, DOWN, 'Z', '\x0f', '\r', '\x18')
    check('quits after saving', a.exited())
    lines = read(d + '/p.rs').split('\n')
    check('Down moves by screen row when wrapped', lines[2] != long and lines[3] == 'last', str(lines))
    a.kill()
    with open(d + '/b.bin', 'wb') as f:
        f.write(b'\0\1\2')
    r = subprocess.run([BIN + '/nano', 'b.bin'], cwd=d, capture_output=True, timeout=10,
                       stdin=subprocess.DEVNULL)
    with open(d + '/b.bin', 'rb') as f:
        check('binary file is refused and untouched', r.returncode != 0 and f.read() == b'\0\1\2')


def vi():
    print('vi')
    d = folder('vi')
    a = start(['vi', 'new.conf'], d, 60, 16)
    check('vi opens a new file', '"new.conf" [New]' in a.screen(), a.screen())
    a.key('i', 'server = 1', wait=0.2)
    check('insert mode is shown', '-- INSERT --' in a.screen(), a.screen())
    # Esc and the next key in one write (a fast typist over SSH) must still work.
    a.key('\x1bo', 'timeout = 30\x1b', ':wq\r')
    check('vi writes with :wq and exits', a.exited(), a.screen())
    check('the file has the typed text', read(d + '/new.conf') == 'server = 1\ntimeout = 30\n',
          repr(read(d + '/new.conf')))
    a.kill()

    write(d + '/old.conf', 'a=1\nb=2\nc=3')
    os.chmod(d + '/old.conf', 0o640)
    a = start(['vi', 'old.conf'], d, 60, 16)
    check('noeol files are flagged', '[noeol]' in a.screen(), a.screen())
    a.key('dd', ':q\r')
    check('vi refuses to quit with changes', 'E37: No write since last change' in a.screen()
          and not a.exited(1), a.screen())
    a.key('u', ':%s/=/: /g\r', '/c\r', 'x', ':w\r')
    check('vi substitutes, searches and saves',
          read(d + '/old.conf') == 'a: 1\nb: 2\n: 3', repr(read(d + '/old.conf')))
    check('permissions are kept', os.stat(d + '/old.conf').st_mode & 0o777 == 0o640)
    a.key(':q\r')
    check('vi quits after saving', a.exited(), a.screen())
    a.kill()


def mc():
    print('mc')
    d = folder('mc')
    folder('mc', 'L', 'sub')
    folder('mc', 'R')
    folder('mc', 'keep')
    write(d + '/L/a.txt', 'AAA\n')
    write(d + '/L/b.txt', 'BBB\n')
    write(d + '/L/sub/c', 'C\n')
    write(d + '/R/b.txt', 'OLD\n')
    write(d + '/keep/k', 'K')
    os.symlink(d + '/keep', d + '/L/sub/link')
    a = start(['mc', 'L', 'R'], d)
    a.key('*', F5, '\r', 'n')
    check('copy tagged files, keep the existing one on No',
          os.path.exists(d + '/R/sub/c') and read(d + '/R/b.txt') == 'OLD\n', a.screen())
    a.key(HOME, DOWN, F5, '\x15', 'sub/inner\r')
    check('refuses to copy a directory into itself', 'into itself' in a.screen(), a.screen())
    a.key('\r', F8, '\r')
    check('delete defaults to No', os.path.isdir(d + '/L/sub'))
    a.key(F7, 'newdir\r')
    check('F7 creates a directory', os.path.isdir(d + '/L/newdir'), a.screen())
    a.key('echo hi > made.txt', '\r', '\r', wait=0.8)
    check('command line runs in the panel directory', os.path.exists(d + '/L/made.txt'))
    a.key(HOME, DOWN, DOWN, F8, 'y', 'y')
    check('recursive delete', not os.path.exists(d + '/L/sub'), a.screen())
    check('delete does not follow symlinks', os.path.exists(d + '/keep/k'))
    a.key(HOME, DOWN, DOWN, F3)
    check('viewer shows the file', 'AAA' in a.screen(), a.screen())
    a.key('q', F6, '\r')
    check('move asks before overwriting', 'already exists' in a.screen(), a.screen())
    a.key('y')
    check('F6 moves to the other panel',
          os.path.exists(d + '/R/a.txt') and not os.path.exists(d + '/L/a.txt'), a.screen())
    with open(d + '/L/z.bin', 'wb') as f:
        f.write(b'AB\0\1needle' + bytes(600))
    a.key('\x12', HOME, '\x1b[F', F3)
    check('binary file opens as hex', '00000000  41 42 00 01' in a.screen(), a.screen())
    a.key(F4, F7, 'needle\r')
    check('viewer search', 'found "needle"' in a.screen(), a.screen())
    a.key('q', F9, RIGHT)
    check('pull-down menu', 'Rename/Move' in a.screen(), a.screen())
    a.key(UP, '\r')
    check('Quit from the menu', a.exited())
    a.kill()


def top():
    print('top')
    r = subprocess.run([BIN + '/top', '-b', '-n', '1'], capture_output=True, text=True, timeout=30)
    check('batch mode', r.returncode == 0 and 'load average' in r.stdout, r.stdout + r.stderr)
    marker = '7%03d.%d' % (os.getpid() % 1000, os.getpid())
    victims = [subprocess.Popen(['sleep', marker]) for _ in range(2)]
    a = start(['top'], folder('top'), 110, 30)
    try:
        a.read(1.8)
        a.key('\\', 'sleep ' + marker, '\r', ' ', ' ', 'k')
        listed = {int(m) for m in re.findall(r'^ *(\d+) +\S+ +-?\d+ +-?\d+ ', a.screen(), re.M)}
        # Only send the signal if the screen holds exactly our own processes.
        safe = listed == {v.pid for v in victims} and 'Send to 2 tagged processes' in a.screen()
        if check('filter and tag select exactly the two test processes', safe, a.screen()):
            a.key('\r')
            time.sleep(0.5)
            check('signal reaches every tagged process', [v.poll() for v in victims] == [-15, -15])
        else:
            a.key('\x1b')
        a.key(F2)
        check('setup line', 'Setup:' in a.screen(), a.screen())
        a.key('\x1b', wait=0.8)
        a.key('q')
        check('q quits', a.exited())
    finally:
        a.kill()
        for v in victims:
            v.kill()


def nano_view():
    print('nano view mode')
    d = folder('nanoview')
    write(d + '/t.conf', '[main]\nkey = value\n')
    a = start(['nano', '-v', 't.conf'], d)
    check('shows the file and its mode', 'key = value' in a.screen() and 'View' in a.screen(), a.screen())
    a.key('x', '\x0b', '\r', 'Z')
    check('typing does not change anything', 'Read-only' in a.screen() and 'Modified' not in a.screen(), a.screen())
    a.key('G')
    check('movement keys work', 'key = value' in a.screen())
    a.key('q')
    check('q quits without asking', a.exited())
    check('the file is untouched', read(d + '/t.conf') == '[main]\nkey = value\n')
    a.kill()


def subshell():
    print('mc shell')
    d = folder('subshell')
    folder('subshell', 'L', 'sub')
    folder('subshell', 'R')
    a = start(['mc', 'L', 'R'], d)
    # Ctrl+O shows a real shell, in the directory of the panel.
    a.key('\x0f', wait=1.5)
    a.key('X=kept; pwd > where.txt; cd sub\r', wait=1.0)
    check('Ctrl+O gives a shell in the panel directory', read(d + '/L/where.txt').strip() == d + '/L')
    a.key('\x0f', wait=1.0)
    check('back in mc, in the directory the shell moved to', 'L/sub' in a.screen(), a.screen())
    # mc goes up a directory; the same shell comes back there, with its variables.
    a.key('cd ..\r', wait=0.8)
    a.key('\x0f', wait=1.0)
    a.key('echo $X > x.txt; pwd > here.txt\r', wait=1.0)
    check('the shell keeps running between visits', os.path.exists(d + '/L/x.txt') and read(d + '/L/x.txt').strip() == 'kept')
    check('and follows the panel directory', os.path.exists(d + '/L/here.txt') and read(d + '/L/here.txt').strip() == d + '/L')
    a.key('\x0f', wait=0.5)
    a.kill()


def process_list():
    print('ps')

    def sh(script):
        r = subprocess.run([BIN + '/sh', '-c', script], env={'PATH': BIN, 'HOME': WORK},
                           capture_output=True, text=True, timeout=30)
        return r.returncode, r.stdout, r.stderr

    rc, out, err = sh('ps aux --sort=-%mem | head -5')
    check('ps aux --sort=-%mem lists the largest first',
          rc == 0 and out.startswith('USER') and '%CPU' in out and len(out.splitlines()) == 5, out + err)
    rc, out, err = sh('ps -eo pid,%mem --no-headers --sort=-%mem')
    shares = [float(line.split()[1]) for line in out.splitlines()]
    check('ps -o picks columns and --sort orders them',
          rc == 0 and shares and shares == sorted(shares, reverse=True), out[:500] + err)
    rc, out, err = sh('ps -o rss= -p $$; ps -o comm= -p $$')
    check('ps -p with empty headers', rc == 0 and out.split()[0].isdigit() and out.split()[1] == 'sh', out + err)
    rc, out, err = sh('ps --sort=nothing')
    check('ps refuses an unknown sort key', rc != 0 and 'nothing' in err, out + err)


def builtins():
    print('builtins')
    d = folder('builtins')
    script = ('umask; umask 077; umask; : > private; (umask 0); umask; ulimit -n 100; ulimit -n;'
              ' (ulimit -S -n 50); ulimit -n; type echo; type -t if; command -v cd; times | wc -l')
    r = subprocess.run([BIN + '/sh', '-c', 'umask 022; ' + script], cwd=d, env={'PATH': BIN, 'HOME': d},
                       capture_output=True, text=True, timeout=30)
    check('umask, ulimit, type, command and times', r.stdout.split('\n') ==
          ['0022', '0077', '0077', '100', '100', 'echo is a shell builtin', 'keyword', 'cd', '2', ''],
          r.stdout + r.stderr)
    check('a new file follows the umask', os.stat(d + '/private').st_mode & 0o777 == 0o600)


def common_flags():
    print('common flags')
    d = folder('flags')
    for script, want in [
        ('kill -l 9; kill -l TERM', 'KILL\n15\n'),
        ('printf "%d %d %d|%+.2d|%g\n" 0x10 010 "\'a" 5 1000000', '16 8 97|+05|1e+06\n'),
        ('printf -- "-%s\n" a; printf "%d\n" abc 2>/dev/null || echo bad', '-a\n0\nbad\n'),
        ('printf "a\n\n\nb\n" | tr -s "\n"; echo hello | tr --delete l', 'a\nb\nheo\n'),
        ('printf "a b\\0c\\0" | xargs -0 -n1', 'a b\nc\n'),
        ('echo a:b:c | cut -d: -f1,3 --output-delimiter=,; echo a:b:c | cut --complement -d: -f1', 'a,c\nb:c\n'),
        (': > m; chmod 1777 m; stat -c %a m; chmod -- 600 m; chmod -c 640 m | grep -c changed', '1777\n1\n'),
        ('mkdir -p t/a/b; : > t/a/b/f; tar -cf t.tar t; mkdir x; tar -xf t.tar --strip-components=2 -C x; ls x', 'b\n'),
        ('mkdir -p r/sub; realpath --relative-to=r r/sub', 'sub\n'),
        ('free -b -t | tail -1 | cut -c1-6', 'Total:\n'),
        ('printf "old\n" > o; printf "new\n" > n; diff -u0 o n | tail -n 3', '@@ -1 +1 @@\n-old\n+new\n'),
    ]:
        r = subprocess.run([BIN + '/sh', '-c', script], cwd=d, env={'PATH': BIN, 'HOME': d},
                           capture_output=True, text=True, timeout=30)
        check('flags: ' + script.split(';')[0].replace('\n', '\\n')[:60], r.stdout == want, r.stdout + r.stderr)


def admin():
    print('admin')
    r = subprocess.run([BIN + '/sh', '-c', 'sysctl -n kernel.ostype; sysctl -a 2>/dev/null | grep -c "^kernel.ostype = Linux";'
                        ' cal 2 2026 | head -3 | tail -1; mkfs.ext4 /dev/null || echo rc=$?'],
                       env={'PATH': BIN, 'HOME': WORK}, capture_output=True, text=True, timeout=30)
    check('sysctl, cal and the pointer to moolux disk', r.stdout == 'Linux\n1\n 1  2  3  4  5  6  7\nrc=1\n'
          and 'moolux disk format' in r.stderr, r.stdout + r.stderr)


def process_substitution():
    print('process substitution')
    d = folder('procsub')
    for script, want in [
        ('cat <(echo x); cat < <(echo y)', 'x\ny\n'),
        ('diff <(echo a) <(echo b); echo rc=$?', '1c1\n< a\n---\n> b\nrc=1\n'),
        ('while read l; do n="$n$l,"; done < <(printf "1\n2\n"); echo $n', '1,2,\n'),
        ('echo hi > >(tr a-z A-Z)', 'HI\n'),
        ('head -n 1 <(yes); f() { cat "$1"; }; f <(echo ")"); echo "<(no)"', 'y\n)\n<(no)\n'),
        ('source <(echo v=7); echo $v; echo <(true); echo <(true)', '7\n/proc/self/fd/10\n/proc/self/fd/10\n'),
    ]:
        r = subprocess.run([BIN + '/sh', '-c', script], cwd=d, env={'PATH': BIN, 'HOME': d},
                           capture_output=True, text=True, timeout=30)
        check('procsub: ' + script.split(';')[0].replace('\n', '\\n'), r.stdout == want, r.stdout[:500] + r.stderr[:500])


def text_tools():
    print('text tools')
    d = folder('texttools')
    for script, want in [
        ('printf "1\n2\n3\n4\n" | head -n -2; printf "abcdef" | head -c -4', '1\n2\nab'),
        ('printf "b 1\na 1\nc 2\n" | uniq -f1; printf "xa\nya\n" | uniq -s1', 'b 1\nc 2\nxa\n'),
        ('basename -a /a/b /c/d; basename -s .txt /a/c.txt; dirname ""; dirname /a', 'b\nd\nc\n.\n/\n'),
        ('echo abc | tee --append t >/dev/null; echo abc | tee -p t; echo -e "\\xZ"; yes -- -n | head -n 1', 'abc\n\\xZ\n-n\n'),
        (': > l; echo l1 > l; cat l nosuch l 2>&1 | head -n 2 | cut -c1-3', 'l1\ncat\n'),
    ]:
        r = subprocess.run([BIN + '/sh', '-c', script], cwd=d, env={'PATH': BIN, 'HOME': d},
                           capture_output=True, text=True, timeout=30)
        check('text: ' + script.split(';')[0].replace('\n', '\\n')[:60], r.stdout == want, r.stdout + r.stderr)


def tar_options():
    print('tar options')
    d = folder('taropts')
    for script, want in [
        ('mkdir -p a/s; echo 1 > a/s/f; tar --no-recursion -cf n.tar a; tar -tf n.tar', 'a/\n'),
        ('ln -s f a/s/l; tar --owner=0 --group=0 --mtime=@0 -cf o.tar a; TZ=UTC0 tar -tvf o.tar | '
         'awk \'{print $2, $4}\' | sort -u', 'root/root 1970-01-01\n'),
        ('mkdir o; tar -xf o.tar -C o; cat o/a/s/f; readlink o/a/s/l', '1\nf\n'),
        ('printf "a/s/f\\0" > list; tar --null -T list -cf l.tar; tar -tf l.tar', 'a/s/f\n'),
        ('tar -xf o.tar --one-top-level; tar -xf o.tar --one-top-level=top; cat o/a/s/f top/a/s/f', '1\n1\n'),
        ('cp -r a b; : > b/keep; tar --exclude=keep --remove-files -cf r.tar b 2>/dev/null; ls b; tar -tf r.tar | head -n 1',
         'keep\nb/\n'),
        ('mkdir c; echo 2 > c/g; tar --remove-files -cf r2.tar c; ls c 2>/dev/null || echo gone; tar -xOf r2.tar', 'gone\n2\n'),
        ('echo 4 > m; tar --transform=s,m,n, -cf x.tar m 2>/dev/null; echo $?; tar --mode=600 -cf x.tar m 2>/dev/null; '
         'echo $?; tar --exclude-vcs -cf x.tar m 2>/dev/null; echo $?; ls x.tar 2>/dev/null || echo none', '1\n1\n1\nnone\n'),
        ('echo 3 > k; tar --remove-files -cf /dev/full k 2>/dev/null; echo rc=$?; cat k', 'rc=1\n3\n'),
    ]:
        r = subprocess.run([BIN + '/sh', '-c', script], cwd=d, env={'PATH': BIN, 'HOME': d},
                           capture_output=True, text=True, timeout=30)
        check('tar: ' + script.split(';')[0][:60], r.stdout == want, r.stdout + r.stderr)


def wifi_share():
    """moolux share: an address with a secret, and nothing without it."""
    print('share')
    import urllib.error
    import urllib.request
    d = folder('share')
    os.makedirs(d + '/in')
    write(d + '/a b.txt', 'hello')
    tool = ROOT + '/build/rootfs/bin/moolux'

    def begin(*args):
        p = subprocess.Popen([tool, 'share', *args], cwd=d, stdout=subprocess.PIPE, text=True)
        url = ''
        while not url.startswith('URL'):
            url = p.stdout.readline()
            if not url:
                return p, ''
        port, secret = re.search(r':(\d+)/([0-9a-f]{32})/$', url.strip()).groups()
        return p, 'http://127.0.0.1:%s/%s/' % (port, secret)

    def fetch(url, data=None, headers={}):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, data, headers), timeout=10) as r:
                return r.status, r.read()
        except urllib.error.HTTPError as e:
            return e.code, e.read()

    p, url = begin('a b.txt')
    try:
        root = url.rsplit('/', 2)[0] + '/'
        check('the address with its secret gives the file', fetch(url) == (200, b'hello'), url)
        check('without it, or with a wrong one: 404',
              [fetch(root)[0], fetch(root + 'a%20b.txt')[0], fetch(root + '0' * 32 + '/')[0]] == [404] * 3)
    finally:
        p.kill()
    p, url = begin('--receive', 'in')
    try:
        body = b'--B\r\nContent-Disposition: form-data; name="file"; filename="../.x.txt"\r\n\r\nhi\r\n--B--\r\n'
        form = {'Content-Type': 'multipart/form-data; boundary=B'}
        root = url.rsplit('/', 2)[0] + '/'
        check('sending without the secret is refused', fetch(root, body, form)[0] == 404 and os.listdir(d + '/in') == [])
        ok = fetch(url, body, form)[0], fetch(url, body, form)[0]
        check('files arrive with safe names, and replace nothing',
              ok == (200, 200) and sorted(os.listdir(d + '/in')) == ['x (1).txt', 'x.txt'], os.listdir(d + '/in'))
    finally:
        p.kill()


def long_lines():
    """A command longer than the terminal is wide: one prompt, however it is edited."""
    print('long lines')
    d = folder('longlines')
    app = start(['sh', '-i'], d, cols=40, rows=12)
    app.key('PS1="P> "\r')
    app.key('clear\r')
    text = 'echo ' + ''.join(chr(97 + i % 26) for i in range(90))
    for c in text:
        os.write(app.fd, c.encode())
    app.read(0.8)
    shown = app.screen()
    check('a long line wraps under one prompt', shown.count('P>') == 1 and text in shown.replace('\n', '')[3:], shown)
    app.key('\x01', 'X', '\x1b[3~', '\x05', '\x7f', 'Z')
    shown = app.screen()
    want = 'Xcho ' + text[5:-1] + 'Z'
    check('editing at both ends keeps it so', shown.count('P>') == 1 and want in shown.replace('\n', ''), shown)
    app.key('\x01', '\x1b[3~', 'e', '\r')
    shown = app.screen()
    check('the output begins below the line', shown.replace('\n', '').count(text[5:-1] + 'Z') == 2 and shown.count('P>') == 2, shown)
    app.kill()


def publish_isos():
    """publish-release.sh puts the ISOs of the bundle's version beside it (dry run, in a copy)."""
    print('publish: ISOs')
    d = folder('publish')
    os.makedirs(d + '/scripts')
    os.makedirs(d + '/build')
    for name in ('publish-release.sh', 'make-release.sh'):
        shutil.copy(ROOT + '/scripts/' + name, d + '/scripts/' + name)
    key = d + '/update.key'
    subprocess.run(['openssl', 'genpkey', '-algorithm', 'ed25519', '-out', key], check=True, capture_output=True)
    write(d + '/release', 'version=9.8.7\nserial=20261221000000\n')
    subprocess.run(['tar', '-C', d, '-cf', d + '/build/moolux-9.8.7.bundle', 'release'], check=True)
    env = dict(os.environ, UPDATE_KEY=key)
    run = lambda **extra: subprocess.run(['sh', d + '/scripts/publish-release.sh', 'build/moolux-9.8.7.bundle', '--dry-run'],
                                         cwd=d, env=dict(env, **extra), capture_output=True, text=True)
    write(d + '/build/moolux-9.8.7.iso', 'desktop')
    r = run()
    check('a missing CLI ISO stops the publish', r.returncode != 0 and 'moolux-cli-9.8.7.iso is missing' in r.stderr, r.stderr)
    check('NO_ISO=1 publishes the bundle alone', run(NO_ISO='1').returncode == 0)
    check('another channel needs no ISO', run(CHANNEL='testing').returncode == 0)
    write(d + '/build/moolux-cli-9.8.7.iso', 'server')
    write(d + '/build/moolux-cli-9.8.7-vm.iso', 'vm')
    write(d + '/build/moolux-cli-9.8.6.iso', 'old')
    r = run()
    sums = d + '/build/release/SHA256SUMS-9.8.7'
    check('with both ISOs the dry run passes', r.returncode == 0, r.stdout + r.stderr)
    check('SHA256SUMS names the ISOs of this version only', os.path.exists(sums) and
          sorted(l.split()[1] for l in read(sums).splitlines()) ==
          ['moolux-9.8.7.iso', 'moolux-cli-9.8.7-vm.iso', 'moolux-cli-9.8.7.iso'], os.path.exists(sums) and read(sums))
    check('the sums are right', subprocess.run(['sha256sum', '-c', sums], cwd=d + '/build', capture_output=True).returncode == 0)
    old = os.path.getmtime(d + '/build/moolux-9.8.7.bundle') - 2 * 86400
    os.utime(d + '/build/moolux-cli-9.8.7-vm.iso', (old, old))
    r = run()
    check('an ISO left from an older build stops the publish',
          r.returncode != 0 and 'moolux-cli-9.8.7-vm.iso is older than the bundle' in r.stderr, r.stderr)
    check('images read the channel that publish-release.sh fills by default',
          'releases/download/%s\\n\' "${UPDATE_CHANNEL:-latest}"' in read(ROOT + '/scripts/build-initramfs.sh') and
          'CHANNEL="${CHANNEL:-latest}"' in read(ROOT + '/scripts/publish-release.sh'))


if __name__ == '__main__':
    try:
        publish_isos()
        setup()
        shell()
        history()
        process_list()
        builtins()
        common_flags()
        admin()
        process_substitution()
        text_tools()
        tar_options()
        wifi_share()
        long_lines()
        archives()
        user_services()
        open_door()
        agent()
        nano()
        nano_view()
        vi()
        mc()
        subshell()
        top()
    finally:
        shutil.rmtree(WORK, ignore_errors=True)
    finish()
