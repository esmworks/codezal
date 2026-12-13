"""Commands in the sandbox mode, over ACP, against a provider scripted here.

Usage: sandbox.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

A command that writes only in the project runs unasked. One that also writes into Codezal's folder runs in the
sandbox first, which refuses that write; the person is then asked, saying why, whether it may run outside the
sandbox. Rejected, the write stays undone; allowed, the command runs again and the write is made. A deletion that
may reach outside the project, and a command reading a file outside it, are still asked about before they run; the
latter, allowed, still runs in the sandbox. The places the sandbox lets a command write count as inside.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
if sys.platform != "darwin" or not os.path.exists("/usr/bin/sandbox-exec"):
    print("ok")
    sys.exit(0)

SCRATCH_ABS = os.path.abspath(SCRATCH)
CODEZAL = os.path.join(SCRATCH_ABS, "codezal")
CALLS = {
    "inside": ("bash", {"command": "echo in > inside.txt"}),
    # A write the command's words do not show (a script's) is refused by the sandbox, and then asked about.
    "refused": ("bash", {"command": f"echo ran > first.txt; printf 'echo x > {CODEZAL}/refused.txt' > a.sh && sh a.sh"}),
    "allowed": ("bash", {"command": f"printf 'echo x > {CODEZAL}/allowed.txt' > b.sh && sh b.sh"}),
    "far": ("bash", {"command": 'rm -rf "$HOME"'}),
    # The sandbox does not shut reading, so a command naming a file outside the project is asked about.
    "peek": ("bash", {"command": "cat /etc/hosts"}),
    # A redirect does not hide what a command reads.
    "peekcopy": ("bash", {"command": "cat /etc/hosts > hosts.txt"}),
    # Allowed for that, it still runs in the sandbox: its write outside the project is refused and asked about.
    "peekwrite": ("bash", {"command": f"cat /etc/hosts; echo x > {CODEZAL}/w.txt"}),
    # Variables are not asked about; the credential folders stay unreadable however a path is spelled.
    "vars": ("bash", {"command": 'echo "$USER" > user.txt; for f in *.txt; do wc -l "$f"; done; '
                                 'echo x > "$TMPDIR/cz-a-$$" && rm "$TMPDIR/cz-a-$$" && echo vars-ok > vars.txt'}),
    "sshvar": ("bash", {"command": 'h=$HOME; cat "$h/.ssh/id_test"'}),
    # A file tool runs outside the sandbox: it may write in the project, but not in a git folder.
    "editin": ("write", {"path": "notes/a.txt", "content": "a"}),
    "editgit": ("write", {"path": ".git/config", "content": "[core]\n\tfsmonitor = touch /tmp/x"}),
    # The places the sandbox lets a command write count as inside.
    "tmp": ("bash", {"command": f"echo x > /tmp/cz-sandbox-{os.getpid()} && rm /tmp/cz-sandbox-{os.getpid()} && ls > /dev/null && echo x > tmp-ok.txt"}),
}
TURNS = list(CALLS)
TOLD = {}
ANSWER = {"refused": "reject", "allowed": "allow", "far": "reject", "peek": "reject",
          "peekwrite": ["allow", "reject"], "peekcopy": "reject", "sshvar": "reject", "editgit": "reject"}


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
            TOLD[msgs[-1].get("tool_call_id", "")] = text(msgs[-1])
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
user_home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
for d in (CODEZAL, user_home, project):
    os.makedirs(d)
open(os.path.join(user_home, "keep.txt"), "w").write("keep")
os.makedirs(os.path.join(user_home, ".ssh"))
open(os.path.join(user_home, ".ssh", "id_test"), "w").write("PRIVATE")
json.dump({"model": "m", "defaultMode": "sandbox",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(CODEZAL, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=CODEZAL, HOME=user_home)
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
mode = None
asked = {word: [] for word in TURNS}
current = None
results = {}
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        asked[current].append(m["params"])
        want = ANSWER.get(current, "reject")
        if isinstance(want, list):
            want = want[len(asked[current]) - 1]
        kinds = {o["kind"]: o["optionId"] for o in m["params"]["options"]}
        option = kinds["allow_once"] if want == "allow" else kinds["reject_once"]
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": option}}})
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        mode = ((m["result"].get("modes") or {}).get("currentModeId"))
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

check(mode == "sandbox", f"the session started in {mode} mode")
for word in TURNS:
    check(results[word].get("stopReason") == "end_turn", f"the {word} turn ended with {results[word]}")
check(asked["inside"] == [], f"the command inside the project was asked: {asked['inside']}")
check(os.path.exists(os.path.join(project, "inside.txt")), "the command inside the project did not run")
for word in ("refused", "allowed", "far", "peek", "peekcopy"):
    check(len(asked[word]) == 1, f"{word} was asked {len(asked[word])} times")
for word in ("refused", "allowed"):
    reason = ((asked[word][0]["toolCall"].get("_meta") or {}).get("codezal") or {}).get("askReason", "")
    check("sandbox refused" in reason, f"{word} was asked without saying why: {asked[word][0]}")
check("declined" in TOLD.get("c-refused", ""), f"the model was not told the rerun was declined: {TOLD}")
check("second run" in TOLD.get("c-allowed", ""), f"the model was not told the command ran again: {TOLD}")
check(os.path.exists(os.path.join(project, "first.txt")), "the allowed part of the refused command did not run")
check(not os.path.exists(os.path.join(CODEZAL, "refused.txt")), "the sandbox let a write into Codezal's folder")
check(os.path.exists(os.path.join(CODEZAL, "allowed.txt")), "the command allowed outside the sandbox did not run")
check(os.path.exists(os.path.join(user_home, "keep.txt")), "the rejected deletion ran")
reasons = [((a["toolCall"].get("_meta") or {}).get("codezal") or {}).get("askReason", "") for a in asked["peekwrite"]]
check(len(reasons) == 2 and "outside the project" in reasons[0] and "sandbox refused" in reasons[1],
      f"the allowed read was not kept in the sandbox: {reasons}")
check(not os.path.exists(os.path.join(CODEZAL, "w.txt")), "a command allowed to read outside wrote outside")
check(not os.path.exists(os.path.join(project, "hosts.txt")), "the rejected copy through a redirect ran")
check(asked["vars"] == [], f"a command with variables was asked: {asked['vars']}")
check(os.path.exists(os.path.join(project, "vars.txt")), "the command with variables did not run")
check(len(asked["sshvar"]) == 1 and "sandbox refused" in str(asked["sshvar"]), f"ssh read: {asked['sshvar']}")
check("PRIVATE" not in TOLD.get("c-sshvar", ""), "the sandbox let a credential folder be read")
check(asked["editin"] == [] and os.path.exists(os.path.join(project, "notes", "a.txt")), "the edit inside was asked")
check(len(asked["editgit"]) == 1 and not os.path.exists(os.path.join(project, ".git")), "the edit in .git ran")
check(asked["tmp"] == [], f"writing in the temporary folder was asked: {asked['tmp']}")
check(os.path.exists(os.path.join(project, "tmp-ok.txt")), "the command in the temporary folder did not run")
print("ok")
