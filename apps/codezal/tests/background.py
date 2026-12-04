"""Background commands over ACP, against a provider scripted here.

Usage: background.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The first turn starts a command in the background, waits with bash_output until it prints its "listening" line and
ends while the command still runs. The command ends between turns, and the next turn's request tells the model so.
A third turn leaves a long command running, which the session's list shows and which is stopped from it; a
fourth leaves another, and closing the session stops that one.
"""

import json
import os
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
# A number no other process on the machine is likely to sleep for, to find this one.
MARKER = "307.25"
SERVER = "echo booting; sleep 0.5; echo listening on 4000; sleep 1; echo bye"
requests = []


def text(m):
    c = m.get("content")
    if isinstance(c, list):
        return " ".join(p.get("text", "") for p in c if isinstance(p, dict))
    return c or ""


def call(name, args):
    return {"tool_calls": [{"index": 0, "id": f"c{len(requests)}", "type": "function",
                            "function": {"name": name, "arguments": json.dumps(args)}}]}


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        msgs = body["messages"]
        if not body.get("tools"):
            return self.stream([{"content": "Title"}], "stop")
        requests.append(msgs)
        last = msgs[-1]
        if last["role"] == "tool":
            out = text(last)
            if out.startswith("Started in the background as bg1"):
                return self.stream([call("bash_output", {"id": "bg1", "until": "listening"})], "tool_calls")
            return self.stream([{"content": "done"}], "stop")
        said = [text(m) for m in msgs if m["role"] == "user" and not text(m).startswith("[Background")]
        word = said[-1].strip() if said else ""
        if word == "start":
            return self.stream([call("bash", {"command": SERVER, "run_in_background": True})], "tool_calls")
        if word == "long":
            return self.stream([call("bash", {"command": f"sleep {MARKER}", "run_in_background": True})],
                               "tool_calls")
        return self.stream([{"content": "ok"}], "stop")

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


def sleeping():
    ps = subprocess.run(["ps", "-Ao", "command"], capture_output=True, text=True).stdout
    return [line for line in ps.splitlines() if f"sleep {MARKER}" in line and "ps -Ao" not in line]


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
codezal_home = os.path.join(SCRATCH, "codezal")
project = os.path.join(SCRATCH, "project")
for d in (codezal_home, project):
    os.makedirs(d)
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(codezal_home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=codezal_home)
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


def answer(rid):
    for line in agent.stdout:
        m = json.loads(line)
        if m.get("id") == rid and "method" not in m:
            return m
    check(False, f"the agent stopped before answering {rid}")


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
answer(1)
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
sid = answer(2)["result"]["sessionId"]

prompt(3, "start")
r = answer(3)
check(r.get("result", {}).get("stopReason") == "end_turn", f"the first turn ended with {r}")
waited = text(requests[2][-1])
check("listening on 4000" in waited and "still running" in waited, f"bash_output gave {waited!r}")
check("bye" not in waited, f"bash_output did not return at the text it waited for: {waited!r}")

time.sleep(2.5)  # the command ends meanwhile
prompt(4, "next")
r = answer(4)
check(r.get("result", {}).get("stopReason") == "end_turn", f"the second turn ended with {r}")
told = [text(m) for m in requests[-1] if "Background commands ended" in text(m)]
check(len(told) == 1 and "bg1" in told[0] and "exited with code 0" in told[0], f"the model was told {told}")

prompt(5, "long")
answer(5)
check(len(sleeping()) == 1, f"the long command is not running: {sleeping()}")

# A person sees them listed, and stops one.
send({"jsonrpc": "2.0", "id": 10, "method": "_codezal/session/jobs", "params": {"sessionId": sid}})
jobs = {j["id"]: j for j in answer(10)["result"]["jobs"]}
check(jobs["bg1"].get("ended") == "exited with code 0" and jobs["bg1"]["bytes"] > 0, f"bg1 is listed as {jobs}")
check("ended" not in jobs["bg2"] and jobs["bg2"]["command"] == f"sleep {MARKER}", f"bg2 is listed as {jobs}")
check(open(jobs["bg1"]["path"]).read() == "booting\nlistening on 4000\nbye\n", "bg1's output file")
send({"jsonrpc": "2.0", "id": 11, "method": "_codezal/session/stop_job", "params": {"sessionId": sid, "id": "bg2"}})
r = answer(11)
check(r.get("result", {}).get("ended") == "was stopped", f"stopping bg2 gave {r}")
check(not sleeping(), f"stopping bg2 left it running: {sleeping()}")
send({"jsonrpc": "2.0", "id": 12, "method": "_codezal/session/stop_job", "params": {"sessionId": sid, "id": "bg9"}})
check("error" in answer(12), "stopping a command that does not exist did not fail")

prompt(13, "long")
answer(13)
check(len(sleeping()) == 1, f"the second long command is not running: {sleeping()}")
send({"jsonrpc": "2.0", "id": 6, "method": "session/close", "params": {"sessionId": sid}})
answer(6)
for _ in range(50):
    if not sleeping():
        break
    time.sleep(0.1)
check(not sleeping(), f"closing the session left the command running: {sleeping()}")

timer.cancel()
agent.terminate()
agent.wait()
print("ok")
