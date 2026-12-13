"""What the terminal UI's end-to-end scripts share: a terminal for codezal to draw on, and a provider to answer it.

`Screen` keeps the grid of cells a terminal would show, from the bytes codezal writes, so a script checks what is
on the screen rather than searching the byte stream: codezal sends only the cells that change, so a sentence is
rarely written in one piece. It knows the sequences codezal and tmux write; one it does not know fails the test,
so a new kind of output is noticed rather than drawn wrong. It also answers the questions a terminal is asked
(where the cursor is, which keyboard protocol it speaks) the way the script says.

`Tui` runs a program in a pseudo-terminal of a given size and environment and waits for conditions on its screen.
`Provider` is an OpenAI Chat Completions endpoint whose answers a function gives.

The scripts run with `python3 -I`, which leaves this folder out of the import path; they add it themselves.
"""

import codecs
import fcntl
import json
import os
import pty
import select
import signal
import struct
import sys
import termios
import threading
import time
import unicodedata
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def fail(what, screen=None):
    print("FAILED:", what)
    if screen is not None:
        print(screen.dump())
    sys.exit(1)


def check(ok, what, screen=None):
    if not ok:
        fail(what, screen)
    print("ok:", what)


def width(ch):
    if unicodedata.combining(ch) or ch in "​‍️":
        return 0
    return 2 if unicodedata.east_asian_width(ch) in "WF" else 1


class Cell:
    __slots__ = ("ch", "fg", "bg", "bold")

    def __init__(self, ch=" ", fg=None, bg=None, bold=False):
        self.ch, self.fg, self.bg, self.bold = ch, fg, bg, bold


