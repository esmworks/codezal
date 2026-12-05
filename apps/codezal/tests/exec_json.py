"""`codezal exec` for scripts: `--json` events, `-o` for the last answer, and `--continue` / `--resume` going on with
a session, against a provider scripted here.

Usage: exec_json.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
BODIES = []


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        BODIES.append(body)
        msgs = body["messages"]
        last = msgs[-1]
        if last["role"] == "tool":
            return self.stream([{"content": "Noted 42."}], "stop")
        text = last["content"] if isinstance(last["content"], str) else last["content"][0]["text"]
        if text == "remember 42":
            args = {"command": "echo hi"}
            return self.stream([{"content": "Checking."}, {"tool_calls": [{
                "index": 0, "id": "c1", "type": "function",
                "function": {"name": "bash", "arguments": json.dumps(args)}}]}], "tool_calls")
        seen = "42" if any("remember 42" in json.dumps(m) for m in msgs[:-1]) else "nothing"
        return self.stream([{"content": f"It was {seen}."}], "stop")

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
other = os.path.join(SCRATCH, "other")
for d in (codezal_home, user_home, project, other):
    os.makedirs(d)
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(codezal_home, "config.json"), "w"))
env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)


def run(*args, cwd=project):
    p = subprocess.run([EXE, "exec", *args], cwd=cwd, env=env, capture_output=True, text=True, timeout=60,
                       stdin=subprocess.DEVNULL)
    return p.returncode, p.stdout, p.stderr


answer = os.path.join(SCRATCH, "answer.txt")
code, out, err = run("--json", "-o", answer, "remember 42")
check(code == 0, f"exit {code}: {err}")
events = [json.loads(line) for line in out.splitlines()]
types = [e["type"] for e in events]
check(types[0] == "session" and types[-1] == "done", f"events {types}")
sid = events[0]["sessionId"]
calls = [e for e in events if e["type"] == "tool_call"]
check(len(calls) == 1 and calls[0]["title"] == "echo hi" and calls[0]["input"] == {"command": "echo hi"},
      f"calls {calls}")
results = [e for e in events if e["type"] == "tool_result"]
check(len(results) == 1 and results[0]["status"] == "completed" and "hi" in results[0]["output"],
      f"results {results}")
check("".join(e["text"] for e in events if e["type"] == "text") == "Checking.Noted 42.", f"text {events}")
done = events[-1]
check(done["stopReason"] == "end_turn" and done["text"] == "Noted 42." and done["sessionId"] == sid, f"done {done}")
check(open(answer).read() == "Noted 42.", "the last answer was not written")

code, out, err = run("--continue", "what number")
check(code == 0 and out.strip() == "It was 42.", f"--continue: {code} {out!r} {err}")
code, out, err = run("--resume", sid, "what number", cwd=other)
check(code == 0 and out.strip() == "It was 42.", f"--resume: {code} {out!r} {err}")
code, out, err = run("--continue", "what number", cwd=other)
check(code != 0 and "no session" in err, f"--continue elsewhere: {code} {out!r} {err}")
code, out, err = run("--resume", "nope", "x")
check(code != 0 and "cannot open session nope" in err, f"--resume of a missing one: {code} {err}")
print("ok")
