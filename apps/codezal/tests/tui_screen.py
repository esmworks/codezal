"""The terminal UI as a terminal shows it: what the screen holds after a turn, and how the program leaves the
terminal.

Usage: tui_screen.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.

A priced model's turn puts its cost in the status line. Wide characters (CJK, emoji) in an answer take two cells
each, and typed into the input they leave the cursor after them. A narrower or wider terminal is drawn anew at
its size. Quitting turns off every mode the program turned on and leaves the alternate screen.
"""

import os
import sys

sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]
ANSWER = "Hi 日本 😀 end"

provider = Provider(lambda body: ANSWER, usage={"prompt_tokens": 1000, "completion_tokens": 100})
# 1000 tokens in at $10 and 100 out at $20 per million.
home, project, env = setup(SCRATCH, provider, {"prices": {"fake::m": {"input": 10, "output": 20}}})
tui = Tui([EXE], env, project, rows=30, cols=100)
try:
    tui.wait_text("Enter send")
    tui.type("hello\r")
    tui.wait_text(ANSWER)
    s = tui.screen
    r, c = s.find(ANSWER)
    check(s.cell(r, c + 3).ch == "日" and s.cell(r, c + 4).ch == "" and s.cell(r, c + 5).ch == "本",
          "a wide character takes two cells", s)
    tui.wait_text("$0.012")
    status = s.find("$0.012")[0]
    check(status == s.rows - 1, "the cost is on the status line", s)

    tui.type("日本x")
    tui.wait_text("日本x")
    r, c = s.find("日本x")
    check((s.y, s.x) == (r, c + 5), f"the cursor follows wide characters typed (at {s.y},{s.x}, text at {r},{c})", s)
    tui.send("\x03")  # Ctrl-C clears the input
    tui.wait(lambda s: s.find("日本x") is None, "the input is cleared")

    for cols in (70, 130):
        tui.resize(30, cols)
        tui.wait(lambda s: (p := s.find("m · full-access")) is not None and p[1] + len("m · full-access") == cols,
                 f"the status line is drawn anew at {cols} columns")

    tui.send("\x04")  # Ctrl-D quits
    status = tui.exit()
    check(status == 0, f"codezal exits cleanly ({status})", tui.screen)
    left_on = tui.screen.modes & {1049, 1000, 1002, 1003, 1004, 1006, 1015, 2004}
    check(not left_on, f"no mode is left on: {sorted(left_on)}")
finally:
    tui.kill()
print("exit status 0")
