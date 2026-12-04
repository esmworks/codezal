"""The terminal UI inside tmux, with this script as the terminal tmux runs in.

Usage: tui_tmux.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the first
that fails; without tmux it says so and passes.

tmux runs on a server of its own (its socket in a short-lived folder under /tmp, as a socket's path must be short) with no configuration file but the few
settings below, once with its mouse support off and once on. In each: keys reach codezal, a paste arrives as one
paste, a click and a drag reach it, and the text dragged over is copied to tmux's buffer with `SSH_TTY` set, as
on a remote machine where only the terminal can take it: tmux keeps the program's own clipboard sequence out
unless told to let it in, so codezal hands the text to tmux.
"""

import base64
import os
import shutil
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]
TMUX = shutil.which("tmux")
if not TMUX:
    print("tmux not found; skipped")
    print("exit status 0")
    sys.exit(0)

WORDS = "pick these words out"
provider = Provider(lambda body: WORDS)

for mouse in ("off", "on"):
    name = f"mouse-{mouse}"
    _, project, env = setup(SCRATCH, provider, name=name)
    sockets = tempfile.mkdtemp(prefix="cz", dir="/tmp")
    conf = os.path.join(SCRATCH, name, "tmux.conf")
    with open(conf, "w") as f:
        f.write(f"set -g mouse {mouse}\nset -g status off\nset -s escape-time 10\n")
    env.pop("COLORTERM", None)
    env["SSH_TTY"] = "/dev/ttyp9"
    tmux = [TMUX, "-S", os.path.join(sockets, "s"), "-f", conf]
    tui = Tui(tmux + ["new-session", EXE], env, project, rows=30, cols=100)
    try:
        tui.wait_text("Enter send", timeout=15)
        tui.type("hello\r")
        tui.wait_text(WORDS)

        tui.send("\x1b[200~one\ntwo\nthree\x1b[201~")
        tui.wait_text("[Pasted text #1 +2 lines]")
        tui.send("\x03")  # Ctrl-C clears the input
        tui.wait(lambda s: s.find("[Pasted") is None, f"{name}: the input is cleared")

        r, c = tui.screen.find(WORDS)
        x0, x1, y = c + 1, c + len(WORDS), r + 1  # the terminal counts from 1
        tui.send(f"\x1b[<0;{x0};{y}M\x1b[<32;{x0 + 5};{y}M\x1b[<32;{x1};{y}M\x1b[<0;{x1};{y}m")
        tui.wait_text(f"copied {len(WORDS)} chars")
        buffer = subprocess.run(tmux + ["show-buffer"], env=env, capture_output=True, text=True)
        check(buffer.stdout == WORDS, f"{name}: the dragged text is in tmux's buffer ({buffer.stdout!r})", tui.screen)
        # tmux sends it on to the terminal's clipboard, here this script.
        sent = ";" + base64.b64encode(WORDS.encode()).decode()
        tui.wait(lambda s: any(o.startswith("52;") and o.endswith(sent) for o in s.osc),
                 f"{name}: tmux sets the terminal's clipboard")

        tui.send("\x04")  # Ctrl-D quits codezal, and with it the session
        check(tui.exit() == 0, f"{name}: tmux ends cleanly")
    finally:
        subprocess.run(tmux + ["kill-server"], env=env, capture_output=True)
        tui.kill()
        shutil.rmtree(sockets, ignore_errors=True)
print("exit status 0")
