"""What the stored session list holds over ACP, against a provider scripted here.

Usage: session_list.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

A session started and closed before its first message leaves no file and is not listed; one that got a message is.
Archiving keeps a session in the list, marked, until it is taken back out, and a session must exist to be archived.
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
        self.rfile.read(int(self.headers["content-length"]))
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for d, finish in [({"content": "answer"}, None), ({}, "stop")]:
            chunk = {"choices": [{"index": 0, "delta": d, "finish_reason": finish}]}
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
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(codezal_home, "config.json"), "w"))
sessions_dir = os.path.join(codezal_home, "sessions")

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


def listed():
    return {s["sessionId"]: s.get("_meta", {}).get("codezal", {}) for s in
            call("session/list", {"cwd": project})["result"]["sessions"]}


def session_files():
    return sorted(n for n in os.listdir(sessions_dir) if n.endswith(".jsonl"))


check("result" in call("initialize", {"protocolVersion": 1}), "initialize")

# Started and closed with nothing said: nothing kept.
empty = call("session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]
check(session_files() == [], session_files())
check(listed() == {}, listed())
check("result" in call("session/close", {"sessionId": empty}), "close")
check(session_files() == [], session_files())
r = call("session/load", {"sessionId": empty, "cwd": project, "mcpServers": []})
check("error" in r, f"a session never written opened again: {r}")

sid = call("session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]
r = call("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "hello"}]})
check(r.get("result", {}).get("stopReason") == "end_turn", r)
check(session_files() == [sid + ".jsonl"], session_files())
check(listed() == {sid: {}}, listed())

check("result" in call("_codezal/session/archive", {"sessionId": sid, "archived": True}), "archive")
check(listed() == {sid: {"archived": True}}, listed())
check("result" in call("_codezal/session/archive", {"sessionId": sid, "archived": False}), "unarchive")
check(listed() == {sid: {}}, listed())
r = call("_codezal/session/archive", {"sessionId": "no-such-session", "archived": True})
check("error" in r, f"archived a session that does not exist: {r}")

timer.cancel()
agent.terminate()
agent.wait()
print("ok")
