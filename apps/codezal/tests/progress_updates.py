"""The notes a model writes between its tool calls, over ACP, against a provider speaking Anthropic's API scripted here.

Usage: progress_updates.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

A model that writes them as thinking blocks is asked for their text, under the beta that returns it. Each note is
sent to the client as the agent's message text, before the tool call it introduces, and goes back to the provider
in the history as the thinking block it came in.
"""

import json
import os
import queue
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
NOTE = "Looking at the files first."
REQUESTS = []  # (headers, body) of each streamed request


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        REQUESTS.append((dict(self.headers), body))
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()

        def event(v):
            self.wfile.write(f"event: {v['type']}\ndata: {json.dumps(v)}\n\n".encode())

        event({"type": "message_start", "message": {"usage": {"input_tokens": 2, "output_tokens": 0}}})
        if len(REQUESTS) == 1:
            # A note, then the tool call it introduces.
            event({"type": "content_block_start", "index": 0,
                   "content_block": {"type": "thinking", "thinking": "", "signature": ""}})
            event({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": NOTE}})
            event({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "s1"}})
            event({"type": "content_block_stop", "index": 0})
            event({"type": "content_block_start", "index": 1,
                   "content_block": {"type": "tool_use", "id": "t1", "name": "bash", "input": {}}})
            event({"type": "content_block_delta", "index": 1, "delta": {
                "type": "input_json_delta", "partial_json": json.dumps({"command": "true"})}})
            event({"type": "content_block_stop", "index": 1})
            event({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 3}})
        else:
            event({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})
            event({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "All done."}})
            event({"type": "content_block_stop", "index": 0})
            event({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 3}})
        event({"type": "message_stop"})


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
json.dump({"model": "claude-fable-5-2", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "anthropic", "baseUrl": f"http://127.0.0.1:{server.server_port}"}},
          open(os.path.join(codezal_home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()
answers = queue.Queue()
updates = []  # the session's updates, in order


def read():
    for line in agent.stdout:
        m = json.loads(line)
        if m.get("method") == "session/update":
            updates.append(m["params"]["update"])
        elif "id" in m and "method" not in m:
            answers.put(m)


threading.Thread(target=read, daemon=True).start()


def call(rid, method, params):
    agent.stdin.write(json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}) + "\n")
    agent.stdin.flush()
    while True:
        m = answers.get(timeout=30)
        if m["id"] == rid:
            return m


call(1, "initialize", {"protocolVersion": 1})
sid = call(2, "session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]
done = call(3, "session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "go"}]})
check(done.get("result", {}).get("stopReason") == "end_turn", f"the turn: {done}")
check(len(REQUESTS) == 2, f"{len(REQUESTS)} requests")

# Asked for, under its beta.
headers, first = REQUESTS[0]
beta = {k.lower(): v for k, v in headers.items()}.get("anthropic-beta", "")
check("thinking-display-updates-2026-08-18" in beta.split(","), f"the beta header: {beta!r}")
check(first.get("thinking") == {"type": "adaptive", "display": "updates"}, f"thinking: {first.get('thinking')}")

# Sent as the agent's words, before the tool call, and not as a thought.
seen = [(u["sessionUpdate"], u.get("content", {}).get("text", "") if isinstance(u.get("content"), dict) else "")
        for u in updates]
said = [i for i, (kind, text) in enumerate(seen) if kind == "agent_message_chunk" and NOTE in text]
tool = [i for i, (kind, _) in enumerate(seen) if kind == "tool_call"]
check(said and tool and said[0] < tool[0], f"the note before the tool call: {seen}")
check(not any(kind == "agent_thought_chunk" and NOTE in text for kind, text in seen), f"the note as a thought: {seen}")
check(any(kind == "agent_message_chunk" and "All done." in text for kind, text in seen), f"the answer: {seen}")

# Back in the history as the thinking block it came in.
_, second = REQUESTS[1]
blocks = [b for m in second["messages"] if m["role"] == "assistant" for b in m["content"]]
check({"type": "thinking", "thinking": NOTE, "signature": "s1"} in blocks, f"the history: {blocks}")
check(not any(b.get("type") == "text" and NOTE in b.get("text", "") for b in blocks), f"the note as text: {blocks}")

agent.kill()
print("ok")
