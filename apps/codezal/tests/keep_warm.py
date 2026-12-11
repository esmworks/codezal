"""The provider's cache kept alive after a turn, over ACP, against a provider speaking Anthropic's API scripted here.

Usage: keep_warm.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

Keeping is sped up to once a second (CODEZAL_KEEP_WARM_EVERY). A turn that asks for it is followed by requests
that repeat its last one for nothing but the prompt; the next turn stops them, a turn that asks for none has none
after it, and keeping stops at the first request that did not read the cache. While a turn's tool runs longer than
that, its last request is kept alive too, whether or not the turn asked. Each is in the usage ledger.
"""

import json
import os
import queue
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
TURNS = []  # the bodies of streamed requests
PINGS = []  # the bodies of requests that keep the cache alive
MISS = [False]  # whether those find the cache gone


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if not body.get("stream"):
            PINGS.append(body)
            read = 0 if MISS[0] else 100
            return self.json({"type": "message", "role": "assistant", "stop_reason": "max_tokens", "content": [],
                              "usage": {"input_tokens": 2, "cache_read_input_tokens": read,
                                        "cache_creation_input_tokens": 100 - read, "output_tokens": 0}})
        TURNS.append(body)
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()

        def event(v):
            self.wfile.write(f"event: {v['type']}\ndata: {json.dumps(v)}\n\n".encode())

        event({"type": "message_start", "message": {"usage": {"input_tokens": 2, "output_tokens": 0,
                                                              "cache_creation_input_tokens": 100}}})
        last = body["messages"][-1]
        if last["role"] == "user" and any(isinstance(p, dict) and p.get("text") == "wait"
                                          for p in last["content"] if isinstance(last["content"], list)):
            # A tool that runs for three seconds.
            event({"type": "content_block_start", "index": 0,
                   "content_block": {"type": "tool_use", "id": "t1", "name": "bash", "input": {}}})
            event({"type": "content_block_delta", "index": 0, "delta": {
                "type": "input_json_delta", "partial_json": json.dumps({"command": "sleep 3"})}})
            event({"type": "content_block_stop", "index": 0})
            event({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 3}})
            event({"type": "message_stop"})
            return
        event({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})
        event({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Done."}})
        event({"type": "content_block_stop", "index": 0})
        event({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 3}})
        event({"type": "message_stop"})

    def json(self, v):
        data = json.dumps(v).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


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
json.dump({"model": "claude-test", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "anthropic", "baseUrl": f"http://127.0.0.1:{server.server_port}"}},
          open(os.path.join(codezal_home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home, CODEZAL_KEEP_WARM_EVERY="1")
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()
answers = queue.Queue()


def read():
    for line in agent.stdout:
        m = json.loads(line)
        if "id" in m and "method" not in m:
            answers.put(m)


threading.Thread(target=read, daemon=True).start()


def call(rid, method, params):
    agent.stdin.write(json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}) + "\n")
    agent.stdin.flush()
    while True:
        m = answers.get(timeout=30)
        if m["id"] == rid:
            return m


def prompt(rid, text, minutes):
    meta = {"codezal": {"keepCacheWarm": minutes}}
    return call(rid, "session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": text}], "_meta": meta})


call(1, "initialize", {"protocolVersion": 1})
sid = call(2, "session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]

# A turn that asks for it: its last request goes again, about once a second, for nothing but its prompt.
check(prompt(10, "one", 1).get("result", {}).get("stopReason") == "end_turn", "the first turn")
time.sleep(3.5)
check(len(PINGS) >= 2, f"{len(PINGS)} requests kept the cache alive")
expected = dict(TURNS[-1])
del expected["stream"]
expected["max_tokens"] = 0
check(all(p == expected for p in PINGS), f"kept with {PINGS[0]} for {TURNS[-1]}")

# The next turn stops them, and one that asks for none has none after it.
check("result" in prompt(11, "two", 0), "the second turn")
after = len(PINGS)
time.sleep(2.5)
check(len(PINGS) == after, f"{len(PINGS) - after} requests after a turn that asked for none")

# A tool that runs longer than the keeping interval has its turn's last request kept alive while it runs, in a turn
# that asked for none after it; once the turn is done, none.
check("result" in prompt(14, "wait", 0), "the turn with a tool")
during = len(PINGS) - after
check(during >= 2, f"{during} requests kept the cache alive while the tool ran")
check(all(p["messages"][-1]["content"][0]["text"] == "wait" for p in PINGS[after:]), f"kept with {PINGS[-1]}")
after = len(PINGS)
time.sleep(2.5)
check(len(PINGS) == after, f"{len(PINGS) - after} requests after the turn with a tool")

# A request that finds the cache gone is the last.
MISS[0] = True
check("result" in prompt(12, "three", 1), "the third turn")
time.sleep(3.5)
check(len(PINGS) == after + 1, f"{len(PINGS) - after} requests after the cache was gone")

# Each is in the usage ledger, with no output.
with open(os.path.join(codezal_home, "usage.jsonl")) as f:
    calls = [json.loads(line) for line in f]
check(len(calls) == len(TURNS) + len(PINGS), f"{len(calls)} calls in the ledger for {len(TURNS)} + {len(PINGS)}")
check(sum(1 for c in calls if c["output"] == 0) == len(PINGS), f"ledger {calls}")

bad = call(13, "session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": "x"}],
                                   "_meta": {"codezal": {"keepCacheWarm": "soon"}}})
check("error" in bad, f"a keepCacheWarm that is not minutes: {bad}")
timer.cancel()
agent.terminate()
agent.wait()
print("ok")
