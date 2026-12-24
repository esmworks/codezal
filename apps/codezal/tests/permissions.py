"""Permission rules kept beyond a session, over ACP, against a provider scripted here.

Usage: permissions.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The config file refuses `git push`; the project's `.codezal/config.json` refuses `ls` and tries to allow `rm`, which
a project may not. "Never" to an edit refuses later edits unasked; "always" to `echo` lets it run unasked in the
next codezal too. A refusal that comes with a reason tells the model that reason instead of blaming the user. Each
prompt names the call the model makes.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
RESULTS = []  # the tool result each turn's model got back
CALLS = {
    "push": ("bash", {"command": "git push origin main"}),
    "ls": ("bash", {"command": "ls -la"}),
    "rm": ("bash", {"command": "rm -f gone.txt"}),
    "edit": ("edit", {"path": "a.txt", "edits": [{"oldText": "one", "newText": "ONE"}]}),
    "echo": ("bash", {"command": "echo hello there"}),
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
        name, args = CALLS[text.strip()]
        deltas = [{"tool_calls": [{"index": 0, "id": f"c{len(RESULTS)}", "type": "function",
                                   "function": {"name": name, "arguments": json.dumps(args)}}]}]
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
for d in (codezal_home, user_home, project, os.path.join(project, ".git"), os.path.join(project, ".codezal")):
    os.makedirs(d)
with open(os.path.join(project, "a.txt"), "w") as f:
    f.write("one\n")
with open(os.path.join(project, "gone.txt"), "w") as f:
    f.write("x\n")
json.dump({"permissions": {"deny": ["bash(ls *)"], "allow": ["bash(rm *)"]}},
          open(os.path.join(project, ".codezal", "config.json"), "w"))
json.dump({"model": "m", "defaultMode": "ask", "permissions": {"deny": ["bash(git push *)"]},
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(codezal_home, "config.json"), "w"))
env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)


def run(prompts, answers):
    """Runs one codezal over `prompts`, answering questions in turn from `answers` (an option's kind, or that and the
    client's reason); returns the titles asked."""
    agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             text=True, bufsize=1, env=env)
    timer = threading.Timer(60, agent.kill)
    timer.daemon = True
    timer.start()

    def send(m):
        agent.stdin.write(json.dumps(m) + "\n")
        agent.stdin.flush()

    asked = []
    answers = list(answers)
    send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
    send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
    sid = None
    rid = 10
    pending = list(prompts)
    for line in agent.stdout:
        m = json.loads(line)
        method = m.get("method")
        if method == "session/request_permission":
            call = m["params"]["toolCall"]
            options = {o["kind"]: o for o in m["params"]["options"]}
            asked.append((call.get("title"), sorted(options)))
            answer = answers.pop(0)
            kind, reason = (answer, None) if isinstance(answer, str) else answer
            check(kind in options, f"{kind} was not offered for {call.get('title')}: {sorted(options)}")
            result = {"outcome": {"outcome": "selected", "optionId": options[kind]["optionId"]}}
            if reason:
                result["_meta"] = {"codezal": {"rejectReason": reason}}
            send({"jsonrpc": "2.0", "id": m["id"], "result": result})
            continue
        if method:
            continue
        if m.get("id") == 2:
            check("result" in m, f"session/new failed: {m}")
            sid = m["result"]["sessionId"]
        elif m.get("id") == rid:
            check("result" in m, f"a prompt failed: {m}")
            rid += 1
        else:
            continue
        if not pending:
            break
        send({"jsonrpc": "2.0", "id": rid, "method": "session/prompt",
              "params": {"sessionId": sid, "prompt": [{"type": "text", "text": pending.pop(0)}]}})
    timer.cancel()
    agent.terminate()
    agent.wait()
    return asked


asked = run(["push", "ls", "rm", "edit", "edit", "echo"], ["reject_once", "reject_always", "allow_always"])
check([a[0] for a in asked] == ["rm -f gone.txt", "Edit a.txt", "echo hello there"], f"asked {asked}")
check("reject_always" in asked[1][1], f"never was not offered for an edit: {asked[1]}")
check("rules refuse" in RESULTS[0] and "git push *" in RESULTS[0], f"push: {RESULTS[0]}")
check("rules refuse" in RESULTS[1] and "ls *" in RESULTS[1], f"ls: {RESULTS[1]}")
check("declined" in RESULTS[2], f"rm: {RESULTS[2]}")
check(os.path.exists(os.path.join(project, "gone.txt")), "the project allowed rm")
check("declined" in RESULTS[3], f"the first edit: {RESULTS[3]}")
check("rules refuse" in RESULTS[4] and "`edit`" in RESULTS[4], f"the second edit: {RESULTS[4]}")
check("hello there" in RESULTS[5], f"echo: {RESULTS[5]}")
kept = json.load(open(os.path.join(codezal_home, "permissions.json")))
lists = list(kept["projects"].values())
check(len(lists) == 1 and lists[0] == {"allow": ["bash(echo *)"], "deny": ["edit"]}, f"kept {kept}")

# The next codezal runs echo unasked and still refuses the edit.
asked = run(["echo", "edit"], [])
check(asked == [], f"asked again: {asked}")
check("hello there" in RESULTS[6], f"echo again: {RESULTS[6]}")
check("rules refuse" in RESULTS[7], f"the edit again: {RESULTS[7]}")
check(open(os.path.join(project, "a.txt")).read() == "one\n", "a refused edit changed the file")

# A client that refuses by a rule of its own says so, and the model is told that, not that the user declined.
run(["rm"], [("reject_once", "This routine only looks.")])
check("This routine only looks." in RESULTS[8] and "declined" not in RESULTS[8], f"rm with a reason: {RESULTS[8]}")
print("ok")
