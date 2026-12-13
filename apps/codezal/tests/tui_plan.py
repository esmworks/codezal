"""Plan mode in the terminal UI in a pseudo-terminal.

Shift+Tab goes through the modes to plan; a plan the model gives between <proposed_plan> lines is drawn under a
"Plan" heading, and once the turn ends the TUI asks whether to carry it out. Enter takes the mode the session was
in before (full access here) and sends the message that starts the work. The provider is played here: it answers
with a plan when the system prompt says plan mode is on, and otherwise "answer <n> to <message> planning=<bool>".

Usage: tui_plan.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the first
that fails.
"""

import fcntl
import json
import os
import pty
import re
import select
import struct
import sys
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
requests = [0]


def text_of(message):
    c = message.get("content")
    if isinstance(c, list):
        return " ".join(p.get("text", "") for p in c if isinstance(p, dict))
    return c or ""


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        asked = text_of(body["messages"][-1]).strip()
        planning = "Plan mode is on" in text_of(body["messages"][0])
        requests[0] += 1
        n = requests[0]
        if planning:
            reply = f"Plan {n} for {asked}.\n<proposed_plan>\n1. Change one thing\n2. Check it\n</proposed_plan>"
        else:
            reply = f"answer {n} to {asked} planning={planning}"
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for chunk in (
            {"choices": [{"index": 0, "delta": {"content": reply}, "finish_reason": None}]},
            {
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 2},
            },
        ):
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()

home, work = os.path.join(SCRATCH, "home"), os.path.join(SCRATCH, "work")
codezal_home = os.path.join(home, ".codezal")
os.makedirs(codezal_home)
os.makedirs(work)
with open(os.path.join(codezal_home, "config.json"), "w") as f:
    json.dump(
        {
            "model": "m",
            "defaultMode": "full-access",
            "provider": {
                "apiType": "openai",
                "baseUrl": f"http://127.0.0.1:{server.server_port}/v1",
                "apiKeyEnv": "FAKE_KEY",
            },
        },
        f,
    )
env = {
    "PATH": os.environ["PATH"],
    "CODEZAL_AUTO_TITLE": "0",
    "HOME": home,
    "CODEZAL_HOME": codezal_home,
    "FAKE_KEY": "k",
    "TERM": "xterm-256color",
    "LANG": "C.UTF-8",
}

pid, fd = pty.fork()
if pid == 0:
    os.chdir(work)
    os.execve(EXE, [EXE], env)
# Never wait forever: a key the TUI did not take would otherwise leave the test hanging.
watchdog = threading.Timer(90, lambda: os.kill(pid, 9))
watchdog.daemon = True
watchdog.start()
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 140, 0, 0))
out = b""


def pump(seconds):
    global out
    end = time.time() + seconds
    while time.time() < end:
        ready, _, _ = select.select([fd], [], [], 0.05)
        if ready:
            try:
                out += os.read(fd, 65536)
            except OSError:
                return


def text(since):
    plain = re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b" ", out[since:]).decode("utf-8", "replace")
    return re.sub(r"\s+", "", plain)


def wait_for(needle, since, seconds=10):
    end = time.time() + seconds
    while True:
        if re.sub(r"\s+", "", needle) in text(since):
            return True
        if time.time() > end:
            return False
        pump(0.1)


def send(keys, settle=0.2):
    os.write(fd, keys.encode())
    pump(settle)


def check(name, ok):
    print(f"{name}: {'ok' if ok else 'NO'}", flush=True)
    if not ok:
        os.kill(pid, 9)
        sys.exit(1)


ENTER, SHIFT_TAB = "\r", "\x1b[Z"

pump(1.5)
mark = len(out)
# Full access, auto, ask, plan: three presses from full access.
send(SHIFT_TAB, 0.5)
send(SHIFT_TAB, 0.5)
send(SHIFT_TAB, 0.5)
check("Shift+Tab goes on to plan mode", wait_for("mode: plan", mark))
mark = len(out)
send("add a flag" + ENTER)
check("the model plans", wait_for("Plan 1 for add a flag", mark))
check("the plan is drawn under a heading", wait_for("1. Change one thing", mark) and "proposed_plan" not in text(mark))
check("the TUI asks whether to carry it out", wait_for("Carry out the plan?", mark))
check("full access, the mode before, comes first", wait_for("Yes, with full access", mark))
mark = len(out)
send(ENTER)
check("Enter carries it out, out of plan mode", wait_for("answer 2 to Carry out the plan. planning=False", mark))

pump(1.0)
send("\x04", 2)
_, status = os.waitpid(pid, 0)
print("exit status", os.waitstatus_to_exitcode(status))
