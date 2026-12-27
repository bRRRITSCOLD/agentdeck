# What a child that outlives its terminal's shell sees, and when the master reads the end.
import os, pty, select, signal, subprocess, sys, time

def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False

def case(name, own_session, ignore_hup):
    pid, master = pty.fork()
    if pid == 0:
        child = os.fork()
        if child == 0:
            if own_session:
                os.setsid()
            else:
                os.setpgid(0, 0)
            if ignore_hup:
                signal.signal(signal.SIGHUP, signal.SIG_IGN)
            os.write(1, b"pid:%d\n" % os.getpid())
            os.execvp("sleep", ["sleep", "20"])
        time.sleep(1)
        os._exit(4)
    seen, start = b"", time.time()
    exited = ended = None
    tty = os.ptsname(master) if hasattr(os, "ptsname") else "?"
    while time.time() - start < 6 and ended is None:
        if exited is None and os.waitpid(pid, os.WNOHANG)[0]:
            exited = time.time() - start
        if select.select([master], [], [], 0.05)[0]:
            try:
                data = os.read(master, 1024)
            except OSError:
                data = b""
            if not data:
                ended = time.time() - start
            seen += data
    if exited is None:
        os.waitpid(pid, 0)
        exited = time.time() - start
    child = int(seen.split(b"pid:")[1].split()[0])
    print(f"== {name} on {tty}")
    print(f"shell exited after {exited:.2f} s; master read the end after", "never in 6 s" if ended is None else f"{ended:.2f} s")
    print("child still alive:", alive(child))
    if alive(child):
        try:
            print("child's session:", os.getsid(child), "shell was", pid)
        except OSError as err:
            print("child's session:", err)
        out = subprocess.run(["lsof", "-a", "-d", "0,1,2", "-p", str(child)], capture_output=True, text=True)
        print(out.stdout)
        os.kill(child, signal.SIGKILL)
    os.close(master)

print(sys.platform)
case("background job in the shell's session", False, False)
case("child in a session of its own", True, False)
case("child in a session of its own that ignores SIGHUP", True, True)
