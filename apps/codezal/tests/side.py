"""Side chats over ACP, against a provider scripted here.

Usage: side.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

`_codezal/session/side` copies a session's conversation into a new session that `session/load` opens in plan
mode: the model sees what was said and the side question, and a write it asks for is refused. The side chat is not
listed; starting another deletes the first; `_codezal/session/promote` lists it and gives it the default mode.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
BODIES = []


def text_of(msg):
    c = msg.get("content")
    if isinstance(c, list):
        return "".join(p.get("text", "") for p in c if isinstance(p, dict))
    return c or ""


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        BODIES.append(body)
        msgs = body["messages"]
        if msgs[-1]["role"] == "tool":
            return self.stream([{"content": "Could not write."}], "stop")
        if text_of(msgs[-1]) == "write a file":
            call = {"index": 0, "id": "w1", "type": "function",
                    "function": {"name": "write", "arguments": json.dumps({"path": "side.txt", "content": "x"})}}
            return self.stream([{"tool_calls": [call]}], "tool_calls")
        return self.stream([{"content": "Answered."}], "stop")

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
prompt(main, "remember the word pelican")
side = request("_codezal/session/side", {"sessionId": main})
check("result" in side, f"starting a side chat failed: {side}")
side = side["result"]["sessionId"]
opened = request("session/load", {"sessionId": side, "cwd": project, "mcpServers": []})
check("result" in opened, f"opening the side chat failed: {opened}")
modes = opened["result"].get("modes", {})
check(modes.get("currentModeId") == "plan", f"the side chat's mode: {modes}")
r = prompt(side, "what word?")["result"]
check(r["stopReason"] == "end_turn", f"the side question ended with {r}")
seen = [text_of(m) for m in BODIES[-1]["messages"] if m["role"] in ("user", "assistant")]
check("remember the word pelican" in seen and seen[-1] == "what word?", f"the side chat sent: {seen}")
prompt(side, "write a file")
check(not os.path.exists(os.path.join(project, "side.txt")), "the side chat wrote a file")
refusal = [m["content"] for m in BODIES[-1]["messages"] if m["role"] == "tool"]
check(refusal and "Plan mode" in refusal[0], f"the write was not refused for plan mode: {refusal}")
ids = listed()
check(main in ids and side not in ids, f"listed: {ids}")

second = request("_codezal/session/side", {"sessionId": main})["result"]["sessionId"]
gone = request("session/load", {"sessionId": side, "cwd": project, "mcpServers": []})
check("error" in gone, f"the first side chat is still there: {gone}")
promoted = request("_codezal/session/promote", {"sessionId": second})
check("result" in promoted, f"promoting failed: {promoted}")
check(second in listed(), "the promoted side chat is not listed")
again = request("session/load", {"sessionId": second, "cwd": project, "mcpServers": []})
check(again["result"]["modes"]["currentModeId"] == "full-access", f"the promoted mode: {again['result']['modes']}")
timer.cancel()
agent.terminate()
agent.wait()
print("ok")
