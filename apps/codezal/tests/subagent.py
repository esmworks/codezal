"""Subagents over ACP, against a provider scripted here.

Usage: subagent.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The parent asks for two subagents in one response (an `explore` one that lists files and a `general` one that
runs a command needing permission), then continues the second with its session_id, then starts one that runs a
long command and is cancelled.
"""

import json
import os
import re
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

EXE, SCRATCH = sys.argv[1], sys.argv[2]
REQUESTS = []
LOCK = threading.Lock()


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
        child = "working as a subagent" in system
        users = [text(m) for m in msgs if m["role"] == "user"]
        last_is_tool = msgs[-1]["role"] == "tool"
        with LOCK:
            REQUESTS.append({
                "t": time.time(),
                "child": child,
                "first": users[0],
                "users": users,
                "tools": [t["function"]["name"] for t in body.get("tools", [])],
                "results": [text(m) for m in msgs if m["role"] == "tool"],
                "limit_said": "at most 3 model calls" in system,
                "effort": body.get("reasoning_effort"),
            })
        if not child:
            last = users[-1]
            if last_is_tool:
                return self.stream([{"content": "parent done"}], "stop")
            if last.startswith("CONTINUE_EXPLORE "):
                # No agent named: a continued subagent keeps the one it was started as.
                return self.calls([call("p5", "subagent", {"session_id": last.split()[1], "description": "more", "prompt": "EXPLORE more"})])
            if last.startswith("CONTINUE "):
                return self.calls([call("p3", "subagent", {"session_id": last.split()[1], "description": "again", "prompt": "GENERAL follow-up"})])
            if last == "STOPS":
                calls = [call(f"p{7 + k}", "subagent", {"description": f"stop {k}", "prompt": "STOPME"}) for k in range(5)]
                for k, c in enumerate(calls):
                    c["index"] = k
                return self.calls(calls)
            if last == "LOOP":
                return self.calls([call("p6", "subagent", {"description": "search on", "prompt": "LOOPCHILD"})])
            if last == "SLOW":
                return self.calls([call("p4", "subagent", {"description": "slow", "prompt": "SLOWCHILD"})])
            explore = call("p1", "subagent", {"agent": "explore", "description": "list files", "prompt": "EXPLORE"})
            general = call("p2", "subagent", {"description": "say hi", "prompt": "GENERAL run echo"})
            general["index"] = 1
            return self.calls([explore, general])
        first = users[0]
        if first == "STOPME":
            time.sleep(30)  # stopped long before this
            return self.stream([{"content": "too late"}], "stop")
        if first == "LOOPCHILD":
            # Searches for ever, unless told to answer.
            if users[-1].startswith("You have reached the last"):
                return self.stream([{"content": "partial answer"}], "stop")
            return self.calls([call(f"l{len(msgs)}", "ls", {})])
        if first == "SLOWCHILD":
            return self.calls([call("z1", "bash", {"command": "sleep 30"})])
        if first == "EXPLORE":
            time.sleep(0.5)  # long enough that the other subagent's requests come in between
            if not last_is_tool:
                return self.calls([call("e1", "ls", {})])
            return self.stream([{"content": "explore answer"}], "stop")
        if not last_is_tool:
            return self.calls([call("g1", "bash", {"command": "echo hi-from-child"})])
        return self.stream([{"content": "general answer: " + text(msgs[-1])[:20]}], "stop")

    def calls(self, calls):
        self.stream([{"tool_calls": calls}], "tool_calls")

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
        print(json.dumps(REQUESTS, indent=1)[:4000])
        sys.exit(1)


