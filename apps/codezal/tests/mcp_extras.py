"""An MCP server's prompts, resources and tool options over ACP, against a model and servers scripted here.

Usage: mcp_extras.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The stdio server has three tools, of which the config gives the model two, one with a short time limit; a prompt
that takes arguments, and one whose command would be the same; and two resources, one of them binary. An HTTP
server that wants a sign-in answers 401.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
SEEN = []  # the last message of each model request, as text
TOOLS = []  # the tool names of the first model request
STEPS = {
    "resources": [("list_mcp_resources", {}), ("read_mcp_resource", {"server": "kb", "uri": "kb://guide"}),
                  ("read_mcp_resource", {"server": "kb", "uri": "kb://logo"})],
    "slow": [("mcp__kb__slow", {})],
}
SERVER = r'''
import json, sys, time
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    meth, p = m["method"], m.get("params", {})
    if meth == "initialize":
        r = {"protocolVersion": "2025-06-18", "serverInfo": {"name": "kb", "version": "1"},
             "capabilities": {"tools": {}, "prompts": {}, "resources": {}}}
    elif meth == "tools/list":
        r = {"tools": [{"name": n, "inputSchema": {"type": "object"}} for n in ("search", "slow", "drop_all")]}
    elif meth == "tools/call":
        if p["name"] == "slow": time.sleep(5)
        r = {"content": [{"type": "text", "text": "called " + p["name"]}]}
    elif meth == "prompts/list":
        r = {"prompts": [{"name": "review file", "description": "Review a file",
                          "arguments": [{"name": "file", "required": True}, {"name": "focus"}]},
                         {"name": "review_file", "description": "Another"}]}
    elif meth == "prompts/get":
        a = p["arguments"]
        r = {"messages": [{"role": "user", "content": {"type": "text", "text": "Review " + a["file"]}},
                          {"role": "assistant", "content": {"type": "text", "text": "Looking at " + a.get("focus", "all")}}]}
    elif meth == "resources/list":
        r = {"resources": [{"uri": "kb://guide", "name": "guide", "description": "How we work"},
                           {"uri": "kb://logo", "name": "logo", "mimeType": "image/png"}]}
    elif meth == "resources/read":
        if p["uri"] == "kb://guide":
            r = {"contents": [{"uri": p["uri"], "mimeType": "text/plain", "text": "Write tests first."}]}
        else:
            r = {"contents": [{"uri": p["uri"], "mimeType": "image/png", "blob": "iVBORw0KGgo="}]}
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32601, "message": "no " + meth}}), flush=True)
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
'''


def text_of(message):
    c = message["content"]
    return c if isinstance(c, str) else "\n".join(p.get("text", "") for p in c)


class Http(BaseHTTPRequestHandler):
    """The model at /v1, and an MCP server at /mcp that wants a sign-in."""

    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if self.path.startswith("/mcp"):
            self.send_response(401)
            self.send_header("www-authenticate", 'Bearer resource_metadata="http://127.0.0.1/none"')
            self.end_headers()
            return
        if not TOOLS:
            TOOLS.extend(t["function"]["name"] for t in body.get("tools", []))
        last = body["messages"][-1]
        SEEN.append(text_of(last))
        turn = max(i for i, m in enumerate(body["messages"]) if m["role"] == "user")
        steps = STEPS.get(text_of(body["messages"][turn]).split()[0], [])
        done = sum(1 for m in body["messages"][turn:] if m["role"] == "tool")
        if done >= len(steps):
            return self.stream([{"content": "Done."}], "stop")
        name, args = steps[done]
        deltas = [{"tool_calls": [{"index": 0, "id": f"c{done}", "type": "function",
                                   "function": {"name": name, "arguments": json.dumps(args)}}]}]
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
server_py = os.path.join(SCRATCH, "kb.py")
with open(server_py, "w") as f:
    f.write(SERVER)
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": base + "/v1"},
           "mcpServers": {
               "kb": {"command": sys.executable, "args": [server_py],
                      "disabledTools": ["drop_*", "typo_tool"], "toolTimeout": 1},
               "locked": {"url": base + "/mcp"}}},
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


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
prompts = ["/mcp:kb:review_file a.rs speed and safety", "/mcp:kb:review_file", "resources", "slow"]
answers = {}
results = []  # each finished tool call's output
commands = []
problems = []
sid = None
rid = 10
pending = list(prompts)
for line in agent.stdout:
    m = json.loads(line)
    if m.get("method") == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "available_commands_update":
            commands = u["availableCommands"]
        if u.get("sessionUpdate") == "tool_call_update" and u.get("status") in ("completed", "failed"):
            results.append((u.get("rawOutput") or {}).get("output", ""))
        continue
    if m.get("method"):
        continue
    if m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        problems = m["result"].get("_meta", {}).get("codezal", {}).get("mcpProblems", [])
    elif m.get("id") == rid:
        answers[prompts[rid - 10]] = m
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

check(any("`locked`" in p and "HTTP 401" in p and "codezal mcp login" in p for p in problems), f"problems {problems}")
check(any("`typo_tool`" in p and "names none" in p for p in problems), f"problems {problems}")
check(not any("drop_" in p for p in problems), f"problems {problems}")
check(any("`review_file` would be /mcp:kb:review_file like `review file`" in p for p in problems), f"problems {problems}")
review = next((c for c in commands if c["name"] == "mcp:kb:review_file"), None)
check(review is not None, f"commands {commands}")
check(review["description"] == "Review a file" and review["input"]["hint"] == "<file> [focus]", f"{review}")
check("mcp__kb__search" in TOOLS and "mcp__kb__slow" in TOOLS, f"tools {TOOLS}")
check("mcp__kb__drop_all" not in TOOLS, f"tools {TOOLS}")
check("list_mcp_resources" in TOOLS and "read_mcp_resource" in TOOLS, f"tools {TOOLS}")
check(SEEN[0] == "Review a.rs\n\n[The assistant, in this prompt:]\nLooking at speed and safety", f"{SEEN[0]!r}")
missing = answers["/mcp:kb:review_file"]
check("error" in missing and "needs file" in json.dumps(missing["error"]), f"missing: {missing}")
check(len(results) == 4, f"results {results}")
check("kb:" in results[0] and "- kb://guide (guide): How we work" in results[0], f"list: {results[0]!r}")
check(results[1] == "Write tests first.", f"read: {results[1]!r}")
check("binary (image/png" in results[2] and "iVBOR" not in results[2], f"blob: {results[2]!r}")
check("did not answer tools/call in time" in results[3], f"slow: {results[3]!r}")
print("ok")
