"""A summary cut off at its length limit, over ACP, against a provider scripted here.

Usage: summary_cut.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

A model that reasons before it answers can spend the summary's length limit on its reasoning. The summary is asked
at the lowest reasoning level where the session reasons at one, and when it is cut off it is asked again once with
four times the room. When that is cut off too, the compaction fails, and the calls after it in the same turn do not
pay for another summary until the history has grown by as much as a compaction keeps.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
REQUESTS = []
LOCK = threading.Lock()
MODE = {"cut": 1}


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
        self.size = len(json.dumps([m for m in msgs if m["role"] != "system"]))
        system = text(msgs[0]) if msgs[0]["role"] == "system" else ""
        summariser = "working notes" in system
        with LOCK:
            REQUESTS.append({
                "summariser": summariser,
                "limit": body.get("max_tokens", body.get("max_completion_tokens")),
                "effort": body.get("reasoning_effort"),
                "size": len(json.dumps([m for m in msgs if m["role"] != "system"])) // 4,
            })
            n = sum(1 for r in REQUESTS if r["summariser"])
        if summariser:
            if n <= MODE["cut"]:
                return self.stream([{"content": "## Task\n- half"}], "length")
            return self.stream([{"content": "## Task\n- notes"}], "stop")
        reads = sum(1 for m in msgs if m["role"] == "tool")
        if reads < 3:
            # The first read is large enough to start a compaction; the two after it are small.
            path = "big.txt" if reads == 0 else "small.txt"
            call = {"index": 0, "id": f"r{reads}", "type": "function",
                    "function": {"name": "read", "arguments": json.dumps({"path": path})}}
            return self.stream([{"tool_calls": [call]}], "tool_calls")
        return self.stream([{"content": "done"}], "stop")

    def stream(self, deltas, finish):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for d in deltas:
            chunk = {"choices": [{"index": 0, "delta": d, "finish_reason": None}]}
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        # The prompt's size as its messages', so the context measured after a failed compaction is still over the
        # line and only the back-off keeps the next call from summarising again.
        end = {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
               "usage": {"prompt_tokens": self.size // 4, "completion_tokens": 10}}
        self.wfile.write(b"data: " + json.dumps(end).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        print(json.dumps(REQUESTS, indent=1)[:4000])
        sys.exit(1)


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()


def run(name):
    """One turn of three reads in a fresh home; the summaries it asked for."""
    REQUESTS.clear()
    home = os.path.join(SCRATCH, name, "home")
    project = os.path.join(SCRATCH, name, "project")
    os.makedirs(home)
    os.makedirs(project)
    # About 2300 tokens: over the 2000 from which a 4000-token window compacts, under the 3000 at which the
    # longest answer would no longer fit.
    open(os.path.join(project, "big.txt"), "w").write("line of the big file\n" * 460)
    open(os.path.join(project, "small.txt"), "w").write("small\n")
    json.dump({"model": "m", "defaultMode": "full-access", "contextWindow": 4000, "maxOutputTokens": 1000,
               "thinking": "high", "compaction": {"keepRecentTokens": 300},
               "provider": {"id": "fake", "apiType": "openai",
                            "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
              open(os.path.join(home, "config.json"), "w"))
    agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL, text=True, bufsize=1, env=dict(os.environ, CODEZAL_HOME=home))
    timer = threading.Timer(60, agent.kill)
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
        if m.get("method"):
            continue
        if m.get("id") == 2:
            check("result" in m, f"session/new failed: {m}")
            send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
                  "params": {"sessionId": m["result"]["sessionId"],
                             "prompt": [{"type": "text", "text": "read the files"}]}})
        elif m.get("id") == 3:
            result = m.get("result") or m.get("error")
            break
    timer.cancel()
    agent.terminate()
    agent.wait()
    check(result and result.get("stopReason") == "end_turn", f"{name}: the turn ended with {result}")
    return [r for r in REQUESTS if r["summariser"]], [r for r in REQUESTS if not r["summariser"]]


# Cut off once: asked again with four times the room, at the lowest reasoning level both times.
MODE["cut"] = 1
summaries, turns = run("widened")
check([s["limit"] for s in summaries] == [1000, 4000], f"summary limits: {[s['limit'] for s in summaries]}")
check(all(s["effort"] == "low" for s in summaries), f"summary efforts: {[s['effort'] for s in summaries]}")
check(all(t["effort"] == "high" for t in turns), f"turn efforts: {[t['effort'] for t in turns]}")

# Cut off every time: the compaction fails once, and the two calls after it ask for no summary.
MODE["cut"] = 99
summaries, turns = run("failed")
check(len(summaries) == 2, f"{len(summaries)} summaries were asked for after a failed compaction")
check(len(turns) == 4, f"{len(turns)} turn calls")
print("ok")
