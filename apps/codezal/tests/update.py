"""`codezal update`, against npm played here.

Usage: update.py <codezal executable> <scratch folder>. Exits non-zero with a message when a check fails.

The executable under test is built from source, so it is not in an npm package: `codezal update` finds the newer
release but says to update it the way it was installed rather than running a package manager.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
LATEST = {"version": "99.0.0"}
current = subprocess.run([EXE, "--version"], capture_output=True, text=True).stdout.split()[-1]


class Npm(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        data = json.dumps(LATEST).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        sys.exit(1)


http = ThreadingHTTPServer(("127.0.0.1", 0), Npm)
threading.Thread(target=http.serve_forever, daemon=True).start()
home = os.path.join(SCRATCH, "codezal")
env = dict(os.environ, CODEZAL_HOME=home, CODEZAL_UPDATE_URL=f"http://127.0.0.1:{http.server_port}/latest")


def update(*args):
    r = subprocess.run([EXE, "update", *args], capture_output=True, text=True, env=env, timeout=60)
    return r.returncode, r.stdout + r.stderr


code, out = update("--check")
check(code == 0 and f"codezal 99.0.0 is out; this is {current}." in out, out)
check(json.load(open(os.path.join(home, "update-check.json")))["latest"] == "99.0.0", "the answer was not kept")

code, out = update()
check(code != 0 and "was not installed from npm" in out and "cargo install --path apps/codezal" in out, out)

LATEST["version"] = current
code, out = update()
check(code == 0 and f"codezal {current} is the latest." in out, out)

LATEST["version"] = "not a version"
code, out = update("--check")
check(code != 0 and "cannot find the latest version" in out, out)
print("ok")
