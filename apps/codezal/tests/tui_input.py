"""Editing the input of the terminal UI, in a pseudo-terminal: Ctrl+W takes a word, Ctrl+R finds an earlier
message, Ctrl+G has an editor write the message, and `!command` runs a command whose output goes with the next
message. The provider is played here: it echoes the last message and keeps every request.

Usage: tui_input.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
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


BODIES = []


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        BODIES.append(body)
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
# The clipboard commands are stand-ins that keep what they are given, so the test leaves your clipboard alone.
bin_dir, clip = os.path.join(SCRATCH, "bin"), os.path.join(SCRATCH, "clip.txt")
os.makedirs(bin_dir)
for name in ("pbcopy", "xclip", "xsel", "wl-copy"):
    path = os.path.join(bin_dir, name)
    with open(path, "w") as f:
        f.write(f"#!/bin/sh\ncat > '{clip}'\n")
    os.chmod(path, 0o755)
editor = os.path.join(SCRATCH, "editor.sh")
with open(editor, "w") as f:
    f.write("#!/bin/sh\nprintf 'written in the editor\\n' > \"$1\"\n")
os.chmod(editor, 0o755)
env = {
    "VISUAL": editor,
    "SHELL": "/bin/sh",
    "PATH": bin_dir + os.pathsep + os.environ["PATH"],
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


ESC, ENTER = "\x1b", "\r"
CTRL_W, CTRL_R, CTRL_U, CTRL_G = "\x17", "\x12", "\x15", "\x07"


def last_message():
    content = BODIES[-1]["messages"][-1]["content"]
    if isinstance(content, list):
        return "\n".join(p.get("text", "") for p in content if isinstance(p, dict))
    return content


pump(1.5)
mark = len(out)
send("alpha beta gamma", 0.2)
send(CTRL_W, 0.2)
send("delta" + ENTER)
check("Ctrl+W took the last word", wait_for("echo alpha beta delta", mark))

mark = len(out)
send("second message" + ENTER)
check("another turn ran", wait_for("echo second message", mark))

mark = len(out)
send(CTRL_R, 0.3)
check("Ctrl+R opens the search", wait_for("Ctrl+R older", mark))
send("alp", 0.3)
check("the message holding the words is shown", wait_for("alpha beta delta", mark))
mark = len(out)
send(ENTER, 0.3)
send(" again" + ENTER)
check("Enter keeps it to change and send", wait_for("echo alpha beta delta again", mark))

mark = len(out)
send("!echo from-the-shell" + ENTER, 1.0)
check("!command runs and shows its output", wait_for("from-the-shell", mark))
check("and says it goes with the next message", wait_for("goes to the model with your next message", mark))
mark = len(out)
send("what did it say" + ENTER)
check("the next turn ran", wait_for("not a request to run it again", mark))
check("its output went with the message", "from-the-shell" in last_message() and "$ echo from-the-shell" in last_message())

mark = len(out)
send("!!important: a message" + ENTER)
check("!! sends a message that starts with !", wait_for("echo !important: a message", mark))

mark = len(out)
send("draft", 0.2)
send(CTRL_G, 1.5)
send(ENTER)
check("Ctrl+G has the editor write the message", wait_for("echo written in the editor", mark))

send("\x04", 2)
_, status = os.waitpid(pid, 0)
print("exit status", os.waitstatus_to_exitcode(status))
