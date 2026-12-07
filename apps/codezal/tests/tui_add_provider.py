"""Adding a provider at an address of one's own from `/providers` › Other.

Usage: tui_add_provider.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.

The steps ask for its kind of API, its address, its name and its key. A key the provider refuses is said and
nothing is kept; the right one adds it, its models are listed to choose from, and a message goes to it. It is kept
in providers.json, its key with the other keys, config.json is left as it was, and the next start lists it as
connected. Two presses of Ctrl+D there remove it, with its key, once its model is no longer the one in use.
"""

import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]
START = 60

provider = Provider(lambda body: "Codezal's provider answers")
lab = Provider(lambda body: "Lab answers")


def list_models(handler):
    """The lab's model list, for its key only."""
    if handler.headers.get("authorization") != "Bearer lab-key":
        handler.send_response(401)
        handler.end_headers()
        return
    body = json.dumps({"data": [{"id": "lab-model"}]}).encode()
    handler.send_response(200)
    handler.send_header("content-type", "application/json")
    handler.send_header("content-length", str(len(body)))
    handler.end_headers()
    handler.wfile.write(body)


lab.server.RequestHandlerClass.do_GET = list_models
home, project, env = setup(SCRATCH, provider)
with open(os.path.join(home, "config.json")) as f:
    config_before = f.read()

tui = Tui([EXE], env, project, rows=40, cols=110)
try:
    tui.wait_text("Enter send", START)
    s = tui.screen
    tui.type("/providers\r")
    tui.wait_text("Other")
    tui.type("Other")
    tui.send("\r")
    tui.wait_text("OpenAI compatible")
    tui.send("\r")
    tui.wait_text("Address")
    tui.type("localhost-without-scheme\r")
    tui.wait_text("starts with https:// or http://")
    tui.send("\x15")  # Ctrl+U
    tui.type(lab.url + "\r")
    # The host is the name to start from.
    tui.wait_text("Name  127.0.0.1")
    tui.send("\x15")
    tui.type("My Lab\r")
    tui.wait_text("leave it empty if it needs none")
    tui.type("wrong\r")
    tui.wait_text("refused this key")
    check(not os.path.exists(os.path.join(home, "providers.json")), "a refused key keeps nothing")
    tui.send("\x15")
    tui.type("lab-key\r")
    tui.wait_text("Models · My Lab", START)
    tui.wait_text("lab-model")
    tui.send("\r")
    tui.wait(lambda s: s.find("Models · My Lab") is None, "the model list closes")
    tui.type("hello\r")
    tui.wait_text("Lab answers")
    check(lab.bodies and lab.bodies[-1]["model"] == "lab-model", "the message went to the provider added")

    with open(os.path.join(home, "providers.json")) as f:
        kept = json.load(f)["providers"]
    check(kept.get("my-lab", {}).get("baseUrl") == lab.url, f"the provider is kept by its address: {kept}")
    check("lab-key" not in json.dumps(kept), "providers.json holds no key")
    with open(os.path.join(home, "config.json")) as f:
        check(f.read() == config_before, "config.json is left as it was")
    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly")
finally:
    tui.kill()

tui = Tui([EXE], env, project, rows=40, cols=110)
try:
    tui.wait_text("Enter send", START)
    s = tui.screen
    tui.type("/providers\r")
    tui.wait_text("My Lab")
    row = s.find("My Lab")
    connected = s.find("Connected")
    not_connected = s.find("Not connected")
    check(connected and row and not_connected and connected[0] < row[0] < not_connected[0],
          "the next start lists it as connected", s)
    tui.type("My Lab")
    tui.wait_text("Ctrl+D remove")
    tui.send("\x04")  # Ctrl+D
    tui.wait_text("Ctrl+D again removes this provider and its key")
    tui.send("\x04")
    # The model of the last run is still the one in use.
    tui.wait_text("its model is in use; choose another model first")
    tui.send("\x1b")
    tui.send("\x1b")
    tui.type("/model\r")
    tui.wait_text("Models")
    tui.type("fake::m\r")
    tui.wait(lambda s: s.find("Models") is None, "another model is chosen")
    tui.type("/providers\r")
    tui.wait_text("My Lab")
    tui.type("My Lab")
    tui.wait_text("Ctrl+D remove")
    tui.send("\x04")
    tui.send("\x04")
    tui.wait_text("removed My Lab and its key")
    with open(os.path.join(home, "providers.json")) as f:
        check("my-lab" not in json.load(f)["providers"], "providers.json no longer holds it")
    with open(os.path.join(home, "auth.json")) as f:
        check("my-lab" not in json.load(f), "its key is gone from auth.json")
    tui.send("\x1b")  # clears the search
    tui.wait_text("Other")
    tui.wait(lambda s: all("removed" in line for line in s.text().splitlines() if "My Lab" in line),
             "the list no longer shows it")
    tui.send("\x1b")
    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly again")
finally:
    tui.kill()
print("exit status 0")
