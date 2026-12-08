"""Memory over ACP, against a provider scripted here.

Usage: memory.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

`_codezal/memory/save`, `list` and `remove` keep notes in the memory folders of a working folder; the system prompt
names the folders and holds their indexes; the model saves a note with the write tool; `"memory": false` leaves the
memory out of the prompt.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
BODIES = []
WRITE_TO = []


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
        msgs = body["messages"]
        if msgs[-1]["role"] == "tool":
            return self.stream([{"content": "Saved."}], "stop")
        if text_of(msgs[-1]) == "remember this":
            args = {"path": WRITE_TO[0], "content": "---\nname: Tabs\ntype: feedback\n---\nUse tabs.\n"}
            call = {"index": 0, "id": "w1", "type": "function",
                    "function": {"name": "write", "arguments": json.dumps(args)}}
            return self.stream([{"tool_calls": [call]}], "tool_calls")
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


timer = start(CONFIG)
listed = request("_codezal/memory/list", {"cwd": project})["result"]
check(listed["enabled"] and listed["global"]["notes"] == [] and listed["project"]["notes"] == [], f"a new memory: {listed}")
gdir, pdir = listed["global"]["dir"], listed["project"]["dir"]
check(gdir.startswith(codezal_home) and pdir.startswith(os.path.join(codezal_home, "memory", "projects")),
      f"the folders: {gdir}, {pdir}")
note = request("_codezal/memory/save", {"cwd": project, "scope": "global", "name": "Speaks: Turkish",
                                        "description": "answer in Turkish", "type": "user", "body": "Always."})
check("result" in note, f"saving failed: {note}")
note = note["result"]["note"]
check(note["file"] == "speaks-turkish.md", f"the note: {note}")
request("_codezal/memory/save", {"cwd": project, "scope": "project", "name": "Deploy", "description": "via make",
                                 "type": "project", "body": "make deploy"})
for bad in ({"file": "../x.md"}, {"file": "MEMORY.md"}, {"type": "secret"}):
    p = {"cwd": project, "scope": "global", "name": "n", "type": "user", **bad}
    check("error" in request("_codezal/memory/save", p), f"a bad note was saved: {bad}")
check("error" in request("_codezal/memory/list", {"cwd": "relative"}), "a relative cwd was taken")

main = request("session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]
prompt(main, "hi")
s = system()
check("# Memory" in s and gdir in s and pdir in s, "the prompt does not name the memory folders")
check("[Speaks: Turkish](speaks-turkish.md) — answer in Turkish" in s and "[Deploy](deploy.md) — via make" in s,
      f"the prompt lacks the indexes: {s[-800:]}")

WRITE_TO.append(os.path.join(pdir, "tabs.md"))
prompt(main, "remember this")
check(os.path.exists(WRITE_TO[0]), "the model could not write its note")
notes = request("_codezal/memory/list", {"cwd": project})["result"]["project"]["notes"]
check({n["file"]: n["type"] for n in notes} == {"deploy.md": "project", "tabs.md": "feedback"}, f"listed: {notes}")
gone = request("_codezal/memory/remove", {"cwd": project, "scope": "global", "file": "speaks-turkish.md"})
check("result" in gone and not os.path.exists(os.path.join(gdir, "speaks-turkish.md")), f"removing: {gone}")
prompt(main, "hi again")
check("speaks-turkish" not in system(), "a removed note is still in the prompt")
stop(timer)

timer = start(dict(CONFIG, memory=False))
main = request("session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]
prompt(main, "hi")
check("# Memory" not in system() and "deploy.md" not in system(), "the memory is in the prompt while off")
check(request("_codezal/memory/list", {"cwd": project})["result"]["enabled"] is False, "the list says it is on")
stop(timer)
print("ok")
