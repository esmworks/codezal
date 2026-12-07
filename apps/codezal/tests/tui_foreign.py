"""The terminal UI driving another ACP agent, named in the config file's `agents` (`codezal --agent <name>`).

Usage: tui_foreign.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.

The agent (foreign_agent.py) answers ACP's own requests and none of Codezal's. The status line names it, the
commands only Codezal's agent carries out are left out of the list and say why when typed, a message gets the
agent's answer, the model picker lists the agent's own models, and no request of Codezal's reaches it. An agent
that asks to be signed in has the ways it lists shown, and one that speaks another version of ACP is refused.
"""

import os
import sys

sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]
AGENT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "foreign_agent.py")
log = os.path.join(SCRATCH, "agent-calls.log")
locked_log = os.path.join(SCRATCH, "locked-calls.log")
config = {"agents": {
    "fake": {"command": "python3", "args": ["-I", AGENT, log]},
    "locked": {"command": "python3", "args": ["-I", AGENT, locked_log, "signin"]},
    "newer": {"command": "python3", "args": ["-I", AGENT, locked_log, "v2"]},
}}
provider = Provider(lambda body: "Codezal's provider should not be asked")
_, project, env = setup(SCRATCH, provider, config=config)

# The agent is a Python program the UI starts, which a busy machine may take a while to bring up.
START = 60

tui = Tui([EXE, "--agent", "fake"], env, project, rows=30, cols=110)
try:
    tui.wait_text("Enter send", START)
    tui.wait_text("Fake Agent")
    s = tui.screen
    check(True, "the status line names the agent")

    tui.type("/re")
    check(s.find("go back to an earlier message") is None, "/rewind is not offered", s)
    check(s.find("give this session a title") is None, "/rename is not offered", s)
    tui.send("\x15")  # Ctrl+U
    tui.type("/rewind\r")
    tui.wait_text("part of Codezal's own agent")

    tui.type("hello\r")
    tui.wait_text("Fake answer to: hello")

    tui.type("/model\r")
    tui.wait_text("Big one")
    check(s.find("asking the providers") is None, "the model picker asks no providers", s)
    tui.send("\x1b")
    tui.wait(lambda s: s.find("Big one") is None, "Esc closes the model picker")

    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly")
finally:
    tui.kill()

with open(log) as f:
    calls = f.read().split()
check("session/prompt" in calls, f"the message went to the agent: {calls}")
codezal_only = [c for c in calls if c.startswith("_codezal/") or c.startswith("providers/")]
check(not codezal_only, f"no request of Codezal's reached the agent: {codezal_only}")
check(not provider.bodies, "Codezal's own provider was never asked")

tui = Tui([EXE, "--agent", "locked"], env, project, rows=30, cols=110)
try:
    tui.wait_text("asks to be signed in", START)
    tui.wait_text("Run `fake login` in a terminal")
    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly")
finally:
    tui.kill()

tui = Tui([EXE, "--agent", "nope"], env, project, rows=30, cols=110)
try:
    tui.wait_text("no agent `nope`", START)
    check(tui.exit() != 0, "an agent the config does not name stops codezal with a reason")
finally:
    tui.kill()

tui = Tui([EXE, "--agent", "newer"], env, project, rows=30, cols=110)
try:
    tui.wait_text("ACP version 2; Codezal speaks version 1", START)
    check(tui.exit() != 0, "an agent of another ACP version stops codezal with a reason")
finally:
    tui.kill()
print("exit status 0")
