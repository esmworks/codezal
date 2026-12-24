# ACP

This page covers the ACP v1 methods `codezal acp` implements, the `_codezal/` extensions a client can use, and how the
terminal UI and the desktop app drive another ACP agent in place of Codezal's own.

## Methods

`codezal acp` implements ACP v1:

- `initialize`
- `session/new`
- `session/load` (replays the history)
- `session/resume`
- `session/list`
- `session/close`
- `session/delete`
- `session/prompt`
- `session/cancel`
- `session/set_mode`
- `session/set_config_option`
- `session/request_permission`
- the provider methods `providers/set`, `providers/list` and `providers/disable`

### Config options

`session/set_config_option` takes `model`, `mode`, and `thinking`, of the `thought_level` category:

- `thinking` is `default` or one of the `thinking` levels (see [Providers](providers.md)), for the session until it
  is opened again, its subagents included.
- A session opened later starts with the level picked last, kept in `~/.codezal/state.json` beside the model, unless
  its project names one.

## Rewind and branches

- `_codezal/session/checkpoints` (`{sessionId}` → your messages, each with whether its files can be restored).
- `_codezal/session/rewind` (`{sessionId, index, files}` → the message text and the paths put back).
- `_codezal/session/redo` (→ the paths put back).
- The last two replay the history as `session/update`s before they answer.
- `_codezal/session/fork` (`{sessionId, index}` → `{sessionId, text}`) starts a branch with the conversation before
  that message, for the client to open with `session/load`.
- `session/list` names the session a branch came from in `_meta.codezal.branchOf`.

See [Rewind](commands.md#rewind) and [Branches](commands.md#branches).

## Titles

- `_codezal/session/rename` (`{sessionId, title}`) gives a session a title in place of the one taken from its first
  message, and says so in a `session_info_update`.
- A new session is titled by its first message's first line at once.
- After the model's first answer, the session's model writes a title of a few words from that message and the answer,
  sent in another `session_info_update` unless the session was renamed meanwhile.
- That is one more small model call per session; `"autoTitle": false` in the config leaves the first line, and an
  unattended client (`codezal exec`) never asks for it.

## Settings

- `_codezal/settings` gives five settings a client may pick (`autoTitle`, `advisorModel`, `searxngUrl`,
  `defaultMode` and `contextLimit`), each `{value, fixed}`.
- `_codezal/settings/set` (`{key, value}`, null to forget) picks one.
- Picks are kept in `~/.codezal/state.json` under `settings`, as `config.json` is never rewritten, and the same
  setting in `config.json` wins (`fixed`).
- A pick holds for sessions opened after it, and for the advisor, the search engine and the context limit from the
  next turn.
- `contextLimit` is a number of tokens, at least 20000, or null for the model's window; `compaction.limitTokens` in
  `config.json` fixes it.

## Goal

- `_codezal/session/goal` (`{sessionId, action}`, action `pause`, `resume` or `stop`) changes the goal without a turn.
- `session_info_update`'s `_meta.codezal.goal` (`{text, iter, maxIter, paused}`, or null with `goalEnded`: `done`,
  `blocked`, `maxIter` or `stopped`) tells each change, and the goal again when a session is opened.

## Side chats

`_codezal/session/side` (`{sessionId}` → `{sessionId}`) starts a side chat: a new session holding the conversation as
it is now, a running turn's included, to ask about it without touching it.

- It runs in plan mode and is not listed.
- A session keeps one, so starting another deletes the one before, and deleting the session deletes it.
- `_codezal/session/promote` (`{sessionId}`) makes it a session of its own, listed and in the mode new sessions
  start in.

## Review

`_codezal/session/review` (`{sessionId}` → `{review}`) has the files the last five turns wrote or edited, ten at most,
reviewed by the built-in read-only agent in a subagent session the client is not told of.

- `review` is `{id, at, files, findings}`, each finding `{id, class: bug | risk | nit, title, description, file, line,
  evidence}`, or null when those turns changed no file.
- Reviews are kept in `reviews.jsonl` in the Codezal home.
- `_codezal/session/reviews` (`{sessionId}` → `{review}`) gives a session's last one again.
- `_codezal/review/verdict` (`{sessionId, findingId, verdict: real | falsePositive}`) records what the person said of
  a finding, which it then carries as `verdict`.

## Memory

These show and change the memory's notes for a working folder:

