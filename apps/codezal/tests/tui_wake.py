"""Turns the agent starts on its own, in the terminal UI in a pseudo-terminal.

Usage: tui_wake.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the first
that fails.

The model starts a command in the background and ends its turn while it runs. When the command ends, the agent
tells the TUI, which starts a turn for it without anyone typing: the news shows as a message and the model answers
it. A command that ends while a turn runs, after its last model call, starts a turn of its own when that turn ends.
One that ends before the person stops the turn does not: its news waits for their next message. Then the model
sets an alarm, which the status line shows by the clock and the list of background commands lists first; Ctrl+D
there takes it back.
"""

import json
import os
import re
import sys
import time

sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, last_user_text, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]
CALLS = []


def call(name, args):
    CALLS.append(name)
    c = {"index": 0, "id": f"c{len(CALLS)}", "type": "function",
         "function": {"name": name, "arguments": json.dumps(args)}}
    return {"deltas": [{"tool_calls": [c]}], "finish": "tool_calls"}


def answer(body):
    last = body["messages"][-1]
    if last["role"] == "tool":
        out = last["content"] if isinstance(last["content"], str) else json.dumps(last["content"])
        if out.startswith("Started in the background as bg2"):
            time.sleep(2.5)  # bg2 ends meanwhile, after this call took the news there was
            return "Started the second build."
        if out.startswith("Started in the background as bg3"):
            time.sleep(4)  # stopped before this answer comes
            return "Started the third build."
        if out.startswith("Started in the background"):
            return "Started the build."
        if out.startswith("Alarm set"):
            return "The alarm is on."
        return "Done."
    said = last_user_text(body).strip()
    if said == "build":
        return call("bash", {"command": "sleep 1; echo built", "run_in_background": True})
    if said in ("build two", "build three"):
        return call("bash", {"command": "sleep 1; echo built", "run_in_background": True})
    if said.startswith("[Background commands ended: bg2"):
        return "The second build has finished."
    if said.startswith("[Background commands ended: bg3"):
        return "The third build has finished."
    if said.startswith("[Background commands ended"):
        return "The build has finished."
    if said == "remind me":
        return call("schedule_wakeup", {"delay": 3600, "note": "check the deploy"})
    return "ok"


provider = Provider(answer)
_, project, env = setup(SCRATCH, provider)
tui = Tui([EXE], env, project, rows=30, cols=110)
s = tui.screen
try:
    tui.wait_text("Enter send")
    tui.type("build\r")
    tui.wait_text("Started the build.")
    tui.wait_text("The build has finished.", timeout=20)
    check(s.find("[Background commands ended: bg1") is not None,
          "the command's end starts a turn of its own, shown as a message", s)
    told = [m for b in provider.bodies for m in b["messages"]
            if m["role"] == "user" and "Background commands ended" in json.dumps(m)]
    check(len(told) == 1, "the model hears of the end once", s)

    tui.type("build two\r")
    tui.wait_text("Started the second build.", timeout=15)
    tui.wait_text("The second build has finished.", timeout=15)
    check(s.find("[Background commands ended: bg2") is not None,
          "a command that ended during the turn starts a turn of its own after it", s)

    asked = len(provider.bodies)
    tui.type("build three\r")
    tui.wait(lambda s: len(provider.bodies) >= asked + 2, "the third build's turn waits for the model")
    time.sleep(2)  # bg3 ends while the answer is awaited
    tui.send("\x1b", settle=0.5)
    tui.wait_text("stopped")
    asked = len(provider.bodies)
    time.sleep(3)
    check(len(provider.bodies) == asked and s.find("[Background commands ended: bg3") is None,
          "news from before a stop does not start a turn", s)
    tui.type("go on\r")
    tui.wait_text("The third build has finished.")
    sent = json.dumps(provider.bodies[-1]["messages"])
    check("Background commands ended: bg3" in sent, "the news goes with the next message", s)

    tui.type("remind me\r")
    tui.wait_text("The alarm is on.")
    status = re.compile(r"alarm (\w{3} )?\d\d:\d\d · /jobs")
    tui.wait(lambda s: status.search(s.text()) is not None, "the status line shows the alarm by the clock")
    tui.type("/jobs\r", settle=0.5)
    tui.wait_text("check the deploy")
    tui.send("\x04")
    tui.wait_text("takes back the alarm")
    tui.send("\x04")
    tui.wait(lambda s: s.find("check the deploy") is None, "Ctrl+D twice takes the alarm back")
    check(s.find("bg1 sleep 1; echo built") is not None, "the ended command stays listed", s)
    tui.send("\x1b", settle=0.5)
    check(s.find("· /jobs") is None, "the status line no longer shows an alarm", s)

    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly")
finally:
    tui.kill()
print("exit status 0")
