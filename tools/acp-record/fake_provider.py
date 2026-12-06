"""Scripted OpenAI-compatible Chat Completions server for recording ACP agents.

The reply depends on the last user message:
  contains "hello"   -> short streamed text
  contains "shell"   -> one shell tool call, then a closing text after the tool result
                        ("sleeper" too: the command sleeps for minutes; "background" too: it runs in the
                        background, prints a line and sleeps)
  contains "slow"    -> long text streamed slowly (for cancel / steering)
  contains "fail401" -> HTTP 401
Requests without tools (title generation and the like) get a short title.
Every request body is appended to requests.jsonl next to this file.
"""

import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

LOG = Path(__file__).with_name("requests.jsonl")
SHELL_TOOL_NAMES = ("bash", "shell", "run_command")


def text_of(message):
    content = message.get("content")
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return " ".join(p.get("text", "") for p in content if isinstance(p, dict))
    return ""


def chunk(delta, finish=None):
    return {
        "id": "chatcmpl-fake",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "fake-model",
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
    }


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_sse(self, events, delay=0.02):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()
        try:
            for event in events:
                self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())
                self.wfile.flush()
                time.sleep(delay)
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass  # the client cancelled

    def text_events(self, words):
        events = [chunk({"role": "assistant", "content": ""})]
        events += [chunk({"content": w}) for w in words]
        events.append(chunk({}, "stop"))
        events.append({**chunk({}), "choices": [], "usage": {"prompt_tokens": 10, "completion_tokens": len(words), "total_tokens": 10 + len(words)}})
        return events

    def do_GET(self):
        if self.path.split("?")[0] == "/zen/go/v1/usage":
            # A plan report shaped as OpenCode Go writes one, for the limit cards.
            body = json.dumps({"usage": {
                "rolling": {"status": "ok", "percent": 0, "resetsAt": None},
                "weekly": {"status": "ok", "percent": 55, "resetsAt": None},
                "monthly": {"status": "rate-limited", "percent": 97, "resetsAt": 1798761600},
            }}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path.rstrip("/").endswith("/models"):
            body = json.dumps({"object": "list", "data": [{"id": "fake-model", "object": "model"}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_error(404)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        body = json.loads(self.rfile.read(length) or b"{}")
        with LOG.open("a") as f:
            f.write(json.dumps({"path": self.path, "body": body}) + "\n")

        messages = body.get("messages", [])
        tools = body.get("tools") or []
        last = messages[-1] if messages else {}
        users = [m for m in messages if m.get("role") == "user"]
        user_text = text_of(users[-1]).lower() if users else ""

        if not tools:
            self.send_sse(self.text_events(["Fixture", " session"]))
            return
        if "fail401" in user_text:
            err = json.dumps({"error": {"message": "Invalid API key", "type": "invalid_request_error", "code": "invalid_api_key"}}).encode()
            self.send_response(401)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(err)))
            self.end_headers()
            self.wfile.write(err)
            return
        if last.get("role") == "tool":
            self.send_sse(self.text_events(["The", " command", " printed", " its", " output.", " Done."]))
            return
        if "two files" in user_text:
            # Two reads in one response, so the TUI puts them on one line and folds the finished turn.
            calls = [("call_fake_a", "a.txt"), ("call_fake_b", "b.txt")]
            events = [chunk({"role": "assistant"})]
            for i, (cid, path) in enumerate(calls):
                events.append(chunk({"tool_calls": [{"index": i, "id": cid, "type": "function", "function": {"name": "read", "arguments": json.dumps({"path": path})}}]}))
            events.append(chunk({}, "tool_calls"))
            self.send_sse(events)
            return
        if "shell" in user_text:
            # "sleeper" asks for a long command, used to check that killing the agent kills the command too
            command = "sleep 307 && echo orphan-check" if "sleeper" in user_text else "echo codezal-fixture"
            names = [t.get("function", {}).get("name") for t in tools]
            name = next((n for n in SHELL_TOOL_NAMES if n in names), None)
            if name is None:
                self.send_sse(self.text_events(["No", " shell", " tool."]))
                return
            call = {"command": command, "description": "Print a marker line"}
            if "background" in user_text:
                # The marker is printed in two parts, so the command's own text does not contain it.
                call = {"command": "printf 'bg-%s\\n' fixture-out; sleep 30", "run_in_background": True}
            args = json.dumps(call)
            events = [
                chunk({"role": "assistant", "content": "Running it."}),
                chunk({"tool_calls": [{"index": 0, "id": "call_fake_1", "type": "function", "function": {"name": name, "arguments": ""}}]}),
                chunk({"tool_calls": [{"index": 0, "function": {"arguments": args}}]}),
                chunk({}, "tool_calls"),
            ]
            self.send_sse(events)
            return
        if "slow" in user_text:
            words = [f" word{i}" for i in range(60)]
            self.send_sse(self.text_events(words), delay=0.25)
            return
        self.send_sse(self.text_events(["Hello", " from", " the", " fake", " model."]))


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 0
    server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    print(server.server_address[1], flush=True)
    server.serve_forever()
