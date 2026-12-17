"""Compaction counted in measured tokens, over ACP, against a provider speaking Anthropic's API scripted here.

Usage: measured_scale.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The provider counts each request at about twice and a fifth of the bytes-per-four estimate, as Claude counts text
in Turkish and long tool definitions. Most of the context is a long message of the person's, and a turn reads small
files one after another until the context passes the line, when only the two oldest outputs can be cleared. Every
clearing of old output and every summary must leave the next request under the line: one that counts on the bare
estimate thinks clearing them freed room it did not, and is followed by another at once, each rewriting the
provider's cache.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
RATE = 2.2
FILES = 14
PROMPT = "Read these notes, then the files one by one. " + "notlar ve ayrıntılar " * 1680
LINE = 34000  # the compaction line of the window below
EVENTS = []  # ("call", measured input) and ("context", note) in order
LOCK = threading.Lock()


def text(content):
    if isinstance(content, str):
        return content
    return " ".join(p.get("text", "") for p in content if isinstance(p, dict))


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        raw = self.rfile.read(int(self.headers["content-length"]))
        body = json.loads(raw)
        measured = int(len(raw) / 4 * RATE)
        summary = "working notes for the assistant" in text(body.get("system", [])) or \
            "Stop the task here." in text(body["messages"][-1]["content"])
        with LOCK:
            if not summary:
                EVENTS.append(("call", measured))
            reads = sum(1 for e in EVENTS if e[0] == "call")
        if summary:
            return self.reply("text", "## Task\n- read the files one by one", measured)
        if reads <= FILES:
            return self.reply("tool", {"path": f"f{reads}.txt"}, measured)
        return self.reply("text", "all read", measured)

    def reply(self, kind, what, measured):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()

        def event(v):
            self.wfile.write(f"event: {v['type']}\ndata: {json.dumps(v)}\n\n".encode())

        event({"type": "message_start", "message": {"usage": {"input_tokens": measured, "output_tokens": 0}}})
        if kind == "text":
            event({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})
            event({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": what}})
            stop = "end_turn"
        else:
            event({"type": "content_block_start", "index": 0,
                   "content_block": {"type": "tool_use", "id": f"t{len(EVENTS)}", "name": "read", "input": {}}})
            event({"type": "content_block_delta", "index": 0,
                   "delta": {"type": "input_json_delta", "partial_json": json.dumps(what)}})
            stop = "tool_use"
        event({"type": "content_block_stop", "index": 0})
        event({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": {"output_tokens": 10}})
        event({"type": "message_stop"})


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        print(EVENTS)
        sys.exit(1)


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
os.makedirs(home)
os.makedirs(project)
for i in range(1, FILES + 1):
    open(os.path.join(project, f"f{i}.txt"), "w").write(f"line {i} of a file read in turn\n" * 20)
# A window of 40000 with room for a 1000-token answer: the line is at 34000, and a compaction keeps 1600.
json.dump({"model": "claude-test", "defaultMode": "full-access", "contextWindow": 40000, "maxOutputTokens": 1000,
           "compaction": {"keepRecentTokens": 1600},
           "provider": {"id": "fake", "apiType": "anthropic", "baseUrl": f"http://127.0.0.1:{server.server_port}"}},
          open(os.path.join(home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=home, HOME=SCRATCH)
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(90, agent.kill)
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
    if m.get("method") == "session/update":
        u = m["params"]["update"]
        t = u.get("content", {}).get("text", "") if u.get("sessionUpdate") == "agent_thought_chunk" else ""
        if t.startswith("[Output of earlier tool calls cleared") or t.startswith("[Earlier conversation summarised"):
            with LOCK:
                EVENTS.append(("context", t))
        continue
    if m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
              "params": {"sessionId": sid, "prompt": [{"type": "text", "text": PROMPT}]}})
    elif m.get("id") == 3:
        result = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check(result and result.get("stopReason") == "end_turn", f"the turn ended with {result}")
freed = [i for i, e in enumerate(EVENTS) if e[0] == "context"]
check(freed, "the context never passed the line: the test reads too little")
for i in freed:
    after = next((e[1] for e in EVENTS[i + 1:] if e[0] == "call"), None)
    check(after is not None and after < LINE, f"after {EVENTS[i][1]!r} the next request measured {after}")
print("ok")
