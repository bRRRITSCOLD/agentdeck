"""Throwaway: runs the scenarios the probes report on. Usage: drive.py <probe> <rprobe or ->"""

import os
import pty
import re
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import time

PROBE = os.path.realpath(sys.argv[1])
RPROBE = os.path.realpath(sys.argv[2]) if sys.argv[2] != "-" else None
ROOT = os.path.realpath(tempfile.mkdtemp(prefix="probe-"))
HOME = os.path.join(ROOT, "home")
os.mkdir(HOME)
for rc in (".zshrc", ".hushlogin"):
    open(os.path.join(HOME, rc), "w").close()
ENV = {
    "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
    "HOME": HOME,
    "USER": os.environ.get("USER", "runner"),
    "SHELL": "/bin/zsh",
    "LANG": "en_US.UTF-8",
    "TERM": "xterm-256color",
    "COLORTERM": "truecolor",
}


def head(text):
    print(f"\n===== {text}", flush=True)


def note(text):
    print(f"  -- {text}", flush=True)


def probe(*args):
    sys.stdout.flush()
    subprocess.run([PROBE, *map(str, args)], check=False)


def rprobe(*args):
    sys.stdout.flush()
    if RPROBE:
        subprocess.run([RPROBE, *map(str, args)], check=False)


def spawn(path, argv, env=None, cwd=None):
    """`path` as the session leader of a new PTY: its pid and the PTY's master side."""
    sys.stdout.flush()
    pid, fd = pty.fork()
    if pid == 0:
        try:
            os.chdir(cwd or HOME)
            os.execve(path, argv, env or ENV)
        except OSError as err:
            print(err)
        os._exit(127)
    return pid, fd


def drain(fd, secs):
    """What the PTY prints within `secs`, and how its end showed (None while it is open)."""
    out, end, deadline = b"", None, time.monotonic() + secs
    while (left := deadline - time.monotonic()) > 0:
        if not select.select([fd], [], [], left)[0]:
            break
        try:
            chunk = os.read(fd, 65536)
        except OSError as err:
            end = f"read failed: {err.strerror}"
            break
        if not chunk:
            end = "read gave 0 bytes"
            break
        out += chunk
    return out, end


def type_in(fd, text):
    os.write(fd, text.encode())


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


def finish(pid, fd):
    # Only the child and a foreground group of its own: 0 would be this script's own group.
    try:
        group = os.tcgetpgrp(fd)
    except OSError:
        group = 0
    for group_or_pid, kill in ((group, os.killpg), (pid, os.kill)):
        if group_or_pid > 1 and group_or_pid != os.getpgrp():
            try:
                kill(group_or_pid, signal.SIGKILL)
            except OSError:
                pass
    drain(fd, 0.3)
    try:
        os.close(fd)
    except OSError:
        pass
    try:
        os.waitpid(pid, 0)
    except ChildProcessError:
        pass


def write(path, text, mode=0o755):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as file:
        file.write(text)
    os.chmod(path, mode)


def copy(path):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    shutil.copy(PROBE, path)
    return path


def names():
    head("1. NAMES: what each call gives for one program started in different ways")
    node = shutil.which("node")
    copy(f"{ROOT}/n/versions/2.1.352")
    os.makedirs(f"{ROOT}/n/bin")
    os.symlink("../versions/2.1.352", f"{ROOT}/n/bin/claude")
    long = copy(f"{ROOT}/n/a-program-name-of-more-than-32-characters")
    write(f"{ROOT}/n/script/claude", "#!/bin/sh\nsleep 30\n:\n")
    package = f"{ROOT}/n/lib/node_modules/@anthropic-ai/claude-code/cli.js"
    write(package, "#!/usr/bin/env node\nsetTimeout(() => {}, 30000)\n")
    os.makedirs(f"{ROOT}/n/npm")
    os.symlink(package, f"{ROOT}/n/npm/claude")
    write(f"{ROOT}/n/titled.js", "process.title = 'claude'\nsetTimeout(() => {}, 30000)\n")
    with_node = dict(ENV, PATH=f"{os.path.dirname(node)}:{ENV['PATH']}") if node else ENV
    cases = [
        ("a symlink `claude` to a file named 2.1.352 (the native install's layout)", f"{ROOT}/n/bin/claude", ["claude", "--resume", "x"], ENV),
        ("a name of 42 characters", long, [long, "sleep", "30"], ENV),
        ("argv[0] chosen by the caller", PROBE, ["-zsh", "sleep", "30"], ENV),
        ("an empty argument, then a last one", PROBE, ["probe", "sleep", "30", "", "last"], ENV),
        ("a `#!/bin/sh` script named claude", f"{ROOT}/n/script/claude", ["claude", "arg"], ENV),
    ]
    if node:
        cases += [
            ("a `#!/usr/bin/env node` script, through an npm-style symlink", f"{ROOT}/n/npm/claude", ["claude", "--continue"], with_node),
            ("node running a script that sets process.title = 'claude'", node, ["node", f"{ROOT}/n/titled.js"], with_node),
        ]
    for label, path, argv, env in cases:
        note(label)
        pid, fd = spawn(path, argv, env)
        drain(fd, 1.5)
        print(f"    leader {pid}, foreground group {os.tcgetpgrp(fd)}")
        probe("info", pid)
        rprobe("facts", pid)
        finish(pid, fd)


