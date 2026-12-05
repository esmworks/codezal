"""The terminal UI's own settings in the config file, and code coloured by its language.

Usage: tui_settings.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.

`tui.theme` changes a colour of the screen and `tui.keys` moves an action to another key, which `/help` then
lists; a setting the UI does not know is said in the transcript and the UI starts all the same. A code block in
an answer is drawn in several colours once it is closed.
"""

import os
import sys

sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]
provider = Provider(lambda body: "Here:\n\n```rust\nfn main() { let x = \"hi\"; }\n```\n")
config = {"tui": {"theme": {"base": "dark", "colors": {"user": "#102030"}},
                  "keys": {"historySearch": "ctrl+f", "fly": "ctrl+x"}}}

_, project, env = setup(SCRATCH, provider, config=config)
tui = Tui([EXE], env, project, rows=80, cols=120)
try:
    tui.wait_text("Enter send")
    tui.wait_text("unknown action `fly`")
    s = tui.screen
    check(True, "a mistake in `tui` is said in the transcript and the UI starts")

    tui.type("hello\r")
    tui.wait_text("fn main")
    r, c = s.find("hello")
    bg = s.cell(r, c).bg
    check(bg == ("rgb", (16, 32, 48)), f"the theme's colour is behind your message ({bg})", s)
    r, c = s.find("fn main")
    colours = {cell.fg for cell in s.grid[r][c:] if cell.ch.strip()}
    check(len(colours) > 1, f"the rust code is drawn in several colours ({colours})", s)

    tui.send("\x06")  # Ctrl+F
    tui.wait_text("Ctrl+F older")
    check(True, "Ctrl+F, bound to historySearch, opens the search")
    tui.send("\x1b")
    tui.wait(lambda s: s.find("search:") is None, "Esc closes the search")
    tui.send("\x12")  # Ctrl+R, no longer bound
    tui.pump(0.5)
    check(s.find("search:") is None, "Ctrl+R no longer opens it", s)

    tui.type("/help\r")
    tui.wait_text("find an earlier message")
    r, _ = s.find("find an earlier message")
    check("Ctrl+F" in s.line(r), f"/help lists the key as bound: {s.line(r).strip()}", s)
    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly")
finally:
    tui.kill()
print("exit status 0")
