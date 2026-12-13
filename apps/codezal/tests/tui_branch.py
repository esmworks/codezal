"""Branching from the terminal UI, in a pseudo-terminal: /branch lists the messages, picking one opens a branch
with that message back in the input, a message sent there is answered in the branch, and /branches lists both
as a tree and goes back to the conversation branched from. The provider is played here: it echoes the last
message.

Usage: tui_branch.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.
"""

import fcntl
import json
import os
import pty
import re
import select
import struct
import subprocess
import sys
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        last = body["messages"][-1]["content"]
        if isinstance(last, list):
            last = " ".join(p.get("text", "") for p in last if isinstance(p, dict))
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for chunk in (
            {"choices": [{"index": 0, "delta": {"content": f"echo {last}"}, "finish_reason": None}]},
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
os.makedirs(os.path.join(home, ".codezal"))
os.makedirs(work)
subprocess.run(["git", "init", "-q", work], check=True)
# What this checks happens in the folder itself, not in a worktree of a chat's own.
with open(os.path.join(home, ".codezal", "worktrees.json"), "w") as f:
    json.dump({"use": "never"}, f)
with open(os.path.join(home, ".codezal", "config.json"), "w") as f:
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
    "CODEZAL_HOME": os.path.join(home, ".codezal"),
    "FAKE_KEY": "k",
    "TERM": "xterm-256color",
    "LANG": "C.UTF-8",
}

pid, fd = pty.fork()
if pid == 0:
    os.chdir(work)
    os.execve(EXE, [EXE], env)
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
    """Whether `needle` (spaces ignored) is drawn after byte `since` within `seconds`."""
    end = time.time() + seconds
    while True:
        if re.sub(r"\s+", "", needle) in text(since):
            return True
        if time.time() > end:
            return False
        pump(0.1)


def send(keys, settle=0.3):
    os.write(fd, keys.encode())
    pump(settle)


def read(name):
    path = os.path.join(work, name)
    if not os.path.exists(path):
        return None
    with open(path) as f:
        return f.read().strip()


def check(name, ok):
    print(f"{name}: {'ok' if ok else 'NO'}", flush=True)
    if not ok:
        os.kill(pid, 9)
        sys.exit(1)


ESC, ENTER, UP = "\x1b", "\r", "\x1b[A"

pump(1.5)
mark = len(out)
send("first" + ENTER)
check("the first turn ran", wait_for("echo first", mark))
# The answer is drawn a moment before its turn ends, and a message sent while a turn runs steers it instead of
# starting the next; a slow runner showed that gap.
pump(1.5)
mark = len(out)
send("second" + ENTER)
check("the second turn ran", wait_for("echo second", mark))
pump(1.5)

mark = len(out)
send("/branch" + ENTER)
check("/branch lists the messages", wait_for("Branch before a message", mark))
check("the list has the newest message", wait_for("second", mark))
mark = len(out)
send(ENTER, 1.0)
check("a branch opened", wait_for("a branch from before that message", mark))
send(ESC)  # clears the message put back in the input
mark = len(out)
send("third" + ENTER)
check("the branch answers", wait_for("echo third", mark))
pump(1.5)

mark = len(out)
send("/branches" + ENTER)
check("/branches lists the branches", wait_for("Branches of this conversation", mark))
check("the branch is under the conversation", wait_for("└", mark))
mark = len(out)
send(UP, 0.2)
send(ENTER, 1.0)
check("the conversation branched from opens again", wait_for("echo second", mark))
check("without the branch's message", "echothird" not in text(mark))

send("\x04", 2)
_, status = os.waitpid(pid, 0)
print("exit status", os.waitstatus_to_exitcode(status))