def foreground():
    head("2. FOREGROUND GROUP through the master side, and `exec` in the same pid")
    pid, fd = spawn("/bin/zsh", ["zsh", "-f", "-i"])
    drain(fd, 1.5)
    note(f"zsh at its prompt: leader {pid}, tcgetpgrp(master) {os.tcgetpgrp(fd)}")
    type_in(fd, f"{PROBE} sleep 20 | cat\r")
    drain(fd, 1)
    group = os.tcgetpgrp(fd)
    note(f"a pipeline in front: tcgetpgrp(master) {group}")
    probe("info", group)
    type_in(fd, "\x03")
    drain(fd, 1)
    note(f"after ctrl-c: {os.tcgetpgrp(fd)}")
    copied = copy(f"{ROOT}/f/second-program")
    sys.stdout.flush()
    watcher = subprocess.Popen([RPROBE, "stale", str(pid)]) if RPROBE else None
    time.sleep(1)
    type_in(fd, f"exec {copied} sleep 20\r")
    drain(fd, 1)
    if watcher:
        watcher.wait()
    note("the kernel's view after `exec`")
    probe("info", pid)
    finish(pid, fd)


def folders():
    head("3. WORKING DIRECTORY")
    real = f"{ROOT}/d/real folder é"
    os.makedirs(real)
    os.symlink(real, f"{ROOT}/d/link")
    os.makedirs(f"{ROOT}/d/gone/inner")
    os.makedirs(f"{ROOT}/d/before")
    pid, fd = spawn("/bin/zsh", ["zsh", "-f", "-i"])
    drain(fd, 1)
    for label, line in [
        ("cd to a symlink of a folder with a space and an accent", f"cd {ROOT}/d/link"),
        ("cd /tmp", "cd /tmp"),
        ("cd to a folder that is then removed", f"cd {ROOT}/d/gone/inner && rm -r {ROOT}/d/gone"),
        ("cd to a folder that is then renamed", f"cd {ROOT}/d/before && mv {ROOT}/d/before {ROOT}/d/after"),
    ]:
        type_in(fd, line + "\r")
        drain(fd, 1)
        note(label)
        probe("cwd", pid)
        rprobe("facts", pid)
    finish(pid, fd)


def replaced():
    head("4. EXECUTABLE replaced, removed or moved while it runs")

    def case(label, change, before=lambda path: None):
        folder = f"{ROOT}/x/{re.sub('[^a-z]', '-', label)}"
        path = copy(f"{folder}/agentdeckd")
        before(path)
        child = subprocess.Popen([path, "sleep", "40"], process_group=0)
        time.sleep(0.5)
        note(f"{label}: before")
        probe("exe", child.pid)
        probe("bypath", path, child.pid)
        rprobe("bypath", child.pid, path)
        change(path)
        print("    ...after")
        probe("exe", child.pid)
        probe("bypath", path, child.pid)
        rprobe("bypath", child.pid, path)
        child.kill()
        child.wait()

    def renamed_over(path):
        shutil.copy(PROBE, path + ".new")
        os.rename(path + ".new", path)

    def removed_and_copied(path):
        os.remove(path)
        shutil.copy(PROBE, path)

    case("removed", os.remove)
    case("renamed over", renamed_over)
    case("removed then copied as cargo does", removed_and_copied)
    case("moved away", lambda path: os.rename(path, path + ".old"))

    def linked(path):
        os.makedirs(os.path.dirname(path) + "/deps")
        os.link(path, os.path.dirname(path) + "/deps/agentdeckd-0123456789abcdef")

    case("hard linked as cargo does, then removed and copied", removed_and_copied, linked)
    if RPROBE:
        note("std::env::current_exe of a program started through a symlink, whose file is then removed")
        os.makedirs(f"{ROOT}/x/self")
        shutil.copy(RPROBE, f"{ROOT}/x/self/real")
        os.symlink(f"{ROOT}/x/self/real", f"{ROOT}/x/self/link")
        sys.stdout.flush()
        child = subprocess.Popen([f"{ROOT}/x/self/link", "self"])
        time.sleep(1)
        os.remove(f"{ROOT}/x/self/real")
        child.wait()


