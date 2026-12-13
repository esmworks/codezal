"""The advisor tool over ACP, against a provider scripted here.

Usage: advisor.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The config names an advisor model, so the model gets `advisor`. Its call sends a request to that model, with the
advisor's own instructions and, as one message, the agent's instructions and a transcript of the session; the
advisor's answer comes back as the call's result.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
AGENT_CALLS = []
ADVISOR_CALLS = []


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
        if body["model"] == "big":
            ADVISOR_CALLS.append(body)
            return self.stream([{"content": "Check the tests first."}], "stop")
        AGENT_CALLS.append(body)
        if msgs[-1]["role"] == "tool":
            return self.stream([{"content": "done"}], "stop")
        call = {"index": 0, "id": "a1", "type": "function", "function": {"name": "advisor", "arguments": "{}"}}
        return self.stream([{"tool_calls": [call]}], "tool_calls")

    def stream(self, deltas, finish):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for d in deltas:
            chunk = {"choices": [{"index": 0, "delta": d, "finish_reason": None}]}
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        end = {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
               "usage": {"prompt_tokens": 100, "completion_tokens": 1}}
        self.wfile.write(b"data: " + json.dumps(end).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        sys.exit(1)


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
os.makedirs(home)
os.makedirs(project)
open(os.path.join(project, "AGENTS.md"), "w").write("Project rule: never touch the vendor folder.\n")
json.dump({"model": "m", "defaultMode": "full-access", "advisorModel": "fake::big",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(home, "config.json"), "w"))
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=dict(os.environ, CODEZAL_HOME=home))
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()


def send(m):
    agent.stdin.write(json.dumps(m) + "\n")
    agent.stdin.flush()


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
result = None
for line in agent.stdout:
    m = json.loads(line)
    if m.get("method"):
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
              "params": {"sessionId": m["result"]["sessionId"],
                         "prompt": [{"type": "text", "text": "plan the refactor"}]}})
    elif m.get("id") == 3:
        result = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check(result.get("stopReason") == "end_turn", f"the turn ended with {result}")
tools = [t["function"]["name"] for t in AGENT_CALLS[0].get("tools", [])]
check("advisor" in tools, f"advisor was not offered: {tools}")
check(len(ADVISOR_CALLS) == 1, f"{len(ADVISOR_CALLS)} advisor calls, not 1")
asked = ADVISOR_CALLS[0]
check(not asked.get("tools"), f"the advisor got tools: {asked.get('tools')}")
system = text(asked["messages"][0])
check(system.startswith("You advise an AI agent"), f"the advisor's instructions were {system[:200]!r}")
message = text(asked["messages"][-1])
check("<agent_instructions>" in message and "never touch the vendor folder" in message,
      f"the agent's instructions were not sent: {message[:300]!r}")
check("<transcript>" in message and "plan the refactor" in message, f"the transcript was not sent: {message[-500:]!r}")
results = [text(m) for m in AGENT_CALLS[-1]["messages"] if m["role"] == "tool"]
check(results == ["Check the tests first."], f"the agent got {results}")
print("ok")
