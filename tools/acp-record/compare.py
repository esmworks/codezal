"""Compare an agent's recordings with the reference fixtures on what ACP clients depend on.

Usage: compare.py <recordings_dir> <fixtures_dir> [<fixtures_dir> ...]
For every scenario recorded in <recordings_dir>, a signature is computed and compared with the same scenario
in each fixtures dir. A scenario passes when its signature equals the signature of at least one reference.

The signature keeps: the order of requests, responses and permission requests; the status sequence of each
tool call; stop reasons; error codes; and, for session/load, the kinds of updates replayed before the response.
It drops what legitimately differs between agents: ids, timing, text and its chunking, usage, titles, available
commands, mode and config notifications, auth notifications, and extension methods used only for setup
(providers/set, session/set_mode).
"""

import json
import sys
from pathlib import Path

SETUP_METHODS = {"providers/set", "session/set_mode"}
IGNORED_UPDATES = {
    "usage_update", "session_info_update", "available_commands_update", "current_mode_update",
    "config_option_update", "agent_thought_chunk", "plan",
}


def signature(path):
    lines = [json.loads(l) for l in path.open()]
    setup_ids = set()
    names = {}  # request id (client->agent) -> method
    events = []
    tool_status = {}
    replay = None
    for line in lines:
        m, d = line["msg"], line["dir"]
        meth = m.get("method")
        if d == "client->agent" and meth and "id" in m:
            if meth in SETUP_METHODS:
                setup_ids.add(m["id"])
                continue
            names[m["id"]] = meth
            events.append(f"> {meth}")
            if meth == "session/load":
                replay = []
        elif d == "client->agent" and meth:
            events.append(f"> {meth} (notification)")
        elif d == "agent->client" and meth == "session/update":
            u = m["params"]["update"]
            kind = u.get("sessionUpdate")
            if kind in IGNORED_UPDATES:
                continue
            if replay is not None:
                if not replay or replay[-1] != kind:
                    replay.append(kind)
                continue
            if kind in ("tool_call", "tool_call_update"):
                st = u.get("status")
                seq = tool_status.setdefault(u["toolCallId"], [])
                if st and (not seq or seq[-1] != st):
                    seq.append(st)
        elif d == "agent->client" and meth and "id" in m:
            events.append(f"< request {meth}")
        elif d == "agent->client" and meth:
            continue  # other notifications (auth status and the like)
        elif d == "agent->client" and "id" in m:
            if m["id"] in setup_ids:
                continue
            meth = names.get(m["id"], "?")
            if "error" in m:
                events.append(f"< {meth} error {m['error'].get('code')}")
            else:
                r = m.get("result") or {}
                extra = ""
                if "stopReason" in r:
                    extra = f" {r['stopReason']}"
                elif "outcome" in r:
                    extra = f" {r['outcome']}"
                events.append(f"< {meth}{extra}")
                if meth == "session/load" and replay is not None:
                    events.append("replay " + ",".join(replay))
                    replay = None
    events.append("tools " + " | ".join("->".join(s) for s in tool_status.values()))
    return events


def main():
    rec = Path(sys.argv[1])
    refs = [Path(p) for p in sys.argv[2:]]
    failed = 0
    for f in sorted(rec.glob("*.jsonl")):
        mine = signature(f)
        theirs = {r.name: signature(r / f.name) for r in refs if (r / f.name).exists()}
        match = [name for name, sig in theirs.items() if sig == mine]
        if match:
            print(f"{f.stem}: ok (matches {', '.join(match)})")
            continue
        failed += 1
        print(f"{f.stem}: DIFFERENT")
        print("  ours:   " + " ; ".join(mine))
        for name, sig in theirs.items():
            print(f"  {name}: " + " ; ".join(sig))
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
