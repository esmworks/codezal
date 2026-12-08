"""Skills turned on and off over ACP, against a provider scripted here.

Usage: skills.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

`_codezal/skills/list` gives the skills of a working folder with where each comes from; `_codezal/skills/set` turns
one off, which takes it out of the system prompt and the announced commands and stops `/skill:` running it, and on
again.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
BODIES = []


def text_of(msg):
    c = msg.get("content")
    if isinstance(c, list):
        return "".join(p.get("text", "") for p in c if isinstance(p, dict))
    return c or ""


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        BODIES.append(body)
        return self.stream([{"content": "Hello."}], "stop")

    def stream(self, deltas, finish):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for d in deltas:
            chunk = {"choices": [{"index": 0, "delta": d, "finish_reason": None}]}
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        end = {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
               "usage": {"prompt_tokens": 100, "completion_tokens": 10}}
        self.wfile.write(b"data: " + json.dumps(end).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        sys.exit(1)


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
codezal_home = os.path.join(SCRATCH, "codezal")
user_home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
for d in (codezal_home, user_home, project):
    os.makedirs(d)
CONFIG = {"model": "m", "defaultMode": "full-access",
          "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}}
env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)
NEXT = [100]
PENDING = {}
AGENT = [None]


def start(config):
    json.dump(config, open(os.path.join(codezal_home, "config.json"), "w"))
    AGENT[0] = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, text=True, bufsize=1, env=env)
    timer = threading.Timer(60, AGENT[0].kill)
    timer.daemon = True
    timer.start()
    request("initialize", {"protocolVersion": 1})
    return timer


def stop(timer):
    timer.cancel()
    AGENT[0].terminate()
    AGENT[0].wait()


def send(m):
    AGENT[0].stdin.write(json.dumps(m) + "\n")
    AGENT[0].stdin.flush()


def request(method, params):
    """Sends a request and reads until its answer, keeping what comes meanwhile."""
    NEXT[0] += 1
    rid = NEXT[0]
    send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
    for line in AGENT[0].stdout:
        m = json.loads(line)
        if m.get("method") == "session/update":
            u = m["params"]["update"]
            PENDING.setdefault(m["params"]["sessionId"], []).append(u)
        elif m.get("method") == "session/request_permission":
            send({"jsonrpc": "2.0", "id": m["id"],
                  "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}})
        elif m.get("id") == rid:
            return m
    check(False, f"the agent ended before answering {method}")


def prompt(sid, text):
    return request("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": text}]})


def listed():
    return [s["sessionId"] for s in request("session/list", {})["result"]["sessions"]]


def system():
    return text_of(BODIES[-1]["messages"][0])


def skill(folder, name, front):
    os.makedirs(os.path.join(folder, name))
    with open(os.path.join(folder, name, "SKILL.md"), "w") as f:
        f.write(f"---\nname: {name}\n{front}\n---\nDo {name}.\n")


skill(os.path.join(project, ".agents", "skills"), "deploy", "description: Ship the app")
skill(os.path.join(user_home, ".claude", "skills"), "lint", "description: Check the code")
skill(os.path.join(codezal_home, "skills"), "notes", "description: Keep notes\ndisable-model-invocation: true")


def commands(sid):
    found = [u for u in PENDING.get(sid, []) if u.get("sessionUpdate") == "available_commands_update"]
    return [c["name"] for c in found[-1]["availableCommands"]] if found else None


timer = start(CONFIG)
listed = request("_codezal/skills/list", {"cwd": project})["result"]
got = {s["name"]: (s["scope"], s["enabled"], s["commandOnly"]) for s in listed["skills"]}
check(got == {"deploy": ("project", True, False), "lint": ("user", True, False), "notes": ("codezal", True, True)},
      f"the skills: {got}")
check(listed["dir"] == os.path.join(codezal_home, "skills"), f"the folder: {listed['dir']}")
main = request("session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]
prompt(main, "hi")
check("<name>deploy</name>" in system() and "<name>lint</name>" in system(), "the prompt lacks the skills")
check("skill:deploy" in (commands(main) or []), f"the commands: {commands(main)}")

PENDING.clear()
check("result" in request("_codezal/skills/set", {"name": "deploy", "enabled": False}), "turning it off failed")
check(commands(main) is not None and "skill:deploy" not in commands(main) and "skill:lint" in commands(main),
      f"the commands after turning it off: {commands(main)}")
prompt(main, "hi")
check("<name>deploy</name>" not in system() and "<name>lint</name>" in system(), "the prompt still has it")
ran = prompt(main, "/skill:deploy now")
check("error" in ran and "turned off" in json.dumps(ran["error"]), f"a skill turned off ran: {ran}")
listed = request("_codezal/skills/list", {"cwd": project})["result"]["skills"]
check([s["enabled"] for s in listed if s["name"] == "deploy"] == [False], "the list says it is on")
check(json.load(open(os.path.join(codezal_home, "skills.json"))) == {"off": ["deploy"]}, "the file")

request("_codezal/skills/set", {"name": "deploy", "enabled": True})
check("skill:deploy" in commands(main), "turned on again, it is not announced")
ran = prompt(main, "/skill:deploy now")
check("result" in ran and "Do deploy." in text_of(BODIES[-1]["messages"][-1]), f"it does not run again: {ran}")
check("error" in request("_codezal/skills/set", {"name": " ", "enabled": False}), "a blank name was taken")
stop(timer)
print("ok")
