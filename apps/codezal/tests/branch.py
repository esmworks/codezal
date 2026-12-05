"""Branching a conversation at an earlier message over ACP, against a provider scripted here.

Usage: branch.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

Two messages are sent in a git repository, so each has a file snapshot. Branching at the second gives a new
session holding the first exchange, listed with the session it came from; its copied message offers no file
snapshot, since that was the other session's. A message sent in the branch stays there, and the session
branched from keeps its own history. No file is changed.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        users = [m for m in body["messages"] if m["role"] == "user"]
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for d, finish in [({"content": f"answer {len(users)}"}, None), ({}, "stop")]:
            chunk = {"choices": [{"index": 0, "delta": d, "finish_reason": finish}]}
            if finish:
                chunk["usage"] = {"prompt_tokens": 100, "completion_tokens": 10}
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        sys.exit(1)


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
codezal_home = os.path.join(SCRATCH, "codezal")
project = os.path.join(SCRATCH, "project")
os.makedirs(codezal_home)
os.makedirs(project)
subprocess.run(["git", "init", "-q", project], check=True)
open(os.path.join(project, "a.txt"), "w").write("one\n")
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(codezal_home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=os.path.join(SCRATCH, "home"))
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()
next_id = [10]


def call(method, params):
    next_id[0] += 1
    rid = next_id[0]
    agent.stdin.write(json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}) + "\n")
    agent.stdin.flush()
    for line in agent.stdout:
        m = json.loads(line)
        if m.get("id") == rid and "method" not in m:
            return m


def prompt(sid, text):
    r = call("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": text}]})
    check(r.get("result", {}).get("stopReason") == "end_turn", r)


def checkpoints(sid):
    cps = call("_codezal/session/checkpoints", {"sessionId": sid})["result"]["checkpoints"]
    return [(c["index"], c["text"], c["files"]) for c in cps]


def items(sid):
    path = os.path.join(codezal_home, "sessions", sid + ".jsonl")
    return [json.loads(l)["item"] for l in open(path) if l.strip() and json.loads(l).get("type") == "item"]


init = call("initialize", {"protocolVersion": 1})
check("result" in init, init)
sid = call("session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]
prompt(sid, "first")
prompt(sid, "second")
check(checkpoints(sid) == [(0, "first", True), (2, "second", True)], checkpoints(sid))

r = call("_codezal/session/fork", {"sessionId": sid, "index": 1})
check("error" in r, f"branching at an answer did something: {r}")
r = call("_codezal/session/fork", {"sessionId": sid, "index": 2})
check(r.get("result", {}).get("text") == "second", r)
branch = r["result"]["sessionId"]
check(branch != sid, r)

listed = call("session/list", {"cwd": project})["result"]["sessions"]
by_id = {s["sessionId"]: s for s in listed}
check(set(by_id) == {sid, branch}, listed)
check(by_id[branch].get("_meta", {}).get("codezal", {}).get("branchOf") == sid, listed)
check("_meta" not in by_id[sid], listed)

r = call("session/load", {"sessionId": branch, "cwd": project, "mcpServers": []})
check("result" in r, r)
check(checkpoints(branch) == [(0, "first", False)], checkpoints(branch))
prompt(branch, "third")
check(checkpoints(branch) == [(0, "first", False), (2, "third", True)], checkpoints(branch))

# The session branched from is as it was, in the agent and in its file.
check(checkpoints(sid) == [(0, "first", True), (2, "second", True)], checkpoints(sid))
said = [i.get("content") for i in items(sid) if i.get("role") == "user" or i.get("type") == "user"]
check("third" not in json.dumps(said) and "second" in json.dumps(said), said)

check(open(os.path.join(project, "a.txt")).read() == "one\n", "a file changed")
timer.cancel()
agent.terminate()
agent.wait()
print("ok")
