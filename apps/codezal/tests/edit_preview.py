"""An edit asked about over ACP carries the change it would make, against a provider scripted here.

Usage: edit_preview.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

In the asking mode the model asks for an edit. The permission question holds a diff of the whole file before and
after, so the client can show what it allows; refused, the file is left as it was.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if body["messages"][-1]["role"] == "tool":
            return self.stream([{"content": "Left it."}], "stop")
        args = {"path": "a.txt", "edits": [{"oldText": "two", "newText": "TWO"}]}
        deltas = [{"tool_calls": [{"index": 0, "id": "e1", "type": "function",
                                   "function": {"name": "edit", "arguments": json.dumps(args)}}]}]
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
target = os.path.join(project, "a.txt")
with open(target, "w") as f:
    f.write("one\ntwo\nthree\n")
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


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
asked = []
result = None
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        asked.append(m["params"]["toolCall"])
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}})
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
              "params": {"sessionId": m["result"]["sessionId"], "prompt": [{"type": "text", "text": "edit it"}]}})
    elif m.get("id") == 3:
        result = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check(result and result.get("stopReason") == "end_turn", f"the turn did not end: {result}")
check(len(asked) == 1, f"asked {len(asked)} times")
diffs = [c for c in asked[0].get("content") or [] if c.get("type") == "diff"]
check(len(diffs) == 1, f"the question carries no diff: {asked[0]}")
check(diffs[0]["path"] == os.path.realpath(target) or diffs[0]["path"] == target, f"diff of {diffs[0]['path']}")
check(diffs[0].get("oldText") == "one\ntwo\nthree\n", f"old text {diffs[0].get('oldText')!r}")
check(diffs[0].get("newText") == "one\nTWO\nthree\n", f"new text {diffs[0].get('newText')!r}")
check(open(target).read() == "one\ntwo\nthree\n", "a refused edit changed the file")
print("ok")