- `_codezal/memory/list` (`{cwd}` → `{enabled, global, project}`, each `{dir, notes}`, a note `{file, name,
  description, type, body}`).
- `_codezal/memory/save` (`{cwd, scope: global | project, file?, name, description, type, body}` → `{note}`; with
  `file` it changes that note).
- `_codezal/memory/remove` (`{cwd, scope, file}`).

## Skills

- `_codezal/skills/list` (`{cwd}` → `{dir, skills}`, a skill `{name, description, path, scope: project | codezal |
  user, enabled, commandOnly}`) lists the skills found for a working folder.
- `_codezal/skills/set` (`{name, enabled}`) turns one off or on again; open sessions then announce their commands
  again.

## Usage

`_codezal/usage` (`{days?}` → `{today, month, monthStart, days, models}`) sums the usage ledger in the machine's
local days:

- `days` holds each of the last `days` days (30 when left out).
- `models` holds the calendar month by model.
- Every sum is `{calls, input, output, cacheRead, cacheWrite, usd, unpriced}`, where `usd` leaves out the `unpriced`
  calls.

## Subagents

- A `subagent` tool call carries `_meta.codezal.subagent: true`, and `subagentSessionId` once its session is known.
- `_codezal/session/history` (`{sessionId, subagentId}` → `{updates}`) returns that subagent's history as the updates
  that replay it, while it runs and after.
- `_codezal/session/stop_subagent` (`{sessionId, toolCallId}` → `{}`) stops the subagent of one call of the running
  turn, one still waiting for a place included, and leaves the turn going.

## Looking-around commands

A `bash` call whose commands only look around, a `cd` among them aside, carries `_meta.codezal.looksOnly: true`, for a
client to show it with the reads; it changes nothing about when the call is asked about.

## Background commands and the alarm

- `_codezal/session/jobs` (`{sessionId}` → `{jobs}`, each with `id`, `command`, `path`, `seconds`, `bytes`, and
  `ended` once it has) lists the session's background commands.
- `_codezal/session/stop_job` (`{sessionId, id}` → `{ended}`) stops one.
- `jobs` also gives the `alarm` while it waits (`{seconds, note}`).
- `_codezal/session/cancel_alarm` (`{sessionId}` → `{}`) takes it back.

### Wake-ups

A client that says `_meta.codezal.wake: true` in `initialize`'s `clientCapabilities` (advertised in
`agentCapabilities._meta.codezal.wake`) gets the notification `_codezal/session/wakeup` (`{sessionId}`) when a session
with no turn running has news for the model (a background command ended on its own, or the alarm went off).

- It answers with the request `_codezal/session/wake` (`{sessionId}` → what `session/prompt` gives) when it can take
  a turn.
- The news goes in as a message, shown to the client as a `user_message_chunk` with `_meta.codezal.news: true` (as is
  news in a history `session/load` replays).
- With none left the turn ends at once and its answer says `_meta.codezal.woke: false`.

## Steering

Mid-turn messages use `_session/steering` (`{sessionId, prompt}` → `{outcome: "injected"}`), advertised in
`agentCapabilities._meta.steering.supported`.

## Instructions for the system prompt

`session/new`, `session/load` and `session/resume` take instructions for the system prompt in
`_meta.codezal.instructions` (a string, added after the instruction files and not stored, so send them each time the
session is opened), advertised in `agentCapabilities._meta.codezal.instructions`.

## Errors

A provider that rejects the key ends the prompt with error `-32000` and `data.reason: "provider_auth"`.

## Cost, session info and commands

- `usage_update` carries the session's `cost` so far once a model with a known price was used; `session/load` and
  `session/resume` send one before they answer.
- The answers to `session/new`, `session/load` and `session/resume` list in `_meta.codezal.instructionFiles` the
  instruction files the system prompt holds and in `_meta.codezal.mcpServers` each MCP server with its `name`,
  `state` (`connected` or `failed`), `tools` and an `error` when there is one.
- `available_commands_update` announces `compact`, `init`, `review`, the skills and the MCP servers' prompts, each
  with a description and an input hint.

## Refusals

A client that answers `session/request_permission` with a reject option (or `cancelled`) may say why in the result's
`_meta.codezal.rejectReason`, a text: the model is told the call was refused for that reason. Without it the model is
told that the user declined, which misleads it when a rule of the client's refused the call.

