"""Plan mode over ACP, against a provider scripted here.

Usage: plan_mode.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The session offers plan mode beside the others. In it, the model is told it is planning; write and the to-do
list are refused; `ls` runs unasked as a command that only reads, and `touch` is asked about (and rejected
here), also when it is to run in the background.
Back in full access, the same write runs and the model is no longer told it is planning.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
BODIES = []


def call(i, name, args):
    return {"index": i, "id": f"c{len(BODIES)}-{i}", "type": "function",
            "function": {"name": name, "arguments": json.dumps(args)}}


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        BODIES.append(body)
        msgs = body["messages"]
        if msgs[-1]["role"] == "tool":
            return self.stream([{"content": "Here it is.\n\n<proposed_plan>\n1. Write a.txt\n</proposed_plan>"}],
                               "stop")
        calls = [
            call(0, "write", {"path": "a.txt", "content": "x"}),
            call(1, "bash", {"command": "ls"}),
            call(2, "bash", {"command": "touch made.txt"}),
            call(3, "update_plan", {"plan": [{"step": "one", "status": "pending"}]}),
            call(4, "bash", {"command": "touch bg.txt", "run_in_background": True}),
        ]
        return self.stream([{"tool_calls": calls}], "tool_calls")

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
open(os.path.join(project, "README.md"), "w").write("hello")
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
modes = None
asked = []
results = {}
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        asked.append(m["params"]["toolCall"].get("title", ""))
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}})
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        modes = m["result"]["modes"]
        send({"jsonrpc": "2.0", "id": 3, "method": "session/set_mode", "params": {"sessionId": sid, "modeId": "plan"}})
    elif m.get("id") == 3:
        check("result" in m, f"setting plan mode failed: {m}")
        prompt(4, "plan it")
    elif m.get("id") == 4:
        results[4] = m.get("result") or m.get("error")
        planned = {f: os.path.exists(os.path.join(project, f)) for f in ("a.txt", "made.txt", "bg.txt")}
        send({"jsonrpc": "2.0", "id": 5, "method": "session/set_mode",
              "params": {"sessionId": sid, "modeId": "full-access"}})
    elif m.get("id") == 5:
        prompt(6, "do it")
    elif m.get("id") == 6:
        results[6] = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

# The sandbox mode is offered only where commands can be sandboxed.
SANDBOX = ["sandbox"] if sys.platform == "darwin" and os.path.exists("/usr/bin/sandbox-exec") else []
check([x["id"] for x in modes["availableModes"]] == ["full-access", *SANDBOX, "auto", "ask", "plan"],
      f"modes offered: {modes}")
check(results[4].get("stopReason") == "end_turn", f"the planning turn ended with {results[4]}")
planning = BODIES[0]["messages"][0]
check(planning["role"] == "system" and "Plan mode is on" in planning["content"], "the model was not told it plans")
outputs = {msg["tool_call_id"].split("-")[1]: msg["content"] for msg in BODIES[1]["messages"] if msg["role"] == "tool"}
check("Plan mode is on" in outputs["0"], f"write was not refused: {outputs['0']}")
check("README.md" in outputs["1"], f"ls did not run: {outputs['1']}")
check("Plan mode is on" in outputs["3"], f"the to-do list was not refused: {outputs['3']}")
check(len(asked) == 2 and all("touch" in a for a in asked), f"asked about: {asked}")
check(not planned["a.txt"], "write ran in plan mode")
check(not planned["made.txt"], "the rejected touch ran")
check(not planned["bg.txt"], "the rejected touch in the background ran")

check(results[6].get("stopReason") == "end_turn", f"the second turn ended with {results[6]}")
check("Plan mode is on" not in BODIES[2]["messages"][0]["content"], "the model was still told it plans")
check(os.path.exists(os.path.join(project, "a.txt")), "write did not run in full access")
check(len(asked) == 2, f"full access asked: {asked}")
print("ok")
