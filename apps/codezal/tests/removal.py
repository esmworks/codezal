"""A deletion that may reach outside the working folder is asked about in full-access mode too, over ACP, against
a provider scripted here.

Usage: removal.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The first turn's `rm -rf "$HOME"` is asked about with no "always" option; rejected, it leaves the folder in
place. The second turn's `rm -rf build` stays in the project and runs unasked.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
COMMANDS = {"far": 'rm -rf "$HOME"', "near": "rm -rf build"}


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
        word = text(msgs[-1]).strip()
        call = {"index": 0, "id": "c-" + word, "type": "function",
                "function": {"name": "bash", "arguments": json.dumps({"command": COMMANDS[word]})}}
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


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
codezal_home = os.path.join(SCRATCH, "codezal")
user_home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
for d in (codezal_home, user_home, os.path.join(project, "build")):
    os.makedirs(d)
open(os.path.join(user_home, "keep.txt"), "w").write("keep")
open(os.path.join(project, "build", "out.o"), "w").write("x")
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(codezal_home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()


def send(m):
    agent.stdin.write(json.dumps(m) + "\n")
    agent.stdin.flush()


def prompt(rid, t):
    send({"jsonrpc": "2.0", "id": rid, "method": "session/prompt",
          "params": {"sessionId": sid, "prompt": [{"type": "text", "text": t}]}})


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
sid = None
asked = {3: [], 4: []}
current = None
results = {}
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        asked[current].append(m["params"])
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}})
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        current = 3
        prompt(3, "far")
    elif m.get("id") == 3:
        results[3] = m.get("result") or m.get("error")
        current = 4
        prompt(4, "near")
    elif m.get("id") == 4:
        results[4] = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check(results[3].get("stopReason") == "end_turn", f"the first turn ended with {results[3]}")
check(len(asked[3]) == 1, f"the deletion of the home folder was asked {len(asked[3])} times")
options = [o["kind"] for o in asked[3][0]["options"]]
check(options == ["allow_once", "reject_once"], f"options offered: {options}")
check(os.path.exists(os.path.join(user_home, "keep.txt")), "the rejected deletion ran")
check(results[4].get("stopReason") == "end_turn", f"the second turn ended with {results[4]}")
check(asked[4] == [], f"the deletion inside the project was asked: {asked[4]}")
check(not os.path.exists(os.path.join(project, "build")), "the deletion inside the project did not run")
print("ok")
