"""Checks at the end of the model's answer, over ACP, against a provider scripted here.

Usage: turn_check.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The first answer is empty: the model is sent back once with a note saying so, and the client is told the note as
the agent's. The answer after it is empty too, and the turn ends there rather than sending the model back again.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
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
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        REQUESTS.append([text(m) for m in body["messages"] if m["role"] == "user"])
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        end = {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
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
json.dump({"model": "m", "defaultMode": "full-access",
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
told = []
result = None
for line in agent.stdout:
    m = json.loads(line)
    if m.get("method") == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "user_message_chunk":
            told.append(u)
    elif m.get("method"):
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
              "params": {"sessionId": m["result"]["sessionId"], "prompt": [{"type": "text", "text": "fix it"}]}})
    elif m.get("id") == 3:
        result = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check(result.get("stopReason") == "end_turn", f"the turn ended with {result}")
check(len(REQUESTS) == 2, f"{len(REQUESTS)} model calls, not 2")
check(any("answer was empty" in u for u in REQUESTS[1]), f"the second call had no note: {REQUESTS[1]}")
news = [u for u in told if ((u.get("_meta") or {}).get("codezal") or {}).get("news")]
check(len(news) == 1 and "answer was empty" in news[0]["content"]["text"], f"the client was told {told}")
print("ok")
