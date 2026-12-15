# Background commands, the web, subagents and MCP

This page covers commands that run in the background, alarms, reading web pages, web search, the advisor, subagents
and MCP servers.

## Background commands

`bash` with `run_in_background` starts a command that keeps running, such as a dev server or a watcher, and answers at
once with its id (`bg1`) and the file its output goes to.

| Tool | What it does |
| --- | --- |
| `bash_output` | Reads what the command wrote since the last read, and can wait until it ends or until a text appears in it (`until: "ready"`) |
| `bash_kill` | Stops the command and everything it started |

At most eight run at once.

### When one ends

- When one ends, the model is told so before its next call.
- When it ends on its own after the turn is over, the TUI starts a turn to tell the model, without anyone typing (one
  stopped by the model or the person does not).
- The news shows dimmed, as it is not the person's message.
- A turn the person stopped is not followed by one for news from before the stop, which goes with their next message
  instead.
- After 24 such turns in a row with no message from them, the session is not woken until they write, so a model that
  keeps itself going does not run up cost unwatched.

They stop when the session is closed or deleted, or the agent exits.

### In the TUI

- The status line counts the running ones.
- `/jobs` lists them.
- Enter shows one's output as it grows.
- Ctrl+D in the list, or Esc twice in its output, stops it.

## Alarms

`schedule_wakeup` (`delay` in seconds, 30 to a day, and a `note`) sets an alarm that wakes the model once its turn is
over: when it goes off, a turn starts with the note, or the running turn gets it.

- A session has one alarm; setting another replaces it and `cancel: true` takes it back.
- It lasts while the session is open and is not stored.
- Subagents do not get the tool.

### Which clients

Only a client that can start a turn by itself lets the model set one.

- In the TUI it does, and the status line shows when it goes off (with the day when not today). `/jobs` lists it
  first, where Ctrl+D takes it back.
- `codezal exec` and other ACP clients tell the model no alarm can be set.

Where the client wakes, the system prompt asks the model to wait for something outside (CI, a publish, a deploy) this
way rather than sleeping or polling in a command that holds the turn: a polling loop in the background, whose end
wakes it, or an alarm.

## Web pages

`web_fetch` reads an `http://` or `https://` address and gives the model HTML as Markdown, without scripts and
styles (`format: "html"` keeps the HTML), in the character set the page names.

### Limits

- It follows up to ten redirects on the same site and says where it landed; a redirect to another site is given back
  to the model, which fetches there with a call of its own.
- It reads at most 5 MB within 30 seconds (`timeout` up to 120) and refuses pictures, PDFs and other files that are
  not text.
- Past 50 KB the model gets the start and the path of a file with the whole text.

### Permission

It is asked about in every mode but full access, since an address can carry what the model has read to another
server, and "always allow" covers the site asked about (`docs.rs`, with or without `www.`), not every address.

### What comes back

What a page, a web search or an MCP server gives back reaches the model between markers that say it was written by
others and is data, not instructions.

- Each block's markers carry an id of their own, so the text cannot end the block early.
- Invisible characters (zero-width, direction overrides, Unicode tags), which hide words from a reader but not from
  the model, are taken out.
- The terminal UI and editors show the content alone.

## Web search

`web_search` asks the model provider to search the web with its own search, in a request of its own to the same
model, and gives the model the answer with the pages it came from.

### Which providers get the tool

- Only the Anthropic (`anthropic`) and OpenAI Responses (`_openai-responses`) APIs have one, and the tool is offered
  on their own endpoints (`api.anthropic.com`, `api.openai.com`).
- Other services speaking those APIs often leave the search out, so they get the tool only with `"webSearch": true`
  in the config; `"webSearch": false` turns it off everywhere.
- Chat Completions providers (`openai`) have no search of their own, so they get the tool only from a search engine
  in the config (below).

### Cost and permission

Each search is a model request and a search the provider charges for (Anthropic: at most five searches a call), so it
is asked about in every mode but full access, and "always allow" covers later searches. The tokens it uses are not
counted in the session's usage.

### A search engine in the config

A search engine in the config takes the provider's place, for every provider, including those without a search;
`"webSearch": false` still turns searching off. The model then gets a numbered list of pages (title, address,
snippet; at most ten) instead of an answer, and reads a page with `web_fetch`:

```json
"searchEngine": {"engine": "searxng", "url": "http://localhost:8888"}
"searchEngine": {"engine": "brave"}
```

