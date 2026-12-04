"""Calls that only read, run together, over ACP, against a provider scripted here that also serves the pages fetched.

Usage: parallel_tools.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The model asks for two web_fetch calls and a read in one answer. The two pages are served only once both have
been requested, each waiting a few seconds for the other: had the calls run one after another, each would come back
"alone". The results go back to the model in the order the calls were given. In the asking mode both fetches are
asked about before either page is requested, one question at a time, and the two still run together.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
BODIES = []
EVENTS = []  # ("hit", path) and ("asked", title), in the order they happened
LOCK = threading.Lock()
BARRIER = [threading.Barrier(2, timeout=5)]


def note(event):
    with LOCK:
        EVENTS.append(event)


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        note(("hit", self.path))
        try:
            BARRIER[0].wait()
            text = f"page {self.path} came together"
        except threading.BrokenBarrierError:
            text = f"page {self.path} came alone"
        body = f"<html><body><p>{text}</p></body></html>".encode()
        self.send_response(200)
        self.send_header("content-type", "text/html; charset=utf-8")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        BODIES.append(body)
        if body["messages"][-1]["role"] == "tool":
            return self.stream([{"content": "Read them."}], "stop")
        base = f"http://127.0.0.1:{self.server.server_port}"
        n = len(BODIES)
        calls = [("web_fetch", {"url": f"{base}/a"}), ("web_fetch", {"url": f"{base}/b"}),
                 ("read", {"path": "notes.txt"})]
        deltas = [{"tool_calls": [{"index": i, "id": f"t{n}-{i}", "type": "function",
                                   "function": {"name": name, "arguments": json.dumps(args)}}]}
                  for i, (name, args) in enumerate(calls)]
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


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
codezal_home = os.path.join(SCRATCH, "codezal")
user_home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
for d in (codezal_home, user_home, project):
    os.makedirs(d)
with open(os.path.join(project, "notes.txt"), "w") as f:
    f.write("the notes say hello\n")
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


MODES = ["full-access", "ask"]
send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
sid = None
step = 0
marks = []  # where each step's events start
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        note(("asked", m["params"]["toolCall"].get("title", "")))
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}})
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        send({"jsonrpc": "2.0", "id": 100, "method": "session/set_mode",
              "params": {"sessionId": sid, "modeId": MODES[0]}})
    elif 100 <= m.get("id", 0) < 200:
        check("result" in m, f"setting a mode failed: {m}")
        with LOCK:
            marks.append(len(EVENTS))
        BARRIER[0] = threading.Barrier(2, timeout=5)
        prompt(200 + step, "read the two pages and the notes")
    elif m.get("id", 0) >= 200:
        check(m.get("result", {}).get("stopReason") == "end_turn", f"step {step} ended with {m}")
        step += 1
        if step == len(MODES):
            break
        send({"jsonrpc": "2.0", "id": 100 + step, "method": "session/set_mode",
              "params": {"sessionId": sid, "modeId": MODES[step]}})
timer.cancel()
agent.terminate()
agent.wait()

check(step == len(MODES), f"only {step} of the steps finished")
# Each step's model call after the tools: the three results, in the order the calls were given.
answers = [b for b in BODIES if b["messages"][-1]["role"] == "tool"]
check(len(answers) == len(MODES), f"model calls with tool results: {len(answers)}")
for i, body in enumerate(answers):
    results = [msg for msg in body["messages"] if msg["role"] == "tool"][-3:]
    ids = [r["tool_call_id"] for r in results]
    check(ids == sorted(ids) and len(set(ids)) == 3, f"step {i}: results in the order {ids}")
    text = [r["content"] if isinstance(r["content"], str) else json.dumps(r["content"]) for r in results]
    check("page /a came together" in text[0], f"step {i}: the first fetch gave {text[0]!r}")
    check("page /b came together" in text[1], f"step {i}: the second fetch gave {text[1]!r}")
    check("the notes say hello" in text[2], f"step {i}: the read gave {text[2]!r}")

full, ask = EVENTS[marks[0]:marks[1]], EVENTS[marks[1]:]
check(all(e[0] == "hit" for e in full), f"full access asked: {full}")
# In the asking mode the two fetches are asked about first, then both pages are requested.
check([e[0] for e in ask] == ["asked", "asked", "hit", "hit"], f"asking mode: {ask}")
check(ask[0][1].endswith("/a") and ask[1][1].endswith("/b"), f"asked in the order {ask[:2]}")
print("ok")
