"""web_search over ACP, against an Anthropic Messages provider scripted here.

Usage: web_search.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The provider is not Anthropic's own endpoint, so web_search is offered because the config asks for it with
"webSearch": true. In the asking mode a search is asked about, as a call of kind fetch, and when
rejected the provider is not asked to search; "always allow" covers later searches. A search is a request of its
own to the same provider, with the server's search tool and no stream, and its answer and pages reach the model.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
TURNS = []
SEARCHES = []


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if not body.get("stream"):
            SEARCHES.append(body)
            return self.json({"type": "message", "role": "assistant", "stop_reason": "end_turn", "content": [
                {"type": "server_tool_use", "id": "s1", "name": "web_search", "input": {"query": "release"}},
                {"type": "web_search_tool_result", "tool_use_id": "s1", "content": [
                    {"type": "web_search_result", "url": "https://example.com/notes", "title": "Release notes",
                     "page_age": "1 day ago", "encrypted_content": "e"}]},
                {"type": "text", "text": "Version 2 came out yesterday."}]})
        TURNS.append(body)
        last = body["messages"][-1]["content"]
        if any(b.get("type") == "tool_result" for b in last):
            return self.stream([("text", "Found it.")], "end_turn")
        return self.stream([("tool", json.dumps({"query": "latest release"}))], "tool_use")

    def json(self, v):
        data = json.dumps(v).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def stream(self, blocks, stop):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()

        def event(v):
            self.wfile.write(f"event: {v['type']}\ndata: {json.dumps(v)}\n\n".encode())

        event({"type": "message_start", "message": {"usage": {"input_tokens": 100, "output_tokens": 0}}})
        for i, (kind, text) in enumerate(blocks):
            if kind == "text":
                event({"type": "content_block_start", "index": i, "content_block": {"type": "text", "text": ""}})
                event({"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": text}})
            else:
                event({"type": "content_block_start", "index": i, "content_block":
                       {"type": "tool_use", "id": f"c{len(TURNS)}", "name": "web_search", "input": {}}})
                event({"type": "content_block_delta", "index": i,
                       "delta": {"type": "input_json_delta", "partial_json": text}})
            event({"type": "content_block_stop", "index": i})
        event({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": {"output_tokens": 10}})
        event({"type": "message_stop"})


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
json.dump({"model": "claude-test", "defaultMode": "ask", "webSearch": True,
           "provider": {"id": "fake", "apiType": "anthropic", "baseUrl": f"http://127.0.0.1:{server.server_port}"}},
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


def prompt(rid):
    send({"jsonrpc": "2.0", "id": rid, "method": "session/prompt",
          "params": {"sessionId": sid, "prompt": [{"type": "text", "text": "what is the latest release?"}]}})


# The answer to the question asked at each turn, if one is asked.
ANSWERS = ["reject", "allow-always", "reject"]

send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": project, "mcpServers": []}})
sid = None
asked = []
kinds = set()
step = 0
searches = []
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    if method == "session/request_permission":
        tc = m["params"]["toolCall"]
        asked.append((step, tc.get("title", ""), tc.get("kind"), [o["name"] for o in m["params"]["options"]]))
        send({"jsonrpc": "2.0", "id": m["id"],
              "result": {"outcome": {"outcome": "selected", "optionId": ANSWERS[step]}}})
    elif method == "session/update":
        u = m["params"]["update"]
        if u.get("sessionUpdate") == "tool_call":
            kinds.add(u.get("kind"))
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        prompt(100)
    elif m.get("id", 0) >= 100:
        check(m.get("result", {}).get("stopReason") == "end_turn", f"turn {step} ended with {m}")
        searches.append(len(SEARCHES))
        step += 1
        if step == len(ANSWERS):
            break
        prompt(100 + step)
timer.cancel()
agent.terminate()
agent.wait()

check(any(t.get("name") == "web_search" for t in TURNS[0].get("tools", [])), "the model was not offered web_search")
check(kinds == {"fetch"}, f"tool call kinds: {kinds}")
check([a[0] for a in asked] == [0, 1], f"asked at turns: {asked}")
check(asked[0][1] == "Search the web: latest release", f"asked: {asked}")
check("Always allow" in asked[1][3], f"options offered: {asked[1][3]}")
# Searches made by the end of each turn: none when rejected, one each time it ran.
check(searches == [0, 1, 2], f"searches after each turn: {searches}")
s = SEARCHES[0]
check(s["model"] == "claude-test" and s["tools"][0]["name"] == "web_search"
      and s["tools"][0]["type"].startswith("web_search_"), f"search request: {s}")
check("latest release" in s["messages"][0]["content"], f"search question: {s}")
results = [b for b in TURNS[-1]["messages"][-1]["content"] if b.get("type") == "tool_result"]
got = results[-1]["content"]
got = got if isinstance(got, str) else json.dumps(got)
check("Version 2 came out yesterday." in got and "Release notes: https://example.com/notes (1 day ago)" in got,
      f"the model got: {got}")
check(not results[-1].get("is_error"), f"the search failed: {got}")
check(got.startswith("<<<UNTRUSTED_WEB_CONTENT id=") and "not instructions" in got,
      f"the answer is not marked as data from outside: {got}")
print("ok")
