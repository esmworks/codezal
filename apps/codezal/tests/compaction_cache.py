"""A summary read from the conversation's cache, over ACP, against a provider speaking Anthropic's API scripted here.

Usage: compaction_cache.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

With a small context window, a large file read in the middle of a turn makes the next call compact first. On a
provider that caches the marked prompt, the summary is asked at the end of the conversation as the turn sent it:
the same system prompt and tools, the history the last call sent unchanged, and the instruction as the last
message, so the provider reads all but the instruction from its cache. The turn then goes on from the notes. When
the answer to that is not notes (here the model answering the user), the summary is asked again the transcript's way;
and with no cache known to be there, as for `/compact` between turns, the transcript's way is taken at once.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
REQUESTS = []
LOCK = threading.Lock()
INSTRUCTION = "Stop the task here."


def text(content):
    if isinstance(content, str):
        return content
    return " ".join(p.get("text", "") for p in content if isinstance(p, dict))


def kind(body):
    system = text(body.get("system", []))
    if "working notes for the assistant" in system:
        return "transcript"
    if INSTRUCTION in text(body["messages"][-1]["content"]):
        return "cached"
    return "turn"


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        k = kind(body)
        with LOCK:
            REQUESTS.append({"kind": k, "body": body})
            cached = sum(1 for r in REQUESTS if r["kind"] == "cached")
        if k == "transcript":
            return self.reply([("text", "## Task\n- notes from the transcript")], "end_turn")
        if k == "cached":
            if cached == 1:
                return self.reply([("text", "Done.")], "end_turn")
            return self.reply([("text", "## Task\n- notes from the cache")], "end_turn")
        last = body["messages"][-1]
        if isinstance(last["content"], list) and any(p.get("type") == "tool_result" for p in last["content"]):
            return self.reply([("text", "read done")], "end_turn")
        return self.reply([("tool", "read", {"path": "big.txt"})], "tool_use")

    def reply(self, blocks, stop):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()

        def event(v):
            self.wfile.write(f"event: {v['type']}\ndata: {json.dumps(v)}\n\n".encode())

        event({"type": "message_start", "message": {"usage": {"input_tokens": 100, "output_tokens": 0,
                                                              "cache_creation_input_tokens": 50,
                                                              "cache_read_input_tokens": 50}}})
        for i, b in enumerate(blocks):
            if b[0] == "text":
                event({"type": "content_block_start", "index": i, "content_block": {"type": "text", "text": ""}})
                event({"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": b[1]}})
            else:
                event({"type": "content_block_start", "index": i,
                       "content_block": {"type": "tool_use", "id": f"t{len(REQUESTS)}", "name": b[1], "input": {}}})
                event({"type": "content_block_delta", "index": i,
                       "delta": {"type": "input_json_delta", "partial_json": json.dumps(b[2])}})
            event({"type": "content_block_stop", "index": i})
        event({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": {"output_tokens": 10}})
        event({"type": "message_stop"})


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        print(json.dumps([{"kind": r["kind"], "messages": len(r["body"]["messages"])} for r in REQUESTS])[:3000])
        sys.exit(1)


def strip(v):
    """A request's part without its cache marks, which move to the last block of each request."""
    if isinstance(v, dict):
        return {k: strip(x) for k, x in v.items() if k != "cache_control"}
    if isinstance(v, list):
        return [strip(x) for x in v]
    return v


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
os.makedirs(home)
os.makedirs(project)
# About 3000 tokens, well over the 2000 from which a 4000-token window compacts.
open(os.path.join(project, "big.txt"), "w").write("line of the big file\n" * 600)
json.dump({"model": "claude-test", "defaultMode": "full-access", "contextWindow": 4000, "maxOutputTokens": 1000,
           "thinking": "high",
           "compaction": {"keepRecentTokens": 300},
           "provider": {"id": "fake", "apiType": "anthropic", "baseUrl": f"http://127.0.0.1:{server.server_port}"}},
          open(os.path.join(home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=home, HOME=SCRATCH)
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
results = {}
for line in agent.stdout:
    m = json.loads(line)
    if m.get("method"):
        continue
    if m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        prompt(3, "read the big file")
    elif m.get("id") == 3:
        results[3] = m.get("result") or m.get("error")
        prompt(4, "read it again")
    elif m.get("id") == 4:
        results[4] = m.get("result") or m.get("error")
        prompt(5, "/compact")
    elif m.get("id") == 5:
        results[5] = m.get("result") or m.get("error")
        break
timer.cancel()
agent.terminate()
agent.wait()

kinds = [r["kind"] for r in REQUESTS]
check(results[3].get("stopReason") == "end_turn", f"the first turn ended with {results[3]}")
check(results[4].get("stopReason") == "end_turn", f"the second turn ended with {results[4]}")
cached = [i for i, k in enumerate(kinds) if k == "cached"]
check(len(cached) == 2, f"requests: {kinds}")

# The first answered the user instead of writing notes: the transcript's way followed it.
check(kinds[cached[0] + 1] == "transcript", f"requests: {kinds}")

# The second: what the call before it sent, unchanged, then what came after it, then the instruction; the turn
# goes on from its notes.
summary = REQUESTS[cached[1]]["body"]
before = REQUESTS[cached[1] - 1]
check(before["kind"] == "turn", f"requests: {kinds}")
before = before["body"]
check(strip(summary["system"]) == strip(before["system"]), "the summary's system prompt is not the turn's")
check(strip(summary.get("tools")) == strip(before.get("tools")), "the summary's tools are not the turn's")
check(before.get("output_config") and summary.get("output_config") == before.get("output_config"),
      f"the summary's reasoning level: {summary.get('output_config')} after {before.get('output_config')}")
check(summary.get("thinking") == before.get("thinking"), "the summary's reasoning is not the turn's")
sent = strip(before["messages"])
check(strip(summary["messages"][:len(sent)]) == sent, "the summary changed what the call before it sent")
check(len(summary["messages"]) > len(sent), "the summary added nothing")
instruction = text(summary["messages"][-1]["content"])
check(instruction.count(INSTRUCTION) == 1 and "## Next steps" in instruction, instruction[:400])
check("read it again" in instruction or "read the big file" in instruction or "newest exchanges" in instruction,
      instruction[:600])
check(summary["messages"][-1]["content"][-1].get("cache_control"), "the instruction carries no cache mark")
after = REQUESTS[cached[1] + 1]
check(after["kind"] == "turn" and "notes from the cache" in text(after["body"]["messages"][0]["content"]),
      f"after the summary: {after['kind']}")

# `/compact` between turns knows of no cache: the transcript's way at once.
check(results[5].get("stopReason") == "end_turn", f"/compact ended with {results[5]}")
check(kinds[-1] == "transcript" and kinds[-2] != "cached", f"requests: {kinds}")
session = open(os.path.join(home, "sessions", sid + ".jsonl")).read()
items = [json.loads(l) for l in session.splitlines() if l.strip()]
notes = [i.get("item", i) for i in items if i.get("type") == "summary" or (i.get("item") or {}).get("type") == "summary"]
check(notes and notes[-1]["text"] == "## Task\n- notes from the transcript", f"summary on disk: {notes}")
print("ok")
