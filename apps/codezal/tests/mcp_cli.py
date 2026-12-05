"""`codezal mcp add/list/remove/login/logout`, and a session using the sign-in, against servers scripted here.

Usage: mcp_cli.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

One local HTTP server plays an MCP server that wants a sign-in and its OAuth authorization server: metadata,
registration, the authorization page (which agrees at once and sends the browser back), and tokens. The browser is
a stand-in `open`/`xdg-open` on PATH that follows the address. The first token runs out at once, so the session
has to renew it; the MCP server takes only the renewed one.
"""

import base64
import hashlib
import json
import os
import stat
import subprocess
import sys
import threading
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
STATE = {"challenge": None, "resource": [], "registered": None}


class Http(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def reply(self, status, body=None, headers=()):
        data = json.dumps(body).encode() if body is not None else b""
        self.send_response(status)
        for k, v in headers:
            self.send_header(k, v)
        if body is not None:
            self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        base = f"http://127.0.0.1:{self.server.server_port}"
        u = urllib.parse.urlparse(self.path)
        if u.path == "/.well-known/oauth-protected-resource/mcp":
            return self.reply(200, {"resource": base + "/mcp", "authorization_servers": [base + "/auth"],
                                    "scopes_supported": ["tools"]})
        if u.path == "/.well-known/oauth-authorization-server/auth":
            return self.reply(200, {"issuer": base + "/auth", "authorization_endpoint": base + "/auth/authorize",
                                    "token_endpoint": base + "/auth/token",
                                    "registration_endpoint": base + "/auth/register",
                                    "code_challenge_methods_supported": ["S256"]})
        if u.path == "/auth/authorize":
            q = dict(urllib.parse.parse_qsl(u.query))
            ok = (q.get("client_id") == "cid-1" and q.get("code_challenge_method") == "S256"
                  and q.get("response_type") == "code" and q.get("scope") == "tools")
            STATE["challenge"] = q.get("code_challenge")
            STATE["resource"].append(q.get("resource"))
            target = q["redirect_uri"] + "?" + urllib.parse.urlencode(
                {"code": "code-1", "state": q["state"]} if ok else {"error": "access_denied", "state": q["state"]})
            return self.reply(302, None, [("location", target)])
        self.reply(404)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        u = urllib.parse.urlparse(self.path)
        if u.path == "/auth/register":
            STATE["registered"] = json.loads(body)
            return self.reply(201, {"client_id": "cid-1"})
        if u.path == "/auth/token":
            f = dict(urllib.parse.parse_qsl(body.decode()))
            STATE["resource"].append(f.get("resource"))
            if f.get("grant_type") == "authorization_code":
                digest = base64.urlsafe_b64encode(hashlib.sha256(f["code_verifier"].encode()).digest())
                if f.get("code") != "code-1" or digest.rstrip(b"=").decode() != STATE["challenge"]:
                    return self.reply(400, {"error": "invalid_grant"})
                return self.reply(200, {"access_token": "tok-1", "refresh_token": "ref-1", "expires_in": 1,
                                        "token_type": "Bearer"})
            if f.get("grant_type") == "refresh_token" and f.get("refresh_token") == "ref-1":
                return self.reply(200, {"access_token": "tok-2", "expires_in": 3600, "token_type": "Bearer"})
            return self.reply(400, {"error": "invalid_grant"})
        if u.path == "/mcp":
            if self.headers.get("authorization") != "Bearer tok-2":
                base = f"http://127.0.0.1:{self.server.server_port}"
                return self.reply(401, {"error": "unauthorized"}, [(
                    "www-authenticate",
                    f'Bearer resource_metadata="{base}/.well-known/oauth-protected-resource/mcp"')])
            m = json.loads(body)
            if "id" not in m:
                return self.reply(202)
            if m["method"] == "initialize":
                r = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                     "serverInfo": {"name": "secure", "version": "1"}}
            elif m["method"] == "tools/list":
                r = {"tools": [{"name": "whoami", "inputSchema": {"type": "object"}}]}
            else:
                r = {}
            return self.reply(200, {"jsonrpc": "2.0", "id": m["id"], "result": r})
        self.reply(404)


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        sys.exit(1)


http = ThreadingHTTPServer(("127.0.0.1", 0), Http)
threading.Thread(target=http.serve_forever, daemon=True).start()
base = f"http://127.0.0.1:{http.server_port}"
codezal_home = os.path.join(SCRATCH, "codezal")
user_home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
bin_dir = os.path.join(SCRATCH, "bin")
for d in (codezal_home, user_home, project, os.path.join(project, ".git"), bin_dir):
    os.makedirs(d)
