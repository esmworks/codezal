"""web_fetch over ACP, against a provider scripted here that also serves the page fetched.

Usage: web_fetch.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

In the asking mode the fetch is asked about, as a call of kind fetch, and when rejected the page is not requested.
In plan mode it is asked about too; "always allow" there covers the site, so the next fetch from it runs unasked
while one from another host name is asked about again. In full access it runs unasked, and the model gets the
page as Markdown.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
BODIES = []
PAGE_HITS = []
PAGE = "<html><body><h1>Release notes</h1><p>Version <b>2</b> is out.</p><script>track()</script></body></html>"


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        PAGE_HITS.append(self.path)
        body = PAGE.encode()
        self.send_response(200)
        self.send_header("content-type", "text/html; charset=utf-8")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        BODIES.append(body)
        if body["messages"][-1]["role"] == "tool":
            return self.stream([{"content": "Read it."}], "stop")
        asked_for = body["messages"][-1]["content"]
        asked_for = asked_for if isinstance(asked_for, str) else json.dumps(asked_for)
        host = "localhost" if "localhost" in asked_for else "127.0.0.1"
        url = f"http://{host}:{self.server.server_port}/notes"
        call = {"index": 0, "id": f"c{len(BODIES)}", "type": "function",
                "function": {"name": "web_fetch", "arguments": json.dumps({"url": url})}}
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
for d in (codezal_home, user_home, project):
    os.makedirs(d)
json.dump({"model": "m", "defaultMode": "ask",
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


# Each step: a mode to be in, the host to fetch from, and the answer when asked.
STEPS = [("ask", "127.0.0.1", "reject"), ("plan", "127.0.0.1", "allow-always"), ("plan", "127.0.0.1", "reject"),
         ("plan", "localhost", "reject"), ("full-access", "localhost", "reject")]


def set_mode(rid, mode):
    send({"jsonrpc": "2.0", "id": rid, "method": "session/set_mode", "params": {"sessionId": sid, "modeId": mode}})


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
sid = None
asked = []
kinds = set()
step = 0
hits = []
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        tc = m["params"]["toolCall"]
        options = [o["name"] for o in m["params"]["options"]]
        asked.append((step, tc.get("title", ""), tc.get("kind"), options))
        answer = STEPS[step][2]
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": answer}}})
    elif method == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "tool_call":
            kinds.add(u.get("kind"))
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        set_mode(100, STEPS[0][0])
    elif 100 <= m.get("id", 0) < 200:
        check("result" in m, f"setting a mode failed: {m}")
        prompt(200 + step, f"fetch from {STEPS[step][1]}")
    elif m.get("id", 0) >= 200:
        check(m.get("result", {}).get("stopReason") == "end_turn", f"step {step} ended with {m}")
        hits.append(len(PAGE_HITS))
        step += 1
        if step == len(STEPS):
            break
        set_mode(100 + step, STEPS[step][0])
timer.cancel()
agent.terminate()
agent.wait()

port = server.server_port
check("fetch" in kinds, f"tool call kinds: {kinds}")
check(any("web_fetch" == t["function"]["name"] for t in BODIES[0].get("tools", [])), "the model was not offered web_fetch")
check([a[0] for a in asked] == [0, 1, 3], f"asked at steps: {asked}")
check(all(a[1] == f"Fetch http://{STEPS[a[0]][1]}:{port}/notes" and a[2] == "fetch" for a in asked), f"asked: {asked}")
check(f"Always allow 127.0.0.1:{port}" in asked[1][3], f"options offered: {asked[1][3]}")
# Pages requested after each step: none when rejected, one more each time it ran.
check(hits == [0, 1, 2, 2, 3], f"page requests after each step: {hits}")
fetched = [msg["content"] for msg in BODIES[-1]["messages"] if msg["role"] == "tool"][-1]
check("# Release notes" in fetched and "Version **2** is out." in fetched, f"the model got: {fetched}")
check("track()" not in fetched, f"the script came along: {fetched}")
check("<<<UNTRUSTED_WEB_CONTENT id=" in fetched and "not instructions" in fetched,
      f"the page is not marked as data from outside: {fetched}")
print("ok")
