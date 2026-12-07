"""A small ACP agent that is not Codezal's, for the terminal UI to drive with `codezal --agent`.

Usage: foreign_agent.py <log file> [signin] [v2] [load] [cursors] [refuse] [limits] [slow]. Every method the client calls is written to the log,
one per line.
It answers ACP's own requests and nothing of Codezal's (`_codezal/*`, `providers/*`), takes no messages during a
turn and no pictures, and answers a message with "Fake answer to: <text>". With `signin` it asks to be signed in
when a session is opened; with `v2` it answers `initialize` for ACP version 2; with `load` it names each session
uniquely and opens one again with `session/load`, replaying the message it was last sent and its answer. With
`load cursors` it keeps each session's whole history and replays it, and to a client that declared
`session.cursors` it announces a cursor before each message but the first: in a replay anchored before the message,
for a message sent now after the answer before it, as an agent does that is not told the id of what it was sent.
`session/fork` at one of them starts a session with the history before it. With `refuse` it turns every message
down, as an agent does whose limit is used up. With `limits` it tells, after an answer, how much of its plan's
limits is used, in the usage news's `_meta` as Claude's agent does. With `slow` an answer takes three seconds,
its first words coming at once.
"""

import json
import os
import sys
import time

LOG, SIGNIN, V2 = sys.argv[1], "signin" in sys.argv[2:], "v2" in sys.argv[2:]
LOAD = "load" in sys.argv[2:]
CURSORS = "cursors" in sys.argv[2:]
REFUSE = "refuse" in sys.argv[2:]
LIMITS = "limits" in sys.argv[2:]
SLOW = "slow" in sys.argv[2:]
told = False
# What each session was last sent, kept beside the log so a later run of the agent can replay it.
SENT = LOG + ".sent.json"

MODELS = [{"value": "small", "name": "Small one"}, {"value": "big", "name": "Big one"}]
model = "small"
made = 0


def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()


def options():
    return [{"id": "model", "name": "Model", "category": "model", "type": "select",
             "currentValue": model, "options": MODELS}]


def sent():
    try:
        with open(SENT) as f:
            return json.load(f)
    except (OSError, ValueError):
        return {}


def update(sid, u):
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": u}})


def text_of(t):
    return {"type": "text", "text": t}


def cursor(sid, i, anchor):
    if told:
        update(sid, {"sessionUpdate": "cursor_update", "cursorId": f"c:{sid}:{i}", "anchor": anchor,
                     "capabilities": {"fork": {}}})


def history(sid):
    return sent().get(sid + "#all", [])


def keep(sid, texts):
    kept = sent()
    kept[sid + "#all"] = texts
    with open(SENT, "w") as f:
        json.dump(kept, f)


def new_session():
    global made
    made += 1
    return f"s-{os.getpid()}-{made}"


def opened():
    return {"modes": {"currentModeId": "default", "availableModes": [{"id": "default", "name": "Default"}]},
            "configOptions": options()}


def answer_with_cursors(method, params):
    """`session/load`, `session/prompt` and `session/fork` of an agent that keeps whole histories."""
    sid = params.get("sessionId")
    if method == "session/load":
        texts = history(sid)
        if not texts:
            return (-32002, "Resource not found")
        for i, t in enumerate(texts):
            update(sid, {"sessionUpdate": "user_message_chunk", "messageId": f"m-{sid}-{i}", "content": text_of(t)})
            if i > 0:
                cursor(sid, i, {"type": "user_message", "messageId": f"m-{sid}-{i}", "position": "before"})
            update(sid, {"sessionUpdate": "agent_message_chunk", "messageId": f"a-{sid}-{i}",
                         "content": text_of(f"Fake answer to: {t}")})
        return opened()
    if method == "session/prompt":
        text = " ".join(b.get("text", "") for b in params.get("prompt", []) if b.get("type") == "text").strip()
        texts = history(sid) + [text]
        keep(sid, texts)
        i = len(texts) - 1
        if i > 0:
            cursor(sid, i, {"type": "agent_message", "messageId": f"a-{sid}-{i - 1}", "position": "after"})
        update(sid, {"sessionUpdate": "agent_message_chunk", "messageId": f"a-{sid}-{i}",
                     "content": text_of(f"Fake answer to: {text}")})
        return {"stopReason": "end_turn"}
    if method == "session/fork":
        _, source, i = params.get("cursorId", "").rsplit(":", 2)
        texts = history(source)
        if source != sid or not i.isdigit() or not 0 < int(i) < len(texts):
            return (-32602, "Invalid cursor")
        new = new_session()
        keep(new, texts[:int(i)])
        return {"sessionId": new, **opened()}
    return None


