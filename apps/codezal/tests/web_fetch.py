"""web_fetch over ACP, against a provider scripted here that also serves the page fetched.

Usage: web_fetch.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

In the asking mode the fetch is asked about, as a call of kind fetch, and when rejected the page is not requested.
In full access it runs unasked, and the model gets the page as Markdown.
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
        url = f"http://127.0.0.1:{self.server.server_port}/notes"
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


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
sid = None
asked = []
kinds = set()
results = {}
hits_after_ask = None
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        tc = m["params"]["toolCall"]
        asked.append((tc.get("title", ""), tc.get("kind")))
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}})
    elif method == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "tool_call":
            kinds.add(u.get("kind"))
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        prompt(3, "read the notes")
    elif m.get("id") == 3:
        results[3] = m.get("result") or m.get("error")
        hits_after_ask = list(PAGE_HITS)
        send({"jsonrpc": "2.0", "id": 4, "method": "session/set_mode",
              "params": {"sessionId": sid, "modeId": "full-access"}})
    elif m.get("id") == 4:
        prompt(5, "read them now")
    elif m.get("id") == 5:
        results[5] = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check(results[3].get("stopReason") == "end_turn", f"the asking turn ended with {results[3]}")
check(len(asked) == 1 and asked[0][0].startswith("Fetch http://127.0.0.1:") and asked[0][1] == "fetch",
      f"asked about: {asked}")
check(hits_after_ask == [], f"the rejected fetch requested the page: {hits_after_ask}")
check("fetch" in kinds, f"tool call kinds: {kinds}")
check(any("web_fetch" == t["function"]["name"] for t in BODIES[0].get("tools", [])), "the model was not offered web_fetch")

check(results[5].get("stopReason") == "end_turn", f"the full access turn ended with {results[5]}")
check(len(asked) == 1, f"full access asked: {asked}")
check(PAGE_HITS == ["/notes"], f"page requests: {PAGE_HITS}")
fetched = [msg["content"] for msg in BODIES[-1]["messages"] if msg["role"] == "tool"][-1]
check("# Release notes" in fetched and "Version **2** is out." in fetched, f"the model got: {fetched}")
check("track()" not in fetched, f"the script came along: {fetched}")
print("ok")