server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=server.serve_forever, daemon=True).start()
home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
os.makedirs(home)
os.makedirs(project)
open(os.path.join(project, "a.txt"), "w").write("a\n")
json.dump({"model": "m", "defaultMode": "ask", "subagentMaxIterations": 3,
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1"}},
          open(os.path.join(home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=home)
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


def stop_subagent(k):
    send({"jsonrpc": "2.0", "id": 100 + k, "method": "_codezal/session/stop_subagent",
          "params": {"sessionId": sid, "toolCallId": f"p{7 + k}"}})


child_id = None
explore_id = None
slow_id = None
stops_sent = 0.0
stops_running = set()
permissions = []
updates = []
cancel_sent = 0.0
results = {}
for line in agent.stdout:
    m = json.loads(line)
    method = m.get("method")
    # The agent numbers its own requests, so an id alone does not say which of ours a message answers.
    if method == "session/request_permission":
        permissions.append(m["params"])
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}})
    elif method == "session/update":
        check(m["params"]["sessionId"] == sid, "an update came for another session id")
        u = m["params"]["update"]
        if u.get("sessionUpdate") in ("tool_call", "tool_call_update"):
            updates.append(u)
            # Only while it runs: loading the session replays these calls too.
            if u["toolCallId"] == "p1" and u.get("status") == "completed" and explore_id is None:
                explore_id = re.search(r"session_id: (\S+)", u["rawOutput"]["output"]).group(1)
            if u["toolCallId"] == "p2" and u.get("status") == "completed" and child_id is None:
                child_id = re.search(r"session_id: (\S+)", u["rawOutput"]["output"]).group(1)
            if u["toolCallId"] in ("p7", "p8", "p9", "p10") and u.get("status") == "in_progress":
                stops_running.add(u["toolCallId"])
            if len(stops_running) == 4 and not stops_sent:
                # Each subagent stopped on its own, once the four that take the places have all started: one
                # stopped before it starts ends as never run. The fifth, still waiting for a place, goes first and
                # alone: stopping a running one frees a place, and the fifth would start before its own stop arrived.
                stops_sent = time.time()
                stop_subagent(4)
            if u["toolCallId"] == "p4" and slow_id is None:
                slow_id = ((u.get("_meta") or {}).get("codezal") or {}).get("subagentSessionId")
            if u["toolCallId"] == "p4/z1" and u.get("status") == "in_progress":
                # Its work can be read while it runs, not only once it is done; then it is stopped.
                send({"jsonrpc": "2.0", "id": 11, "method": "_codezal/session/history",
                      "params": {"sessionId": sid, "subagentId": slow_id}})
    elif method:
        continue
    elif m.get("id") == 2:
        check("result" in m, f"session/new failed: {m}")
        sid = m["result"]["sessionId"]
        # How hard the model thinks is set per session, as a client sets the model.
        send({"jsonrpc": "2.0", "id": 20, "method": "session/set_config_option",
              "params": {"sessionId": sid, "configId": "thinking", "value": "low"}})
    elif m.get("id") == 20:
        results[20] = m.get("result") or m.get("error")
        send({"jsonrpc": "2.0", "id": 21, "method": "session/set_config_option",
              "params": {"sessionId": sid, "configId": "thinking", "value": "hihg"}})
    elif m.get("id") == 21:
        results[21] = m
        prompt(3, "do two things")
    elif 100 <= (m.get("id") or 0) < 105:
        results[m["id"]] = m.get("result", m.get("error"))
        if m["id"] == 104:
            for k in range(4):
                stop_subagent(k)
    elif m.get("id") == 11:
        results[11] = m.get("result") or m.get("error")
        cancel_sent = time.time()
        send({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": sid}})
    elif m.get("id") in (3, 4, 5, 7, 8, 9, 10, 12, 13):
        results[m["id"]] = m.get("result") or m.get("error")
        if m["id"] == 3:
            # A subagent's work can be read while the session still holds it...
            send({"jsonrpc": "2.0", "id": 9, "method": "_codezal/session/history",
                  "params": {"sessionId": sid, "subagentId": explore_id}})
        elif m["id"] == 9:
            prompt(4, f"CONTINUE {child_id}")
        elif m["id"] == 4:
            # Loading the session again forgets the subagents it ran; continuing one reads it from disk.
            results["loaded_at"] = time.time()
            send({"jsonrpc": "2.0", "id": 7, "method": "session/load",
                  "params": {"sessionId": sid, "cwd": project, "mcpServers": []}})
        elif m["id"] == 7:
            # ...and from disk once it has forgotten it.
            send({"jsonrpc": "2.0", "id": 10, "method": "_codezal/session/history",
                  "params": {"sessionId": sid, "subagentId": child_id}})
        elif m["id"] == 10:
            prompt(8, f"CONTINUE_EXPLORE {explore_id}")
        elif m["id"] == 8:
            prompt(12, "LOOP")
        elif m["id"] == 12:
            prompt(13, "STOPS")
        elif m["id"] == 13:
            results["stops_took"] = time.time() - stops_sent
            prompt(5, "SLOW")
        else:
            results["cancel_took"] = time.time() - cancel_sent
            send({"jsonrpc": "2.0", "id": 6, "method": "session/list", "params": {}})
    elif m.get("id") == 6:
        results["list"] = m["result"]["sessions"]
        break


def ask(rid, method, params):
    send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
    for line in agent.stdout:
        m = json.loads(line)
        if m.get("id") == rid and "method" not in m:
            return m


# A branch shows the subagents of the conversation it copied, read from disk as the session's own are.
cps = ask(30, "_codezal/session/checkpoints", {"sessionId": sid})["result"]["checkpoints"]
branch = ask(31, "_codezal/session/fork", {"sessionId": sid, "index": cps[-1]["index"]})["result"]["sessionId"]
loaded = ask(32, "session/load", {"sessionId": branch, "cwd": project, "mcpServers": []})
check("result" in loaded, f"the branch did not open: {loaded}")
seen = ask(33, "_codezal/session/history", {"sessionId": branch, "subagentId": explore_id})
check(len(seen.get("result", {}).get("updates", [])) > 0, f"the branch cannot show a copied subagent: {seen}")
timer.cancel()
agent.terminate()
agent.wait()

check(set(results) == {3, 4, 5, 7, 8, 9, 10, 11, 12, 13, 20, 21, "loaded_at", 100, 101, 102, 103, 104, "stops_took", "cancel_took", "list"}, f"not every request was answered: {results}")
# The client is told which calls run subagents and which session each runs in, to read its work by.
named = [(u.get("_meta") or {}).get("codezal", {}) for u in updates if u["toolCallId"] == "p1"]
calls = [u for u in updates if u["toolCallId"] == "p1" and u["sessionUpdate"] == "tool_call"]
check(calls and all(u["_meta"]["codezal"]["subagent"] for u in calls), f"the subagent call is not marked: {calls}")
check(any(n.get("subagentSessionId") == explore_id for n in named), f"the subagent's session is not named: {named}")
kinds = [u["sessionUpdate"] for u in results[9]["updates"]]
check(kinds[0] == "user_message_chunk" and "tool_call" in kinds, f"the explore subagent's work: {kinds}")
users = [u["content"]["text"] for u in results[10]["updates"] if u["sessionUpdate"] == "user_message_chunk"]
check(users == ["GENERAL run echo", "GENERAL follow-up"], f"the general subagent's work read from disk: {users}")
running = [u["content"]["text"] for u in results[11].get("updates", []) if u["sessionUpdate"] == "user_message_chunk"]
check(running == ["SLOWCHILD"], f"the running subagent's work: {results[11]}")
parent_tools = next(r["tools"] for r in REQUESTS if not r["child"])
check("subagent" in parent_tools, "the parent is not offered the subagent tool")
explore = [r for r in REQUESTS if r["child"] and r["first"] == "EXPLORE"]
general = [r for r in REQUESTS if r["child"] and r["first"].startswith("GENERAL")]
check(explore[0]["tools"] == ["read", "grep", "find", "ls"], f"explore got {explore[0]['tools']}")
check("bash" in general[0]["tools"] and "subagent" not in general[0]["tools"], f"general got {general[0]['tools']}")
# Both subagents' first requests come before the slow one's second: they ran at the same time.
check(general[0]["t"] < explore[1]["t"], "the two subagents did not run together")
# echo in the first run and again in the follow-up, then sleep.
asked = [p["toolCall"]["toolCallId"] for p in permissions]  # explore never asks
check(asked == ["p2/g1", "p3/g1", "p4/z1"], f"permission questions: {asked}")
q = permissions[0]
check(q["sessionId"] == sid and q["toolCall"]["toolCallId"] == "p2/g1", f"the question was not under the parent: {q}")
check(q["toolCall"]["_meta"]["codezal"]["parentToolCallId"] == "p2", "the question does not name its parent call")
check(any(u["toolCallId"] == "p1/e1" and (u.get("_meta") or {}).get("codezal") for u in updates),
      "the subagent's calls were not passed on")
parent_saw = next(r["results"] for r in REQUESTS if not r["child"] and len(r["results"]) == 2)
check(parent_saw[0].startswith("explore answer\n\nsession_id: "), f"first result: {parent_saw[0]!r}")
check(parent_saw[1].startswith("general answer: hi-from-child"), f"second result: {parent_saw[1]!r}")
check(results[3]["usage"]["inputTokens"] == 600, f"usage does not count the subagents: {results[3]}")
followup = [r for r in REQUESTS if r["child"] and r["users"][-1] == "GENERAL follow-up"]
check(followup and followup[0]["users"] == ["GENERAL run echo", "GENERAL follow-up"], "the continued subagent lost its history")
again = [r for r in REQUESTS if r["child"] and r["users"][-1] == "EXPLORE more"]
check(again and again[0]["tools"] == ["read", "grep", "find", "ls"] and again[0]["users"][0] == "EXPLORE",
      f"the explore subagent continued from disk changed: {again[:1]}")
check(results[5]["stopReason"] == "cancelled", f"the cancelled turn ended with {results[5]}")
check(results["cancel_took"] < 5, f"cancelling took {results['cancel_took']:.1f}s")
check(len(results["list"]) == 1 and results["list"][0]["sessionId"] == sid, "subagent sessions are listed")
# Stopping subagents one by one leaves the turn going: it ends as usual once each is stopped.
check(all(results[100 + k] == {} for k in range(5)), f"stopping: {[results[100 + k] for k in range(5)]}")
check(results[13]["stopReason"] == "end_turn", f"the turn whose subagents were stopped: {results[13]}")
check(results["stops_took"] < 5, f"stopping the subagents took {results['stops_took']:.1f}s")
stopped = next(r["results"][-5:] for r in REQUESTS if not r["child"] and r["users"][-1] == "STOPS" and
               any("too late" in x or "cancelled" in x for x in r["results"][-5:]))
check(all(x.startswith("The subagent was cancelled.") for x in stopped[:4]), f"the running ones ended: {stopped[:4]}")
check(stopped[4] == "The tool call was cancelled by the user before it ran.", f"the waiting one: {stopped[4]!r}")
saved = [f for f in os.listdir(os.path.join(home, "sessions")) if f.endswith(".jsonl") and not f.startswith(branch)]
check(len(saved) == 9, "subagent sessions were not saved")
# A subagent that would search for ever is told its limit, and on its last call to answer with what it has.
loop = [r for r in REQUESTS if r["child"] and r["first"] == "LOOPCHILD"]
thinking = [o for o in results[20].get("configOptions", []) if o.get("id") == "thinking"]
check(thinking and thinking[0]["category"] == "thought_level" and thinking[0]["currentValue"] == "low",
      f"the thinking option: {results[20]}")
check("error" in results[21], f"a level that does not exist was taken: {results[21]}")
# Until the session is opened again, which starts it over at the config's level.
before = [r for r in REQUESTS if r["t"] < results["loaded_at"]]
check(all(r["effort"] == "low" for r in before), f"efforts sent: {[r['effort'] for r in before]}")
check(any(r["child"] for r in before), "no subagent request was seen")
check(len(loop) == 3 and all(r["limit_said"] for r in loop), f"the searching subagent made {len(loop)} calls")
check(loop[-1]["users"][-1].startswith("You have reached the last"), f"its last call: {loop[-1]['users']}")
looped = [r["results"] for r in REQUESTS if not r["child"] and any("partial answer" in x for x in r["results"])]
check(looped and looped[0][-1].startswith("partial answer\n\nsession_id: "), f"the parent got {looped[:1]}")
print("ok")