def answer(method, params):
    """The result of a request, or an `(code, message)` error."""
    global model, made, told
    if method == "initialize":
        told = (params.get("clientCapabilities") or {}).get("session", {}).get("cursors") is not None
        return {"protocolVersion": 2 if V2 else 1,
                "agentCapabilities": {"loadSession": LOAD, "promptCapabilities": {"image": False}},
                "agentInfo": {"name": "fake-acp", "title": "Fake Agent", "version": "0.0.0"},
                "authMethods": [{"id": "fake-login", "name": "Log in",
                                 "description": "Run `fake login` in a terminal"}]}
    if method == "session/new":
        if SIGNIN:
            return (-32000, "Authentication required")
        made += 1
        return {"sessionId": f"s-{os.getpid()}-{made}" if LOAD else "s1",
                "modes": {"currentModeId": "default",
                          "availableModes": [{"id": "default", "name": "Default"}]},
                "configOptions": options()}
    if REFUSE and method == "session/prompt":
        return (-32603, "Usage limit reached")
    if LOAD and CURSORS and method in ("session/load", "session/prompt", "session/fork"):
        got = answer_with_cursors(method, params)
        if got is not None:
            return got
    if method == "session/load" and LOAD:
        text = sent().get(params["sessionId"])
        if text is None:
            return (-32002, "Resource not found")
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": params["sessionId"],
            "update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": text}}}})
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": params["sessionId"],
            "update": {"sessionUpdate": "agent_message_chunk",
                       "content": {"type": "text", "text": f"Fake answer to: {text}"}}}})
        return {"modes": {"currentModeId": "default",
                          "availableModes": [{"id": "default", "name": "Default"}]},
                "configOptions": options()}
    if method == "session/set_config_option" and params.get("configId") == "model":
        model = params.get("value", model)
        return {"configOptions": options()}
    if method == "session/prompt":
        text = " ".join(b.get("text", "") for b in params.get("prompt", []) if b.get("type") == "text")
        if LOAD:
            kept = sent()
            kept[params["sessionId"]] = text.strip()
            with open(SENT, "w") as f:
                json.dump(kept, f)
        if SLOW:
            update(params["sessionId"], {"sessionUpdate": "agent_message_chunk",
                                         "content": {"type": "text", "text": "Started. "}})
            time.sleep(3)
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": params["sessionId"],
            "update": {"sessionUpdate": "agent_message_chunk",
                       "content": {"type": "text", "text": f"Fake answer to: {text.strip()}"}}}})
        if LIMITS:
            update(params["sessionId"], {"sessionUpdate": "usage_update", "used": 10, "size": 1000, "_meta": {
                "_claude/rateLimit": {"status": "allowed", "rateLimitType": "five_hour", "unifiedWindows": {
                    "five_hour": {"utilization": 0.12, "resetsAt": 4_102_444_800, "status": "allowed"},
                    "seven_day": {"utilization": 0.56, "resetsAt": 4_102_444_800, "status": "allowed"}}}}})
        return {"stopReason": "end_turn"}
    if method == "session/close":
        return {}
    return (-32601, f"Method not found: {method}")


with open(LOG, "a") as log:
    for line in sys.stdin:
        msg = json.loads(line)
        method = msg.get("method")
        if method is None:
            continue
        log.write(method + "\n")
        log.flush()
        if "id" not in msg:
            continue
        result = answer(method, msg.get("params") or {})
        if isinstance(result, tuple):
            send({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": result[0], "message": result[1]}})
        else:
            send({"jsonrpc": "2.0", "id": msg["id"], "result": result})
