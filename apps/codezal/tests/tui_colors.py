"""The terminal UI's colours in terminals that take more or fewer of them.

Usage: tui_colors.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.

The panel behind your message is a 24-bit grey where the terminal says it takes 24-bit colour (COLORTERM). One
that says only 256 colours (TERM, as macOS Terminal and tmux do) gets the nearest grey of its palette and no
24-bit colour at all, as a 16-colour one does; with NO_COLOR set nothing is coloured.
"""

import os
import sys

sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]
provider = Provider(lambda body: "an answer")

# (name, variables, what the panel's background must be: a kind of colour and a test of its value)
CASES = [
    ("24-bit", {"TERM": "xterm-256color", "COLORTERM": "truecolor"}, "rgb", lambda v: v == (30, 41, 59)),
    ("256 colours", {"TERM": "xterm-256color"}, "256", lambda v: 232 <= v <= 255),
    ("16 colours", {"TERM": "xterm"}, None, None),
    ("no colour", {"TERM": "xterm-256color", "COLORTERM": "truecolor", "NO_COLOR": "1"}, None, None),
]

for name, variables, kind, value in CASES:
    _, project, env = setup(SCRATCH, provider, name=name.replace(" ", "-"))
    env.pop("COLORTERM", None)
    env.update(variables)
    tui = Tui([EXE], env, project, rows=24, cols=80)
    try:
        tui.wait_text("Enter send")
        tui.type("hello\r")
        tui.wait_text("an answer")
        s = tui.screen
        r, c = s.find("hello")
        bg = s.cell(r, c).bg
        if kind:
            check(bg is not None and bg[0] == kind and value(bg[1]), f"{name}: the panel behind your message is {bg}", s)
        if name != "24-bit":
            check("rgb" not in s.colors, f"{name}: no 24-bit colour is sent ({sorted(s.colors)})")
        if name == "no colour":
            check(not s.colors, f"{name}: nothing is coloured ({sorted(s.colors)})")
        tui.send("\x04")
        check(tui.exit() == 0, f"{name}: codezal exits cleanly")
    finally:
        tui.kill()
print("exit status 0")
