"""Compaction over ACP, against a provider scripted here.

Usage: compaction.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

With a small context window, a large file read in the middle of a turn makes the next call compact first: the
read's output was added after the last call measured the context. Then `/compact` with a focus compacts again on
request: the earlier notes are updated, the file read is listed in the summary, and no model turn follows. The
project is a git repository, and a file that changes during the first turn by no tool of the model's (as a command's
output would) is listed in the summary as changed.
"""

import json
import os
import shutil
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
REQUESTS = []
LOCK = threading.Lock()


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
        system = text(msgs[0]) if msgs[0]["role"] == "system" else ""
        summariser = "working notes" in system
        with LOCK:
            REQUESTS.append({
                "summariser": summariser,
                "users": [text(m) for m in msgs if m["role"] == "user"],
                "roles": [m["role"] for m in msgs],
                "tools": [t["function"]["name"] for t in body.get("tools", [])],
            })
            n = sum(1 for r in REQUESTS if r["summariser"])
        if summariser:
            return self.stream([{"content": f"## Task\n- notes {n}"}], "stop")
        if msgs[-1]["role"] == "tool":
            # Something other than write or edit changes a file while the turn runs.
            open(os.path.join(project, "gen.txt"), "w").write("generated\n")
            return self.stream([{"content": "read done"}], "stop")
        call = {"index": 0, "id": "r1", "type": "function",
                "function": {"name": "read", "arguments": json.dumps({"path": "big.txt"})}}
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
        print(json.dumps(REQUESTS, indent=1)[:6000])
        sys.exit(1)


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
os.makedirs(home)
os.makedirs(project)
if not shutil.which("git"):
    print("FAILED: git not found: the summary's list of changed files comes from snapshots kept with git")
    sys.exit(1)
subprocess.run(["git", "init", "-q", project], check=True)
# About 3000 tokens, well over the 2000 from which a 4000-token window compacts.
open(os.path.join(project, "big.txt"), "w").write("line of the big file\n" * 600)
json.dump({"model": "m", "defaultMode": "full-access", "contextWindow": 4000, "maxOutputTokens": 1000,
           "compaction": {"keepRecentTokens": 300}, "prices": {"m": {"input": 10, "output": 100}},
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=home)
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
said = {3: [], 4: []}
thoughts = []
results = {}
current = None
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/update":
        u = m["params"]["update"]
        kind = u.get("sessionUpdate")
        if kind == "available_commands_update":
            commands = [c["name"] for c in u["availableCommands"]]
        elif kind == "agent_message_chunk" and current:
            said[current].append(u["content"]["text"])
        elif kind == "agent_thought_chunk":
            thoughts.append(u["content"]["text"])
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        current = 3
        prompt(3, "read the big file")
    elif m.get("id") == 3:
        results[3] = m.get("result") or m.get("error")
        current = 4
        prompt(4, "/compact keep the file name")
    elif m.get("id") == 4:
        results[4] = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check("compact" in commands, f"/compact was not offered: {commands}")
check(results[3].get("stopReason") == "end_turn", f"the first turn ended with {results[3]}")
turns = [r for r in REQUESTS if not r["summariser"]]
summaries = [r for r in REQUESTS if r["summariser"]]
check(len(turns) == 2 and len(summaries) == 2, f"{len(turns)} turn calls and {len(summaries)} summaries")

# The automatic one ran inside the turn, between the read and the next call.
first = summaries[0]["users"][0]
check(summaries[0]["tools"] == [] and summaries[0]["roles"] == ["system", "user"], "the summariser got a conversation")
check("<transcript>\n[user]\nread the big file" in first and "earlier-notes" not in first, first[:400])
after = turns[1]
check(after["roles"] == ["system", "user", "assistant", "tool"], f"history after compaction: {after['roles']}")
check(after["users"][0].startswith("Summary of the earlier conversation:\n## Task\n- notes 1"), after["users"][0])
check("The user's request being worked on, as they wrote it:\nread the big file" in after["users"][0],
      after["users"][0])
# Clients tell a summary from this opening (the OpenRustBot server among them): it is kept word for word.
check(any(t.startswith("[Earlier conversation summarised to free context") for t in thoughts),
      f"no notice of the compaction: {thoughts}")

# The one asked for updates the notes, takes the focus, and starts no turn.
second = summaries[1]["users"][0]
check(second.startswith("<earlier-notes>\n## Task\n- notes 1"), second[:300])
check("[tool call] read" in second and second.endswith("concentrate on this: keep the file name"), second[-300:])
check(results[4].get("stopReason") == "end_turn", f"/compact ended with {results[4]}")
check(any(s.startswith("Conversation compacted: about ") for s in said[4]), f"/compact answered {said[4]}")

session = open(os.path.join(home, "sessions", sid + ".jsonl")).read()
items = [json.loads(l) for l in session.splitlines() if l.strip()]
summary = [i for i in items if i.get("type") == "summary" or (i.get("item") or {}).get("type") == "summary"]
check(len(summary) == 1, f"the session file holds {len(summary)} summaries:\n{session[:2000]}")
s = summary[0].get("item", summary[0])
check(s["text"].startswith("## Task\n- notes 2") and s.get("read_files") == ["big.txt"], f"summary on disk: {s}")
check(s.get("changed_files") == ["gen.txt"], f"summary on disk: {s}")
# The first turn was answered before /compact, so its request is not carried as one still being worked on.
check("request" not in s, f"summary on disk: {s}")
check("/compact" not in session, "the /compact request went into the history")
# What every call cost, the summaries' included, outlives the file being written anew; each call is 100 tokens in
# and 10 out.
spent = [i["usd"] for i in items if i.get("type") == "spent"]
check(spent and abs(spent[-1] - len(REQUESTS) * 0.002) < 1e-9, f"cost on disk: {spent}, calls: {len(REQUESTS)}")
print("ok")
