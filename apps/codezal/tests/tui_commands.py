"""Session commands of the terminal UI, in a pseudo-terminal: /thinking lists the levels and shows the one picked,
/thinking <level> sets it, /rename names the session where /sessions lists it, /export writes the conversation as
Markdown next to the work, /copy takes the last answer, /status shows the model, mode and thinking level, and /diff
shows the working tree's change against HEAD and its untracked files, without sending anything to the model. A
newer release, which npm is played here to tell of, is installed on its own with the package manager that put codezal
where it is (a stand-in npm here, in a copy of codezal laid out as npm lays it out), the banner says so, and /update
does not install it twice. The provider is played here: it echoes the last message.

Usage: tui_commands.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.
"""

import fcntl
import json
import os
import pty
import re
import select
import shutil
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

    def do_GET(self):
        # npm's answer for the latest release.
        data = json.dumps({"name": "@esmworks/codezal", "version": "99.0.0"}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        REQUESTS.append(body)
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
with open(os.path.join(work, "notes.txt"), "w") as f:
    f.write("one\n")
git_identity = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]
subprocess.run(["git", *git_identity, "add", "notes.txt"], cwd=work, check=True)
subprocess.run(["git", *git_identity, "commit", "-q", "-m", "first"], cwd=work, check=True)
REQUESTS = []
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
# The clipboard commands are stand-ins that keep what they are given, so the test leaves your clipboard alone.
bin_dir, clip = os.path.join(SCRATCH, "bin"), os.path.join(SCRATCH, "clip.txt")
os.makedirs(bin_dir)
# Codezal where npm puts it, so it updates itself with npm; the stand-in npm keeps what it was asked and puts a
# "new release" in its place, as a program that says it is 99.0.0. The running one goes on as it was.
installed = os.path.join(SCRATCH, "npm", "lib", "node_modules", "@esmworks", "codezal", "node_modules", "@esmworks",
                         "codezal-test", "bin", "codezal")
os.makedirs(os.path.dirname(installed))
shutil.copy2(EXE, installed)
npm_args = os.path.join(SCRATCH, "npm-args.txt")
with open(os.path.join(bin_dir, "npm"), "w") as f:
    f.write(f"#!/bin/sh\necho \"$@\" > '{npm_args}'\necho added 1 package\n"
            f"printf '#!/bin/sh\\necho codezal 99.0.0\\n' > '{installed}.new'\n"
            f"chmod 755 '{installed}.new' && mv '{installed}.new' '{installed}'\n")
os.chmod(os.path.join(bin_dir, "npm"), 0o755)
for name in ("pbcopy", "xclip", "xsel", "wl-copy"):
    path = os.path.join(bin_dir, name)
    with open(path, "w") as f:
        f.write(f"#!/bin/sh\ncat > '{clip}'\n")
    os.chmod(path, 0o755)
env = {
    "PATH": bin_dir + os.pathsep + os.environ["PATH"],
    "HOME": home,
    "CODEZAL_HOME": os.path.join(home, ".codezal"),
    "FAKE_KEY": "k",
    "CODEZAL_UPDATE_URL": f"http://127.0.0.1:{server.server_port}/latest",
    "TERM": "xterm-256color",
    "LANG": "C.UTF-8",
}

pid, fd = pty.fork()
if pid == 0:
    os.chdir(work)
    os.execve(installed, [installed], env)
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


ESC, ENTER, UP, DOWN = "\x1b", "\r", "\x1b[A", "\x1b[B"

pump(1.5)
check("a newer release is installed and the banner says so",
      wait_for("codezal 99.0.0 is installed: start codezal again to use it", 0))
check("with the package manager that installed codezal",
      open(npm_args).read().strip() == "install -g @esmworks/codezal@latest")
check("whose output is kept out of the screen",
      "added 1 package" in open(os.path.join(home, ".codezal", "logs", "update.log")).read())
mark = len(out)
send("/update" + ENTER, 0.8)
check("/update does not install it twice", wait_for("codezal 99.0.0 is installed; start codezal again", mark))

mark = len(out)
send("hello there" + ENTER)
check("a turn ran", wait_for("echo hello there", mark))

mark = len(out)
send("/thinking" + ENTER)
check("/thinking lists the levels", wait_for("careful reasoning", mark))
mark = len(out)
send("high", 0.2)
send(ENTER, 0.8)
check("the level picked is set", wait_for("thinking: high", mark))
check("and shown by the model", wait_for("thinking high", mark))
mark = len(out)
send("/thinking max" + ENTER, 0.8)
check("/thinking <level> sets it", wait_for("thinking: max", mark))
mark = len(out)
send("/thinking hard" + ENTER, 0.8)
check("an unknown level is refused", wait_for("unknown thinking level hard", mark))

mark = len(out)
send("/rename  The   parser  work " + ENTER, 0.8)
check("/rename names the session", wait_for("session named: The parser work", mark))
mark = len(out)
send("/sessions" + ENTER, 1.0)
check("the list shows the name", wait_for("The parser work", mark))
send(ESC, 0.5)

mark = len(out)
send("/export" + ENTER, 0.8)
check("/export says where", wait_for("saved to", mark))
md = read("codezal-the-parser-work.md")
check("the file holds the conversation", md is not None and "## You" in md and "echo hello there" in md)
mark = len(out)
send("/export codezal-the-parser-work.md" + ENTER, 0.8)
check("/export leaves a file that is there", wait_for("is there already", mark))
check("and the file is as it was", read("codezal-the-parser-work.md") == md)

mark = len(out)
send("/copy" + ENTER, 0.8)
check("/copy takes the last answer", wait_for("copied 16 chars", mark))
check("the clipboard holds it", os.path.exists(clip) and open(clip).read() == "echo hello there")

mark = len(out)
send("/status" + ENTER, 0.8)
check("/status shows the model", wait_for("model m", mark))
check("and the mode", wait_for("mode full-access", mark))
check("and the thinking level", wait_for("thinking max", mark))
check("and that no MCP server is used", wait_for("mcp none", mark))

with open(os.path.join(work, "notes.txt"), "w") as f:
    f.write("two\n")
asked = len(REQUESTS)
mark = len(out)
send("/diff" + ENTER, 1.0)
check("/diff names the changed file", wait_for("diff --git a/notes.txt b/notes.txt", mark))
check("with the line removed and the one added", wait_for("-one", mark) and wait_for("+two", mark))
check("and the untracked files", wait_for("untracked files", mark) and wait_for("codezal-the-parser-work.md", mark))
mark = len(out)
send("/diff nothing-here.txt" + ENTER, 1.0)
check("/diff <path> keeps to the path", wait_for("no changes in nothing-here.txt against HEAD", mark))
check("nothing went to the model", len(REQUESTS) == asked)

send("\x04", 2)
_, status = os.waitpid(pid, 0)
print("exit status", os.waitstatus_to_exitcode(status))
