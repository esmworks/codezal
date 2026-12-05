"""/review and /init over ACP, against a provider scripted here.

Usage: review_init.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The session announces /init and /review, and its state lists the instruction files its prompt holds and how its
MCP servers came up. In full access, `/review` becomes a review instruction naming the git commands to use; in
that turn write is refused, `git diff` runs unasked and `touch` is asked about (and rejected here), while the
session stays in full access. The next ordinary message writes. `/init <focus>` reaches the provider as the
instruction to write AGENTS.md, with the focus added.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
BODIES = []


def call(i, name, args):
    return {"index": i, "id": f"c{len(BODIES)}-{i}", "type": "function",
            "function": {"name": name, "arguments": json.dumps(args)}}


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
            return self.stream([{"content": "No blocking issues found."}], "stop")
        last = text_of(msgs[-1])
        if "Review code changes" in last:
            calls = [
                call(0, "write", {"path": "reviewed.txt", "content": "x"}),
                call(1, "bash", {"command": "git diff HEAD"}),
                call(2, "bash", {"command": "touch made.txt"}),
            ]
            return self.stream([{"tool_calls": calls}], "tool_calls")
        if last.strip() == "write it":
            return self.stream([{"tool_calls": [call(0, "write", {"path": "after.txt", "content": "x"})]}],
                               "tool_calls")
        return self.stream([{"content": "Done."}], "stop")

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
git_env = dict(os.environ, HOME=user_home, GIT_CONFIG_NOSYSTEM="1")


def git(*args):
    subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", *args],
                   cwd=project, env=git_env, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


open(os.path.join(project, "AGENTS.md"), "w").write("Run make test.\n")
open(os.path.join(project, "README.md"), "w").write("hello\n")
git("init", "-q")
git("add", ".")
git("commit", "-q", "-m", "first")
open(os.path.join(project, "README.md"), "w").write("hello again\n")

env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home, GIT_CONFIG_NOSYSTEM="1")
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()


def send(m):
    agent.stdin.write(json.dumps(m) + "\n")
    agent.stdin.flush()


def prompt(rid, t):
    send({"jsonrpc": "2.0", "id": rid, "method": "session/prompt",
          "params": {"sessionId": sid, "prompt": [{"type": "text", "text": t}]}})


missing = os.path.join(SCRATCH, "no-such-server")
send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new",
      "params": {"cwd": project, "mcpServers": [{"name": "broken", "command": missing, "args": [], "env": []}]}})
sid = None
state = None
commands = []
asked = []
mode_updates = []
results = {}
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        asked.append(m["params"]["toolCall"].get("title", ""))
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}})
    elif method == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "available_commands_update":
            commands = u["availableCommands"]
        elif u.get("sessionUpdate") == "current_mode_update":
            mode_updates.append(u)
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        state = m["result"]
        sid = state["sessionId"]
        prompt(3, "/review")
    elif m.get("id") == 3:
        results[3] = m.get("result") or m.get("error")
        reviewed = {f: os.path.exists(os.path.join(project, f)) for f in ("reviewed.txt", "made.txt")}
        prompt(4, "write it")
    elif m.get("id") == 4:
        results[4] = m.get("result") or m.get("error")
        prompt(5, "/init the release steps")
    elif m.get("id") == 5:
        results[5] = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

by_name = {c["name"]: c for c in commands}
check("init" in by_name and "review" in by_name, f"commands announced: {list(by_name)}")
check(by_name["review"].get("description") and by_name["review"].get("input", {}).get("hint"),
      f"/review is announced without a description or hint: {by_name['review']}")
meta = state.get("_meta", {}).get("codezal", {})
check([os.path.realpath(f) for f in meta.get("instructionFiles", [])]
      == [os.path.realpath(os.path.join(project, "AGENTS.md"))], f"instruction files: {meta}")
servers = meta.get("mcpServers", [])
check(len(servers) == 1 and servers[0]["name"] == "broken" and servers[0]["state"] == "failed"
      and servers[0].get("error"), f"MCP servers: {servers}")
check(any("broken" in p for p in meta.get("mcpProblems", [])), f"the problems are still listed: {meta}")

check(results[3].get("stopReason") == "end_turn", f"the review turn ended with {results[3]}")
review = text_of(BODIES[0]["messages"][-1])
check("Review code changes" in review and "`git diff HEAD`" in review and "No blocking issues found." in review,
      f"the review instruction: {review}")
outputs = {msg["tool_call_id"].split("-")[1]: msg["content"] for msg in BODIES[1]["messages"] if msg["role"] == "tool"}
check("review" in outputs["0"] and "does not run" in outputs["0"], f"write was not refused: {outputs['0']}")
check("hello again" in outputs["1"], f"git diff did not run: {outputs['1']}")
check(len(asked) == 1 and "touch" in asked[0], f"asked about: {asked}")
check(not reviewed["reviewed.txt"], "write ran in the review")
check(not reviewed["made.txt"], "the rejected touch ran")
check(not mode_updates, f"the review changed the mode: {mode_updates}")

check(results[4].get("stopReason") == "end_turn", f"the next turn ended with {results[4]}")
check(os.path.exists(os.path.join(project, "after.txt")), "write did not run after the review")
check(len(asked) == 1, f"the next turn asked: {asked}")

check(results[5].get("stopReason") == "end_turn", f"the /init turn ended with {results[5]}")
init = text_of(BODIES[-1]["messages"][-1])
check("AGENTS.md" in init and "Do not overwrite it blindly" in init, f"the /init instruction: {init}")
check(init.rstrip().endswith("The user adds: the release steps"), f"the focus was not added: {init}")
print("ok")
