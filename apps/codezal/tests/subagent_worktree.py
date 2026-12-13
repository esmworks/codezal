"""A subagent in a git worktree of its own, over ACP, against a provider scripted here.

Usage: subagent_worktree.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The project is a repository. The parent starts a subagent with isolation `worktree`, which first finds the
project's files there (the ignore file that hides the worktrees from the project must not hide the worktree's own
files from it), then writes a file; the file lands in the worktree, not in the project, and the answer names the
branch and the file. The parent continues the subagent with its session_id, and the follow-up writes in the same
worktree.
"""

import json
import os
import re
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
RESULTS = []
FOUND = []


def text(m):
    c = m.get("content")
    if isinstance(c, list):
        return " ".join(p.get("text", "") for p in c if isinstance(p, dict))
    return c or ""


def call(cid, name, args):
    return {"index": 0, "id": cid, "type": "function", "function": {"name": name, "arguments": json.dumps(args)}}


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        msgs = body["messages"]
        system = text(msgs[0]) if msgs[0]["role"] == "system" else ""
        users = [text(m) for m in msgs if m["role"] == "user"]
        tools = [text(m) for m in msgs if m["role"] == "tool"]
        last_is_tool = msgs[-1]["role"] == "tool"
        if "working as a subagent" in system:
            name = "c.txt" if "WT2" in users[-1] else "b.txt"
            if not last_is_tool and name == "b.txt":
                return self.stream([{"tool_calls": [call("f", "find", {"pattern": "*.txt"})]}], "tool_calls")
            if last_is_tool and name == "b.txt" and len(tools) == 1:
                FOUND.append(tools[-1])
                return self.stream([{"tool_calls": [call("w", "write", {"path": name, "content": "from child\n"})]}],
                                   "tool_calls")
            if last_is_tool:
                return self.stream([{"content": "child done"}], "stop")
            return self.stream([{"tool_calls": [call("w", "write", {"path": name, "content": "from child\n"})]}],
                               "tool_calls")
        if not tools:
            args = {"description": "edit apart", "prompt": "WT1 write b", "isolation": "worktree"}
            return self.stream([{"tool_calls": [call("s1", "subagent", args)]}], "tool_calls")
        RESULTS.append(tools[-1])
        if len(tools) == 1:
            sid = re.search(r"session_id: (\S+)", tools[-1])
            args = {"description": "more", "prompt": "WT2 write c", "session_id": sid.group(1) if sid else "none"}
            return self.stream([{"tool_calls": [call("s2", "subagent", args)]}], "tool_calls")
        return self.stream([{"content": "parent done"}], "stop")

    def stream(self, deltas, finish):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for d in deltas:
            chunk = {"choices": [{"index": 0, "delta": d, "finish_reason": None}]}
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        end = {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
               "usage": {"prompt_tokens": 100, "completion_tokens": 1}}
        self.wfile.write(b"data: " + json.dumps(end).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        sys.exit(1)


def git(*args):
    return subprocess.run(["git", "-C", project, "-c", "user.name=t", "-c", "user.email=t@t",
                           "-c", "commit.gpgsign=false", *args],
                          capture_output=True, text=True, check=True).stdout


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
home = os.path.join(SCRATCH, "home")
project = os.path.realpath(os.path.join(SCRATCH, "project"))
os.makedirs(home)
os.makedirs(project)
git("init", "-q")
open(os.path.join(project, "a.txt"), "w").write("a\n")
git("add", "-A")
git("commit", "-q", "-m", "first")
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(home, "config.json"), "w"))
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=dict(os.environ, CODEZAL_HOME=home))
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()


def send(m):
    agent.stdin.write(json.dumps(m) + "\n")
    agent.stdin.flush()


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
result = None
for line in agent.stdout:
    m = json.loads(line)
    if m.get("method"):
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
              "params": {"sessionId": m["result"]["sessionId"], "prompt": [{"type": "text", "text": "go"}]}})
    elif m.get("id") == 3:
        result = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check(result.get("stopReason") == "end_turn", f"the turn ended with {result}")
check(len(RESULTS) == 2, f"the parent got {RESULTS}")
check(len(FOUND) == 1 and "a.txt" in FOUND[0], f"the subagent's find in its worktree gave {FOUND}")
first, second = RESULTS
branch = re.search(r"branch (codezal/subagent-\w+)", first)
check(branch is not None and "b.txt" in first and "child done" in first, f"the first answer was {first}")
wt = re.search(r"worktree (\S+) on branch", first)
check(wt is not None, f"the first answer names no worktree: {first}")
wt = wt.group(1)
check(wt.startswith(os.path.join(project, ".codezal", "worktrees")), f"the worktree is at {wt}")
check(os.path.exists(os.path.join(wt, "b.txt")), "the child's file is not in the worktree")
check(not os.path.exists(os.path.join(project, "b.txt")), "the child's file reached the project")
check("c.txt" in second and branch.group(1) in second, f"the follow-up answer was {second}")
check(os.path.exists(os.path.join(wt, "c.txt")), "the follow-up did not write in the same worktree")
check(not os.path.exists(os.path.join(project, "c.txt")), "the follow-up wrote in the project")
check(git("status", "--porcelain") == "", f"the project's status is {git('status', '--porcelain')!r}")
check(branch.group(1) in git("branch", "--list", "codezal/*"), "the branch is gone")
print("ok")
