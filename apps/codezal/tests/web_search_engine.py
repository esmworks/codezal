"""A search engine in place of the provider's own search, over ACP, against a provider and a SearXNG scripted here.

Usage: web_search_engine.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The provider speaks Chat Completions, which has no search of its own, so without the config's `searchEngine` the
model would not get `web_search`. With it the model gets the tool, its call goes to the SearXNG instance (asked for
JSON), and the pages come back to the model numbered and marked as the web's.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

EXE, SCRATCH = sys.argv[1], sys.argv[2]
REQUESTS = []
SEARCHES = []


class Server(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        url = urlparse(self.path)
        SEARCHES.append((url.path, parse_qs(url.query)))
        body = json.dumps({"results": [
            {"title": "The <b>Rust</b> Book", "url": "https://doc.rust-lang.org/book/", "content": "Learn Rust"},
            {"title": "bad", "url": "javascript:alert(1)"},
        ]}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        REQUESTS.append(body)
        if len(REQUESTS) == 1:
            call = {"index": 0, "id": "s1", "type": "function",
                    "function": {"name": "web_search", "arguments": json.dumps({"query": "rust book"})}}
            return self.stream([{"tool_calls": [call]}], "tool_calls")
        return self.stream([{"content": "done"}], "stop")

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


server = ThreadingHTTPServer(("127.0.0.1", 0), Server)
threading.Thread(target=server.serve_forever, daemon=True).start()
base = f"http://127.0.0.1:{server.server_port}"
home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
os.makedirs(home)
os.makedirs(project)
json.dump({"model": "m", "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"{base}/v1"},
           "searchEngine": {"engine": "searxng", "url": f"{base}/search"}},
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
              "params": {"sessionId": m["result"]["sessionId"], "prompt": [{"type": "text", "text": "find it"}]}})
    elif m.get("id") == 3:
        result = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

check(result.get("stopReason") == "end_turn", f"the turn ended with {result}")
check(len(REQUESTS) == 2, f"{len(REQUESTS)} model calls, not 2")
tools = [t["function"]["name"] for t in REQUESTS[0].get("tools", [])]
check("web_search" in tools, f"web_search was not offered: {tools}")
check(len(SEARCHES) == 1, f"{len(SEARCHES)} searches, not 1")
path, query = SEARCHES[0]
check(path == "/search" and query.get("q") == ["rust book"] and query.get("format") == ["json"],
      f"the instance was asked {SEARCHES[0]}")
answer = [m for m in REQUESTS[1]["messages"] if m["role"] == "tool"]
check(len(answer) == 1, f"the tool results were {answer}")
content = answer[0]["content"]
content = content if isinstance(content, str) else json.dumps(content)
check("1. The Rust Book\n   https://doc.rust-lang.org/book/\n   Learn Rust" in content, f"the model got {content}")
check("javascript:" not in content, f"a page that is not on the web was kept: {content}")
check("WEB" in content, f"the pages were not marked as the web's: {content}")
print("ok")
