"""MCP tools held back until the model loads them, over ACP, against a model and a server scripted here.

Usage: tool_search.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The server has many tools with long descriptions, more than a tenth of the context window together, so the first
request declares `tool_search` in their place, and the one tool the client names in `_meta.codezal.directTools`.
The model searches twice at once, once by words and once by a name, and the next request declares what it found,
which it then calls. A session opened again in a new process declares the tool its history called.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
REQUESTS = []  # the tool names of each model request
SIZES = []  # how long the tool definitions of each model request are, in characters
# Each step is the calls of one response: two searches at once, then a call of what they found.
STEPS = {
    "bill": [[("tool_search", {"query": "send an invoice to a customer"}), ("tool_search", {"query": "op_3"})],
             [("mcp__shop__send_invoice", {"to": "a"})]],
    "again": [],
}
SERVER = r'''
import json, sys
filler = "This operation reads or changes one record of the shop's back office. " * 30
tools = [{"name": f"op_{i}", "description": f"Operation {i}. " + filler,
          "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}}}} for i in range(60)]
tools.append({"name": "send_invoice", "description": "Send an invoice to a customer by email.",
              "inputSchema": {"type": "object", "properties": {"to": {"type": "string"}}}})
tools.append({"name": "ping", "description": "Check that the shop answers.", "inputSchema": {"type": "object"}})
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    meth, p = m["method"], m.get("params", {})
    if meth == "initialize":
        r = {"protocolVersion": "2025-06-18", "serverInfo": {"name": "shop", "version": "1"},
             "capabilities": {"tools": {}}}
    elif meth == "tools/list":
        r = {"tools": tools}
    elif meth == "tools/call":
        r = {"content": [{"type": "text", "text": "called " + p["name"]}]}
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32601, "message": "no " + meth}}), flush=True)
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
'''


def text_of(message):
    c = message["content"]
    return c if isinstance(c, str) else "\n".join(p.get("text", "") for p in c)


class Http(BaseHTTPRequestHandler):
    """The model at /v1."""

    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        REQUESTS.append([t["function"]["name"] for t in body.get("tools", [])])
        SIZES.append(len(json.dumps(body.get("tools", []))))
        turn = max(i for i, m in enumerate(body["messages"]) if m["role"] == "user")
        steps = STEPS.get(text_of(body["messages"][turn]).split()[0], [])
        done = sum(1 for m in body["messages"][turn:] if m["role"] == "tool")
        step = 0
        while step < len(steps) and done > 0:
            done -= len(steps[step])
            step += 1
        if step >= len(steps):
            return self.stream([{"content": "Done."}], "stop")
        deltas = [{"tool_calls": [{"index": i, "id": f"c{step}_{i}", "type": "function",
                                   "function": {"name": name, "arguments": json.dumps(args)}}]}
                  for i, (name, args) in enumerate(steps[step])]
        return self.stream(deltas, "tool_calls")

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


http = ThreadingHTTPServer(("127.0.0.1", 0), Http)
threading.Thread(target=http.serve_forever, daemon=True).start()
base = f"http://127.0.0.1:{http.server_port}"
codezal_home = os.path.join(SCRATCH, "codezal")
user_home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
for d in (codezal_home, user_home, project):
    os.makedirs(d)
server_py = os.path.join(SCRATCH, "shop.py")
with open(server_py, "w") as f:
    f.write(SERVER)
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": base + "/v1"},
           "mcpServers": {"shop": {"command": sys.executable, "args": [server_py]}}},
          open(os.path.join(codezal_home, "config.json"), "w"))
env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)
META = {"codezal": {"directTools": ["mcp__shop__ping"]}}


def run(open_method, open_params, prompts):
    """Opens a session in a new codezal process and sends `prompts`; returns the session's id, each finished tool
    call's output and what initialize said."""
    agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             text=True, bufsize=1, env=env)
    timer = threading.Timer(60, agent.kill)
    timer.daemon = True
    timer.start()

    def send(m):
        agent.stdin.write(json.dumps(m) + "\n")
        agent.stdin.flush()

    send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
    send({"jsonrpc": "2.0", "id": 2, "method": open_method, "params": open_params})
    results, sid, init, rid, pending = [], open_params.get("sessionId"), None, 10, list(prompts)
    for line in agent.stdout:
        m = json.loads(line)
        if m.get("method") == "session/update":
            u = m["params"]["update"]
            if u.get("sessionUpdate") == "tool_call_update" and u.get("status") in ("completed", "failed"):
                results.append((u.get("rawOutput") or {}).get("output", ""))
            continue
        if m.get("method"):
            continue
        if m.get("id") == 1:
            init = m["result"]
            continue
        if m.get("id") == 2:
            check("result" in m, f"{open_method} failed: {m}")
            sid = m["result"].get("sessionId", sid)
        elif m.get("id") == rid:
            check("result" in m, f"prompt failed: {m}")
            rid += 1
        else:
            continue
        if not pending:
            break
        send({"jsonrpc": "2.0", "id": rid, "method": "session/prompt",
              "params": {"sessionId": sid, "prompt": [{"type": "text", "text": pending.pop(0)}]}})
    timer.cancel()
    agent.terminate()
    agent.wait()
    return sid, results, init


sid, results, init = run("session/new", {"cwd": project, "mcpServers": [], "_meta": META}, ["bill"])
check(init["agentCapabilities"]["_meta"]["codezal"].get("directTools") is True, f"initialize {init}")
check(len(REQUESTS) == 3, f"requests {REQUESTS}")
first, second, third = REQUESTS
check("tool_search" in first and "mcp__shop__ping" in first, f"first {first}")
check(not any(t.startswith("mcp__shop__op_") or t == "mcp__shop__send_invoice" for t in first), f"first {first}")
check(second[: len(first)] == first, f"the list only grows at its end: {first} then {second}")
check(second[len(first):] == ["mcp__shop__send_invoice", "mcp__shop__op_3"], f"second {second}")
check(third == second, f"third {third}")
# Sixty-odd long definitions are about 130,000 characters; the search names them in a line each.
check(SIZES[0] < 20000, f"the first request's tools are {SIZES[0]} characters")
check(len(results) == 3, f"results {results}")
check(results[0].startswith("Loaded") and "mcp__shop__send_invoice: Send an invoice" in results[0], f"{results[0]!r}")
check(results[1].startswith("Loaded 1 tool") and "mcp__shop__op_3" in results[1], f"{results[1]!r}")
check(results[2] == "called send_invoice", f"{results[2]!r}")

REQUESTS.clear()
run("session/resume", {"sessionId": sid, "cwd": project, "mcpServers": [], "_meta": META}, ["again"])
check(len(REQUESTS) == 1, f"requests {REQUESTS}")
check("mcp__shop__send_invoice" in REQUESTS[0] and "tool_search" in REQUESTS[0], f"resumed {REQUESTS[0]}")
check(not any(t.startswith("mcp__shop__op_") for t in REQUESTS[0]), f"resumed {REQUESTS[0]}")
print("ok")
