"""`codezal exec --worktree`: the turn works in a git worktree of its own on a new branch; one it committed work in
stays and is named, one it changed nothing in is removed; the project's own folder is untouched either way.

Usage: exec_worktree.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
COMMIT = "echo made > made.txt && git add made.txt && git -c user.name=t -c user.email=t@example.com commit -qm made"


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        last = body["messages"][-1]
        if last["role"] == "tool":
            return self.stream([{"content": "Done."}], "stop")
        text = last["content"] if isinstance(last["content"], str) else last["content"][0]["text"]
        if text == "make a file":
            args = {"command": COMMIT}
            return self.stream([{"tool_calls": [{
                "index": 0, "id": "c1", "type": "function",
                "function": {"name": "bash", "arguments": json.dumps(args)}}]}], "tool_calls")
        return self.stream([{"content": "Hi."}], "stop")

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


def git(*args, cwd):
    return subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
codezal_home = os.path.join(SCRATCH, "codezal")
user_home = os.path.join(SCRATCH, "home")
project = os.path.realpath(os.path.join(SCRATCH, "project"))
for d in (codezal_home, user_home, project):
    os.makedirs(d)
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(codezal_home, "config.json"), "w"))
env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)
git("init", "-q", "-b", "main", cwd=project)
open(os.path.join(project, "a.txt"), "w").write("one\n")
git("add", ".", cwd=project)
git("-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "start", cwd=project)


def run(*args):
    p = subprocess.run([EXE, "exec", *args], cwd=project, env=env, capture_output=True, text=True, timeout=60,
                       stdin=subprocess.DEVNULL)
    return p.returncode, p.stdout, p.stderr


code, out, err = run("--json", "--worktree", "make a file")
check(code == 0, f"exit {code}: {err}")
events = [json.loads(line) for line in out.splitlines()]
wt = [e for e in events if e["type"] == "worktree"]
check(len(wt) == 1 and wt[0]["removed"] is False and wt[0]["base"] == "main", f"worktree event {wt}")
root, branch = wt[0]["path"], wt[0]["branch"]
check(root.startswith(os.path.join(project, ".codezal", "worktrees")), f"worktree at {root}")
check(open(os.path.join(root, "made.txt")).read() == "made\n", "the file is not in the worktree")
check(not os.path.exists(os.path.join(project, "made.txt")), "the file landed in the project's own folder")
check(git("log", "-1", "--format=%s", branch, cwd=project) == "made", "the commit is not on the branch")
check(git("status", "--porcelain", cwd=project) == "", "the project's status is not clean")

code, out, err = run("--worktree", "say hi")
check(code == 0 and out.strip() == "Hi.", f"a turn that changed nothing: {code} {out!r} {err}")
left = sorted(n for n in os.listdir(os.path.join(project, ".codezal", "worktrees")) if n != ".gitignore")
check(left == [os.path.basename(root)], f"worktrees left: {left}")

code, out, err = run("--worktree", "--continue", "x")
check(code != 0 and "cannot be used with" in err, f"--worktree with --continue: {code} {err}")
print("ok")
