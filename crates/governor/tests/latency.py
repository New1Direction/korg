"""Compare direct and governed warm HTTP/1.1 requests on loopback."""
import base64
import http.client
import http.server
import json
import os
from pathlib import Path
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlsplit


def measure(port, governed):
    if governed:
        proxy = urlsplit(os.environ["http_proxy"])
        conn = http.client.HTTPConnection(proxy.hostname, proxy.port)
        target = f"http://127.0.0.1:{port}/"
        auth = base64.b64encode(f"{proxy.username}:{proxy.password}".encode()).decode()
        headers = {"Proxy-Authorization": f"Basic {auth}"}
    else:
        conn = http.client.HTTPConnection("127.0.0.1", port)
        target, headers = "/", {}
    samples = []
    for i in range(220):
        before = time.perf_counter_ns()
        conn.request("GET", target, headers=headers)
        response = conn.getresponse()
        assert response.status == 200 and response.read() == b"ok"
        if i >= 20:
            samples.append((time.perf_counter_ns() - before) / 1000)
    conn.close()
    return samples


class Origin(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def setup(self):
        super().setup()
        self.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"ok")

    def log_message(self, *args):
        pass


if sys.argv[1] == "client":
    print(json.dumps(measure(int(sys.argv[2]), True)))
else:
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Origin)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as audit:
        direct = measure(server.server_port, False)
        proxied = json.loads(subprocess.check_output([
            sys.argv[1], "run", "--audit-dir", audit, "--", sys.executable,
            Path(__file__).resolve(), "client", str(server.server_port)]))
        for name, samples in [("direct", direct), ("governed", proxied)]:
            print(f"{name:8} p50 {statistics.median(samples):.1f} µs  p95 {sorted(samples)[189]:.1f} µs")
