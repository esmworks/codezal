"""/goal over ACP, against a provider scripted here.

Usage: goal.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

`/goal <text>` sends the goal with its instructions and keeps the turn going with a note that sends the model back
to it until an answer ends with [GOAL_DONE] alone on a line; a client hears each step in `session_info_update`'s
`_meta.codezal.goal`. An answer starting a line with [GOAL_BLOCKED] ends it as blocked. A goal paused through
`_codezal/session/goal` while its first answer is on the way stays when that answer ends, is told again when the
session is opened anew, and `/goal resume` takes it up again. Pausing with no goal is an error.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
BODIES = []
PAUSED = threading.Event()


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
        last = text_of(body["messages"][-1])
        if "goal: make it work" in last:
            if "Iteration: 3/30" in last:
                return self.stream("All checked.\n[GOAL_DONE]")
            return self.stream("Still working.")
        if "goal: a key thing" in last:
            return self.stream("I tried.\n[GOAL_BLOCKED] I need an API key.")
        if "goal: later" in last:
            if "Iteration: 1/30" in last and last.startswith("later"):
                PAUSED.wait(20)
                return self.stream("Stopping here for now.")
            return self.stream("Finished.\n[GOAL_DONE]")
        return self.stream("Done.")

    def stream(self, text):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        chunk = {"choices": [{"index": 0, "delta": {"content": text}, "finish_reason": None}]}
        self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        end = {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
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


def send(m):
    agent.stdin.write(json.dumps(m) + "\n")
    agent.stdin.flush()


def prompt(rid, t):
    send({"jsonrpc": "2.0", "id": rid, "method": "session/prompt",
          "params": {"sessionId": sid, "prompt": [{"type": "text", "text": t}]}})


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
sid = None
commands = []
goals = []
calls_at = {}
results = {}
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "available_commands_update":
            commands = u["availableCommands"]
        elif u.get("sessionUpdate") == "session_info_update" and "_meta" in u:
            g = u["_meta"]["codezal"]
            goals.append(g)
            if (g.get("goal") or {}).get("text") == "later" and 7 not in results and not PAUSED.is_set():
                send({"jsonrpc": "2.0", "id": 20, "method": "_codezal/session/goal",
                      "params": {"sessionId": sid, "action": "pause"}})
    elif method:
        continue
    elif m.get("id") == 2:
        sid = m["result"]["sessionId"]
        prompt(3, "/goal make it work")
    elif m.get("id") == 3:
        results[3] = m.get("result") or m.get("error")
        calls_at[3] = len(BODIES)
        first_goals = list(goals)
        prompt(4, "/goal pause")
    elif m.get("id") == 4:
        results[4] = m
        prompt(5, "/goal a key thing")
    elif m.get("id") == 5:
        results[5] = m.get("result") or m.get("error")
        blocked = any(g.get("goalEnded") == "blocked" for g in goals)
        goals.clear()
        prompt(6, "/goal later")
    elif m.get("id") == 20:
        results[20] = m
        PAUSED.set()
    elif m.get("id") == 6:
        results[6] = m.get("result") or m.get("error")
        calls_at[6] = len(BODIES)
        send({"jsonrpc": "2.0", "id": 7, "method": "session/load",
              "params": {"sessionId": sid, "cwd": project, "mcpServers": []}})
        goals_before_load = len(goals)
    elif m.get("id") == 7:
        results[7] = m
        loaded = goals[goals_before_load:]
        prompt(8, "/goal resume")
    elif m.get("id") == 8:
        results[8] = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

by_name = {c["name"]: c for c in commands}
check("goal" in by_name and by_name["goal"].get("input", {}).get("hint"), f"/goal is announced: {list(by_name)}")

check(results[3].get("stopReason") == "end_turn", f"the goal turn ended with {results[3]}")
check(calls_at[3] == 3, f"the goal took {calls_at[3]} calls, not 3")
first = text_of(BODIES[0]["messages"][-1])
check(first.startswith("make it work\n") and "[GOAL_DONE]" in first and "Iteration: 1/30" in first,
      f"the first message: {first}")
nudge = text_of(BODIES[1]["messages"][-1])
check(nudge.startswith("[Goal: sent by the agent") and nudge.endswith("Continue.") and "Iteration: 2/30" in nudge,
      f"the note sending it back: {nudge}")
steps = [(g["goal"] or {}).get("iter") for g in first_goals]
check(steps == [0, 1, 2, None] and first_goals[3].get("goalEnded") == "done", f"the goal as told: {first_goals}")

check("error" in results[4], f"pausing with no goal did not fail: {results[4]}")
check(results[5].get("stopReason") == "end_turn" and blocked,
      f"the blocked goal: {results[5]} {goals}")

check("result" in results[20], f"pausing failed: {results[20]}")
check(results[6].get("stopReason") == "end_turn" and calls_at[6] == calls_at[3] + 2,
      f"the paused goal went on: {results[6]}, {len(BODIES)} calls")
check(any(g["goal"] and g["goal"]["text"] == "later" and g["goal"]["paused"] for g in loaded),
      f"opening the session again did not tell the paused goal: {loaded}")
check(results[8].get("stopReason") == "end_turn", f"resuming ended with {results[8]}")
resumed = text_of(BODIES[-1]["messages"][-1])
check(resumed.startswith("[Goal: sent by the agent") and "later" in resumed, f"the resumed turn sent: {resumed}")
check(goals[-1].get("goal") is None and goals[-1].get("goalEnded") == "done", f"the resumed goal: {goals[-1]}")
print("ok")