def zombies():
    head("5. A ZOMBIE, then the same pid once reaped")
    pid = os.fork()
    if pid == 0:
        os._exit(3)
    time.sleep(0.5)
    probe("info", pid)
    rprobe("facts", pid)
    os.waitpid(pid, 0)
    note("reaped")
    probe("info", pid)
    rprobe("facts", pid)
    pid = os.fork()
    if pid == 0:
        os.setpgid(0, 0)
        os._exit(0)
    time.sleep(0.5)
    try:
        os.killpg(pid, signal.SIGHUP)
        note("killpg to a group holding only a zombie: ok")
    except OSError as err:
        note(f"killpg to a group holding only a zombie: {err}")
    os.waitpid(pid, 0)


def others():
    head("6. PROCESSES OF OTHER USERS, and login(1)")
    note("pid 1, launchd (root)")
    probe("info", 1)
    user = ENV["USER"]
    pid, fd = spawn("/usr/bin/login", ["login", "-flp", user, "/bin/zsh", "-f", "-i"])
    out, end = drain(fd, 3)
    note(f"login -flp <user> zsh in a PTY: leader {pid}, ended: {end}")
    try:
        front = os.tcgetpgrp(fd)
    except OSError as err:
        front = 0
        note(f"tcgetpgrp: {err}")
    probe("info", pid)
    if front and front != pid:
        note(f"its foreground group {front}")
        probe("info", front)
    finish(pid, fd)


