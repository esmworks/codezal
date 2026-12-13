"""Clearing old tool output before summarising, over ACP, against a provider scripted here.

Usage: clear_output.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The model reads one file after another in a single turn. The provider reports each request's size from its body,
so the context grows as in a real session; once it is full enough to compact, the output of the older reads is
cleared instead of summarised: no summary is asked for, the next request carries a placeholder in place of each
older read and the latest reads whole, and the client is told.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
FILES = 60
REQUESTS = []


def text(m):
    c = m.get("content")
    if isinstance(c, list):
        return " ".join(p.get("text", "") for p in c if isinstance(p, dict))
    return c or ""


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        raw = self.rfile.read(int(self.headers["content-length"]))
        body = json.loads(raw)
        msgs = body["messages"]
        summariser = "working notes" in (text(msgs[0]) if msgs[0]["role"] == "system" else "")
        REQUESTS.append({"summariser": summariser, "tools": [text(m) for m in msgs if m["role"] == "tool"]})
        if summariser:
            return self.stream([{"content": "## Task\n- notes"}], "stop", len(raw))
        done = sum(1 for m in msgs if m["role"] == "tool")
        if any("was cleared to free context" in text(m) for m in msgs) or done >= FILES:
            return self.stream([{"content": "read them all"}], "stop", len(raw))
        call = {"index": 0, "id": f"r{done}", "type": "function",
                "function": {"name": "read", "arguments": json.dumps({"path": f"f{done:02}.txt"})}}
        return self.stream([{"tool_calls": [call]}], "tool_calls", len(raw))

    def stream(self, deltas, finish, size):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for d in deltas:
            chunk = {"choices": [{"index": 0, "delta": d, "finish_reason": None}]}
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        end = {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
               "usage": {"prompt_tokens": size // 4, "completion_tokens": 10}}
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
# About 1000 tokens each.
for i in range(FILES):
    open(os.path.join(project, f"f{i:02}.txt"), "w").write(f"file {i} line\n" * 300)
json.dump({"model": "m", "defaultMode": "full-access", "contextWindow": 60000, "maxOutputTokens": 1000,
           "compaction": {"keepRecentTokens": 2000},
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=home)
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(120, agent.kill)
timer.daemon = True
timer.start()


def send(m):
    agent.stdin.write(json.dumps(m) + "\n")
    agent.stdin.flush()


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
thoughts = []
result = None
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "agent_thought_chunk":
            thoughts.append(u["content"]["text"])
    elif method == "session/request_permission":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}})
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
              "params": {"sessionId": sid, "prompt": [{"type": "text", "text": "read every file"}]}})
    elif m.get("id") == 3:
        result = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check(result.get("stopReason") == "end_turn", f"the turn ended with {result}")
check(not any(r["summariser"] for r in REQUESTS), "a summary was asked for")
last = REQUESTS[-1]["tools"]
cleared = [t for t in last if "was cleared to free context" in t]
whole = [t for t in last if "line" in t]
check(cleared and len(last) < FILES, f"no read was cleared after {len(last)} reads")
check(len(whole) >= 5 and all("was cleared" not in t for t in last[-5:]), "the latest reads were cleared")
check(any("cleared to free context" in t for t in thoughts), f"the client was not told: {thoughts}")
print("ok")
