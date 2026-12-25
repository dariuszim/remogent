"""End-to-end check against a real sshd in Docker: python3 test_e2e.py [docker-context]"""
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

tmp = Path(tempfile.mkdtemp(prefix="remogent"))
os.environ["REMOGENT_HOME"] = str(tmp / "home")
os.environ["PATH"] = f"{tmp}/bin:{os.environ['PATH']}"
import remogent as r  # noqa: E402  (reads REMOGENT_HOME)

DOCKER = ["docker", *(["--context", sys.argv[1]] if len(sys.argv) > 1 else [])]
BOX = f"remogent-e2e-{os.getpid()}"
IMAGE = os.environ.get("IMAGE", "debian:stable-slim")


def docker(*a, **kw):
    return subprocess.run([*DOCKER, *a], check=True, text=True, stdout=subprocess.PIPE, **kw).stdout.strip()


def askpass(answer):
    # Only the dialog itself is faked; ssh-keygen still runs the real remogent.py.
    p = tmp / "bin/osascript"
    p.parent.mkdir(exist_ok=True)
    p.write_text(f"#!/bin/sh\nprintf '%s' \"$3\" >'{tmp}/shown'\n{answer}\n")
    p.chmod(0o700)


def refused(fn, *a, text=""):
    try:
        fn(*a)
    except r.Refused as e:
        assert text in str(e), e
    else:
        raise AssertionError(f"{fn.__name__}{a} should have been refused")


def raw(d, meta, request, opts=(), stdin=""):
    argv = r.ssh_argv(d, meta, request)
    p = subprocess.run([argv[0], *opts, *argv[1:]], capture_output=True, text=True, input=stdin)
    return p.returncode, p.stdout + p.stderr


