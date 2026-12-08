"""What a session costs, over ACP, against a provider scripted here.

Usage: cost.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The model's price is set in config.json. Every model call reports the same tokens, part of them read from the
cache, so each costs the same. The first turn is one call; the second has the model start a subagent, whose call
counts for the parent too. After the agent is started again, loading the session reports the same total. A model
with no known price reports no cost. The usage ledger keeps every call, the unpriced ones counted apart.
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
# Per million tokens.
PRICE = {"input": 3, "output": 15, "cacheRead": 0.3}
USAGE = {"prompt_tokens": 1000, "completion_tokens": 100, "prompt_tokens_details": {"cached_tokens": 400}}
CALL = (600 * 3 + 400 * 0.3 + 100 * 15) / 1e6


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
        child = msgs[0]["role"] == "system" and "working as a subagent" in text(msgs[0])
        last = text(msgs[-1])
        if child or msgs[-1]["role"] == "tool" or last != "DELEGATE":
            return self.stream([{"content": "done"}], "stop")
        call = {"index": 0, "id": "c1", "type": "function",
                "function": {"name": "subagent", "arguments": json.dumps({"description": "look", "prompt": "look"})}}
        return self.stream([{"tool_calls": [call]}], "tool_calls")

    def stream(self, deltas, finish):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for d in deltas:
            chunk = {"choices": [{"index": 0, "delta": d, "finish_reason": None}]}
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        end = {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}], "usage": USAGE}
        self.wfile.write(b"data: " + json.dumps(end).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")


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
json.dump({"model": "m", "models": ["m", "unpriced"], "defaultMode": "full-access",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"},
           "prices": {"fake::m": PRICE}},
          open(os.path.join(codezal_home, "config.json"), "w"))
env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)


class Agent:
    def __init__(self):
        self.p = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, text=True, bufsize=1, env=env)
        self.timer = threading.Timer(60, self.p.kill)
        self.timer.daemon = True
        self.timer.start()
        self.next_id = 1
        self.request("initialize", {"protocolVersion": 1})

    def request(self, method, params):
        """Sends a request and returns its result, with the cost of every usage_update that came before it."""
        rid = self.next_id
        self.next_id += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        costs = []
        for line in self.p.stdout:
            m = json.loads(line)
            if m.get("method") == "session/update":
                u = m["params"]["update"]
                if u.get("sessionUpdate") == "usage_update":
                    costs.append(u.get("cost"))
            elif m.get("method"):
                continue
            elif m.get("id") == rid:
                check("result" in m, f"{method} failed: {m}")
                return m["result"], costs
        check(False, f"the agent stopped before answering {method}")

    def close(self):
        self.timer.cancel()
        self.p.terminate()
        self.p.wait()


def amount(cost):
    check(cost is not None and cost["currency"] == "USD", f"cost: {cost}")
    return cost["amount"]


def near(a, b):
    return abs(a - b) < 1e-9


agent = Agent()
r, _ = agent.request("session/new", {"cwd": project, "mcpServers": []})
sid = r["sessionId"]
prompt = lambda t: agent.request("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": t}]})

_, costs = prompt("hello")
check(len(costs) == 1 and near(amount(costs[0]), CALL), f"first turn: {costs}, one call is {CALL}")

# The parent's call, the subagent's, then the parent's again: the subagent's is added once the parent hears back.
_, costs = prompt("DELEGATE")
check(len(costs) == 2, f"second turn's updates: {costs}")
check(near(amount(costs[0]), 2 * CALL), f"after the parent's first call: {costs[0]}")
check(near(amount(costs[1]), 4 * CALL), f"after the subagent and the parent's last call: {costs[1]}")
agent.close()

# Started again: loading the session reports the total it had.
agent = Agent()
_, costs = agent.request("session/load", {"sessionId": sid, "cwd": project, "mcpServers": []})
check(len(costs) == 1 and near(amount(costs[0]), 4 * CALL), f"after loading: {costs}")

# A model with no price adds nothing; the total stays as it was.
agent.request("session/set_config_option", {"sessionId": sid, "configId": "model", "value": "fake::unpriced"})
_, costs = prompt("hello again")
check(len(costs) == 1 and near(amount(costs[0]), 4 * CALL), f"an unpriced model: {costs}")
agent.close()

# A new session costs nothing yet, and says nothing about cost.
agent = Agent()
r, _ = agent.request("session/new", {"cwd": project, "mcpServers": []})
sid = r["sessionId"]
agent.request("session/set_config_option", {"sessionId": sid, "configId": "model", "value": "fake::unpriced"})
_, costs = prompt("hello")
check(costs == [None], f"an unpriced session: {costs}")

# The ledger has every call, the subagent's and the unpriced ones too, summed for today and by model.
usage, _ = agent.request("_codezal/usage", {"days": 7})
today = usage["today"]
check(today["calls"] == 6 and today["unpriced"] == 2, f"today's calls: {today}")
check(near(today["usd"], 4 * CALL) and near(usage["month"]["usd"], 4 * CALL), f"today's cost: {today}")
check(len(usage["days"]) == 7 and usage["days"][-1]["sum"] == today, f"the days: {usage['days']}")
models = {m["model"]: m["sum"]["calls"] for m in usage["models"]}
check(models == {"m": 4, "unpriced": 2}, f"by model: {usage['models']}")
agent.close()
print("ok")
