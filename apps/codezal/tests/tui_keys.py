"""What the terminal UI asks the terminal at start, and the keys that start a new line, in three terminals.

Usage: tui_keys.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the first
that fails.

A terminal that speaks the kitty keyboard protocol has it turned on while codezal runs and off when it quits, and
there Shift+Enter starts a new line; Alt+Enter does in any terminal. A terminal that gives its background colour
gets panels to suit it, light or dark, whatever COLORFGBG says. A terminal that answers nothing still gets the
UI within a moment, and what was typed while codezal waited for it is kept.
"""

import os
import sys
import time

sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, last_user_text, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]
provider = Provider(lambda body: f"got {len(last_user_text(body).splitlines())} lines")
SHIFT_ENTER = "\x1b[13;2u"  # as the kitty keyboard protocol sends it
ALT_ENTER = "\x1b\r"

# (name, how the terminal answers, the keys that start a new line, the panel colour expected)
CASES = [
    ("kitty-like, light", dict(keyboard_protocol=True, background=(255, 255, 255)), [SHIFT_ENTER, ALT_ENTER],
     (226, 232, 244)),
    ("plain, dark", dict(background=(0, 0, 0)), [ALT_ENTER, ALT_ENTER], (30, 41, 59)),
    ("silent", dict(answers=False), [ALT_ENTER, ALT_ENTER], (30, 41, 59)),
]

for name, terminal, newlines, panel in CASES:
    _, project, env = setup(SCRATCH, provider, name=name.replace(",", "").replace(" ", "-"))
    env["COLORFGBG"] = "15;0"  # says dark; the terminal's own answer wins
    started = time.time()
    tui = Tui([EXE], env, project, rows=24, cols=80, **terminal)
    try:
        tui.wait_text("Enter send", timeout=5)
        check(time.time() - started < 3, f"{name}: the UI is up in {time.time() - started:.1f}s")
        s = tui.screen
        protocol = terminal.get("keyboard_protocol", False)
        check(s.keyboard == ([1] if protocol else []) and s.pushes == (1 if protocol else 0),
              f"{name}: the keyboard protocol is {'on' if protocol else 'left alone'} ({s.keyboard})")
        tui.type("one")
        tui.send(newlines[0])
        tui.type("two")
        tui.send(newlines[1])
        tui.type("three")
        tui.wait(lambda s: (a := s.find("one")) and (b := s.find("two")) and (c := s.find("three"))
                 and (a[0] + 1, a[0] + 2) == (b[0], c[0]), f"{name}: each key started a new line")
        tui.send("\r")
        tui.wait_text("got 3 lines")
        r, c = s.find("one")
        bg = s.cell(r, c).bg
        check(bg == ("rgb", panel), f"{name}: the panel behind your message is {bg}", s)
        # With the protocol on, the terminal sends Esc and Ctrl+D as the protocol writes them.
        esc, ctrl_d = ("\x1b[27u", "\x1b[100;5u") if protocol else ("\x1b", "\x04")
        tui.type("leftover")
        tui.wait_text("leftover")
        tui.send(esc)
        tui.wait(lambda s: s.find("leftover") is None, f"{name}: Esc clears the input")
        tui.send(ctrl_d)
        check(tui.exit() == 0, f"{name}: codezal exits cleanly")
        check(s.keyboard == [], f"{name}: the keyboard protocol is off again ({s.keyboard})")
    finally:
        tui.kill()
# Typed at once, while codezal still waits for a terminal that answers nothing: the text is kept, not read as an
# answer and dropped.
_, project, env = setup(SCRATCH, provider, name="typed-early")
tui = Tui([EXE], env, project, rows=24, cols=80, answers=False)
try:
    tui.send("early words", settle=0)
    tui.wait_text("Enter send", timeout=5)
    tui.wait_text("early words")
    tui.send("\x1b")
    tui.wait(lambda s: s.find("early words") is None, "typed early: Esc clears the input")
    tui.send("\x04")
    check(tui.exit() == 0, "typed early: codezal exits cleanly")
finally:
    tui.kill()
print("exit status 0")
