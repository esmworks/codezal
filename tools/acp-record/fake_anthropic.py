"""Scripted Anthropic Messages API server for recording ACP agents.

Replies follow the same keywords as fake_provider.py, looked up in the text of the last user turn:
  "hello" -> short text, "shell" -> one shell tool call then a closing text (the command writes a file: read-only
  commands such as a bare `echo` are approved without asking, so they would never show the permission flow), "slow" -> long slow text,
  "fail401" -> HTTP 401. Requests without tools (titles, classifiers) get a short text.
Request bodies are appended to anthropic-requests.jsonl; of the headers only whether the API key is the test key
is kept, so no real credential is ever written down.
"""

import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

LOG = Path(__file__).with_name("anthropic-requests.jsonl")
TEST_KEY = "test-key"
SHELL_TOOL_NAMES = ("Bash", "bash", "shell")


def user_text(message):
    content = message.get("content")
    if isinstance(content, str):
        return content
    return " ".join(b.get("text", "") for b in content or [] if isinstance(b, dict) and b.get("type") == "text")


def has_tool_result(message):
    content = message.get("content")
    return isinstance(content, list) and any(isinstance(b, dict) and b.get("type") == "tool_result" for b in content)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def json_reply(self, status, obj):
        body = json.dumps(obj).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.split("?")[0].rstrip("/").endswith("/models"):
            self.json_reply(200, {"data": [{"type": "model", "id": "claude-fake", "display_name": "Claude Fake",
                                            "created_at": "2026-01-01T00:00:00Z"}],
                                  "has_more": False, "first_id": "claude-fake", "last_id": "claude-fake"})
            return
        self.json_reply(404, {"type": "error", "error": {"type": "not_found_error", "message": "not found"}})

    def do_HEAD(self):
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        body = json.loads(self.rfile.read(length) or b"{}")
        key = self.headers.get("x-api-key") or (self.headers.get("authorization") or "").removeprefix("Bearer ")
        with LOG.open("a") as f:
            f.write(json.dumps({"path": self.path, "test_key": key == TEST_KEY, "body": body}) + "\n")

        if "count_tokens" in self.path:
            self.json_reply(200, {"input_tokens": 10})
            return
        if not self.path.split("?")[0].endswith("/messages"):
            self.json_reply(404, {"type": "error", "error": {"type": "not_found_error", "message": "not found"}})
            return

        messages = body.get("messages", [])
        tools = body.get("tools") or []
        last = messages[-1] if messages else {}
        # A resumed conversation can put the new prompt in the same user message as an earlier tool result, so the
        # prompt's own text decides first; a message holding only tool results asks for the closing text.
        text = user_text(last).lower() if last.get("role") == "user" else ""
        only_tool_result = has_tool_result(last) and not any(k in text for k in ("hello", "shell", "slow", "fail401"))

        if not tools:
            self.reply(body, [("text", "Fixture session")])
        elif "fail401" in text:
            self.json_reply(401, {"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}})
        elif only_tool_result:
            self.reply(body, [("text", "The command printed its output. Done.")], words=True)
        elif "shell" in text:
            names = [t.get("name") for t in tools]
            name = next((n for n in SHELL_TOOL_NAMES if n in names), None)
            if name is None:
                self.reply(body, [("text", "No shell tool.")])
            else:
                self.reply(body, [("text", "Running it."),
                                  ("tool_use", name, {"command": "touch marker.txt && echo codezal-fixture", "description": "Create a marker file"})])
        elif "slow" in text:
            self.reply(body, [("text", "".join(f" word{i}" for i in range(60)))], words=True, delay=0.25)
        else:
            self.reply(body, [("text", "Hello from the fake model.")], words=True)

    def reply(self, body, blocks, words=False, delay=0.02):
        stop = "tool_use" if any(b[0] == "tool_use" for b in blocks) else "end_turn"
        if not body.get("stream"):
            content = [{"type": "text", "text": b[1]} if b[0] == "text"
                       else {"type": "tool_use", "id": "toolu_fake_1", "name": b[1], "input": b[2]} for b in blocks]
            self.json_reply(200, {"id": "msg_fake", "type": "message", "role": "assistant", "model": body.get("model", "claude-fake"),
                                  "content": content, "stop_reason": stop, "stop_sequence": None,
                                  "usage": {"input_tokens": 10, "output_tokens": 5}})
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True

        def ev(kind, data):
            self.wfile.write(f"event: {kind}\ndata: {json.dumps(data)}\n\n".encode())
            self.wfile.flush()
            time.sleep(delay)

        try:
            ev("message_start", {"type": "message_start", "message": {
                "id": "msg_fake", "type": "message", "role": "assistant", "model": body.get("model", "claude-fake"),
                "content": [], "stop_reason": None, "stop_sequence": None,
                "usage": {"input_tokens": 10, "output_tokens": 1}}})
            for i, b in enumerate(blocks):
                if b[0] == "text":
                    ev("content_block_start", {"type": "content_block_start", "index": i, "content_block": {"type": "text", "text": ""}})
                    pieces = [p for p in b[1].replace(" ", "\0 ").split("\0") if p] if words else [b[1]]
                    for p in pieces:
                        ev("content_block_delta", {"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": p}})
                else:
                    ev("content_block_start", {"type": "content_block_start", "index": i, "content_block": {
                        "type": "tool_use", "id": "toolu_fake_1", "name": b[1], "input": {}}})
                    ev("content_block_delta", {"type": "content_block_delta", "index": i, "delta": {
                        "type": "input_json_delta", "partial_json": json.dumps(b[2])}})
                ev("content_block_stop", {"type": "content_block_stop", "index": i})
            ev("message_delta", {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None},
                                 "usage": {"output_tokens": 5}})
            ev("message_stop", {"type": "message_stop"})
        except (BrokenPipeError, ConnectionResetError):
            pass  # the client cancelled


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 0
    server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    print(server.server_address[1], flush=True)
    server.serve_forever()
