"""Going back to a message from the terminal UI, in a pseudo-terminal: double Esc opens the list, the files go
back and forward again with /redo, "Conversation only" leaves them, and an Esc that cleared the input does not
count towards a double Esc. The provider is played here: it answers the first message with a bash call that
changes two files.

Usage: tui_rewind.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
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
        messages = body["messages"]
        if messages[-1]["role"] == "tool":
            delta, finish = {"content": "All changed."}, "stop"
        else:
            command = "echo two > kept.txt && echo new > made.txt"
            call = {
                "index": 0,
                "id": f"c{len(messages)}",
                "type": "function",
                "function": {"name": "bash", "arguments": json.dumps({"command": command})},
            }
            delta, finish = {"tool_calls": [call]}, "tool_calls"
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for chunk in (
            {"choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
            {
                "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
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
with open(os.path.join(work, "kept.txt"), "w") as f:
    f.write("one\n")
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


ESC, ENTER, DOWN = "\x1b", "\r", "\x1b[B"

pump(1.5)
mark = len(out)
send("change the files" + ENTER)
check("the turn ran", wait_for("All changed.", mark))
check("the files changed", read("kept.txt") == "two" and read("made.txt") == "new")

mark = len(out)
send("x", 0.2)
send(ESC, 0.1)
send(ESC, 1.0)
check("an Esc that cleared the input does not open the list", "Gobacktoamessage" not in text(mark))
send(ESC, 1.0)  # the first Esc stays alone after the 600 ms

mark = len(out)
send(ESC, 0.1)
send(ESC)
check("double Esc opens the list", wait_for("Go back to a message", mark))
check("the list has the message", wait_for("change the files", mark))
mark = len(out)
send(ENTER)
check("it asks about the files", wait_for("Conversation and files", mark))
mark = len(out)
send(ENTER)
check("it went back", wait_for("2 files changed", mark))
check("the files are back", read("kept.txt") == "one" and read("made.txt") is None)

send(ESC)  # clears the message put back in the input
mark = len(out)
send("/redo" + ENTER)
check("redo", wait_for("redone", mark))
check("the files are forward again", read("kept.txt") == "two" and read("made.txt") == "new")

send(ESC, 1.0)
mark = len(out)
send(ESC, 0.1)
send(ESC)
check("the list opens again", wait_for("Go back to a message", mark))
send(ENTER)
check("it asks again", wait_for("Conversation only", mark))
mark = len(out)
send(DOWN, 0.2)
send(ENTER)
check("conversation only went back", wait_for("went back", mark))
check("the files stayed", read("kept.txt") == "two" and read("made.txt") == "new")

send(ESC)
send("\x04", 2)
_, status = os.waitpid(pid, 0)
print("exit status", os.waitstatus_to_exitcode(status))
