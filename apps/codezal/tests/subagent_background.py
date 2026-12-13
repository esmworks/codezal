"""Subagents in the background, over ACP, against a provider scripted here.

Usage: subagent_background.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

A client that wakes: the parent starts a subagent with `background: true`; the call returns at once and the turn
ends while the subagent still works (its model call waits until then). When it finishes, the agent tells the client
`_codezal/session/wakeup`; the client asks for the turn with `_codezal/session/wake`, and that turn's model call
carries the subagent's answer, shown to the client as news. A client that does not wake: the same call runs in the
foreground and says so.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
PARENT_DONE = threading.Event()
PARENT_CALLS = []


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
        if "working as a subagent" in system:
            if "BG task" in users[0]:
                # Answers only once the parent's turn is over, so the answer can only come back as news.
                PARENT_DONE.wait(20)
                told = "in the background" in users[0]
                return self.stream([{"content": f"bg answer 42 told={told}"}], "stop")
            return self.stream([{"content": "fg answer 7"}], "stop")
        PARENT_CALLS.append({"users": users, "tools": [text(m) for m in msgs if m["role"] == "tool"]})
        if msgs[-1]["role"] == "tool":
            return self.stream([{"content": "parent done"}], "stop")
        if users[-1] in ("go", "go fg"):
            task = "BG task" if users[-1] == "go" else "FG task"
            args = {"description": "slow job", "prompt": task, "background": True}
            return self.stream([{"tool_calls": [call("s1", "subagent", args)]}], "tool_calls")
        return self.stream([{"content": "noted"}], "stop")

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


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
os.makedirs(home)
os.makedirs(project)
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(home, "config.json"), "w"))


def session(wakes, prompt):
    """Runs one agent: a turn with `prompt`, and when the client wakes, the turn its wakeup asks for. Gives the
    results of the turns, the news chunks and whether a permission question came."""
    agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             text=True, bufsize=1, env=dict(os.environ, CODEZAL_HOME=home))
    timer = threading.Timer(60, agent.kill)
    timer.daemon = True
    timer.start()

    def send(m):
        agent.stdin.write(json.dumps(m) + "\n")
        agent.stdin.flush()

    caps = {"_meta": {"codezal": {"wake": True}}} if wakes else {}
    send({"jsonrpc": "2.0", "id": 1, "method": "initialize",
          "params": {"protocolVersion": 1, "clientCapabilities": caps}})
    send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
    results, news, asked, sid = {}, [], False, None
    for line in agent.stdout:
        m = json.loads(line)
        method = m.get("method")
        if method == "session/update":
            u = m["params"]["update"]
            if u.get("sessionUpdate") == "user_message_chunk" and ((u.get("_meta") or {}).get("codezal") or {}).get("news"):
                news.append(u["content"]["text"])
        elif method == "session/request_permission":
            asked = True
        elif method == "_codezal/session/wakeup":
            send({"jsonrpc": "2.0", "id": 4, "method": "_codezal/session/wake", "params": {"sessionId": sid}})
        elif method:
            continue
        elif m.get("id") == 2:
            check("result" in m, f"session/new failed: {m}")
            sid = m["result"]["sessionId"]
            send({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
                  "params": {"sessionId": sid, "prompt": [{"type": "text", "text": prompt}]}})
        elif m.get("id") == 3:
            results[3] = m.get("result") or m.get("error")
            PARENT_DONE.set()
            if not wakes:
                break
        elif m.get("id") == 4:
            results[4] = m.get("result") or m.get("error")
            break
    timer.cancel()
    agent.terminate()
    agent.wait()
    return results, news, asked


results, news, asked = session(True, "go")
check(results.get(3, {}).get("stopReason") == "end_turn", f"the first turn ended with {results}")
first = PARENT_CALLS[1]["tools"][-1]
check("works in the background" in first and "session_id: " in first, f"the call gave {first}")
check("bg answer" not in first, f"the call waited for the answer: {first}")
check(results.get(4, {}).get("stopReason") == "end_turn", f"the woken turn ended with {results}")
woken = PARENT_CALLS[2]["users"][-1]
check(woken.startswith("[Background subagent finished: slow job. Its answer follows; the subagent wrote it, not the user.]"),
      f"the woken turn was told {woken!r}")
check("bg answer 42 told=True" in woken and "session_id: " in woken, f"the woken turn was told {woken!r}")
check(len(news) == 1 and news[0] == woken, f"the client was shown {news}")
check(not asked, "a permission question came")

PARENT_CALLS.clear()
results, news, asked = session(False, "go fg")
check(results.get(3, {}).get("stopReason") == "end_turn", f"the foreground turn ended with {results}")
out = PARENT_CALLS[1]["tools"][-1]
check("fg answer 7" in out and "ran in the foreground" in out, f"the foreground call gave {out}")
print("ok")
