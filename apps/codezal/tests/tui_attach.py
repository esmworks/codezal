"""Files named with @ and pictures pasted as a path, in the terminal UI in a pseudo-terminal.

Typing @ lists the working folder's files without the ignored ones, and Tab puts the chosen path in the input; a
picture file's path pasted into the terminal (as dragging the file onto it does) goes in as [Image #1] and is sent
as a picture, scaled down by the agent when it is wider than providers take. Run again with a model set up
without image input, the message is refused and goes back into the input. The provider is played here: it
answers "answer <n> to <text> with <k> images <widths>", n counting the requests.

Usage: tui_attach.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.
"""

import base64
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
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
requests = [0]


def png(width, height):
    """A grey PNG, written by hand so the test needs nothing beyond Python."""

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    rows = b"".join(b"\x00" + bytes([128]) * width for _ in range(height))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 0, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows))
        + chunk(b"IEND", b"")
    )


def describe(message):
    c = message.get("content")
    if not isinstance(c, list):
        return (c or "").strip() + " with 0 images"
    text = " ".join(p.get("text", "") for p in c if p.get("type") == "text").strip()
    widths = []
    for p in c:
        if p.get("type") == "image_url":
            data = base64.b64decode(p["image_url"]["url"].split(",", 1)[1])
            widths.append(str(struct.unpack(">I", data[16:20])[0]) if data.startswith(b"\x89PNG") else "?")
    return f"{text} with {len(widths)} images {' '.join(widths)}".strip()


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        asked = describe(body["messages"][-1])
        requests[0] += 1
        n = requests[0]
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


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()

home, work = os.path.join(SCRATCH, "home"), os.path.join(SCRATCH, "work")
codezal_home = os.path.join(home, ".codezal")
os.makedirs(codezal_home)
os.makedirs(os.path.join(work, "src"))
os.makedirs(os.path.join(work, "target"))
for name, text in (("README.md", "hello"), ("src/main.rs", ""), ("target/READ_ME_NOT", ""), (".gitignore", "target/\n")):
    with open(os.path.join(work, name), "w") as f:
        f.write(text)
shots = os.path.join(SCRATCH, "my shots")
os.makedirs(shots)
picture = os.path.join(shots, "wide shot.png")
with open(picture, "wb") as f:
    f.write(png(3000, 20))


def configure(image_input):
    with open(os.path.join(codezal_home, "config.json"), "w") as f:
        json.dump(
            {
                "model": "m",
                "defaultMode": "full-access",
                "imageInput": image_input,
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

pid, fd, out, watchdog = 0, 0, b"", None


def start(image_input):
    global pid, fd, out, watchdog
    configure(image_input)
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(work)
        os.execve(EXE, [EXE], env)
    # Never wait forever: a key the TUI did not take would otherwise leave the test hanging.
    watchdog = threading.Timer(60, lambda p=pid: os.kill(p, 9))
    watchdog.daemon = True
    watchdog.start()
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 140, 0, 0))
    out = b""
    pump(1.5)


def stop():
    pump(0.5)
    send("\x04", 2)
    _, status = os.waitpid(pid, 0)
    watchdog.cancel()
    print("exit status", os.waitstatus_to_exitcode(status))
    return os.waitstatus_to_exitcode(status)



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


def send(keys, settle=0.3):
    os.write(fd, keys.encode())
    pump(settle)


def check(name, ok):
    print(f"{name}: {'ok' if ok else 'NO'}", flush=True)
    if not ok:
        os.kill(pid, 9)
        sys.exit(1)


ENTER, TAB = "\r", "\t"
PASTE_START, PASTE_END = "\x1b[200~", "\x1b[201~"

start(True)
mark = len(out)
send("look at @READ", 1.0)
check("@ lists the matching file", wait_for("@README.md", mark))
check("and not the ignored one", "READ_ME_NOT" not in text(mark))
send(TAB)
send("please" + ENTER)
check("Tab puts its path in the message", wait_for("answer 1 to look at @README.md please with 0 images", mark))

# A folder stays open for a name in it; Enter on it as typed sends the message.
pump(0.5)
mark = len(out)
send("in @sr", 1.0)
send(TAB)
send(ENTER)
check("Enter sends a folder as typed", wait_for("answer 2 to in @src/ with 0 images", mark))

pump(0.5)
mark = len(out)
send(PASTE_START + picture.replace(" ", "\\ ") + PASTE_END)
check("a pasted picture path becomes a label", wait_for("[Image #1]", mark))
send(" what is this" + ENTER)
check(
    "the picture is sent, scaled down to 2000 wide",
    wait_for("answer 3 to [Image #1] what is this with 1 images 2000", mark),
)
check("the first run ends", stop() == 0)

# A model without image input: the message is refused and goes back into the input. Its label goes on after the
# one kept in the messages typed before.
start(False)
mark = len(out)
send(PASTE_START + picture.replace(" ", "\\ ") + PASTE_END)
check("the next run's label goes on from the last", wait_for("[Image #2]", mark))
send(" again" + ENTER, 2.0)
check("a model without image input refuses it", wait_for("imageInput", mark))
check("nothing reaches the provider", requests[0] == 3)
# A character typed at the start of the input moves the whole line, so it is drawn again with what it holds.
mark = len(out)
send("\x1b[H", 0.3)
send("Z")
check("the message is back in the input", wait_for("Z[Image #2] again", mark, 3))
send("\x03")  # Ctrl+C clears the input, so Ctrl+D can quit
sys.exit(stop())
