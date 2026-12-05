"""Hooks over ACP, against a provider scripted here.

Usage: hooks.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The config file sets hooks before a prompt, before `bash` and after `edit`; its entry for the project adds one at
the end of a turn. The repository's own `.codezal/config.json` tries to set a hook too, which it may not. Each
prompt names what the model does.
"""

import json
import os
import stat
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
SEEN = []  # the last message of each model request, as text
CALLS = {
    "rm": ("bash", {"command": "rm -rf build"}),
    "echo": ("bash", {"command": "echo hello there"}),
    "edit": ("edit", {"path": "a.txt", "edits": [{"oldText": "one", "newText": "ONE"}]}),
}


def text_of(message):
    c = message["content"]
    return c if isinstance(c, str) else "\n".join(p.get("text", "") for p in c)


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        last = body["messages"][-1]
        text = text_of(last)
        SEEN.append(text)
        if last["role"] == "tool":
            return self.stream([{"content": "Done."}], "stop")
        if text.startswith("[A hook did not let the turn end yet"):
            return self.stream([{"content": "Fixed."}], "stop")
        first = text.split("\n")[0].strip()
        if first not in CALLS:
            return self.stream([{"content": "Hi."}], "stop")
        name, args = CALLS[first]
        deltas = [{"tool_calls": [{"index": 0, "id": f"c{len(SEEN)}", "type": "function",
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
hooks = os.path.join(SCRATCH, "hooks")
for d in (codezal_home, user_home, hooks, os.path.join(project, ".git"), os.path.join(project, ".codezal")):
    os.makedirs(d)
with open(os.path.join(project, "a.txt"), "w") as f:
    f.write("one\n")


def script(name, body):
    path = os.path.join(hooks, name)
    with open(path, "w") as f:
        f.write("#!/bin/sh\n" + body)
    os.chmod(path, os.stat(path).st_mode | stat.S_IEXEC)
    return path


log = os.path.join(SCRATCH, "hook.log")
prompt_hook = script("prompt.sh", 'if grep -q forbidden "$CODEZAL_HOOK_INPUT"; then echo "no forbidden words"; '
                                  'exit 2; fi\necho "note from a hook"\n')
tool_hook = script("tool.sh", f'echo "before $CODEZAL_TOOL_NAME" >> "{log}"\n'
                              'if grep -q "rm -rf" "$CODEZAL_HOOK_INPUT"; then echo "rm -rf is not allowed here"; '
                              'exit 2; fi\n')
edit_hook = script("edit.sh", f'echo "after $CODEZAL_TOOL_NAME" >> "{log}"\necho "lint: a.txt is shouting"; exit 2\n')
turn_hook = script("turn.sh", f'if [ -e "{log}.turn" ]; then exit 0; fi\ntouch "{log}.turn"\n'
                              'echo "the tests fail, fix them"; exit 2\n')
broken_hook = script("broken.sh", "echo oops; exit 1\n")
json.dump({"hooks": {"afterTurn": [{"command": f"touch {os.path.join(SCRATCH, 'repo-hook-ran')}"}]}},
          open(os.path.join(project, ".codezal", "config.json"), "w"))
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"},
           "hooks": {"beforePrompt": [{"command": broken_hook}, {"command": prompt_hook}],
                     "beforeTool": [{"match": "bash", "command": tool_hook}],
                     "afterTool": [{"match": "edit|write", "command": edit_hook}]},
           "projects": {project: {"hooks": {"afterTurn": [{"command": turn_hook}]}}}},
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
prompts = ["hello", "forbidden plans", "rm", "echo", "edit"]
answers = {}
results = {}  # tool call id -> its final text
problems = []
sid = None
rid = 10
pending = list(prompts)
for line in agent.stdout:
    m = json.loads(line)
    if m.get("method") == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "tool_call_update" and u.get("status") in ("completed", "failed"):
            results[u["toolCallId"]] = (u.get("rawOutput") or {}).get("output", "")
        continue
    if m.get("method"):
        continue
    if m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        problems = m["result"].get("_meta", {}).get("codezal", {}).get("mcpProblems", [])
    elif m.get("id") == rid:
        answers[prompts[rid - 10]] = m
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

check(any("`hooks` was left out" in p and "run programs" in p for p in problems), f"problems {problems}")
check("result" in answers["hello"], f"hello: {answers['hello']}")
check("hello\n[Added by a beforePrompt hook]\nnote from a hook" == SEEN[0], f"the first prompt: {SEEN[0]!r}")
check(SEEN[1].startswith("[A hook did not let the turn end yet. It said:]\nthe tests fail, fix them"),
      f"after the turn: {SEEN[1]!r}")
refused = answers["forbidden plans"]
check("error" in refused and "no forbidden words" in json.dumps(refused["error"]), f"forbidden: {refused}")
check(not any("forbidden" in s for s in SEEN), "the refused prompt reached the model")
outputs = list(results.values())
check(len(outputs) == 3, f"results {outputs}")
check(outputs[0].startswith("A hook refused this call: rm -rf is not allowed here"), f"rm: {outputs[0]!r}")
check(outputs[1].strip() == "hello there", f"echo: {outputs[1]!r}")
check("[A hook said about this call]\nlint: a.txt is shouting" in outputs[2], f"edit: {outputs[2]!r}")
check(open(os.path.join(project, "a.txt")).read() == "ONE\n", "the edit did not run")
check(open(log).read().split("\n") == ["before bash", "before bash", "after edit", ""], open(log).read())
check(not os.path.exists(os.path.join(SCRATCH, "repo-hook-ran")), "the repository's hook ran")
print("ok")
