"""A project's settings over ACP: its `.codezal/config.json` and the config file's `projects` entry for it.

Usage: project_settings.py <codezal binary> <scratch dir>. Exits non-zero with a message when a check fails.

The repository's file asks for plan mode and a thinking level, names a model and tries to run without asking, which
a repository may not. The config file's entry for the project picks another model, which wins. A session opened
in a folder of the project gets those; one opened elsewhere gets the config file's own.
"""

import json
import os
import subprocess
import sys
import threading

EXE, SCRATCH = sys.argv[1], sys.argv[2]


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        sys.exit(1)


codezal_home = os.path.join(SCRATCH, "codezal")
user_home = os.path.join(SCRATCH, "home")
project = os.path.join(SCRATCH, "project")
elsewhere = os.path.join(SCRATCH, "elsewhere")
for d in (codezal_home, user_home, os.path.join(project, ".git"), os.path.join(project, ".codezal"),
          os.path.join(project, "src"), elsewhere):
    os.makedirs(d)
json.dump({"defaultMode": "full-access", "thinking": "high", "model": "repo-model", "mcpServers": {}},
          open(os.path.join(project, ".codezal", "config.json"), "w"))
json.dump({"model": "m", "defaultMode": "ask",
           "provider": {"id": "fake", "apiType": "openai", "baseUrl": "http://127.0.0.1:9/v1"},
           "projects": {project: {"model": "own-model", "defaultMode": "plan"}}},
          open(os.path.join(codezal_home, "config.json"), "w"))

env = dict(os.environ, CODEZAL_HOME=codezal_home, HOME=user_home)
agent = subprocess.Popen([EXE, "acp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         text=True, bufsize=1, env=env)
timer = threading.Timer(60, agent.kill)
timer.daemon = True
timer.start()


def send(m):
    agent.stdin.write(json.dumps(m) + "\n")
    agent.stdin.flush()


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}})
send({"jsonrpc": "2.0", "id": 2, "method": "session/new",
      "params": {"cwd": os.path.join(project, "src"), "mcpServers": []}})
send({"jsonrpc": "2.0", "id": 3, "method": "session/new", "params": {"cwd": elsewhere, "mcpServers": []}})
results = {}
for line in agent.stdout:
    m = json.loads(line)
    if m.get("id") in (2, 3):
        results[m["id"]] = m.get("result") or m.get("error")
        if len(results) == 2:
            break
timer.cancel()
agent.terminate()
agent.wait()


def current(r, option):
    return next(o["currentValue"] for o in r["configOptions"] if o["id"] == option)


inside, outside = results[2], results[3]
check("modes" in inside, f"session/new failed: {inside}")
check(inside["modes"]["currentModeId"] == "plan", f"mode {inside['modes']['currentModeId']}")
check(current(inside, "model") == "fake::own-model", f"model {current(inside, 'model')}")
check(current(inside, "thinking") == "high", f"thinking {current(inside, 'thinking')}")
problems = inside.get("_meta", {}).get("codezal", {}).get("mcpProblems", [])
check(any("defaultMode" in p and "ask more" in p for p in problems), f"problems {problems}")
check(any("`mcpServers` was left out" in p for p in problems), f"problems {problems}")
check(outside["modes"]["currentModeId"] == "ask", f"elsewhere mode {outside['modes']['currentModeId']}")
check(current(outside, "model") == "fake::m", f"elsewhere model {current(outside, 'model')}")
check(current(outside, "thinking") == "default", f"elsewhere thinking {current(outside, 'thinking')}")
print("ok")
