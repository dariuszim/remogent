"""End-to-end check of a built binary, over the real network:
python3 test_e2e.py path/to/latchbell [--service]
--service installs, uses and removes permanent access on THIS machine; meant for CI and throwaway systems."""
import json
import os
import queue
import re
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

EXE = str(Path(sys.argv[1]).resolve())
WIN = os.name == "nt"
sys.stdout.reconfigure(encoding="utf-8")


class Proc:
    def __init__(self, *args, **env):
        self.p = subprocess.Popen([EXE, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                  encoding="utf-8", env={**os.environ, "LATCHBELL_LANG": "en", **env})
        self.q, self.seen = queue.Queue(), ""
        threading.Thread(target=lambda: [self.q.put(l) for l in self.p.stdout], daemon=True).start()

    def say(self, s):
        self.p.stdin.write(s + "\n")
        self.p.stdin.flush()

    def expect(self, pattern, timeout=60):
        end = time.time() + timeout
        while not (m := re.search(pattern, self.seen)):
            try:
                self.seen += self.q.get(timeout=max(0.01, end - time.time()))
            except queue.Empty:
                raise AssertionError(f"no {pattern!r} in:\n{self.seen}")
        self.seen = self.seen[m.end():]
        return m


class Agent(Proc):
    n = 0

    def start(self, tool, **args):
        self.n += 1
        self.say(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": "tools/call", "params": {"name": tool, "arguments": args}}))
        return self.n

    def result(self, n, timeout=90):
        m = json.loads(self.expect(rf'(?m)^.*"id":{n}\D.*$', timeout)[0])["result"]
        return m["isError"], m["content"][0]["text"]

    def ok(self, tool, **args):
        err, text = self.result(self.start(tool, **args))
        assert not err, text
        return text

    def fails(self, tool, **args):
        err, text = self.result(self.start(tool, **args))
        assert err, text
        return text


def connect(agent, host, answer):
    code = host.expect(r"[0-9A-Z]{4}(-[0-9A-Z]{4}){3}")[0]
    n = agent.start("connect", target=code.lower())
    host.expect("Allow it")
    for typo in code + answer, "":  # neither consent nor refusal: asks again
        host.say(typo)
        host.expect("is not an answer")
    host.say(answer)
    return code, agent.result(n)


def adhoc(tmp):
    a = Agent("mcp", LATCHBELL_HOME=str(tmp / "a"))
    assert "neither" in a.fails("connect", target="nope")
    assert "not connected" in a.fails("exec", computer="x", command="id")

    h = Proc("share", "5", LATCHBELL_HOME=str(tmp / "h"))
    code, (err, text) = connect(a, h, "no")
    assert err and "declined" in text, text
    assert "declined" in a.fails("connect", target=code)  # refused again without bothering the owner
    h.say("q")
    h.expect("has ended")
    assert h.p.wait(15) == 0

    h = Proc("share", "5", LATCHBELL_HOME=str(tmp / "h"))
    code, (err, text) = connect(a, h, "yes")
    assert not err, text
    c = json.loads(text)["computer"]
    print(text)

    # one-shot commands: a code works as a name, output is tidied, the exit code and the full output are kept
    h2 = Proc("share", "5", LATCHBELL_HOME=str(tmp / "h2"))
    code2 = h2.expect(r"[0-9A-Z]{4}(-[0-9A-Z]{4}){3}")[0]

    def cli(*args, stdin=""):
        return subprocess.run([EXE, *args], input=stdin, capture_output=True, encoding="utf-8", timeout=90, env={**os.environ, "LATCHBELL_LANG": "en", "LATCHBELL_HOME": str(tmp / "c")})

    threading.Thread(target=lambda: (h2.expect("Allow it"), h2.say("yes"))).start()
    r = cli("connect", code2)
    assert r.returncode == 0 and "elevated" in r.stdout, r
    r = cli("x", code2, "30", stdin="echo 'a  \"b\"   '\necho ''\necho ''\necho ż\nexit 3\n")
    assert (r.returncode, r.stdout) == (3, 'a  "b"\n\nż\n[exit 3]\n'), r
    r = cli("x", code2, stdin="'x' * 300000" if WIN else "head -c 300000 /dev/zero | tr '\\0' x")
    full = Path(re.search(r"full output: (.*) \.\.\.\]", r.stdout)[1])
    assert len(r.stdout) < 6500 and full.stat().st_size >= 300000
    (tmp / "cp.txt").write_text("cp")
    r = cli("cp", str(tmp / "cp.txt"), f"{code2}:{tmp / 'cp2.txt'}")
    assert r.returncode == 0 and (tmp / "cp2.txt").read_text() == "cp", r
    assert cli("x", "nope", stdin="echo hi").returncode == 1
    h2.say("q")

    # another agent with the same code gets nothing once one is approved
    b = Agent("mcp", LATCHBELL_HOME=str(tmp / "b"))
    assert "declined" in b.fails("connect", target=code)

    def run(cmd, **kw):
        return a.ok("exec", computer=c, command=cmd, **kw)

    assert run("echo zażółć; exit 3").replace("\r", "") == "exit 3\nzażółć\n"
    h.expect(r"\$ echo zażółć; exit 3")
    quotes = "$x = 'a  \"b\"'\nWrite-Output $x" if WIN else "x='a  \"b\"'\necho \"$x\""
    assert run(quotes).replace("\r", "") == 'exit 0\na  "b"\n'
    assert run("cmd /c exit 7" if WIN else "(exit 7)").startswith("exit 7")
    assert not run("Get-Item C:\\nope" if WIN else "ls /nope").startswith("exit 0")
    assert "omitted" in run("'x' * 300000" if WIN else "head -c 300000 /dev/zero | tr '\\0' x")
    t = time.time()
    assert "timed out" in run("ping -n 60 127.0.0.1" if WIN else "sleep 60; true", timeout=2) and time.time() - t < 20

    src, back = tmp / "src.bin", tmp / "back.bin"
    src.write_bytes(os.urandom(5_000_000))
    remote = str(tmp / "new folder ż" / "dst.bin")
    for _ in range(2):  # create, then replace
        a.ok("upload", computer=c, local_path=str(src), remote_path=remote)
    a.ok("download", computer=c, remote_path=remote, local_path=str(back))
    assert back.read_bytes() == src.read_bytes()
    a.fails("download", computer=c, remote_path=str(tmp), local_path=str(tmp / "z"))
    a.fails("upload", computer=c, local_path=str(src), remote_path=str(tmp))
    assert not list(tmp.glob("**/*.latchbell-*"))

    # calls run in parallel; stopping the share kills what is running and cuts the agent off
    mark = tmp / "mark"
    n = a.start("exec", computer=c, timeout=100, command=f"Start-Sleep 8; New-Item '{mark}'" if WIN else f"sleep 8; touch '{mark}'")
    run("echo ok")
    if WIN:
        h.say("q")
    else:
        h.p.send_signal(signal.SIGHUP)  # as when the terminal window is closed
    h.expect("has ended")
    assert "CONNECTION LOST" in a.result(n)[1]
    h.p.wait(15)
    time.sleep(9)
    assert not mark.exists(), "command outlived the session"
    assert "not connected" in a.fails("exec", computer=c, command="echo hi")
    b.p.stdin.close()
    a.p.stdin.close()
    assert a.p.wait(15) == 0


def service(tmp):
    a = Agent("mcp", LATCHBELL_HOME=str(tmp / "a"))
    h = Proc("pair")
    _, (err, text) = connect(a, h, "yes")
    assert not err, text
    c = json.loads(text)["computer"]
    h.expect("Done", 60)
    assert h.p.wait(20) == 0

    def soon(cmd):
        for _ in range(6):
            err, text = a.result(a.start("exec", computer=c, command=cmd))
            if not err:
                return text
            time.sleep(3)
        raise AssertionError(text)

    print(soon("whoami"))
    a.p.stdin.close()
    a.p.wait(15)
    a = Agent("mcp", LATCHBELL_HOME=str(tmp / "a"))  # a new agent process needs no code
    assert soon("echo again").startswith("exit 0")
    b = Agent("mcp", LATCHBELL_HOME=str(tmp / "b"))  # another agent that learned the id is refused
    (tmp / "b").mkdir(exist_ok=True)
    (tmp / "b/computers.json").write_text((tmp / "a/computers.json").read_text())
    b.fails("exec", computer=c, command="echo hi")

    # `update` from a newer file replaces the installed program, and the running service switches to it
    newer = tmp / ("newer.exe" if WIN else "newer")
    newer.write_bytes(Path(EXE).read_bytes() + b"\0")
    newer.chmod(0o755)
    pid = "(Get-CimInstance Win32_Process -Filter \"ProcessId=$PID\").ParentProcessId" if WIN else "echo $PPID; readlink /proc/$PPID/exe"
    before = soon(pid)
    out = subprocess.run([str(newer), "update"], capture_output=True, encoding="utf-8", timeout=60, env={**os.environ, "LATCHBELL_LANG": "en"})
    assert out.returncode == 0 and "Updated" in out.stdout, out
    time.sleep(8)
    after = soon(pid)
    print(before, after)
    assert before != after if WIN else before == after, "the service did not restart in place"
    installed = Path("C:/Program Files/Latchbell/latchbell.exe" if WIN else "/usr/local/bin/latchbell")
    assert installed.read_bytes() == newer.read_bytes()

    # pairing a second agent leaves exactly one service
    d = Agent("mcp", LATCHBELL_HOME=str(tmp / "d"))
    h = Proc("pair")
    _, (err, text) = connect(d, h, "yes")
    assert not err, text
    h.expect("Done", 60)
    assert h.p.wait(20) == 0
    time.sleep(6)
    after = soon(pid)
    count = ["powershell", "-NoProfile", "-Command", "@(Get-CimInstance Win32_Process -Filter \"Name='latchbell.exe'\" | ? { $_.CommandLine -like '* service*' }).Count"] \
        if WIN else ["pgrep", "-fc", "^/usr/local/bin/latchbell service$"]
    n = subprocess.run(count, capture_output=True, text=True).stdout.strip()
    assert n == "1", f"{n} services running"

    # revoking cuts off a connected agent at once, and uninstall still works afterwards
    (Path("C:/Program Files/Latchbell") if WIN else Path("/etc/latchbell")).joinpath("allowed").unlink()
    time.sleep(3)
    a.fails("exec", computer=c, command="echo hi")
    u = Proc("uninstall")
    u.expect("revoked")
    a.fails("exec", computer=c, command="echo hi")
    time.sleep(3)
    left = subprocess.run(["tasklist", "/fi", f"PID eq {after.split()[-1]}"] if WIN else ["ps", "-p", after.split()[2]], capture_output=True, text=True)
    assert "latchbell" not in left.stdout, left.stdout
    for x in a, b, d:
        x.p.stdin.close()


with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
    (service if "--service" in sys.argv else adhoc)(Path(d))
print("ok")