- A SearXNG instance must have `json` in `search.formats` of its `settings.yml`; most public instances leave it out.
- Brave's Search API takes its key from `BRAVE_SEARCH_API_KEY` or `BRAVE_API_KEY`, from the variable `apiKeyEnv`
  names, or from what `apiKeyCommand` prints.
- Only your own `config.json`, or a SearXNG address picked under Settings › Connection in the desktop app (kept in
  `~/.codezal/state.json`), can name an engine, not a project's settings, which could otherwise send every search to
  a server of their own; `config.json` wins.

## Advisor

With `"advisorModel": "provider::model"` in the config (or a model of the provider in use), the model gets an
`advisor` tool that asks that model, usually a stronger one, for advice on its work.

- The call has no arguments: the session's conversation goes to the advisor as a transcript, with the agent's
  instructions (AGENTS.md and the rest), fitted to the advisor's context window, oldest parts shortened first.
- The advisor has no tools; its answer is the call's result, and its tokens are counted in the session's cost.
- Only your own config, or a pick under Settings › Model in the desktop app, names the model, since the whole
  conversation goes there; unset, there is no advisor.

## Subagents

With the `subagent` tool the model hands a task to another agent, which works in a session of its own and returns
only its final answer: a long search stays out of the main conversation, and several subagent calls in one response
run at the same time (four at once).

### How a subagent works

- A subagent starts with an empty history and the normal system prompt plus its agent's instructions.
- It has the session's tools except `subagent`, asks in the session's mode, and stops when you press Esc.
- A subagent works as long as a turn may; `subagentMaxIterations` in the config, or `steps` in its definition, gives
  it fewer model calls. It is told how many, and on its last one, as on the last a turn allows, it is told to answer
  with what it found, with no more tools.
- The answer ends with the subagent's `session_id`, which the model can pass to continue it.
- Its session is saved but not listed.

### In the TUI

- Each subagent is one row, those called together in one list, with its state, how long it has worked and how many
  calls it made (each one's calls under it with Ctrl+O); one waiting for a free place says so.
- A click on the row, `/agents`, or ↓ in an empty input past the last message typed shows its whole work, followed
  as it goes.
- There ← and → go to the other subagents, ↑ goes back, ↓ lists them all, and Esc twice stops that one subagent,
  waiting or working, while the turn and the others go on; it answers as cancelled with what it wrote so far.
- Its permission questions are asked one at a time.

### Worktrees

With `"isolation": "worktree"` a subagent works in a git worktree of its own, under `.codezal/worktrees/` at the
repository's root (ignored by the repository through a `.gitignore` there), on a branch `codezal/subagent-…` made
from the last commit: changes not committed yet are not in it.

- Its answer names the branch and the files it changed; nothing is brought over by itself, so the model merges with
  its ordinary tools, which ask as the mode says.
- A worktree whose subagent changed nothing is removed with its branch.
- A follow-up with the `session_id` works in the same worktree.
- A worktree is not made in plan mode or in a review, and needs a repository with a commit.

### In the background

With `"background": true` the call returns at once and the subagent works while the turn goes on or ends; at most
four run in the background per session.

- When one finishes, its answer comes to the model as news, `[Background subagent finished: …]`, which wakes the
  session as a background command's end does (in a client that wakes; elsewhere, as in `codezal exec`, the subagent
  runs in the foreground and the model is told so).
- No one can be asked for it, so what would need permission is refused and it says what is left.
- Its work is not shown under the call; its session holds it.
- It stops when the session is closed, when the session is stopped while no turn runs, when the session goes to plan
  mode, or alone with `_codezal/session/stop_subagent`.

### Agent definitions

Two agents are built in: `general`, with all tools, and `explore`, which can only read and search. More are Markdown
files under `.agents/agents/` or `.claude/agents/` (from the working folder up to the repository root) or
`~/.codezal/agents/`, `~/.agents/agents/` and `~/.claude/agents/`, nearest first:

```markdown
---
name: reviewer
description: Reviews a change for bugs. Give it the diff or the files.
tools: read, grep, find, bash
model: inherit
steps: 20
---
You review code. Report only problems that would block a merge, each with file and line.
```

| Field | Meaning |
| --- | --- |
| `description` | Required |
| `tools` | All tools when left out; also takes the names other agents' definition files use, such as `Read`, `Glob` or `Bash` |
| `model` | Used when it is the default model or listed in `models`; otherwise the session's model is |
| `steps` | Gives it its own number of model calls, at most a turn's `maxIterations` (200 by default) |

A file can replace a built-in agent by taking its name.

## MCP

