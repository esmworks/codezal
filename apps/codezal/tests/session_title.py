"""A session titled by its model, over ACP, against a provider scripted here.

Usage: session_title.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The first message titles the session by its first line at once. After the model answered it, the session's model
is asked once for a short title (the first message and the answer, no tools), and the client is told the new one,
cleaned of the quotes and full stop the model added. A second turn asks for no title.
"""

import json
import os
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
TURNS = []
TITLES = []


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
        if text(msgs[0]).startswith("You name chats"):
            TITLES.append(body)
            return self.stream("\"Windows build fix.\"")
        TURNS.append(body)
        return self.stream("Fixed the linker flags.")

    def stream(self, words):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        chunk = {"choices": [{"index": 0, "delta": {"content": words}, "finish_reason": None}]}
        self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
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
env = dict(os.environ, CODEZAL_HOME=home)
env.pop("CODEZAL_AUTO_TITLE", None)
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()


def send(m):
    agent.stdin.write(json.dumps(m) + "\n")
    agent.stdin.flush()


FIRST = "the windows build fails at the link step, can you look\nlog: error LNK2019 unresolved external"
send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
told, results, sid = [], {}, None
for line in agent.stdout:
    m = json.loads(line)
    if m.get("method") == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "session_info_update" and u.get("title"):
            told.append(u["title"])
            if len(told) == 2 and 3 in results:
                send({"jsonrpc": "2.0", "id": 4, "method": "session/prompt",
                      "params": {"sessionId": sid, "prompt": [{"type": "text", "text": "and the tests?"}]}})
    elif m.get("method"):
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
              "params": {"sessionId": sid, "prompt": [{"type": "text", "text": FIRST}]}})
    elif m.get("id") == 3:
        results[3] = m.get("result") or m.get("error")
        if len(told) == 2:
            send({"jsonrpc": "2.0", "id": 4, "method": "session/prompt",
                  "params": {"sessionId": sid, "prompt": [{"type": "text", "text": "and the tests?"}]}})
    elif m.get("id") == 4:
        results[4] = m.get("result") or m.get("error")
        break
time.sleep(0.5)
timer.cancel()
agent.terminate()
agent.wait()

check(results.get(3, {}).get("stopReason") == "end_turn", f"the first turn ended with {results}")
check(results.get(4, {}).get("stopReason") == "end_turn", f"the second turn ended with {results}")
check(told == ["the windows build fails at the link step, can you look", "Windows build fix"],
      f"the client was told the titles {told}")
check(len(TITLES) == 1, f"{len(TITLES)} title calls, not 1")
asked = TITLES[0]
check(not asked.get("tools"), f"the title call carried tools: {asked.get('tools')}")
message = text(asked["messages"][-1])
check("LNK2019" in message and "Fixed the linker flags." in message, f"the title call was asked {message!r}")
check(len(TURNS) == 2, f"{len(TURNS)} turn calls, not 2")
print("ok")