class Screen:
    """A terminal's screen and modes, fed with what a program writes to it."""

    def __init__(self, rows, cols, keyboard_protocol=False, background=None, answers=True):
        self.rows, self.cols = rows, cols
        # How the terminal answers questions: whether it speaks the kitty keyboard protocol, its background colour
        # (r, g, b) if it tells it, and whether it answers anything at all.
        self.background = background
        self.answers = answers
        self.pushes = 0  # times the keyboard protocol was turned on
        self.grid = [[Cell() for _ in range(cols)] for _ in range(rows)]
        self.x = self.y = 0
        self.wrap = False
        self.fg = self.bg = None
        self.bold = False
        self.modes = set()  # private modes set with CSI ? n h, such as 1049, 1000, 2004
        self.keyboard = []  # the kitty keyboard protocol's stack of flags
        self.keyboard_protocol = keyboard_protocol
        self.colors = set()  # kinds of colour used: "16", "256", "rgb"
        self.osc = []  # operating system commands received, such as "52;c;<base64>"
        self.replies = b""  # answers to queries, for the harness to write back
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        self.pending = ""  # an escape sequence not yet complete

    # ---- reading what the program wrote ----

    def feed(self, data):
        text = self.pending + self.decoder.decode(data)
        self.pending = ""
        i = 0
        while i < len(text):
            c = text[i]
            if c == "\x1b":
                end = self.escape(text, i)
                if end is None:
                    self.pending = text[i:]
                    return
                i = end
                continue
            if c == "\r":
                self.x, self.wrap = 0, False
            elif c == "\n":
                self.line_feed()
            elif c == "\b":
                self.x = max(0, self.x - 1)
            elif c == "\t":
                self.x = min(self.cols - 1, (self.x // 8 + 1) * 8)
            elif c in "\x07\x00\x0e\x0f":
                pass
            elif ord(c) < 0x20:
                fail(f"control character {c!r} not known to the test terminal")
            else:
                self.put(c)
            i += 1

    def escape(self, t, i):
        """Handles the sequence at t[i]; returns where it ends, or None when it is not complete yet."""
        if i + 1 >= len(t):
            return None
        k = t[i + 1]
        if k == "[":
            j = i + 2
            while j < len(t) and not ("\x40" <= t[j] <= "\x7e"):
                j += 1
            if j >= len(t):
                return None
            self.csi(t[i + 2 : j], t[j])
            return j + 1
        if k in "]P_^X":
            # Ends at BEL (OSC only) or ST.
            j = i + 2
            while j < len(t):
                if k == "]" and t[j] == "\x07":
                    body, end = t[i + 2 : j], j + 1
                    break
                if t[j] == "\x1b" and j + 1 < len(t) and t[j + 1] == "\\":
                    body, end = t[i + 2 : j], j + 2
                    break
                j += 1
            else:
                return None
            if k == "]":
                self.osc.append(body)
                if body == "11;?" and self.background and self.answers:
                    r, g, b = self.background
                    self.replies += f"\x1b]11;rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}\x1b\\".encode()
            elif k != "P" or not body.startswith(("+q", "$q")):
                fail(f"string sequence ESC {k} {body[:40]!r} not known to the test terminal")
            return end
        if k in "()":
            return i + 3 if i + 2 < len(t) else None
        if k == "7":
            self.saved = (self.x, self.y)
        elif k == "8":
            self.x, self.y = getattr(self, "saved", (0, 0))
        elif k in "=>":
            pass  # keypad modes
        elif k == "M":
            self.y = max(0, self.y - 1)
        elif k == "c":
            self.__init__(self.rows, self.cols, self.keyboard_protocol, self.background, self.answers)
        else:
            fail(f"escape sequence ESC {k!r} not known to the test terminal")
        return i + 2

    def csi(self, params, final):
        self.wrap = False
        private = params[:1] if params[:1] in "?<>=" else ""
        body = params[len(private):]
        # Intermediate bytes (space, $ and the like) come before the final byte.
        inter = ""
        while body and body[-1] in " !\"#$%&'()*+,-./":
            inter = body[-1] + inter
            body = body[:-1]
        nums = [int(p) if p.isdigit() else None for p in body.split(";")] if body else []
        n = lambda k, d=1: nums[k] if len(nums) > k and nums[k] is not None else d
        if inter == " " and final == "q":
            return  # cursor shape
        if final == "u":
            if private == "?":
                if self.keyboard_protocol and self.answers:
                    self.replies += f"\x1b[?{self.keyboard[-1] if self.keyboard else 0}u".encode()
            elif private == ">":
                self.keyboard.append(n(0, 0))
                self.pushes += 1
            elif private == "<":
                for _ in range(n(0, 1)):
                    if self.keyboard:
                        self.keyboard.pop()
            elif private == "=":
                if self.keyboard:
                    self.keyboard[-1] = n(0, 0)
            else:
                self.x, self.y = getattr(self, "saved", (0, 0))
            return
        if private == "?" and final in "hl":
            for m in nums:
                (self.modes.add if final == "h" else self.modes.discard)(m)
            if 1049 in nums:
                self.clear()
            return
        if private:
            # Questions about the terminal (version, colour scheme, modes) that a terminal may leave unanswered,
            # and settings such as xterm's modifyOtherKeys.
            if (private, final) in {(">", "c"), (">", "q"), ("?", "n"), (">", "m"), ("?", "p"), ("?", "S")}:
                return
            fail(f"CSI {params}{final} not known to the test terminal")
        if final in "Hf":
            self.y, self.x = min(self.rows, n(0)) - 1, min(self.cols, n(1)) - 1
        elif final == "m":
            self.sgr(nums or [0])
        elif final == "J":
            mode = n(0, 0)
            if mode == 0:
                self.erase_line(self.y, self.x, self.cols)
                for r in range(self.y + 1, self.rows):
                    self.erase_line(r, 0, self.cols)
            elif mode == 1:
                for r in range(self.y):
                    self.erase_line(r, 0, self.cols)
                self.erase_line(self.y, 0, self.x + 1)
            else:
                self.clear()
        elif final == "K":
            mode = n(0, 0)
            a, b = {0: (self.x, self.cols), 1: (0, self.x + 1), 2: (0, self.cols)}[mode]
            self.erase_line(self.y, a, b)
        elif final == "A":
            self.y = max(0, self.y - n(0))
        elif final == "B":
            self.y = min(self.rows - 1, self.y + n(0))
        elif final == "C":
            self.x = min(self.cols - 1, self.x + n(0))
        elif final == "D":
            self.x = max(0, self.x - n(0))
        elif final == "G":
            self.x = min(self.cols, n(0)) - 1
        elif final == "d":
            self.y = min(self.rows, n(0)) - 1
        elif not self.answers and final in "nc":
            pass
        elif final == "n":
            if n(0, 0) == 6:
                self.replies += f"\x1b[{self.y + 1};{self.x + 1}R".encode()
        elif final == "c":
            self.replies += b"\x1b[?62;22c"
        elif final == "t":
            pass  # window operations
        elif final == "r":
            pass  # scrolling region: the whole screen is all codezal uses
        else:
            fail(f"CSI {params}{final} not known to the test terminal")

    def sgr(self, p):
        i = 0
        while i < len(p):
            v = p[i] if p[i] is not None else 0
            if v == 0:
                self.fg = self.bg = None
                self.bold = False
            elif v == 1:
                self.bold = True
            elif v == 22:
                self.bold = False
            elif v in (2, 3, 4, 5, 7, 8, 9, 23, 24, 25, 27, 28, 29, 59):
                pass
            elif 30 <= v <= 37 or 90 <= v <= 97:
                self.fg = ("16", v)
                self.colors.add("16")
            elif 40 <= v <= 47 or 100 <= v <= 107:
                self.bg = ("16", v)
                self.colors.add("16")
            elif v == 39:
                self.fg = None
            elif v == 49:
                self.bg = None
            elif v in (38, 48, 58):
                kind = p[i + 1] if i + 1 < len(p) else None
                if kind == 5:
                    color, i = ("256", p[i + 2]), i + 2
                elif kind == 2:
                    color, i = ("rgb", tuple(p[i + 2 : i + 5])), i + 4
                else:
                    fail(f"SGR {p} not known to the test terminal")
                if v != 58:
                    self.colors.add(color[0])
                    if v == 38:
                        self.fg = color
                    else:
                        self.bg = color
            else:
                fail(f"SGR {v} in {p} not known to the test terminal")
            i += 1

    def put(self, ch):
        w = width(ch)
        if w == 0:
            if self.x > 0:
                self.grid[self.y][self.x - 1].ch += ch
            return
        # A character written in the last column leaves the cursor there; the next one starts a new line.
        if self.wrap or self.x + w > self.cols:
            self.x, self.wrap = 0, False
            self.line_feed()
        self.grid[self.y][self.x] = Cell(ch, self.fg, self.bg, self.bold)
        if w == 2:
            self.grid[self.y][self.x + 1] = Cell("", self.fg, self.bg, self.bold)
        if self.x + w >= self.cols:
            self.x, self.wrap = self.cols - 1, True
        else:
            self.x += w

    def line_feed(self):
        if self.y < self.rows - 1:
            self.y += 1
        else:
            self.grid.pop(0)
            self.grid.append([Cell() for _ in range(self.cols)])

    def erase_line(self, r, a, b):
        for c in range(a, min(b, self.cols)):
            self.grid[r][c] = Cell(bg=self.bg)

    def clear(self):
        self.grid = [[Cell() for _ in range(self.cols)] for _ in range(self.rows)]

    def resize(self, rows, cols):
        grid = [[Cell() for _ in range(cols)] for _ in range(rows)]
        for r in range(min(rows, self.rows)):
            for c in range(min(cols, self.cols)):
                grid[r][c] = self.grid[r][c]
        self.grid, self.rows, self.cols = grid, rows, cols
        self.x, self.y = min(self.x, cols - 1), min(self.y, rows - 1)

    # ---- looking at the screen ----

    def line(self, r):
        return "".join(c.ch for c in self.grid[r])

    def text(self):
        return "\n".join(self.line(r) for r in range(self.rows))

    def find(self, needle):
        """The row and column of `needle`'s first cell, or None."""
        for r in range(self.rows):
            cells = self.grid[r]
            for c in range(self.cols):
                if cells[c].ch and "".join(x.ch for x in cells[c:]).startswith(needle):
                    return r, c
        return None

    def cell(self, r, c):
        return self.grid[r][c]

    def dump(self):
        bar = "+" + "-" * self.cols + "+"
        return "\n".join([bar] + ["|" + self.line(r).ljust(self.cols) + "|" for r in range(self.rows)] + [bar])


class Tui:
    """A program in a pseudo-terminal, with the screen it draws."""

    def __init__(self, argv, env, cwd, rows=30, cols=100, keyboard_protocol=False, background=None, answers=True):
        self.screen = Screen(rows, cols, keyboard_protocol, background, answers)
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(cwd)
            os.execve(argv[0], argv, env)
        self.set_size(rows, cols)
        self.status = None
        self.raw = b""

    def set_size(self, rows, cols):
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def resize(self, rows, cols):
        self.screen.resize(rows, cols)
        self.set_size(rows, cols)

    def pump(self, seconds):
        end = time.time() + seconds
        while True:
            left = end - time.time()
            r, _, _ = select.select([self.fd], [], [], max(0, min(left, 0.05)))
            if r:
                try:
                    data = os.read(self.fd, 65536)
                except OSError:
                    data = b""
                if not data:
                    return False
                self.raw += data
                self.screen.feed(data)
                if self.screen.replies:
                    os.write(self.fd, self.screen.replies)
                    self.screen.replies = b""
            elif left <= 0:
                return True

    def wait(self, ok, what, timeout=10):
        """Waits until `ok(screen)` holds; fails the test with the screen when it does not in time."""
        end = time.time() + timeout
        while time.time() < end:
            if ok(self.screen):
                print("ok:", what)
                return
            if not self.pump(0.1) and not ok(self.screen):
                fail(f"{what} (the program ended)", self.screen)
        fail(what, self.screen)

    def wait_text(self, needle, timeout=10):
        self.wait(lambda s: s.find(needle) is not None, f"{needle!r} on the screen", timeout)

    def wait_wrapped(self, needle, timeout=10):
        """Like `wait_text`, for text that may be wrapped onto the next rows: a message holding a path as long as
        the machine's temporary folder makes it."""
        flowing = lambda s: "".join(s.line(r) for r in range(s.rows))
        self.wait(lambda s: needle in flowing(s), f"{needle!r} on the screen", timeout)

    def send(self, data, settle=0.2):
        os.write(self.fd, data.encode() if isinstance(data, str) else data)
        self.pump(settle)

    def type(self, text, settle=0.3):
        for ch in text:
            self.send(ch, 0.02)
        self.pump(settle)

    def exit(self, timeout=10):
        """Waits for the program to end and returns its exit status."""
        end = time.time() + timeout
        while time.time() < end:
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                self.pump(0.2)
                self.status = os.waitstatus_to_exitcode(status)
                return self.status
            self.pump(0.1)
        os.kill(self.pid, signal.SIGKILL)
        fail("the program did not end", self.screen)

    def kill(self):
        try:
            os.kill(self.pid, signal.SIGKILL)
            os.waitpid(self.pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass


class Provider:
    """A Chat Completions endpoint. `answer(body)` gives the text of the reply, or a dict with `deltas`, `finish`
    and `usage` for anything else."""

    def __init__(self, answer, usage=None):
        self.bodies = []
        provider = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["content-length"])))
                provider.bodies.append(body)
                reply = answer(body)
                if isinstance(reply, str):
                    reply = {"deltas": [{"content": reply}]}
                self.send_response(200)
                self.send_header("content-type", "text/event-stream")
                self.end_headers()
                try:
                    for d in reply["deltas"]:
                        chunk = {"choices": [{"index": 0, "delta": d, "finish_reason": None}]}
                        self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
                    end = {"choices": [{"index": 0, "delta": {}, "finish_reason": reply.get("finish", "stop")}],
                           "usage": reply.get("usage", usage or {"prompt_tokens": 10, "completion_tokens": 2})}
                    self.wfile.write(b"data: " + json.dumps(end).encode() + b"\n\n")
                    self.wfile.write(b"data: [DONE]\n\n")
                except OSError:
                    pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_port}/v1"


def last_user_text(body):
    for m in reversed(body["messages"]):
        if m["role"] == "user":
            c = m.get("content")
            if isinstance(c, list):
                return " ".join(p.get("text", "") for p in c if isinstance(p, dict))
            return c or ""
    return ""


def setup(scratch, provider, config=None, name="run"):
    """A codezal home and a project folder under `scratch`, with the provider in the config; returns the home, the
    project folder and an environment to run codezal in."""
    base = os.path.join(scratch, name)
    home = os.path.join(base, "codezal")
    user = os.path.join(base, "home")
    project = os.path.join(base, "project")
    for d in (home, user, project):
        os.makedirs(d, exist_ok=True)
    cfg = {"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": provider.url}}
    cfg.update(config or {})
    with open(os.path.join(home, "config.json"), "w") as f:
        json.dump(cfg, f)
    env = {"PATH": os.environ["PATH"], "CODEZAL_AUTO_TITLE": "0", "HOME": user, "CODEZAL_HOME": home, "TERM": "xterm-256color",
           "LANG": "C.UTF-8", "COLORTERM": "truecolor"}
    return home, project, env
