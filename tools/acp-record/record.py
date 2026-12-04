"""Drive an ACP agent over stdio through fixed scenarios and record both directions.

Usage: record.py <out_dir> <scenario> [<scenario> ...]
Each scenario runs in its own agent process. Output: <out_dir>/<scenario>.jsonl, one line per message:
  {"t": ms since start, "dir": "client->agent" | "agent->client", "msg": {...}}
stderr goes to <out_dir>/<scenario>.stderr.txt (not a fixture).
"""

import json
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).parent
STATE = Path(os.environ.get("REC_STATE") or HERE / "state.json")  # session ids shared between scenarios


class Agent:
    def __init__(self, cmd, env, cwd, out, stderr_path, permission="allow"):
        self.t0 = time.monotonic()
        self.out = out.open("w")
        self.proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=stderr_path.open("w"), env=env, cwd=cwd)
        self.next_id = 0
        self.responses = {}
        self.cv = threading.Condition()
        self.updates = queue.Queue()
        self.permission = permission
        threading.Thread(target=self._read, daemon=True).start()

    def _log(self, direction, msg):
        line = {"t": int((time.monotonic() - self.t0) * 1000), "dir": direction, "msg": msg}
        self.out.write(json.dumps(line, ensure_ascii=False) + "\n")
        self.out.flush()

    def _send(self, msg):
        self._log("client->agent", msg)
        self.proc.stdin.write((json.dumps(msg) + "\n").encode())
        self.proc.stdin.flush()

    def _read(self):
        for raw in self.proc.stdout:
            raw = raw.strip()
            if not raw:
                continue
            try:
                msg = json.loads(raw)
            except json.JSONDecodeError:
                self._log("agent->client", {"_non_json": raw.decode(errors="replace")})
                continue
            self._log("agent->client", msg)
            if "method" in msg and "id" in msg:
                self._answer(msg)
            elif "method" in msg:
                self.updates.put(msg)
            else:
                with self.cv:
                    self.responses[msg.get("id")] = msg
                    self.cv.notify_all()
        with self.cv:
            self.cv.notify_all()

    def _answer(self, req):
        method = req["method"]
        if method == "session/request_permission":
            options = req["params"].get("options", [])
            want = "allow_once" if self.permission == "allow" else "reject_once"
            chosen = next((o for o in options if o.get("kind") == want), options[0] if options else None)
            result = {"outcome": {"outcome": "selected", "optionId": chosen["optionId"]}} if chosen else {"outcome": {"outcome": "cancelled"}}
            self._send({"jsonrpc": "2.0", "id": req["id"], "result": result})
        else:
            self._send({"jsonrpc": "2.0", "id": req["id"], "error": {"code": -32601, "message": f"Method not found: {method}"}})

    def request_async(self, method, params):
        self.next_id += 1
        rid = self.next_id
        self._send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        return rid

    def wait(self, rid, timeout=90):
        end = time.monotonic() + timeout
        with self.cv:
            while rid not in self.responses:
                left = end - time.monotonic()
                if left <= 0 or self.proc.poll() is not None:
                    raise TimeoutError(f"no response to id {rid}")
                self.cv.wait(left)
            return self.responses[rid]

    def request(self, method, params, timeout=90):
        return self.wait(self.request_async(method, params), timeout)

    def notify(self, method, params):
        self._send({"jsonrpc": "2.0", "method": method, "params": params})

    def wait_chunks(self, n, timeout=60):
        seen, end = 0, time.monotonic() + timeout
        while seen < n and time.monotonic() < end:
            try:
                msg = self.updates.get(timeout=1)
            except queue.Empty:
                continue
            upd = msg.get("params", {}).get("update", {})
            if upd.get("sessionUpdate") == "agent_message_chunk":
                seen += 1
        return seen

    def close(self):
        try:
            self.proc.stdin.close()
        except Exception:
            pass
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
        self.out.close()