def session():
    head("7. SESSION, terminal holders, KERN_PROC_SESSION")
    pid, fd = spawn("/bin/zsh", ["zsh", "-f", "-i"])
    drain(fd, 1)
    tty = subprocess.run(["ps", "-o", "tty=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    tty = tty if tty.startswith("/dev/") else f"/dev/{tty}"
    type_in(fd, f"{PROBE} sleep 21 &\r")
    type_in(fd, f"{PROBE} setsid 22 &\r")
    type_in(fd, f"{PROBE} devtty 23 &\r")
    out, _ = drain(fd, 2)
    note(f"leader {pid} on {tty}: a background job, a child in a session of its own, one with only /dev/tty open")
    probe("tty", tty)
    rprobe("tty", tty)
    rprobe("members", pid)
    for child in subprocess.run(["pgrep", "-f", f"{PROBE} (sleep|setsid|devtty) 2[123]"], capture_output=True, text=True).stdout.split():
        sid = os.getsid(int(child))
        print(f"    child {child}: getsid {sid}{' = the leader' if sid == pid else ''}")
        probe("fds", child)
    probe("session", pid)
    finish(pid, fd)
    subprocess.run(["pkill", "-9", "-f", f"{PROBE} (sleep|setsid|devtty) 2[123]"], check=False)


def exits():
    head("8. THE LEADER EXITS and leaves a child behind")
    cases = [
        ("same process group", f"{PROBE} sleep 31 & echo CHILD $!; sleep 1; exit 0"),
        ("a process group of its own (job control)", f"set -m; {PROBE} sleep 32 & echo CHILD $!; sleep 1; exit 0"),
        ("nohup, a process group of its own", f"set -m; nohup {PROBE} sleep 33 & echo CHILD $!; sleep 1; exit 0"),
        ("a session of its own, still holding the terminal", f"{PROBE} setsid 34 & sleep 1; exit 0"),
    ]
    for label, script in cases:
        note(label)
        pid, fd = spawn("/bin/bash", ["bash", "-c", script])
        out, end, exited, closed = b"", None, None, None
        started = time.monotonic()
        while time.monotonic() - started < 5 and (exited is None or closed is None):
            if closed is None:
                more, end = drain(fd, 0.02)
                out += more
                closed = time.monotonic() if end else None
            else:
                time.sleep(0.02)
            if exited is None and os.waitpid(pid, os.WNOHANG)[0] == pid:
                exited = time.monotonic()
        child = re.search(rb"CHILD (\d+)", out)
        print(f"    leader reaped: {exited is not None}; PTY end: {end}"
              + (f", {1000 * (closed - exited):.0f} ms after the leader was reaped" if closed and exited else ""))
        if child:
            child = int(child[1])
            time.sleep(0.3)
            print(f"    child {child} alive: {alive(child)}; the leader was {pid}")
            rprobe("members", pid)
            if alive(child):
                probe("fds", child)
                probe("info", child)
                os.kill(child, signal.SIGKILL)
        try:
            print(f"    tcgetpgrp(master) afterwards: {os.tcgetpgrp(fd)}")
        except OSError as err:
            print(f"    tcgetpgrp(master) afterwards: {err}")
        os.close(fd)
    for label, end_it in [
        ("`exit`, twice, typed in an interactive zsh with a background job", lambda pid, fd: type_in(fd, "exit\rexit\r")),
        ("SIGHUP to an interactive zsh with a background job", lambda pid, fd: os.kill(pid, signal.SIGHUP)),
        ("SIGKILL to an interactive zsh with a background job", lambda pid, fd: os.kill(pid, signal.SIGKILL)),
    ]:
        note(label)
        pid, fd = spawn("/bin/zsh", ["zsh", "-f", "-i"])
        drain(fd, 1)
        type_in(fd, f"{PROBE} sleep 35 &\r")
        drain(fd, 1)
        jobs = subprocess.run(["pgrep", "-f", f"{PROBE} sleep 35"], capture_output=True, text=True).stdout.split()
        end_it(pid, fd)
        _, end = drain(fd, 2)
        if os.waitpid(pid, os.WNOHANG)[0] != pid:
            print("    the shell is still running: killing it")
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        time.sleep(0.3)
        print(f"    PTY end: {end}; job {jobs} alive: {[alive(int(job)) for job in jobs]}")
        os.close(fd)
        subprocess.run(["pkill", "-9", "-f", f"{PROBE} sleep 35"], check=False)
    note("output nobody reads: does the leader finish exiting?")
    pid, fd = spawn("/bin/bash", ["bash", "-c", "head -c 3000 /dev/zero | tr '\\0' x; exit 0"])
    time.sleep(3)
    before = os.waitpid(pid, os.WNOHANG)[0] == pid
    out, end = drain(fd, 2)
    after = before or os.waitpid(pid, os.WNOHANG)[0] == pid
    print(f"    reaped after 3 s unread: {before}; {len(out)} bytes read then ({end}); reaped after reading: {after}")
    if not after:
        finish(pid, fd)


def osc7():
    head("9. OSC 7 out of the box, in the environment agentdeck gives a pane")
    shells = [("/bin/zsh", ["-zsh"]), ("/bin/zsh", ["zsh", "-i"]), ("/bin/bash", ["-bash"]), ("/bin/bash", ["bash", "-i"]), ("/bin/sh", ["sh", "-i"])]
    for program in (None, "Apple_Terminal"):
        env = dict(ENV, TERM_PROGRAM=program) if program else ENV
        for path, argv in shells:
            pid, fd = spawn(path, argv, env)
            out, _ = drain(fd, 1.5)
            type_in(fd, "cd /tmp\r")
            more, _ = drain(fd, 1)
            type_in(fd, "echo NAME=$HOST$HOSTNAME\r")
            named, _ = drain(fd, 0.7)
            found = re.findall(rb"\x1b\]7;[^\x07\x1b]*", out + more)
            host = re.findall(rb"NAME=([^\r\n$]+)", named)
            print(f"    TERM_PROGRAM={program} {argv}: OSC 7 {[f[2:].decode() for f in found]} host variable {host[-1:]}")
            finish(pid, fd)


def host():
    head("10. HOSTNAME")
    for command in (["hostname"], ["uname", "-n"], ["sysctl", "-n", "kern.hostname"], *(["scutil", "--get", key] for key in ("HostName", "LocalHostName", "ComputerName"))):
        done = subprocess.run(command, capture_output=True, text=True)
        print(f"    {' '.join(command)}: {(done.stdout or done.stderr).strip()!r}")
    rprobe("host")


def costs():
    head("11. COST")
    probe("cost")
    child = subprocess.Popen([PROBE, "sleep", "60"])
    time.sleep(0.5)
    rprobe("cost", child.pid)
    child.kill()
    child.wait()


for scenario in (names, foreground, folders, replaced, zombies, others, session, exits, osc7, host, costs):
    try:
        scenario()
    except Exception as err:  # one broken scenario must not hide the others
        print(f"  !! {scenario.__name__}: {type(err).__name__}: {err}", flush=True)
