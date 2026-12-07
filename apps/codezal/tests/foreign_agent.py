"""A small ACP agent that is not Codezal's, for the terminal UI to drive with `codezal --agent`.

Usage: foreign_agent.py <log file> [signin] [v2] [load]. Every method the client calls is written to the log, one per line.
It answers ACP's own requests and nothing of Codezal's (`_codezal/*`, `providers/*`), takes no messages during a
turn and no pictures, and answers a message with "Fake answer to: <text>". With `signin` it asks to be signed in
when a session is opened; with `v2` it answers `initialize` for ACP version 2; with `load` it names each session
uniquely and opens one again with `session/load`, replaying the message it was last sent and its answer.
"""

import json
import os
import sys

LOG, SIGNIN, V2 = sys.argv[1], "signin" in sys.argv[2:], "v2" in sys.argv[2:]
LOAD = "load" in sys.argv[2:]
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


def answer(method, params):
    """The result of a request, or an `(code, message)` error."""
    global model, made
    if method == "initialize":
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
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": params["sessionId"],
            "update": {"sessionUpdate": "agent_message_chunk",
                       "content": {"type": "text", "text": f"Fake answer to: {text.strip()}"}}}})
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