def main():
    r.HOME.mkdir(parents=True)
    r.run("ssh-keygen", "-q", "-t", "ed25519", "-N", "correct horse", "-f", r.CA, check=True)
    docker("run", "-d", "--name", BOX, "-p", "127.0.0.1::22", IMAGE, "sleep", "infinity")
    docker("exec", BOX, "sh", "-c", "apt-get update -qq && apt-get install -yqq openssh-server sudo procps socat cron "
           "bsdutils >/dev/null 2>&1; mkdir -p /run/sshd; /usr/sbin/sshd; "
           "useradd -m bystander")
    ca = Path(f"{r.CA}.pub").read_text().strip()
    script = Path("host-install.sh").read_text()
    for _ in range(2):  # must be re-runnable
        print(docker("exec", BOX, "bash", "-c", script, "host-install.sh", "box", ca))
    port = int(docker("port", BOX, "22").splitlines()[0].rsplit(":", 1)[1])
    key = docker("exec", BOX, "cat", "/etc/ssh/ssh_host_ed25519_key.pub").split()
    r.KNOWN.write_text(f"box {key[0]} {key[1]}\nother {key[0]} {key[1]}\n")
    at = {"address": "127.0.0.1", "port": port}
    r.HOSTS.write_text(r.json.dumps({"box": at, "other": at}))
    time.sleep(1)

    # approval
    askpass("exit 1")
    refused(r.request_session, "box", "diag", "x", text="not approved")
    askpass("echo wrong")
    refused(r.request_session, "box", "diag", "x", text="not approved")
    assert not r.open_sessions()
    askpass("echo correct horse")
    refused(r.request_session, "nope", "diag", "x")
    refused(r.request_session, "box", "diag", "x", 61)
    refused(r.exec_, "../..", "id")

    # no syslog: refuse to run anything unlogged
    s = r.request_session("box", "diag", "x")["session"]
    assert "audit log" in r.exec_(s, "id")
    docker("exec", "-d", BOX, "socat", "-u", "-b", "70000", "UNIX-RECV:/dev/log,mode=666", "CREATE:/tmp/audit")
    time.sleep(1)

    # expiry is enforced by the host, for running commands and for new ones (takes a minute, so in parallel)
    e = r.session(r.request_session("box", "admin", "x", 1)["session"])
    expired = []

    def run_past_expiry():
        start = time.time()
        # a connection opened in time must not outlive the certificate either
        master = subprocess.Popen(["ssh", "-M", "-S", str(tmp / "m"), "-N", *r.ssh_argv(*e, "x")[1:-1]])
        time.sleep(2)
        assert raw(*e, "5 id -un", ["-S", str(tmp / "m")]) == (0, "root\n")
        expired.extend([raw(*e, "600 sleep 4343")[0], time.time() - start,
                        raw(*e, "5 id", ["-S", str(tmp / "m")])])
        master.kill()

    expiry = threading.Thread(target=run_past_expiry)
    expiry.start()

    # diag
    s = r.request_session("box", "diag", "logi\nHost: fake")["session"]
    assert "\nHost: fake" not in (tmp / "shown").read_text()
    out = r.exec_(s, "id -un; exit 3")
    assert out == "exit 3\nremogent-diag\n", out
    assert "exit 0" not in r.exec_(s, "sudo -n true")
    assert r.exec_(s, "echo a\necho 'b  c'") == "exit 0\na\nb  c\n"
    assert "timed out" in r.exec_(s, "sleep 20", 1)
    assert "bytes omitted" in r.exec_(s, "head -c 300000 /dev/zero | tr '\\0' x")
    assert "too long" in r.exec_(s, "#" * 7001)
    assert "too long" in r.exec_(s, ": " + "\u0080" * 2000 + "; echo HIDDEN")
    d, meta = r.session(s)
    assert raw(d, {**meta, "scope": "admin"}, "5 id")[0] == 255, "diag certificate must not open admin"
    assert raw(d, meta, "id")[0] == 126
    assert "SNEAKY" not in raw(d, meta, "5 bash", stdin="echo SNEAKY\n")[1], "stdin must not reach the command"
    assert "not allowed" in r.exec_(s, "echo '* * * * * id' | crontab -")
    docker("exec", "-u", "bystander", BOX, "sh", "-c", "echo '* * * * * id' | crontab -")

    # a certificate for another host is rejected
    o = r.request_session("other", "diag", "x")["session"]
    assert raw(*r.session(o), "5 id")[0] == 255

    # a wrong host key is rejected
    good = r.KNOWN.read_text()
    fake = Path(f"{r.CA}.pub").read_text().split()
    r.KNOWN.write_text(f"box {fake[0]} {fake[1]}\n")
    assert raw(d, meta, "5 id")[0] == 255
    r.KNOWN.write_text(good)

    # admin; closing stops a running command
    a = r.request_session("box", "admin", "x")["session"]
    assert r.exec_(a, "id -un") == "exit 0\nroot\n"
    shutil.copytree(r.SESSIONS / a, tmp / "stolen")
    stolen = tmp / "stolen", r.session(a)[1]
    assert raw(*stolen, "5 id -un") == (0, "root\n")
    t = threading.Thread(target=r.exec_, args=(a, "sleep 4242", 600))
    t.start()
    time.sleep(2)
    assert "4242" in docker("exec", BOX, "ps", "ax")
    assert r.close_session(a) == "closed"
    t.join(15)
    assert not t.is_alive() and "sleep 4242" not in docker("exec", BOX, "ps", "ax")
    refused(r.exec_, a, "id")
    code, out = raw(*stolen, "5 id")
    assert code == 126 and "session closed" in out, out
    assert r.close_session(s) == "closed"  # diag can close too

    # a failed close is reported and can be retried
    f = r.request_session("other", "diag", "x")["session"]
    refused(r.close_session, f, text="NOT closed")
    assert f in r.open_sessions()

    # malformed input does not stop the MCP server
    bad = '\n5\n{"id":1,"method":"tools/call","params":[1]}\n' + "[" * 200000 + '\n{"id":2,"method":"ping"}\n'
    p = subprocess.run([sys.executable, r.ASKPASS, "mcp"], input=bad, capture_output=True, text=True)
    assert p.returncode == 0 and '"id": 2, "result": {}' in p.stdout, p

    expiry.join()
    code, took, late = expired
    assert late[0] == 126 and "expired" in late[1], late
    assert code == 124 and took < 70, expired
    assert raw(*e, "5 id")[0] != 0

    audit = docker("exec", BOX, "cat", "/tmp/audit")
    assert f"session={s} user=remogent-diag" in audit and "sleep\\ 4242" in audit
    print("ok")


try:
    main()
finally:
    subprocess.run([*DOCKER, "rm", "-f", BOX], capture_output=True)
    shutil.rmtree(tmp)
