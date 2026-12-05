"""Notices that codezal waits for the person, sent only while the terminal is out of focus.

Usage: tui_notify.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.

The UI asks the terminal to report focus. Before the terminal has said anything about focus a finished turn sends
no notice, since a terminal that never reports it would otherwise notify for every turn in front of the person.
Once it reports losing focus, a finished turn and a permission request each send an OSC 9 (the terminal here
calls itself WezTerm, which shows those); with focus back, or a turn the person stopped, nothing is sent.
"""

import json
import os
import sys
import time

sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, last_user_text, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]


def answer(body):
    messages = body["messages"]
    if messages[-1]["role"] == "tool":
        return "Ran it."
    text = last_user_text(body)
    # Slow enough for the terminal to lose focus while the turn runs.
    if text.startswith(("slow", "run")):
        time.sleep(1.5)
    if text.startswith("run"):
        call = {"index": 0, "id": "c1", "type": "function",
                "function": {"name": "bash", "arguments": json.dumps({"command": "echo notified"})}}
        return {"deltas": [{"tool_calls": [call]}], "finish": "tool_calls"}
    return f"Answer to {text}."


provider = Provider(answer)
_, project, env = setup(SCRATCH, provider, config={"defaultMode": "ask"})
env["TERM_PROGRAM"] = "WezTerm"
# A multiplexer would wrap the notice; the test terminal reads it as the terminal itself gets it.
for var in ("TMUX", "STY"):
    env.pop(var, None)
tui = Tui([EXE], env, project, rows=30, cols=100)
s = tui.screen


def notices():
    return [o[2:] for o in s.osc if o.startswith("9;")]


try:
    tui.wait_text("Enter send")
    check(1004 in s.modes, "the UI asks the terminal to report focus", s)

    tui.type("first\r")
    tui.wait_text("Answer to first.")
    tui.pump(0.5)
    check(notices() == [], f"no focus reported yet: no notice ({notices()})", s)

    tui.type("slow one\r")
    tui.send("\x1b[O")  # the terminal lost focus
    tui.wait(lambda s: notices(), "a turn finished while away sends a notice", timeout=15)
    tui.wait_text("Answer to slow one.")
    check(notices() == ["codezal: turn finished in project"], f"it names the folder: {notices()}", s)

    tui.send("\x1b[I")  # back
    tui.type("third\r")
    tui.wait_text("Answer to third.")
    tui.pump(0.5)
    check(len(notices()) == 1, f"with focus back, no notice ({notices()})", s)

    tui.type("slow two\r")
    tui.send("\x1b[O")
    tui.pump(0.3)
    tui.send("\x1b")  # stopped by the person
    tui.wait_text("stopped")
    tui.pump(2)
    check(len(notices()) == 1, f"a turn the person stopped sends none ({notices()})", s)

    tui.send("\x1b[I")
    tui.type("run it\r")
    tui.send("\x1b[O")
    tui.wait(lambda s: len(notices()) == 2, "a permission request while away sends a notice", timeout=15)
    check(notices()[1] == "codezal: waiting for permission in project: a command", f"it says so, without the command: {notices()}", s)
    tui.send("\x1b[I")
    tui.send("y")
    tui.wait_text("Ran it.")
    tui.pump(0.5)
    check(len(notices()) == 2, f"the turn it was in ends with focus back: no notice ({notices()})", s)

    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly")
    check(1004 not in s.modes, "focus reports are turned off on the way out", s)
finally:
    tui.kill()
print("exit status 0")
