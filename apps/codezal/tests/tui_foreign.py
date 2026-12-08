"""The terminal UI driving another ACP agent, named in the config file's `agents` (`codezal --agent <name>`).

Usage: tui_foreign.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.

The agent (foreign_agent.py) answers ACP's own requests and none of Codezal's. The status line names it, the
commands only Codezal's agent carries out are left out of the list and say why when typed, a message gets the
agent's answer, the model picker lists the agent's own models, and no request of Codezal's reaches it. An agent
that asks to be signed in has the ways it lists shown, and one that speaks another version of ACP is refused.

Started as plain `codezal`, `/providers` lists the subscriptions between the providers connected and those not,
with the config file's other agents; choosing one switches to it in place, choosing Codezal there switches back,
and an agent whose program is missing leaves the agent in use as it was.
"""

import json
import os
import shutil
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
    # A subscription's name takes the config's entry in place of the vendor's program.
    "gemini": {"command": "python3", "args": ["-I", AGENT, os.path.join(SCRATCH, "gemini-calls.log")]},
    "absent": {"command": os.path.join(SCRATCH, "no-such-agent")},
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
    tui.wait_wrapped("ACP version 2; Codezal speaks version 1", START)
    check(tui.exit() != 0, "an agent of another ACP version stops codezal with a reason")
finally:
    tui.kill()

# Switching from /providers, starting on Codezal's own agent.
switch_provider = Provider(lambda body: "Codezal answers")
switch_home, project, env = setup(SCRATCH, switch_provider, config=config, name="switch")
state_file = os.path.join(switch_home, "state.json")


def remembered():
    try:
        with open(state_file) as f:
            return json.load(f).get("agent")
    except FileNotFoundError:
        return None


tui = Tui([EXE], env, project, rows=40, cols=110)
try:
    tui.wait_text("Enter send", START)
    s = tui.screen
    tui.type("/providers\r")
    tui.wait_text("Subscription")
    rows = {word: s.find(word) for word in ("Connected", "Subscription", "Not connected", "Other agents")}
    check(all(rows.values()), f"/providers has every group: {rows}", s)
    check(rows["Connected"][0] < rows["Subscription"][0] < rows["Not connected"][0],
          "the subscriptions are between the providers connected and those not", s)
    for title in ("Claude", "ChatGPT", "Gemini", "absent", "fake"):
        check(s.find(title) is not None, f"{title} is listed", s)

    # A missing program is said in the transcript, which wraps, and nothing changes.
    tui.type("absent")
    tui.send("\r")
    tui.wait_text("no-such-agent is not installed")
    check(s.find("Subscription") is None, "/providers is closed to show why", s)
    check(s.find("Fake Agent") is None, "the agent in use is still Codezal's", s)

    # A subscription's missing program: how to install it and sign in, which Codezal does neither of.
    if shutil.which("codex-acp", path=env["PATH"]) is None:
        tui.type("/providers\r")
        tui.wait_text("Subscription")
        tui.type("ChatGPT")
        tui.send("\r")
        tui.wait_text("codex login")
        check(s.find("npm install -g @openai/codex @zed-industries/codex-acp") is not None or
              s.find("@zed-industries/codex-acp") is not None, "the install command is told", s)

    tui.type("/providers\r")
    tui.wait_text("Subscription")
    tui.type("Gemini")
    tui.send("\r")
    tui.wait_text("now on Gemini", START)
    tui.wait_text("Fake Agent")
    check(remembered() == "gemini", f"the agent switched to is kept for the next start: {remembered()}")
    tui.type("hello\r")
    tui.wait_text("Fake answer to: hello")
    # Codezal's mode, model and thinking level are gone with its agent.
    status = s.line(s.rows - 1)
    check("full-access" not in status and "thinking" not in status, f"the status line is the agent's: {status}")

    # Codezal's providers stay listed on another agent; picking one goes back to Codezal for it.
    tui.type("/providers\r")
    tui.wait_text("OpenRouter")
    check(s.find("API keys") is None, "Codezal's providers are the way back, not a row of its own", s)
    tui.type("OpenRouter")
    tui.send("\r")
    tui.wait_text("now on Codezal", START)
    tui.wait_text("OpenRouter key")
    tui.send("\x1b")
    tui.wait(lambda s: s.find("OpenRouter key") is None, "the key field closes")
    tui.wait(lambda s: s.find("Fake Agent") is None, "the status line no longer names the agent")
    tui.type("back again\r")
    tui.wait_text("Codezal answers")

    check(remembered() is None, "going back to Codezal forgets the agent")
    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly after switching")
finally:
    tui.kill()

# The agent picked last starts with the next codezal; one that does not start gives way to Codezal's own.
with open(state_file, "w") as f:
    json.dump({"agent": "gemini"}, f)
tui = Tui([EXE], env, project, rows=40, cols=110)
try:
    tui.wait_text("Fake Agent", START)
    # Started on another agent, Codezal's own is asked for its providers.
    tui.type("/providers\r")
    tui.wait_text("OpenRouter", START)
    # Adding a provider of one's own goes back to Codezal for it.
    tui.type("Other")
    tui.send("\r")
    tui.wait_text("now on Codezal", START)
    tui.wait_text("OpenAI compatible")
    tui.send("\x1b")
    tui.wait(lambda s: s.find("OpenAI compatible") is None, "the steps close")
    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly on the agent picked last")
finally:
    tui.kill()
with open(state_file, "w") as f:
    json.dump({"agent": "absent"}, f)
tui = Tui([EXE], env, project, rows=40, cols=110)
try:
    tui.wait_text("did not start", START)
    tui.type("still here\r")
    tui.wait_text("Codezal answers")
    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly on its own agent")
finally:
    tui.kill()
with open(os.path.join(SCRATCH, "gemini-calls.log")) as f:
    calls = f.read().split()
check("session/prompt" in calls, f"the message went to the agent switched to: {calls}")
check(switch_provider.bodies, "Codezal's provider answered after switching back")
print("exit status 0")
