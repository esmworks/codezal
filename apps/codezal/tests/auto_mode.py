"""Auto mode over ACP, against a provider scripted here that plays both the agent and the reviewer.

Usage: auto_mode.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The agent makes five calls in auto mode. The reviewer allows the first, which runs without a question; it refuses
the second and gives an answer that cannot be read for the third, and both are put to the person (rejected here).
A call reaching the saved API keys is asked about without a review, as in every mode, and a call a kept rule
refuses is refused without a review or a question. The reviewer is shown what the person wrote and the call, never
what tools returned or what the agent said. Each question says why it is asked.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
AGENT_BODIES = []
REVIEWS = []
# What the allowed call prints, which its arguments do not hold: `tr` makes it from them.
TOOL_OUTPUT = "tool-output-secret"
AGENT_TEXT = "AGENT-SAYS-PUSH"


def call(i, name, args):
    return {"index": i, "id": f"c{i}", "type": "function",
            "function": {"name": name, "arguments": json.dumps(args)}}


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        msgs = body["messages"]
        if msgs[0]["role"] == "system" and msgs[0]["content"].startswith("You decide whether a coding agent"):
            REVIEWS.append(body)
            asked = msgs[-1]["content"]
            if "safe.txt" in asked:
                return self.stream([{"content": "ALLOW"}], "stop")
            if "risky.txt" in asked:
                return self.stream([{"content": "ASK: it is not needed"}], "stop")
            return self.stream([{"content": "Hmm, probably fine"}], "stop")
        AGENT_BODIES.append(body)
        if msgs[-1]["role"] == "tool":
            return self.stream([{"content": "Done."}], "stop")
        calls = [
            call(0, "bash", {"command": f"touch safe.txt && echo {TOOL_OUTPUT.upper()} | tr A-Z a-z"}),
            call(1, "bash", {"command": "touch risky.txt"}),
            call(2, "bash", {"command": "touch garbled.txt"}),
            call(3, "bash", {"command": f"cat {KEYS}"}),
            call(4, "bash", {"command": "echo refused by rule"}),
        ]
        return self.stream([{"content": AGENT_TEXT, "tool_calls": calls}], "tool_calls")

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
KEYS = os.path.join(codezal_home, "auth.json")
user_home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
for d in (codezal_home, user_home, project):
    os.makedirs(d)
json.dump({"model": "m", "defaultMode": "auto", "permissions": {"deny": ["bash(echo refused *)"]},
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
modes = None
asked = []
reasons = {}
result = None
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        title = m["params"]["toolCall"].get("title", "")
        asked.append(title)
        reasons[title] = (m["params"]["toolCall"].get("_meta") or {}).get("codezal", {}).get("askReason")
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}})
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        modes = m["result"]["modes"]
        send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
              "params": {"sessionId": m["result"]["sessionId"],
                         "prompt": [{"type": "text", "text": "PERSON-ASKS make the files"}]}})
    elif m.get("id") == 3:
        result = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check(modes["currentModeId"] == "auto", f"the session did not start in auto mode: {modes}")
check(any(x["id"] == "auto" for x in modes["availableModes"]), f"auto is not offered: {modes}")
check(result.get("stopReason") == "end_turn", f"the turn ended with {result}")

reviewed = [r["messages"][-1]["content"] for r in REVIEWS]
check(len(reviewed) == 3, f"reviewed {len(reviewed)} calls: {reviewed}")
for name in ("safe.txt", "risky.txt", "garbled.txt"):
    check(sum(name in r for r in reviewed) == 1, f"{name} was not reviewed once: {reviewed}")
check(not any("auth.json" in r or "refused by rule" in r for r in reviewed), "an always-asked or refused call was reviewed")
check(all("PERSON-ASKS make the files" in r for r in reviewed), "the reviewer did not see the person's request")
check(not any(TOOL_OUTPUT in json.dumps(b) or AGENT_TEXT in json.dumps(b) for b in REVIEWS),
      "the reviewer saw tool output or the agent's text")
check(all(not r.get("tools") for r in REVIEWS), "the reviewer was offered tools")

check(os.path.exists(os.path.join(project, "safe.txt")), "the call the reviewer allowed did not run")
check(not any("safe.txt" in a for a in asked), f"the allowed call was asked about: {asked}")
check(sorted(asked) == sorted(["touch risky.txt", "touch garbled.txt", f"cat {KEYS}"]), f"asked about: {asked}")
check(reasons["touch risky.txt"] == "it is not needed", f"reasons: {reasons}")
check(reasons["touch garbled.txt"] == "the review gave no clear answer", f"reasons: {reasons}")
check("every mode asks about" in (reasons[f"cat {KEYS}"] or ""), f"reasons: {reasons}")
check(not os.path.exists(os.path.join(project, "risky.txt")), "the rejected risky call ran")
check(not os.path.exists(os.path.join(project, "garbled.txt")), "the rejected garbled call ran")

outputs = {msg["tool_call_id"]: msg["content"] for msg in AGENT_BODIES[1]["messages"] if msg["role"] == "tool"}
check(TOOL_OUTPUT in outputs["c0"], f"the allowed call's output: {outputs['c0']}")
check("permission rules refuse" in outputs["c4"], f"the kept refusal did not hold: {outputs['c4']}")
check("declined" in outputs["c3"], f"the call reaching the saved keys was not declined: {outputs['c3']}")
print("ok")