def text(s):
    return [{"type": "text", "text": s}]


def init(a):
    r = a.request("initialize", {
        "protocolVersion": 1,
        "clientCapabilities": {"fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False},
        "clientInfo": {"name": "codezal-recorder", "version": "0.0.0"},
    })
    provider = os.environ.get("REC_PROVIDER")  # JSON params for providers/set, for agents configured over ACP
    if provider:
        a.request("providers/set", json.loads(provider))
    return r


def new_session(a, cwd):
    r = a.request("session/new", {"cwd": cwd, "mcpServers": []})
    sid = r["result"]["sessionId"]
    mode = os.environ.get("REC_MODE")  # some agents start in a mode that never asks for permission
    if mode:
        a.request("session/set_mode", {"sessionId": sid, "modeId": mode})
    return sid


def load_state():
    return json.loads(STATE.read_text()) if STATE.exists() else {}


def save_state(**kw):
    s = load_state()
    s.update(kw)
    STATE.write_text(json.dumps(s))


def scenario(name, a, cwd):
    init(a)
    if name == "basic":
        sid = new_session(a, cwd)
        save_state(basic=sid)
        a.request("session/prompt", {"sessionId": sid, "prompt": text("hello")})
        a.request("session/prompt", {"sessionId": sid, "prompt": text("run the shell command please")})
    elif name == "permission-reject":
        sid = new_session(a, cwd)
        a.request("session/prompt", {"sessionId": sid, "prompt": text("run the shell command please")})
    elif name == "cancel":
        sid = new_session(a, cwd)
        rid = a.request_async("session/prompt", {"sessionId": sid, "prompt": text("slow answer please")})
        a.wait_chunks(4)
        a.notify("session/cancel", {"sessionId": sid})
        a.wait(rid)
        a.request("session/prompt", {"sessionId": sid, "prompt": text("hello again")})
    elif name == "steering":
        sid = new_session(a, cwd)
        rid = a.request_async("session/prompt", {"sessionId": sid, "prompt": text("slow answer please")})
        a.wait_chunks(4)
        sr = a.request_async("_session/steering", {"sessionId": sid, "prompt": text("hello, also mention steer-marker")})
        a.wait(rid, timeout=120)
        a.wait(sr, timeout=120)
    elif name == "provider-401":
        sid = new_session(a, cwd)
        a.request("session/prompt", {"sessionId": sid, "prompt": text("fail401 now")}, timeout=480)  # some agents retry a 401 with backoff
    elif name == "load":
        sid = load_state()["basic"]
        a.request("session/list", {"cwd": cwd})
        a.request("session/load", {"sessionId": sid, "cwd": cwd, "mcpServers": []})
        a.request("session/prompt", {"sessionId": sid, "prompt": text("hello after load")})
    elif name == "resume":
        sid = load_state()["basic"]
        a.request("session/resume", {"sessionId": sid, "cwd": cwd, "mcpServers": []})
        a.request("session/prompt", {"sessionId": sid, "prompt": text("hello after resume")})
        a.request("session/close", {"sessionId": sid})
    else:
        raise SystemExit(f"unknown scenario {name}")
    time.sleep(0.5)  # let trailing notifications arrive


def main():
    out_dir = Path(sys.argv[1])
    out_dir.mkdir(parents=True, exist_ok=True)
    cwd = os.environ["REC_WORKDIR"]
    cmd = os.environ.get("REC_AGENT", "opencode acp").split()
    for name in sys.argv[2:]:
        permission = "reject" if name == "permission-reject" else "allow"
        a = Agent(cmd, dict(os.environ), cwd, out_dir / f"{name}.jsonl", out_dir / f"{name}.stderr.txt", permission)
        try:
            scenario(name, a, cwd)
            print(f"{name}: ok")
        except Exception as e:
            print(f"{name}: FAILED {e!r}")
        finally:
            a.close()


if __name__ == "__main__":
    main()
