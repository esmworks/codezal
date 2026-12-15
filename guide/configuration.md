# Project settings and hooks

This page covers the settings a project can carry, the hooks that run your commands at points of a turn, and
`CODEZAL_HOME`.

## Project settings

A session opened in a project takes the project's mode, model and thinking level.

### A repository's own settings

A repository's own `.codezal/config.json` (at its root) is shared with everyone who works on it. Since a repository
is opened rather than trusted, it sets only what cannot make codezal do more unasked:

- `model`
- `thinking`
- a `defaultMode` of `ask` or `plan`
- refusals under `permissions.deny` (see [Permission rules](permissions.md#permission-rules))

### Your own settings for a folder

Your own settings for a folder go under `projects` in `~/.codezal/config.json`. They may set all of the above,
permissions to allow included, and win over the repository's:

```json
{ "projects": { "~/work/api": { "model": "work::claude-sonnet-5-5", "defaultMode": "ask",
                                "permissions": { "allow": ["bash(cargo test *)"] } } } }
```

A session takes the entry of the folder nearest above it. A model no connected provider offers is left out, and
what a project file sets that it may not is named when the session opens.

## Hooks

Hooks run your commands at points of a turn, to check, format or log what happens. They go under `hooks` in
`~/.codezal/config.json`, or in a `projects` entry for that folder's sessions. A repository's `.codezal/config.json`
cannot set them, since they run programs:

```json
{ "hooks": {
    "beforePrompt": [{ "command": "git status --short" }],
    "beforeTool":   [{ "match": "bash", "command": "~/bin/check-command" }],
    "afterTool":    [{ "match": "edit|write", "command": "~/bin/format-changed", "timeout": 30 }],
    "afterTurn":    [{ "command": "cargo test -q >/dev/null 2>&1 || { echo 'the tests fail'; exit 2; }" }] } }
```

### What a hook gets

A hook runs in the session's folder through the shell, with the environment commands get.

- `CODEZAL_HOOK_INPUT` names a JSON file with the event, the session id, the folder, and for tool events the tool's
  name and input (and after it, its output and whether it failed).
- `CODEZAL_HOOK_EVENT`, `CODEZAL_TOOL_NAME` and `CODEZAL_SESSION_ID` say the same in short.
- `match` names tools with `|` between them and `*` for any text, all tools when left out.

### Exit codes

Exit 2 is the hook speaking, with what it wrote as its words:

| Hook | Exit 2 |
| --- | --- |
| Before a prompt | It refuses the prompt. |
| Before a tool | It refuses the call, and the model is told why. |
| After a tool | What it wrote is added to the result. |
| After a turn | It is given to the model as a new message and the turn goes on (three times in a turn at most). |

What a `beforePrompt` hook writes with exit 0 is added to the prompt, as it is to a message sent while the model
works; other output of exit 0 is ignored. Any other exit, or a hook that runs past its `timeout` (60 seconds by
default), is logged and passed over, so a broken hook does not stop work.

### Order and reach

- Hooks run one after another, in the order given; the first to exit 2 ends the rest.
- `beforePrompt` hooks also see the news a turn the agent starts on its own begins with (a background command ended,
  an alarm went off) and may refuse it.
- Hooks do not run in subagents' prompts or turns, nor for the subagent call itself; the tools a subagent calls do
  have them.

## The home folder

`CODEZAL_HOME` moves the whole home folder (default `~/.codezal`).
