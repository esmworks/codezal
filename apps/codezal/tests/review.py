"""Shadow reviews over ACP, against a provider scripted here.

Usage: review.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

`_codezal/session/review` hands the files the last turns wrote to a read-only agent the client never sees, and
gives the findings in its answer; `_codezal/session/reviews` gives them again with the verdicts
`_codezal/review/verdict` recorded.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
BODIES = []
FOUND = [{"class": "bug", "title": "Wrong value", "description": "x should be 2", "file": "a.rs", "line": 1,
          "evidence": "let x = 1;"}]


def text_of(msg):
    c = msg.get("content")
    if isinstance(c, list):
        return "".join(p.get("text", "") for p in c if isinstance(p, dict))
    return c or ""


def call(name, args):
    return {"tool_calls": [{"index": 0, "id": name + "1", "type": "function",
                            "function": {"name": name, "arguments": json.dumps(args)}}]}


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        BODIES.append(body)
        msgs = body["messages"]
        users = [text_of(m) for m in msgs if m["role"] == "user"]
        reviewing = users and users[0].startswith("Another agent")
        if reviewing:
            if msgs[-1]["role"] == "tool":
                return self.stream([{"content": "Found:\n" + json.dumps(FOUND)}], "stop")
            return self.stream([call("read", {"path": "a.rs"})], "tool_calls")
        if msgs[-1]["role"] == "tool":
            return self.stream([{"content": "Written."}], "stop")
        if users[-1] == "write a file":
            return self.stream([call("write", {"path": "a.rs", "content": "let x = 1;\n"})], "tool_calls")
        return self.stream([{"content": "Hello."}], "stop")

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
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(codezal_home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()
NEXT = [100]
PENDING = {}


def send(m):
    agent.stdin.write(json.dumps(m) + "\n")
    agent.stdin.flush()


def request(method, params):
    """Sends a request and reads until its answer, keeping what comes meanwhile."""
    NEXT[0] += 1
    rid = NEXT[0]
    send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
    for line in agent.stdout:
        m = json.loads(line)
        if m.get("method") == "session/update":
            u = m["params"]["update"]
            PENDING.setdefault(m["params"]["sessionId"], []).append(u)
        elif m.get("method") == "session/request_permission":
            send({"jsonrpc": "2.0", "id": m["id"],
                  "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}})
        elif m.get("id") == rid:
            return m
    check(False, f"the agent ended before answering {method}")


def prompt(sid, text):
    return request("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": text}]})


def listed():
    return [s["sessionId"] for s in request("session/list", {})["result"]["sessions"]]


request("initialize", {"protocolVersion": 1})
main = request("session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]
prompt(main, "hello")
r = request("_codezal/session/review", {"sessionId": main})
check(r.get("result") == {"review": None}, f"a session that changed nothing was reviewed: {r}")
prompt(main, "write a file")
check(os.path.exists(os.path.join(project, "a.rs")), "the main session did not write")
PENDING.clear()
sent = len(BODIES)
r = request("_codezal/session/review", {"sessionId": main})
check("result" in r, f"the review failed: {r}")
review = r["result"]["review"]
check(review["files"] == ["a.rs"], f"the files reviewed: {review['files']}")
f = review["findings"]
check(len(f) == 1 and f[0]["class"] == "bug" and f[0]["line"] == 1 and f[0]["id"], f"the findings: {f}")
asked = BODIES[sent:]
check(len(asked) == 2, f"the reviewer made {len(asked)} model calls")
tools = {t["function"]["name"] for t in asked[0].get("tools", [])}
check(tools and not tools & {"write", "edit", "bash"}, f"the reviewer's tools: {tools}")
first = text_of([m for m in asked[0]["messages"] if m["role"] == "user"][0])
check("- a.rs" in first and "write a file" in first and "let x = 1;" in first, f"the reviewer was told: {first}")
told = [u for us in PENDING.values() for u in us if u.get("sessionUpdate") != "usage_update"]
check(not told, f"the client was told of the review: {told}")
check(listed() == [main], f"listed: {listed()}")

again = request("_codezal/session/reviews", {"sessionId": main})["result"]["review"]
check(again == review, f"the review read again: {again}")
bad = request("_codezal/review/verdict", {"sessionId": main, "findingId": f[0]["id"], "verdict": "maybe"})
check("error" in bad, f"an unknown verdict was taken: {bad}")
ok = request("_codezal/review/verdict", {"sessionId": main, "findingId": f[0]["id"], "verdict": "falsePositive"})
check("result" in ok, f"the verdict failed: {ok}")
again = request("_codezal/session/reviews", {"sessionId": main})["result"]["review"]
check(again["findings"][0].get("verdict") == "falsePositive", f"the verdict was not kept: {again}")
none = request("_codezal/session/reviews", {"sessionId": "nobody"})["result"]
check(none == {"review": None}, f"a session never reviewed: {none}")
timer.cancel()
agent.terminate()
agent.wait()
print("ok")
