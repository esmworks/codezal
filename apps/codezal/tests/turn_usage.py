"""What a turn is said to have used, over ACP, against a provider scripted here.

Usage: turn_usage.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

Every model call that answers reports the same tokens, so a turn's usage tells how many calls it counts. A call
whose last message is a tool's result is refused when the turn is meant to fail: such a turn has one call that
answered, and its error carries that call's tokens. A subagent that fails the same way counts for its parent, as
does one in the background, with the turn that ends next.
"""

import json
import os
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
IN, OUT, CACHED = 1000, 100, 400
child_answered = threading.Event()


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
        child = msgs[0]["role"] == "system" and "working as a subagent" in text(msgs[0])
        after_tool = msgs[-1]["role"] == "tool"
        asked = [text(m) for m in msgs if m["role"] == "user"][-1]
        if "FAIL" in asked and (child or "SUBAGENT" not in asked):
            if after_tool:
                return self.refuse()
            return self.call("bash", {"command": "true"})
        if not child and not after_tool and "SUBAGENT" in asked and not asked.startswith("["):
            return self.call("subagent", {"description": "look", "prompt": asked.replace("SUBAGENT", ""),
                                          "background": "BEHIND" in asked})
        self.stream([{"content": "done"}], "stop")
        if child:
            child_answered.set()

    def refuse(self):
        out = json.dumps({"error": {"message": "refused here"}}).encode()
        self.send_response(400)
        self.send_header("content-length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    def call(self, name, args):
        self.stream([{"tool_calls": [{"index": 0, "id": "c1", "type": "function",
                                      "function": {"name": name, "arguments": json.dumps(args)}}]}], "tool_calls")

    def stream(self, deltas, finish):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for d in deltas:
            chunk = {"choices": [{"index": 0, "delta": d, "finish_reason": None}]}
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        end = {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
               "usage": {"prompt_tokens": IN, "completion_tokens": OUT,
                         "prompt_tokens_details": {"cached_tokens": CACHED}}}
        self.wfile.write(b"data: " + json.dumps(end).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        sys.exit(1)


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
codezal_home, user_home, project = (os.path.join(SCRATCH, d) for d in ("codezal", "home", "project"))
for d in (codezal_home, user_home, project):
    os.makedirs(d)
json.dump({"model": "m", "models": ["m"], "defaultMode": "full-access", "autoTitle": False,
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(codezal_home, "config.json"), "w"))
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home))
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()
ids = iter(range(1, 1000))


def request(method, params):
    rid = next(ids)
    agent.stdin.write(json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}) + "\n")
    agent.stdin.flush()
    for line in agent.stdout:
        m = json.loads(line)
        if m.get("id") == rid and "method" not in m:
            return m
    check(False, f"the agent stopped before answering {method}")


def calls(usage):
    """How many calls `usage` counts, all of its numbers agreeing on it."""
    n = usage["outputTokens"] // OUT
    want = {"inputTokens": n * IN, "outputTokens": n * OUT, "totalTokens": n * (IN + OUT), "cachedReadTokens": n * CACHED}
    check(usage == want, f"usage: {usage}, not {want}")
    return n


request("initialize", {"protocolVersion": 1})
sid = request("session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]
prompt = lambda t: request("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": t}]})

r = prompt("hello")
check(calls(r["result"]["usage"]) == 1, r)

# The turn's second call is refused, and what the first used is told with the error.
r = prompt("FAIL")
check("refused here" in r["error"]["data"]["details"], r)
check(calls(r["error"]["data"]["usage"]) == 1, r)

# The parent's two calls, and the subagent's one before it failed.
r = prompt("SUBAGENT FAIL")
check(calls(r["result"]["usage"]) == 3, r)

# The one in the background ends after the turn that started it, or before; between them, the turns count all three.
r = prompt("SUBAGENT BEHIND")
first = calls(r["result"]["usage"])
check(child_answered.wait(10), "the background subagent answers")
time.sleep(1)
r = prompt("hello")
check(first + calls(r["result"]["usage"]) in (4, 5), f"with the background subagent: {first}, then {r}")
timer.cancel()
agent.terminate()
print("ok")
