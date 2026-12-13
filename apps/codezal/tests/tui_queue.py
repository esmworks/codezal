"""Messages that wait for the turn, and messages typed before, in the terminal UI in a pseudo-terminal.

Tab during a turn keeps a message until the turn ends and then sends it; Esc stops the turn and puts the waiting
message back in the input; ↑ and ↓ bring back the messages typed before, which are kept in a file. The provider
is played here: it answers each message slowly with "answer <n> to <message>", n counting the requests, so an
answer drawn again when the screen is redrawn is not taken for a new one.

Usage: tui_queue.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.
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
DELAY = 1.5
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
        requests[0] += 1
        n = requests[0]
        time.sleep(DELAY)
        try:
            self.send_response(200)
            self.send_header("content-type", "text/event-stream")
            self.end_headers()
            for chunk in (
                {"choices": [{"index": 0, "delta": {"content": f"answer {n} to {asked}"}, "finish_reason": None}]},
                {
                    "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 2},
                },
            ):
                self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
            self.wfile.write(b"data: [DONE]\n\n")
        except OSError:
            pass  # the turn was stopped and the agent closed the request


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


ESC, ENTER, TAB, UP, DOWN = "\x1b", "\r", "\t", "\x1b[A", "\x1b[B"

pump(1.5)
mark = len(out)
send("first" + ENTER)
send("second" + TAB)
check("Tab during a turn keeps the message", wait_for("after the turn: second", mark, 1))
check("it is sent once the turn ends", wait_for("answer 1 to first", mark) and wait_for("answer 2 to second", mark))

# ↑ twice brings back the message before the last one; Enter sends it again.
pump(0.5)
mark = len(out)
send(UP)
send(UP)
send(DOWN)
send(UP)
send(ENTER)
check("↑ brings back a message typed before", wait_for("answer 3 to first", mark))

pump(0.5)
mark = len(out)
send("third" + ENTER)
send("fourth" + TAB)
check("waiting again", wait_for("after the turn: fourth", mark, 1))
mark = len(out)
send(ESC, 1.0)
check("Esc puts the waiting message back", wait_for("back in the input", mark))
pump(DELAY + 0.5)
check("and does not send it", "answer5tofourth" not in text(mark))
mark = len(out)
send(ENTER)
check("Enter sends it from the input", wait_for("answer 5 to fourth", mark))

kept = [json.loads(l)["text"] for l in open(os.path.join(codezal_home, "prompt-history.jsonl"))]
check("the messages are kept in the file", kept == ["first", "second", "first", "third", "fourth"])

# A command in the history: ↑ goes on past it rather than into the command list it would open.
mark = len(out)
send("/help" + ENTER, 0.5)
send(UP)
send(UP)
send(ENTER)
check("↑ goes on past a command", wait_for("answer 6 to fourth", mark))

pump(1.0)
send("\x04", 2)
_, status = os.waitpid(pid, 0)
print("exit status", os.waitstatus_to_exitcode(status))
