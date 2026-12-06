"""The session picker of the terminal UI and its archive, in a pseudo-terminal.

Usage: tui_sessions.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.

Starting the UI and leaving without a message keeps no session. A session with a message is listed; Ctrl+A puts it
in the archive, which Tab reaches after this folder's sessions and every folder's, and Ctrl+A there takes it out.
"""

import os
import sys

sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, last_user_text, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]
ESC, TAB, CTRL_A, CTRL_D = "\x1b", "\t", "\x01", "\x04"

provider = Provider(lambda body: f"Answer to {last_user_text(body)}.")
home, project, env = setup(SCRATCH, provider)
sessions = os.path.join(home, "sessions")


def session_files():
    return [n for n in os.listdir(sessions) if n.endswith(".jsonl")] if os.path.isdir(sessions) else []


tui = Tui([EXE], env, project, rows=30, cols=110)
tui.wait_text("Enter send")
tui.send(CTRL_D)
check(tui.exit() == 0, "codezal exits cleanly")
check(session_files() == [], f"leaving without a message keeps no session: {session_files()}")

tui = Tui([EXE], env, project, rows=30, cols=110)
tui.wait_text("Enter send")
tui.type("tidy the parser\r")
tui.wait_text("Answer to tidy the parser.")
tui.type("/sessions\r")
tui.wait_text("Sessions · this folder")
tui.wait_text("tidy the parser")
tui.send(CTRL_A, 0.5)
tui.wait_text("no sessions in this folder")
tui.send(TAB, 0.5)
tui.wait_text("Sessions · all folders")
tui.send(TAB, 0.5)
tui.wait_text("Sessions · archived")
tui.wait_text("tidy the parser")
tui.wait_text("Ctrl+A take out")
tui.send(CTRL_A, 0.5)
tui.wait_text("nothing archived")
tui.send(TAB, 0.5)
tui.wait_text("Sessions · this folder")
tui.wait_text("tidy the parser")
tui.send(ESC, 0.3)
tui.send(ESC, 0.3)
tui.send(CTRL_D)
check(tui.exit() == 0, "codezal exits cleanly")
check(len(session_files()) == 1, f"the session with a message is kept: {session_files()}")
print("exit status 0")