# The browser: follows the address, and the redirect to codezal's callback.
for opener in ("open", "xdg-open"):
    path = os.path.join(bin_dir, opener)
    with open(path, "w") as f:
        f.write(f"#!/bin/sh\necho \"$1\" >> '{os.path.join(SCRATCH, 'opened')}'\n"
                f"exec '{sys.executable}' -c 'import sys, urllib.request; "
                f"urllib.request.urlopen(sys.argv[1]).read()' \"$1\" >/dev/null 2>&1 &\n")
    os.chmod(path, os.stat(path).st_mode | stat.S_IEXEC)
config = {"model": "m", "defaultMode": "full-access",
          "provider": {"id": "fake", "apiType": "openai", "baseUrl": "http://127.0.0.1:9/v1"},
          "mcpServers": {"docs": {"url": "https://docs.example/mcp"}}}
config_text = json.dumps(config, indent=2)
with open(os.path.join(codezal_home, "config.json"), "w") as f:
    f.write(config_text)
with open(os.path.join(project, ".mcp.json"), "w") as f:
    json.dump({"mcpServers": {"db": {"command": "db-mcp", "args": ["--ro"]}}}, f)
env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home, PATH=bin_dir + os.pathsep + os.environ["PATH"])


def cli(*args, ok=True):
    r = subprocess.run([EXE, "mcp", *args], capture_output=True, text=True, env=env, cwd=project, timeout=60)
    check((r.returncode == 0) == ok, f"mcp {args}: {r.returncode}\n{r.stdout}\n{r.stderr}")
    return r.stdout + r.stderr


cli("add", "kb", "--env", "KB_TOKEN=secret-value", "--", "kb-mcp", "--ro")
out = cli("add", "kb", "--", "other", ok=False)
check("--force" in out, out)
out = cli("add", "docs", "--url", "https://other/mcp", ok=False)
check("change it there" in out, out)
out = cli("add", "x", ok=False)
check("after `--`" in out, out)
cli("add", "secure", "--url", base + "/mcp")
check(open(os.path.join(codezal_home, "config.json")).read() == config_text, "config.json was changed")

out = cli("list")
check("kb  kb-mcp --ro" in out and "sets KB_TOKEN (values not shown)" in out, out)
check("secret-value" not in out, out)
check("docs  https://docs.example/mcp" in out, out)
check("db  db-mcp --ro" in out and "not allowed yet" in out, out)

out = cli("login", "kb", ok=False)
check("is a program" in out, out)
out = cli("login", "secure")
check("Signed in to `secure`" in out, out)
opened = open(os.path.join(SCRATCH, "opened")).read().split()
check(len(opened) == 1 and opened[0].startswith(base + "/auth/authorize?"), f"opened {opened}")
check(STATE["registered"]["redirect_uris"][0].startswith("http://127.0.0.1:"), STATE["registered"])
check(STATE["resource"] == [base + "/mcp", base + "/mcp"], STATE["resource"])
auth_file = os.path.join(codezal_home, "mcp-auth.json")
check(oct(os.stat(auth_file).st_mode & 0o777) == "0o600", oct(os.stat(auth_file).st_mode))
check("(signed in)" in cli("list"), "list does not show the sign-in")
check("tok-1" not in cli("list"), "list shows the token")

# A session: the first token has run out, so it is renewed, and the server's tool is there.
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()
agent.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                              "params": {"protocolVersion": 1}}) + "\n")
agent.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 2, "method": "session/new",
                              "params": {"cwd": project, "mcpServers": []}}) + "\n")
agent.stdin.flush()
result = None
for line in agent.stdout:
    m = json.loads(line)
    if m.get("id") == 2:
        result = m.get("result")
        break
timer.cancel()
agent.terminate()
agent.wait()
check(result is not None, "session/new failed")
problems = result.get("_meta", {}).get("codezal", {}).get("mcpProblems", [])
check(not any("`secure`" in p for p in problems), f"problems {problems}")
check(any("`docs`" in p for p in problems), f"problems {problems}")
kept = json.load(open(auth_file))["secure"]
check(kept["accessToken"] == "tok-2" and kept["refreshToken"] == "ref-1", "the renewed token was not kept")

out = cli("logout", "secure")
check("Signed out" in out, out)
check("secure" not in json.load(open(auth_file)), "the sign-in was not forgotten")
cli("remove", "kb")
out = cli("remove", "docs", ok=False)
check("removed there" in out, out)
check("kb-mcp" not in cli("list"), "kb is still listed")
print("ok")