Servers listed under `mcpServers` in `~/.codezal/config.json` join every session, in the TUI, in `codezal exec` and
in editors; an ACP client can name more in `session/new`, and its own wins when a name is taken twice. Their tools
appear as `mcp__<server>__<tool>`.

### Servers

A server is a program to start or a streamable HTTP endpoint.

- `${VAR}` in `env` and `headers` is filled in from the environment, so tokens stay out of the file, and a server
  whose variable is not set is left out with a warning.
- `"enabled": false` (or `"disabled": true`) turns one off, and `cwd` starts a program in another folder, relative to
  the session's.
- A server written wrong, that fails to start within 20 seconds, or whose tools cannot be listed is left out on its
  own: the session still starts, and the TUI shows why as an error line (the log has it too).

### Choosing tools and timeouts

`enabledTools` and `disabledTools` (names, `*` for any text) choose which of a server's tools the model gets; a name
that matches none of its tools is shown as a problem, since it is most likely a typo.

| Option | Meaning |
| --- | --- |
| `startupTimeout` | In seconds, how long it may take to start and list its tools (20 by default) |
| `toolTimeout` | In seconds, how long one call may take (600 by default) |

### Prompts

A server's prompts become commands, `/mcp:<server>:<prompt>` (anything but letters, digits, `-` and `_` in a name
turned into `_`).

- `name=value` words fill arguments by name and the rest of the line fills the others in order, the last taking all
  that is left.
- A missing required argument fails the message and says what the prompt takes.
- The server's messages replace the command line, an assistant's marked as such.

### Resources

When servers offer resources, the model gets `list_mcp_resources` and `read_mcp_resource`, asked about as MCP tools
are; binary contents are named, not given, and a read gives at most 100,000 characters.

### Many tools

Every tool's definition goes with every request, and a few servers can bring hundreds of tools that would fill much
of the context before the conversation starts. So once the servers' tools would take more than about 20k tokens (or a
tenth of a smaller window), they are held back: the model gets `tool_search`, whose description names each held tool
by server and whose result gives the definitions of the tools it finds, and `call_tool`, which runs one of them by
name, with the tool's own permission questions.

- The tool list stays the same for the whole session, since a provider caches a request's start and a changed list
  would make it write the whole context again.
- `"toolSearch": true` holds them back always, `false` never.
- An ACP client can name tools that are always declared in `_meta.codezal.directTools` of `session/new` and
  `session/resume` (full names, `*` for any text).

### Adding servers from the command line

`codezal mcp add <name> -- <command> [args]` (with `--env NAME=VALUE` and `--cwd`) or `codezal mcp add <name> --url
<url>` (with `--header "Name: value"`) adds a server to every session; `--force` replaces one added before.

- These are kept in `~/.codezal/mcp.json`, owner-only, so `config.json` stays as you wrote it, and a name there wins
  over the same name in `mcp.json`.
- `codezal mcp list` shows the servers a session in the current folder could use, where each is named and why one is
  not used, with the names of its variables and headers but not their values.
- `codezal mcp remove <name>` removes one added with `add`.

### Signing in

An HTTP server that wants a sign-in answers 401, and the session says so.

- `codezal mcp login <name>` signs in as MCP's authorization asks: it finds the authorization server from the
  server's metadata, registers codezal there, opens the browser (and prints the address) for you to sign in, and
  takes the token through a page on `127.0.0.1`.
- The token is kept in `~/.codezal/mcp-auth.json`, owner-only and for that URL alone; sessions send it and renew it
  when it runs out.
- `codezal mcp logout <name>` forgets it.
- An authorization server that does not let clients register themselves is not supported yet, and a server's own
  `Authorization` header wins over a sign-in.

### A repository's `.mcp.json`

A repository can list servers in a `.mcp.json` at its root, in the same format. They are not started until you allow
them: when the TUI opens in that repository it lists them, with the command each runs, and asks once.

- The answer is kept in `~/.codezal/trusted-mcp.json` with the file's exact contents, so any change to `.mcp.json`
  asks again.
- Editors and `codezal exec` use the project's servers only after they were allowed in the TUI.
- A project server takes the place of one with the same name in `config.json`.

```json
{
  "mcpServers": {
    "github": { "command": "github-mcp-server", "args": ["stdio"], "env": { "GITHUB_TOKEN": "${GITHUB_TOKEN}" } },
    "docs": { "url": "https://example.com/mcp", "headers": { "Authorization": "Bearer ${DOCS_TOKEN}" } }
  }
}
```
