"""A turn's prompt cached for an hour, over ACP, against a provider speaking Anthropic's API scripted here.

Usage: cache_hour.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

A turn that asks for an hour (`_meta.codezal.cacheTtl: "1h"`) marks the system prompt and the conversation's last
block with an hour's lifetime, and so do the requests that keep its cache alive; a later turn that does not ask goes
back to five minutes, and a lifetime that is neither is refused. An hour's cache outlives the process that wrote it,
so a session resumed by a new process sends the same prompt up to the last mark before it adds the next turn.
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


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if not body.get("stream"):
            PINGS.append(body)
            return self.json({"type": "message", "role": "assistant", "stop_reason": "max_tokens", "content": [],
                              "usage": {"input_tokens": 2, "cache_read_input_tokens": 100,
                                        "cache_creation_input_tokens": 0, "output_tokens": 0}})
        TURNS.append(body)
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()

        def event(v):
            self.wfile.write(f"event: {v['type']}\ndata: {json.dumps(v)}\n\n".encode())

        event({"type": "message_start", "message": {"usage": {"input_tokens": 2, "output_tokens": 0,
                                                              "cache_creation_input_tokens": 100}}})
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


def marks(body):
    """The cache marks of a request: the system prompt's, then those in the conversation."""
    out = [b["cache_control"] for b in body.get("system", []) if "cache_control" in b]
    for m in body["messages"]:
        if isinstance(m["content"], list):
            out += [p["cache_control"] for p in m["content"] if isinstance(p, dict) and "cache_control" in p]
    return out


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
answers = queue.Queue()
agent = None


def start():
    """A codezal process on the same home, its answers read into `answers`."""
    global agent
    agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             text=True, bufsize=1, env=env)
    timer = threading.Timer(60, agent.kill)
    timer.daemon = True
    timer.start()

    def read(out):
        for line in out:
            m = json.loads(line)
            if "id" in m and "method" not in m:
                answers.put(m)

    threading.Thread(target=read, args=(agent.stdout,), daemon=True).start()
    return timer


timer = start()


def call(rid, method, params):
    agent.stdin.write(json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}) + "\n")
    agent.stdin.flush()
    while True:
        m = answers.get(timeout=30)
        if m["id"] == rid:
            return m


def prompt(rid, text, codezal):
    return call(rid, "session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": text}],
                                        "_meta": {"codezal": codezal}})


call(1, "initialize", {"protocolVersion": 1})
sid = call(2, "session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]
HOUR = {"type": "ephemeral", "ttl": "1h"}
FIVE = {"type": "ephemeral"}

# An hour asked: both marks say so, and so do the requests that keep the cache alive after the turn.
check(prompt(10, "one", {"cacheTtl": "1h", "keepCacheWarm": 1}).get("result", {}).get("stopReason") == "end_turn",
      "the first turn")
check(marks(TURNS[-1]) == [HOUR, HOUR], f"marks of an hour's turn: {marks(TURNS[-1])}")
time.sleep(2.5)
check(PINGS and all(marks(p) == [HOUR, HOUR] for p in PINGS), f"marks of its keeping: {[marks(p) for p in PINGS]}")

# A turn that does not ask goes back to five minutes.
check("result" in prompt(11, "two", {"keepCacheWarm": 0}), "the second turn")
check(marks(TURNS[-1]) == [FIVE, FIVE], f"marks of a turn that did not ask: {marks(TURNS[-1])}")

bad = prompt(12, "x", {"cacheTtl": "2h"})
check("error" in bad, f"a lifetime that is neither: {bad}")


def cached(body):
    """A request up to and including its last cache mark, without the marks: what the provider's cache holds."""
    def strip(v):
        if isinstance(v, dict):
            return {k: strip(x) for k, x in v.items() if k != "cache_control"}
        if isinstance(v, list):
            return [strip(x) for x in v]
        return v
    msgs = body["messages"]
    last = max(i for i, m in enumerate(msgs) if isinstance(m["content"], list)
               and any(isinstance(p, dict) and "cache_control" in p for p in m["content"]))
    return {"tools": strip(body.get("tools")), "system": strip(body.get("system")), "messages": strip(msgs[:last + 1])}


def starts_with(head, body):
    """Whether `body` sends everything `head` cached, in the same bytes, before anything new."""
    whole = cached(body)
    return (head["tools"] == whole["tools"] and head["system"] == whole["system"]
            and strip_eq(head["messages"], whole["messages"]))


def strip_eq(head, msgs):
    if len(msgs) < len(head):
        return False
    # The last cached message may grow by the next turn's blocks; every earlier one is the same.
    if head[:-1] != msgs[:len(head) - 1]:
        return False
    a, b = head[-1], msgs[len(head) - 1]
    return a["role"] == b["role"] and (a["content"] == b["content"] or b["content"][:len(a["content"])] == a["content"])


# An hour asked again, then the process ends and a new one resumes the session: its turn sends what was cached.
check("result" in prompt(13, "three", {"cacheTtl": "1h", "keepCacheWarm": 0}), "the third turn")
before = cached(TURNS[-1])
timer.cancel()
agent.terminate()
agent.wait()
timer = start()
call(20, "initialize", {"protocolVersion": 1})
resumed = call(21, "session/resume", {"sessionId": sid, "cwd": project, "mcpServers": []})
check("result" in resumed, f"the session resumed: {resumed}")
check("result" in prompt(22, "four", {"cacheTtl": "1h", "keepCacheWarm": 0}), "the turn after resuming")
check(marks(TURNS[-1]) == [HOUR, HOUR], f"marks after resuming: {marks(TURNS[-1])}")
check(starts_with(before, TURNS[-1]), "the resumed turn changed what the hour's cache holds")
timer.cancel()
agent.terminate()
agent.wait()
print("ok")
