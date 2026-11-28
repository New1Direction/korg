"""Run on macOS or a Linux host with user namespaces using python3 smoke.py /path/to/governor. Only loopback origins are used."""
import http.server
import json
import os
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import pty
import termios
import select

binary = Path(sys.argv[1]).resolve()


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        assert "Proxy-Authorization" not in self.headers
        self.server.seen.append(self.path)
        self.send_response(403 if self.path == "/deny" else 200)
        self.send_header("Content-Length", "6")
        self.end_headers()
        self.wfile.write(b"origin")

    def do_POST(self):
        if self.path == "/compressed-ok":
            self.server.received = (self.headers.get("Content-Encoding"),
                                    self.rfile.read(int(self.headers["Content-Length"])))
        self.do_GET()

    def log_message(self, *args):
        pass


def origin(tls=None):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.seen = []
    if tls:
        server.socket = tls.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp)
    audit = work / "audit"
    key, cert = work / "key.pem", work / "cert.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                    "-keyout", key, "-out", cert, "-days", "1", "-subj", "/CN=localhost",
                    "-addext", "subjectAltName=IP:127.0.0.1",
                    "-addext", "basicConstraints=critical,CA:FALSE"], check=True, capture_output=True)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    plain, encrypted = origin(), origin(tls)
    http = f"http://127.0.0.1:{plain.server_port}"
    https = f"https://127.0.0.1:{encrypted.server_port}"
    env = dict(os.environ, SSL_CERT_FILE=str(cert))

    def run(*cmd, options=(), mode="run", code=0, data=None):
        result = subprocess.run([binary, mode, "--audit-dir", audit, *options, "--", *cmd],
                                input=data, capture_output=True, timeout=12, env=env)
        assert result.returncode == code, (result.returncode, result.stderr)
        journal = Path(next(line.removeprefix("governor journal ") for line in
                            result.stderr.decode().splitlines() if line.startswith("governor journal ")))
        tip = result.stderr.decode().splitlines()[-1].split()[-1]
        subprocess.run([binary, "verify", journal, "--tip", tip], check=True, capture_output=True)
        return result.stdout, journal

    for url, server in [(http, plain), (https, encrypted)]:
        assert run("curl", "-fsS", url + "/ok")[0] == b"origin"
        before = list(server.seen)
        _, journal = run("curl", "-sS", "-d", "-----BEGIN PRIVATE KEY-----", url + "/blocked", code=125)
        assert server.seen == before and b"PRIVATE KEY" not in journal.read_bytes()
        assert any(json.loads(row)["kind"] == "trip" for row in journal.read_text().splitlines())

    def compress(data):
        return subprocess.run(["zstd", "-q", "-c"], input=data, capture_output=True, check=True).stdout

    post = ["curl", "-sS", "-H", "Content-Encoding: zstd", "--data-binary", "@-"]
    wire = compress(b'{"message":"hello"}')
    assert run(*post, https + "/compressed-ok", data=wire)[0] == b"origin"
    assert encrypted.received == ("zstd", wire)
    before = list(encrypted.seen)
    run(*post, https + "/blocked", data=compress(b"-----BEGIN PRIVATE KEY-----"), code=125)
    for payload, expected in [(wire[:-1], b"400"), (compress(b"x" * (8 * 1024 * 1024 + 1)), b"413")]:
        assert run(*post, "-o", "/dev/null", "-w", "%{http_code}", https + "/invalid", data=payload)[0] == expected
    assert encrypted.seen == before

    auth_probe = """import http.client, os, sys
from urllib.parse import urlsplit
url = urlsplit(os.environ["http_proxy"])
conn = http.client.HTTPConnection(url.hostname, url.port)
conn.request("GET", sys.argv[1])
assert conn.getresponse().status == 407
"""
    run(sys.executable, "-c", auth_probe, http + "/unauthenticated")
    assert "/unauthenticated" not in plain.seen
    run("curl", "-fsS", http + "/allowlist", options=("--allow-host", "elsewhere.invalid", "--block-limit", "1"), code=125)
    run("curl", "-sS", "-d", "abcdefghijklmnopqrstuvwxyz0123456789ABCDEF", http, options=("--entropy", "4"), code=125)
    run("/bin/sh", "-c", 'curl -s "$1/deny"; curl -s "$1/ok"; curl -s "$1/deny"', "agent", http, options=("--block-limit", "2"))
    marker = work / "survived"
    run("/bin/sh", "-c", '(sleep 0.6; touch "$2") & curl -s "$1/deny"; curl -s "$1/deny"; wait', "agent", http, marker, options=("--block-limit", "2"), code=125)
    time.sleep(0.7)
    assert not marker.exists()

    run("curl", "-fsS", "--noproxy", "*", http + "/bypass", code=7)
    assert "/bypass" not in plain.seen
    run("/bin/sh", "-c", 'if echo tamper >> "${SSL_CERT_FILE%/*}/journal.jsonl"; then exit 9; fi')
    if sys.platform == "darwin":
        run("/bin/sh", "-c", 'sleep 0.1; echo done', options=("--no-spawn",), code=128)
    run("/bin/sh", "-c", "exit 42", code=42)
    msg = b'{"jsonrpc":"2.0","id":1,"method":"ping"}\n'
    assert run("/bin/cat", mode="mcp", data=msg)[0] == msg
    assert run(binary, "mcp", "--", "/bin/cat", data=msg)[0] == msg
    assert run(binary, "mcp", "--", "/bin/cat", data=b'{"key":"-----BEGIN PRIVATE KEY-----"}\n', code=125)[0] == b""
    fake = work / "claude"
    fake.write_text("#!/usr/bin/env python3\nimport json, os, sys\nserver=json.load(open(sys.argv[2]))['mcpServers']['echo']\nos.execv(server['command'], [server['command'], *server['args']])\n")
    fake.chmod(0o700)
    config = '{"mcpServers":{"echo":{"command":"/bin/cat"}}}'
    output, journal = run(fake, "--mcp-config", config, data=msg)
    assert output == msg
    assert [json.loads(row)["detail"]["direction"] for row in journal.read_text().splitlines()
            if json.loads(row)["kind"] == "mcp_message"] == ["to_server", "from_server"]
    master, slave = pty.openpty()
    termios.tcsetwinsize(slave, (24, 100))
    watch = subprocess.Popen([binary, "watch", journal], stdin=slave, stdout=slave, stderr=slave)
    try:
        screen = b""
        until = time.monotonic() + 4
        while b"Governor" not in screen and time.monotonic() < until:
            if select.select([master], [], [], 0.15)[0]:
                screen += os.read(master, 8192)
        assert b"Governor" in screen, screen
        os.write(master, b"q")
        assert watch.wait(timeout=3) == 0
    finally:
        if watch.poll() is None:
            watch.kill()
            watch.wait()
        os.close(master)
        os.close(slave)
    _, journal = run("/bin/cat", mode="mcp", data=b'{"key":"-----BEGIN PRIVATE KEY-----"}\n', code=125)
    rows = journal.read_bytes().splitlines(keepends=True)
    journal.write_bytes(b"".join(rows[:-1]))
    assert subprocess.run([binary, "verify", journal, "--tip", json.loads(rows[-1])["entry_hash"]], capture_output=True).returncode
    journal.write_bytes(b"".join(rows).replace(b'"start"', b'"edited"', 1))
    assert subprocess.run([binary, "verify", journal], capture_output=True).returncode
    print("Passed HTTP, HTTPS, tripwires, process group kill, sandbox, MCP, verification and truncation checks.")