## The question tool

The `question` tool asks a client that says `_meta.codezal.question: true` in `initialize`'s `clientCapabilities` with
the agent-to-client request `_codezal/session/question` (`{sessionId, toolCallId, questions}`, each question with
`question`, an optional `header`, `options` of `{label, description?}` and `multiple` → `{outcome: "answered",
answers}`, an answer per question with the `selected` labels and the person's own `text`, or `{outcome:
"cancelled"}`); the agent advertises it in `agentCapabilities._meta.codezal.question`.

- Any other client, or one that answers that request with an error, is asked each question with
  `session/request_permission`: one `allow_once` option per choice and a `reject_once` one to skip it, so only one
  choice and no typed answer can be given there.
- A client that says `_meta.codezal.interactive: false` runs unattended and is not asked at all.

## Driving another ACP agent

The terminal UI can drive another ACP agent in place of Codezal's own, and so can the desktop app.

### Subscriptions

`/providers` lists, between the providers connected and those not, the subscriptions: Claude, ChatGPT and Gemini, each
through the vendor's own program, which signs in with its own login under its own terms:

| Subscription | Program |
| --- | --- |
| Claude | `claude-agent-acp` (with Claude Code's login) |
| ChatGPT | `codex-acp` (with Codex's login) |
| Gemini | `agy acp` (with Antigravity's login) |

- Choosing one starts that program and opens a new session with it; the agent in use is kept until it answers.
- A program that is not installed is named with the command that installs it and the one that signs in to it;
  Codezal installs neither itself, since the program is of no use before its sign-in.
- Codezal's providers stay listed there while another agent is in use: picking one goes back to Codezal for it.
- The agent picked there is the one the next `codezal` starts with, unless `--agent`, `--model` or `--resume` asks for
  another; when it does not start, Codezal's own starts in its place and says why.
- Codezal never signs in for these programs, reads no token of theirs and asks for no password.

### Other agents

Other agents are named in `agents` in `~/.codezal/config.json`, with the program to start, its arguments and any
variables to set for it; `/providers` lists them under the subscriptions. An entry named `claude`, `chatgpt` or
`gemini` takes that subscription's place.

```json
{
  "agents": {
    "example": { "command": "example-agent-acp", "args": ["--stdio"], "env": { "EXAMPLE_LOG": "1" } }
  }
}
```

- Only your own config file can name an agent; a repository's `.codezal/config.json` cannot, since an entry is a
  program to run.
- The agent's stderr goes to `~/.codezal/logs/agent-<name>.log`.
- An agent that does not answer `initialize` within two minutes, or answers for another version of ACP than 1, is
  stopped with the reason.

### Starting one

`codezal --agent <name>` starts the UI on one of them, or on a subscription (the desktop app takes the same
`--agent <name>`, for new chats).

### In the desktop app

- The desktop app runs Codezal's own agent always and another beside it: its home screen's model list holds Codezal's
  providers and every installed subscription and configured agent, and picking a model of one starts the new chat
  there.
- Each chat stays on the agent it started on and is listed with Codezal's own; the window keeps which chats are
  another agent's in `~/.codezal/desktop-chats.json`, since that agent lists every session of its program.
- The agent picked last is the one new chats start on, also set under Settings › Connection › Subscriptions; the
  desktop's own choice, kept apart from the terminal UI's.

### What changes while another agent is in use

That agent does the work with its own tools, settings and account, so Codezal's modes, guards, rewinding, background
commands and providers do not apply, and the status line shows the agent's name.

The UI offers what the agent said it has in `initialize`:

- The commands only Codezal's agent carries out (`/rewind`, `/redo`, `/branch`, `/branches`, `/rename`, `/jobs`,
  `/agents`) are left out, and so are `/sessions` and `/resume` when it cannot list or open stored sessions.
- `/model` lists the models from the session's options, or from its `models` for an agent that lists them there and
  switches with `session/set_model`.
- `/thinking` sets the option of category `thought_level`, whatever the agent calls it.
- `/help` stays the UI's own, with the agent's commands among the rest.
- A message sent during a turn waits for the turn's end unless the agent takes `_session/steering`, and pictures are
  left out of messages when it takes none.

Codezal never signs in on the agent's behalf: when the agent asks to be signed in (error `-32000`), the UI shows the
ways the agent lists, to be done in the agent's own program, under that program's terms.
