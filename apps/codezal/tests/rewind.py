"""Going back to an earlier message over ACP, against a provider scripted here.

Usage: rewind.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

A turn in a git repository changes a file and makes another with a command. Going back to its message with the
files puts back what the turn changed and cuts the history, while what was changed after the turn (by the user
or another session) stays; redo puts both forward again. Going back without the files leaves them as they
are.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
COMMAND = "echo two > kept.txt && echo new > made.txt"


def text(m):
    c = m.get("content")
    if isinstance(c, list):
        return " ".join(p.get("text", "") for p in c if isinstance(p, dict))
    return c or ""


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        msgs = body["messages"]
        if msgs[-1]["role"] == "tool":
            return self.stream([{"content": "done"}], "stop")
        call = {"index": 0, "id": f"c{len(msgs)}", "type": "function",
                "function": {"name": "bash", "arguments": json.dumps({"command": COMMAND})}}
        return self.stream([{"tool_calls": [call]}], "tool_calls")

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


def read(name):
    p = os.path.join(project, name)
    return open(p).read().strip() if os.path.exists(p) else None


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
codezal_home = os.path.join(SCRATCH, "codezal")
project = os.path.join(SCRATCH, "project")
os.makedirs(codezal_home)
os.makedirs(project)
subprocess.run(["git", "init", "-q", project], check=True)
open(os.path.join(project, "kept.txt"), "w").write("one\n")
open(os.path.join(project, "notes.txt"), "w").write("n1\n")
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


init = call("initialize", {"protocolVersion": 1})
check("result" in init, init)
sid = call("session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]

r = call("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "change the files"}]})
check(r.get("result", {}).get("stopReason") == "end_turn", r)
check(read("kept.txt") == "two" and read("made.txt") == "new", "the command did not run")

# Someone else changes a file and makes one after the turn.
open(os.path.join(project, "notes.txt"), "w").write("n2\n")
open(os.path.join(project, "other.txt"), "w").write("mine\n")

cps = call("_codezal/session/checkpoints", {"sessionId": sid})["result"]["checkpoints"]
check([(c["index"], c["text"], c["files"]) for c in cps] == [(0, "change the files", True)], cps)

r = call("_codezal/session/rewind", {"sessionId": sid, "index": 0, "files": True})
check(r.get("result") == {"text": "change the files", "paths": ["kept.txt", "made.txt"]}, r)
check(read("kept.txt") == "one" and read("made.txt") is None, "the files were not put back")
check(read("notes.txt") == "n2" and read("other.txt") == "mine", "changes made after the turn were undone")
check(call("_codezal/session/checkpoints", {"sessionId": sid})["result"]["checkpoints"] == [], "history not cut")
session_file = os.path.join(codezal_home, "sessions", sid + ".jsonl")
records = [json.loads(l) for l in open(session_file) if l.strip()]
check([r for r in records if r.get("type") == "item"] == [], f"the session file still holds the history: {records}")

r = call("_codezal/session/redo", {"sessionId": sid})
check(r.get("result") == {"paths": ["kept.txt", "made.txt"]}, r)
check(read("kept.txt") == "two" and read("made.txt") == "new", "redo did not put the files forward")
check(len(call("_codezal/session/checkpoints", {"sessionId": sid})["result"]["checkpoints"]) == 1, "redo history")
r = call("_codezal/session/redo", {"sessionId": sid})
check("error" in r, f"a second redo did something: {r}")

r = call("_codezal/session/rewind", {"sessionId": sid, "index": 0, "files": False})
check(r.get("result") == {"text": "change the files", "paths": []}, r)
check(read("kept.txt") == "two" and read("made.txt") == "new", "going back without the files changed them")
r = call("_codezal/session/rewind", {"sessionId": sid, "index": 0, "files": True})
check("error" in r, f"going back past the start did something: {r}")

# The user's own repository is left alone: nothing staged, no commit made.
status = subprocess.run(["git", "-C", project, "status", "--porcelain"], capture_output=True, text=True).stdout
check(status.splitlines() == ["?? kept.txt", "?? made.txt", "?? notes.txt", "?? other.txt"], status)
timer.cancel()
agent.terminate()
agent.wait()
print("ok")
