"""The `question` tool over ACP, against a provider scripted here.

Usage: question.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

A client that says `_meta.codezal.question` in `initialize` gets `_codezal/session/question`, in plan mode too, and
the answers it gives (a choice, the person's own words) reach the model as the call's result; dismissing gives a
result saying the person declined, and a turn cancelled while it waits ends as cancelled. A client that does not
say it is asked each question with `session/request_permission`, one option per choice and a skip. Bad questions
come back to the model as an error, and `codezal exec`, which runs unattended, tells the model to decide itself.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
RESULTS = []  # the tool result each turn's model got back
DB = {"question": "Which database?", "header": "Database", "options": [
    {"label": "Postgres", "description": "a server"}, {"label": "SQLite", "description": "a file"}]}
EXTRAS = {"question": "Which extras?", "multiple": True, "options": [{"label": "Auth"}, {"label": "Search"}]}
CALLS = {
    "two": {"questions": [DB, EXTRAS]},
    "one": {"questions": [DB]},
    "bad": {"questions": [{"question": "Which?", "options": [{"label": "only"}]}]},
}


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        last = body["messages"][-1]
        if last["role"] == "tool":
            RESULTS.append(last["content"] if isinstance(last["content"], str) else json.dumps(last["content"]))
            return self.stream([{"content": "Done."}], "stop")
        text = last["content"] if isinstance(last["content"], str) else last["content"][0]["text"]
        args = CALLS[text.strip()]
        deltas = [{"tool_calls": [{"index": 0, "id": f"c{len(RESULTS)}", "type": "function",
                                   "function": {"name": "question", "arguments": json.dumps(args)}}]}]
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
json.dump({"model": "m", "defaultMode": "ask",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(codezal_home, "config.json"), "w"))
env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)


class Agent:
    def __init__(self, capabilities):
        self.p = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, text=True, bufsize=1, env=env)
        self.timer = threading.Timer(60, self.p.kill)
        self.timer.daemon = True
        self.timer.start()
        self.next_id = 10
        init = self.call("initialize", {"protocolVersion": 1, "clientCapabilities": capabilities})
        check("result" in init, init)
        self.sid = self.call("session/new", {"cwd": project, "mcpServers": []})["result"]["sessionId"]

    def send(self, m):
        self.p.stdin.write(json.dumps(m) + "\n")
        self.p.stdin.flush()

    def call(self, method, params, on_request=None):
        """Sends a request and reads until its answer, giving the agent's requests to `on_request`."""
        self.next_id += 1
        rid = self.next_id
        self.send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        for line in self.p.stdout:
            m = json.loads(line)
            if "method" in m and "id" in m:
                check(on_request is not None, f"unexpected request {m}")
                answer = on_request(m)
                if answer is not None:
                    self.send({"jsonrpc": "2.0", "id": m["id"], "result": answer})
                continue
            if m.get("id") == rid and "method" not in m:
                return m

    def prompt(self, text, on_request=None):
        return self.call("session/prompt", {"sessionId": self.sid, "prompt": [{"type": "text", "text": text}]},
                         on_request)

    def close(self):
        self.timer.cancel()
        self.p.terminate()
        self.p.wait()


# A client taking the method, in plan mode: the questions come whole and the answers reach the model.
agent = Agent({"_meta": {"codezal": {"question": True}}})
check("result" in agent.call("session/set_mode", {"sessionId": agent.sid, "modeId": "plan"}), "plan mode")
asked = []


def answer_whole(m):
    asked.append(m)
    check(m["method"] == "_codezal/session/question", f"asked with {m['method']}")
    return {"outcome": "answered", "answers": [{"selected": ["SQLite"]}, {"selected": ["Auth"], "text": "and SSO"}]}


r = agent.prompt("two", answer_whole)
check(r["result"]["stopReason"] == "end_turn", r)
check(len(asked) == 1, asked)
params = asked[0]["params"]
check(params["sessionId"] == agent.sid and params["toolCallId"] == "c0", params)
check([q["question"] for q in params["questions"]] == ["Which database?", "Which extras?"], params)
check(params["questions"][0]["header"] == "Database" and params["questions"][1]["multiple"] is True, params)
check(params["questions"][0]["options"][1] == {"label": "SQLite", "description": "a file"}, params)
check(RESULTS[-1] == '"Which database?" → SQLite\n"Which extras?" → Auth; "and SSO" (in their own words)',
      f"answers: {RESULTS[-1]!r}")

# Dismissed: the model is told the person declined.
r = agent.prompt("one", lambda m: {"outcome": "cancelled"})
check(r["result"]["stopReason"] == "end_turn", r)
check("declined to answer" in RESULTS[-1], f"dismissed: {RESULTS[-1]!r}")

# A turn cancelled while the question waits ends as cancelled.
def cancel_instead(m):
    agent.send({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": agent.sid}})
    return None


r = agent.prompt("one", cancel_instead)
check(r["result"]["stopReason"] == "cancelled", f"cancelled: {r}")

# Bad questions come back to the model as an error, without asking anyone.
n = len(RESULTS)
r = agent.prompt("bad")
check(r["result"]["stopReason"] == "end_turn", r)
check(len(RESULTS) == n + 1 and "questions[0].options must have 2 to 6" in RESULTS[-1], f"bad: {RESULTS[-1:]}")
agent.close()

# A client that does not take the method: each question as a permission request.
agent = Agent({})
permissions = []


def answer_permission(m):
    check(m["method"] == "session/request_permission", f"asked with {m['method']}")
    permissions.append(m["params"])
    option = "q1" if len(permissions) == 1 else "skip"
    return {"outcome": {"outcome": "selected", "optionId": option}}


r = agent.prompt("two", answer_permission)
check(r["result"]["stopReason"] == "end_turn", r)
check(len(permissions) == 2, permissions)
first = permissions[0]
check(first["toolCall"]["title"] == "Database: Which database?", first)
check([(o["optionId"], o["name"], o["kind"]) for o in first["options"]] ==
      [("q0", "Postgres", "allow_once"), ("q1", "SQLite", "allow_once"), ("skip", "Skip", "reject_once")], first)
check("SQLite: a file" in json.dumps(first["toolCall"].get("content")), first)
check(permissions[1]["toolCall"]["title"] == "Which extras?", permissions[1])
check(RESULTS[-1] == '"Which database?" → SQLite\n"Which extras?" → (no answer)', f"fallback: {RESULTS[-1]!r}")
agent.close()

# `codezal exec` runs unattended: the model is told at once that no one answers.
p = subprocess.run([EXE, "exec", "--json", "one"], cwd=project, env=env, capture_output=True, text=True,
                   timeout=60, stdin=subprocess.DEVNULL)
check(p.returncode == 0, f"exec: {p.returncode} {p.stderr}")
events = [json.loads(line) for line in p.stdout.splitlines()]
results = [e for e in events if e["type"] == "tool_result"]
check(len(results) == 1 and results[0]["status"] == "completed" and "No one is available" in results[0]["output"],
      f"exec results {results}")
check(not [e for e in events if e["type"] == "declined"], f"exec declined something: {events}")
check("No one is available" in RESULTS[-1], f"exec: {RESULTS[-1]!r}")
print("ok")
