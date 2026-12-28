"""Throwaway: what a pane's agent and its leftovers look like on macOS. Prints no environment."""
import ctypes, errno, os, pty, re, select, signal, struct, subprocess, sys, time

lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)


def info(pid, flavor, arg, size):
    buf = ctypes.create_string_buffer(size)
    ctypes.set_errno(0)
    n = lib.proc_pidinfo(pid, flavor, ctypes.c_uint64(arg), buf, size)
    return buf.raw[:n] if n > 0 else None


def name(pid):
    buf = ctypes.create_string_buffer(64)
    return buf.value.decode() if lib.proc_name(pid, buf, 64) > 0 else None


def args(pid):
    """(launch path, argv), never the environment that follows them."""
    mib = (ctypes.c_int * 3)(1, 49, pid)
    size = ctypes.c_size_t(1 << 20)
    buf = ctypes.create_string_buffer(1 << 20)
    if lib.sysctl(mib, 3, buf, ctypes.byref(size), None, 0) != 0:
        return None, None
    raw = buf.raw[: size.value]
    argc = struct.unpack("i", raw[:4])[0]
    path, rest = raw[4:].split(b"\0", 1)
    rest = rest.lstrip(b"\0")
    return path.decode(), [a.decode(errors="replace") for a in rest.split(b"\0")[:argc]]


def folder(pid):
    raw = info(pid, 9, 0, 2352)
    return raw[152 : 152 + 1024].split(b"\0")[0].decode() if raw else None


def fds(pid):
    """Each vnode descriptor: (fd, device number or None, path or the error)."""
    raw = info(pid, 1, 0, 8 * 4096)
    if raw is None:
        return None
    found = []
    for i in range(0, len(raw), 8):
        fd, kind = struct.unpack("iI", raw[i : i + 8])
        if kind != 1:
            continue
        buf = ctypes.create_string_buffer(1200)
        ctypes.set_errno(0)
        if lib.proc_pidfdinfo(pid, fd, 2, buf, 1200) <= 0:
            found.append((fd, None, errno.errorcode.get(ctypes.get_errno(), "?")))
        else:
            rdev = struct.unpack("I", buf.raw[24 + 116 : 24 + 120])[0]
            found.append((fd, rdev, buf.raw[24 + 152 :].split(b"\0")[0].decode()))
    return found


def pids():
    buf = (ctypes.c_int * 8192)()
    n = lib.proc_listallpids(buf, ctypes.sizeof(buf))
    return [p for p in buf[:n] if p > 0]


def sid(pid):
    try:
        return os.getsid(pid)
    except OSError as err:
        return errno.errorcode[err.errno]


def drain(fd, seconds, out=b""):
    end = time.time() + seconds
    while time.time() < end:
        if select.select([fd], [], [], 0.05)[0]:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                return out, True
            if not chunk:
                return out, True
            out += chunk
    return out, False


def spawn(argv, env=None, cwd=None):
    pid, fd = pty.fork()
    if pid == 0:
        if cwd:
            os.chdir(cwd)
        os.execvpe(argv[0], argv, env or os.environ)
    return pid, fd


OWN = "perl -e 'use POSIX; exit if fork; POSIX::setsid(); exec @ARGV' sleep"
LEFT = [
    ("holds the terminal", "set -m; sleep 101 & sleep 1", 101),
    ("nohup, output to a file", "set -m; nohup sleep 102 >/tmp/n 2>&1 </dev/null & sleep 1", 102),
    ("nohup as typed", "cd /tmp; set -m; nohup sleep 103 & sleep 1", 103),
    ("own session, holds the terminal", f"{OWN} 104; sleep 1", 104),
    ("own session, let go of it", f"{OWN} 105 >/dev/null 2>&1 </dev/null; sleep 1", 105),
]


def find(n):
    out = subprocess.run(["pgrep", "-f", f"^sleep {n}$"], capture_output=True, text=True).stdout.split()
    return int(out[0]) if out else None


def leftovers():
    print("\n## Leftovers: descriptors before and after the shell exits")
    print("before:", sum(any(f[2] == "ENOENT" for f in fds(p) or []) for p in pids()), "processes of", len(pids()), "have a dead descriptor")
    for label, script, n in LEFT:
        shell, master = spawn(["bash", "-c", script])
        drain(master, 0.6)
        child = find(n)
        before = fds(child) if child else None
        _, closed = drain(master, 3)
        os.waitpid(shell, 0)
        time.sleep(0.2)
        child = find(n)
        print(f"\n{label}: terminal closed {closed}, child {'alive' if child else 'gone'}, shell was {shell}")
        print("   before:", before)
        if child:
            print("   after: ", fds(child), "session", sid(child))
            os.kill(child, signal.SIGKILL)
    for how in ["exit", "SIGHUP"]:
        shell, master = spawn(["/bin/zsh", "-f", "-i"])
        drain(master, 1)
        os.write(master, b"sleep 106 &!\r")
        drain(master, 1)
        os.write(master, b"exit\r") if how == "exit" else os.kill(shell, signal.SIGHUP)
        drain(master, 2)
        os.waitpid(shell, 0)
        child = find(106)
        print(f"\nzsh, a disowned job, ended by {how}: child {'alive' if child else 'gone'}, shell was {shell}")
        if child:
            print("   after: ", fds(child), "session", sid(child))
            os.kill(child, signal.SIGKILL)


def agents(cases):
    print("\n## Agents typed into an interactive zsh")
    os.makedirs("/tmp/probe-folder", exist_ok=True)
    for label, first, typed in cases:
        env = {k: v for k, v in os.environ.items() if not re.search("TOKEN|KEY|SECRET", k)}
        env.update(PATH=f"{first}:{env['PATH']}", TERM="xterm-256color", COLORTERM="truecolor")
        shell, master = spawn(["/bin/zsh", "-f", "-i"], env, "/tmp/probe-folder")
        drain(master, 1)
        os.write(master, typed.encode() + b"\r")
        print(f"\n{label}: `{typed}`")
        seen = None
        for tick in range(60):
            out, closed = drain(master, 0.2)
            leader = os.tcgetpgrp(master)
            path, argv = args(leader) if leader > 0 else (None, None)
            now = "back at the shell" if leader == shell else (name(leader), path, argv, folder(leader))
            if now != seen:
                print(f"   {tick * 0.2:4.1f}s", now)
                seen = now
        for sig in (signal.SIGKILL,):
            for group in {os.tcgetpgrp(master), shell}:
                try:
                    os.killpg(group, sig)
                except OSError:
                    pass
        drain(master, 1)
        os.waitpid(shell, 0)


ID = "11111111-2222-4333-8444-555555555555"
if __name__ == "__main__":
    leftovers()
    home = os.path.expanduser("~")
    cases = []
    for label, first in [("native", f"{home}/.local/bin"), ("npm", "/tmp/npm/bin"), ("Homebrew", "/opt/homebrew/bin")]:
        for program, typed in [("claude", ["claude", f"claude --resume {ID}"]), ("codex", ["codex", f"codex resume {ID}"])]:
            if os.path.exists(f"{first}/{program}"):
                print(label, program, "->", os.path.realpath(f"{first}/{program}"))
                cases += [(f"{label} {program}", first, t) for t in typed]
            else:
                print(label, program, "isn't installed")
    os.makedirs("/tmp/script", exist_ok=True)
    with open("/tmp/script/claude", "w") as script:
        script.write("#!/bin/sh\nsleep 4\n")
    os.chmod("/tmp/script/claude", 0o755)
    agents([("a shell script named claude", "/tmp/script", "claude --resume x")] + cases)
