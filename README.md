# Codezal

[![Written in Rust](https://img.shields.io/badge/written_in-Rust-B7410E?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![npm](https://img.shields.io/npm/v/@esmworks/codezal?logo=npm&label=npm)](https://www.npmjs.com/package/@esmworks/codezal)
[![CI](https://github.com/esmworks/codezal/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/esmworks/codezal/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

A coding agent for the terminal, **written in Rust**. It runs on your machine, works with the model provider you
choose, and speaks the Agent Client Protocol (ACP), so editors and other tools can drive it as well as its own
terminal interface.

It comes two ways: the command line tool (`codezal`, from npm) and a desktop app for macOS, which carries the same
agent (see [Install](#install)).

Status: early; 2.2.0 is the latest release. The agent, its ACP server, the terminal UI and
`codezal exec` work and are tested against scripted providers.

Codezal is not affiliated with the Rust Foundation or the Rust project.

## Why Codezal

- **One agent, any front end.** The terminal UI, `codezal exec` and editors all drive the same agent over ACP, so an
  editor gets the whole agent, not a reduced one. Its ACP behaviour is checked against recordings of other ACP agents
  (see [ACP](#acp)).
- **Mistakes can be undone.** In a git repository, `/rewind` takes the conversation and the files back to an earlier
  message, and `/redo` brings them forward again. The recordings live in a store of their own, so your repository's
  history, index and stash are left alone (see Rewind under [Behaviour worth knowing](#behaviour-worth-knowing)).
  `/branch` tries another way from an earlier message without losing the one taken, and `/branches` moves
  between them.
- **Long sessions keep their thread.** Compaction updates the notes of the last compaction instead of summarising a
  summary, keeps the request being worked on word for word, and carries the list of files read and changed.
- **Your provider, your keys, nothing else.** OpenAI Chat Completions, OpenAI Responses and Anthropic Messages, with
  prompt caching where the provider offers it. No telemetry; besides them it asks only npm, at each start and hourly, for a newer codezal (see Updating). Keys stay out of
  session files and out of error messages that echo them, and
  commands run with variables that look like secrets removed from their environment.
- **Guards that explain themselves.** In `ask` mode, "always allow" covers the command's leading words, which the
  question shows, and reads outside the project are asked about because they go to the provider. A recursive or
  forced `rm` that reaches outside the project, and any tool reaching the saved API keys, are asked about in every
  mode.
- **One binary.** Written in Rust; npm or cargo installs a single executable, with no runtime beside it (on Windows,
  commands run in Git Bash).

## Safety defaults

Codezal starts in `full-access` mode: it runs commands and edits files without asking, as the account that started
it, and with no sandbox. That suits a project under version control on your own machine. For anything else, set
`"defaultMode": "ask"` in `~/.codezal/config.json` (or pick it under Settings › Model in the desktop app, or press
Shift+Tab, or type `/mode ask`, in the TUI), or run it
in a container or a virtual machine. On macOS, the `sandbox` mode runs commands without asking inside the system's
sandbox, which lets them write only in the project. In every mode it asks each time before a recursive or forced `rm` reaches
outside the project, before a tool reaches the file holding the API keys typed into it (`~/.codezal/auth.json`),
and before a command sends a file or a command's output off the machine (`curl -d @file`, `-T`, `-F x=@file`,
`wget --post-file`, output piped into `curl` or `nc`, `$(…)` in the address fetched, `/dev/tcp`), unless it goes
to `localhost`.
Commands run with variables that look like secrets removed from their environment. In `ask` mode, "always allow"
remembers a command's first words, which the question shows, and never covers code handed to an interpreter inline
(`python3 -c`, `node -e`). [Modes](#behaviour-worth-knowing) below has the details; these guards catch mistakes, not
a determined script.

## Install

### Desktop app

Download the package for your system from the newest release on the
[releases page](https://github.com/esmworks/codezal/releases):

- macOS on Apple Silicon: `Codezal-<version>-arm64.dmg`. Open it and drag Codezal into Applications. It is signed
  with a Developer ID and notarized by Apple.
- Windows x64: `Codezal-<version>-windows-x64.zip`. Unpack it and start `codezal-desktop.exe`.
- Linux x64: `Codezal-<version>-linux-x86_64.AppImage`, or `Codezal-<version>-linux-x64.tar.gz` where FUSE is
  missing. The window needs libxkbcommon-x11, which desktop installs usually have.

The Windows and Linux packages are not signed yet, so Windows SmartScreen and some Linux desktops warn on the first
start. Each package carries its own codezal, so nothing else needs installing. The app looks for updates from those
releases; on macOS it puts them in place itself, elsewhere it opens the new package in the browser. Chats and settings
live in `~/.codezal`, shared with the terminal UI.

### Command line tool

With npm:

```bash
npm install -g @esmworks/codezal
```

From source, with [rustup](https://rustup.rs), which installs the Rust that `rust-toolchain.toml` names on its own:

```bash
cargo install --path apps/codezal
```

Builds target macOS and Linux on arm64 and x64, and Windows on x64. On Windows, commands run in Git Bash, so Git
for Windows must be installed (or `CODEZAL_GIT_BASH_PATH` set to its `bash.exe`).

#### Updating

The terminal UI asks npm for the latest release each time it starts and every hour while it stays open, in the
background. A newer one is installed then, with the package manager that installed this codezal (npm, pnpm or bun), its
output going to `~/.codezal/logs/update.log`; the codezal running goes on as it is, and the banner says to start it
again for the new one. A version is installed on its own once: if that fails, the banner says so and `/update` tries
again and says why. `/update` looks and installs at any time without quitting, and so does `codezal update` from a shell
(`--check` only says whether there is one). `"autoUpdate": false` in `~/.codezal/config.json` keeps it to saying a newer
one is out, `"checkForUpdates": false` stops looking, and `codezal exec` and `codezal acp` never look. On Windows, where
a running program cannot be written over, it gives the command to run once every codezal is closed. A codezal built from
source is updated from its source.

## Use

```bash
export ANTHROPIC_API_KEY=...          # or OPENAI_API_KEY, or OPENROUTER_API_KEY
codezal                               # terminal UI in the current folder
codezal exec "add a test for parse()" # one prompt; the answer on stdout, progress on stderr
codezal acp                           # ACP on stdin/stdout, for editors and other clients
codezal --agent <name>                # terminal UI on a subscription or another ACP agent (see "Driving another ACP agent")
```

`codezal exec` is for scripts and CI too. `--json` prints every event of the turn as a line of JSON on stdout
instead of the answer: `session` (its `sessionId`), `text` and `thought` as they stream, `tool_call` (`id`, `title`,
`kind`, `input`) and `tool_result` (`id`, `status`, `output`, the files it `changed`), with `parent` naming the
subagent call a call belongs to, `plan`, `usage`, `declined` for a call no one was there to allow, and last `done`
(`stopReason`, the last answer as `text`, `usage`) or `error`. `-o <file>` also writes the last answer to a file.
`--continue` (`-c`) goes on with the working folder's most recent session and `--resume <id>` with that one, so a
script can ask in steps. With `--ask`, calls that would be asked about are declined.

In the terminal UI, Enter sends a message. While the agent is working, Enter adds your message to the running turn
(the agent stops its current answer and reads it), Tab keeps it until the turn ends and then sends it, and Esc
stops the turn (messages kept with Tab then go back into the input instead of being sent). ↑ and ↓ in an empty
input bring back the messages you typed before; the last 100, from every folder, are kept in
`~/.codezal/prompt-history.jsonl`. An `@` lists the files and folders of the working folder that match what
follows it, leaving out what `.gitignore` ignores; Tab or Enter puts the chosen path in the message, and the model
reads the file itself when it needs it. A message starting with `!` runs the rest as a command in the working
folder with your shell, shown as a call of its own; what it prints goes to the model with your next message (Esc
stops it, and everything it started); begin with `!!` to send a message that starts with `!`. Ctrl+R finds an earlier message by words in it (Ctrl+R again for an older one, Enter to keep it, Esc to
put back what was there); Ctrl+G opens the message in `$VISUAL` or `$EDITOR` (`vi` without either) and takes
back what you save. Ctrl+W, Ctrl+U and Ctrl+K delete the word before the cursor, the line up to it and the line
after it; Ctrl+A and Ctrl+E go to the line's start and end, Alt+← and Alt+→ (or Alt+B, Alt+F) by words. Ctrl+V pastes a picture from the clipboard, and a picture file's path
pasted or dragged onto the terminal adds that picture; each shows as `[Image #1]` and is sent with the message. A
picture wider or taller than 2000 pixels, or larger than 3.75 MB, is sent as a smaller copy, and a model set up
without image input refuses the message, which goes back into the input. A `/` lists the commands. `/sessions`
finds, opens or deletes an earlier session; `/model` chooses a model from every connected provider, and Tab there
(or `/providers`) connects another one by its API key. `/new`, `/mode` and `/help` do what they say; Shift+Tab
goes on to the next mode (full access, ask, plan; see Modes below). `/rewind`, or
Esc twice on an empty input, goes back to one of your earlier messages (see Rewind below); `/branch` and
`/branches` open and switch between branches of the conversation (see Branches below). `/thinking` sets how hard
the model thinks in this session and in the ones opened after it, until `default` is picked (shown next to the model
once set); `/rename <title>` names the session as
`/sessions` lists it; `/copy` puts the last answer on the clipboard; `/export` saves the conversation as Markdown,
with each edit's change and each command's output, to a new `codezal-<title>.md` in the working folder or to the
file named after it (`~/` for the home folder), never over a file that is there. `/status` shows what the session
runs with in one block: codezal's version, the session, folder and branch, the model and its provider, mode,
thinking, context, tokens, cache and cost, background commands, the instruction files its prompt holds and how each
MCP server came up (connected with its tool count, or why it failed), asked of the agent anew so an `AGENTS.md`
written since, by `/init` for one, is listed. `/diff` shows the working tree's changes against HEAD, untracked files included, coloured as a diff
(`/diff <path>` keeps to one path); git runs without a shell and only reads, the first 2000 lines are shown, and
none of it goes to the model. Both work while a turn runs. `/init`, `/review` and `/goal` come from the agent, so other ACP
clients offer them too (see Behaviour worth knowing below). Answers are drawn as
Markdown. A tool call is one line, with the last lines of a command's output or a failure's message under it (a
command that only looks shows how many lines it got, as a read does); blank lines are left out of that glimpse and
each line of it keeps to one row, while a long title, and the whole output Ctrl+O shows, go on under their own text
rather than at the screen's edge; an
edit or write shows the lines it changes, numbered, added in green and removed in red, with how many of each after
its title, and shows them while it waits to be allowed, so a question to allow it shows what it does; reads, searches and fetches made one after another share one "Explored" group from the first of them on: in the
turn still running it lists each call and the thought between them on a line of its own and only grows, so nothing
leaves the screen while the model looks around (a click closes it); in a finished turn it is one line a click opens,
and so do shell commands that only look (`sed -n`, `grep`, `ls`, `git log`, `gh run view`), which the agent marks as
such; a `cd` into the working folder is left out of a command's title, since every command runs there already. A
command the model said what it does for (the `description` it gives `bash`) is headed by those words, with the command
itself dim under them; a question to allow a command always shows the command.
Once a turn has ended, its work before the answer folds into one line that counts it and, for a turn run in this
window, says how long it took ("7 steps · 1 edit, 2 commands, 2 reads · 1m 12s"), with failed calls, errors,
subagents, the latest plan, a plan offered to be carried out, and its last text when no answer follows, left in
sight; a click opens it. Ctrl+O shows every call with its whole output. The model's thoughts each take one line
that does not grow as they stream, so what is under them stays put: "Thinking" with its latest finished sentence
while it is written, then "Thought" with its first. A click opens one; Ctrl+T shows them all whole, or back on one
line each, and the choice is kept in `tui.json` in Codezal's folder. While a turn runs, a line over the input says
what it is doing (thinking, writing, the command it runs, the subagents it waits for), with a mark that keeps
turning, how long the turn has run and about how many tokens the model has written, so a long step never looks
stuck. Under it the turn's plan stays in sight, as how many steps are done and the one being worked on; a click
lists every step. The call that updates the plan has no row of its own, since the plan shows. A bar at the right edge shows where the screen is in a transcript longer than it. The keys named here are
the defaults; `tui.keys` in the config moves them (see Terminal UI settings below), and `/help` lists them as they
are bound.

## Models and providers

Codezal talks to three wire formats: OpenAI Chat Completions (which most OpenAI-compatible endpoints serve),
OpenAI Responses and Anthropic Messages. It picks a provider in this order:

1. A provider an ACP client sets with `providers/set` (`apiType` `openai` for Chat Completions,
   `_openai-responses` for Responses, `anthropic` for Messages; `_meta.model` names the model).
2. The model picked last in the terminal UI, while its provider still has a key.
3. `provider` in `~/.codezal/config.json`.
4. The first of `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` and `OPENROUTER_API_KEY` that is set.

Besides those, codezal knows Anthropic, OpenAI, OpenRouter, OpenCode Go, DeepSeek, Moonshot AI, Z.ai, xAI and Groq
by their usual key variables, and `providers` in the config file adds any other. A key typed into the terminal UI
is first checked by asking the provider for its models, then kept in `~/.codezal/auth.json`, a file only you can
read (mode 0600); Ctrl+D in the provider list forgets it. A saved key wins over the environment's.

A provider may have several keys, from several accounts: requests go with the first, and when it reaches its limit
(a 429 or 402 answer) or is refused, it rests, for the wait the provider names, a minute after a rate limit or an
hour after a spent quota, while the next key takes over at once; the first is used again as soon as it works. Keys
are kept in `auth.json` as `spares` beside the first key, and an ACP client adds or removes one with `"spare"` in
`_codezal/providers/login` (`true`) and `_codezal/providers/logout` (its place in the list); the provider list shows
each spare by its last four characters only, as the desktop app does under Settings › Connection, where Add spare
and Remove change them. An `apiKeyCommand` that prints several lines gives several keys.

**Other** in the provider list adds one at an address of your own, OpenAI or Anthropic compatible (a local server,
a gateway): it asks for its kind of API, its address, a name and its key, which may be left empty for a server that
needs none. The provider is asked for its models first and kept only when it answers (one that answers but lists none,
such as some gateways, is kept with a note saying so), in `~/.codezal/providers.json`
(in the format of `providers` below, without the key), so `config.json` stays as you wrote it; a provider of the
same id there wins. Ctrl+D on its row, pressed twice, removes it again with its key; on one of `config.json` it
only forgets the saved key. The desktop app asks the same in one form, under Settings › Connection › Other provider, and
removes one again from its row with two presses of Remove.

`CODEZAL_MODEL` overrides the model. A config file looks like this; a key is named in it, never written:

```json
{
  "model": "my-model",
  "models": ["my-model", "my-other-model"],
  "provider": { "apiType": "openai", "baseUrl": "http://localhost:11434/v1", "apiKeyEnv": "MY_KEY" },
  "providers": {
    "work": { "name": "Work gateway", "apiType": "anthropic", "baseUrl": "https://llm.example.com",
              "apiKeyEnv": "WORK_KEY", "models": ["claude-sonnet-5-5"] }
  },
  "contextWindows": { "my-model": 128000 },
  "defaultMode": "full-access",
  "thinking": "high"
}
```

Instead of a variable, `apiKeyCommand` names a command that prints the key, so it can stay in a password manager
or the system keychain: `"apiKeyCommand": "security find-generic-password -s work-llm -w"` on macOS, or
`"op read op://Private/work-llm/key"`. It runs once per start of codezal, through `sh -c` (`cmd /C` on Windows),
and wins over the variable; when it fails, the reason is shown with the config's other problems, never what it
printed. Only `config.json` may name one: a command in `providers.json`, which a client writes, is not run.

`thinking` sets how hard the model thinks: `low`, `medium`, `high`, `xhigh` or `max`. Anthropic models get it as
their effort level, with a summary of their reasoning shown; OpenAI's APIs get `reasoning_effort` (`xhigh` and
`max` become `high`). Left out, each model thinks as much as it does by default.

**Context windows.** Each model has its own: the list from [models.dev](https://models.dev) that codezal comes
with (and `codezal prices update` refreshes) gives the window of the models these providers sell, so a session that
moves to a model with a smaller window compacts in time for it. A model no list has, such as a local one, is given
its window in the config under `contextWindows`, by `provider::model` or the bare model id; `contextWindow` sets one
window for every model the config says nothing else about, over the list's. With none of these, a model is taken
to have 200,000 tokens.

**What a session costs.** Codezal comes with the prices of the models these providers sell, taken from
[models.dev](https://models.dev), and adds up what each model call costs, subagents and compaction included; the
TUI's status line shows the total, and it is kept with the session. Nothing is fetched to do this. `codezal prices
update` fetches the list anew into `~/.codezal/prices.json`, used from the next start on. A model no list has, or
one you pay another rate for, is priced in the config, in US dollars per million tokens, by `provider::model` or
the bare model id; the cache rates are the input rate when left out:

```json
{ "prices": { "work::claude-sonnet-5-5": { "input": 2, "output": 10, "cacheRead": 0.1, "cacheWrite": 2.5 } } }
```

Every model call is also added to `~/.codezal/usage.jsonl`, one line with its session, model, tokens and, when the
price is known, cost, so tokens of unpriced models are counted too. `_codezal/usage` sums it by day and by model.

**Project settings.** A session opened in a project takes the project's mode, model and thinking level. A
repository's own `.codezal/config.json` (at its root) is shared with everyone who works on it, and since a
repository is opened rather than trusted it sets only what cannot make codezal do more unasked: `model`,
`thinking`, a `defaultMode` of `ask` or `plan`, and refusals under `permissions.deny` (see Permission rules below).
Your own settings for a folder go under `projects` in `~/.codezal/config.json`, which may set all of these,
permissions to allow included, and wins over the repository's:

```json
{ "projects": { "~/work/api": { "model": "work::claude-sonnet-5-5", "defaultMode": "ask",
                                "permissions": { "allow": ["bash(cargo test *)"] } } } }
```

A session takes the entry of the folder nearest above it. A model no connected provider offers is left out, and
what a project file sets that it may not is named when the session opens.

**Hooks** run your commands at points of a turn, to check, format or log what happens. They go under `hooks` in
`~/.codezal/config.json`, or in a `projects` entry for that folder's sessions; a repository's `.codezal/config.json`
cannot set them, since they run programs:

```json
{ "hooks": {
    "beforePrompt": [{ "command": "git status --short" }],
    "beforeTool":   [{ "match": "bash", "command": "~/bin/check-command" }],
    "afterTool":    [{ "match": "edit|write", "command": "~/bin/format-changed", "timeout": 30 }],
    "afterTurn":    [{ "command": "cargo test -q >/dev/null 2>&1 || { echo 'the tests fail'; exit 2; }" }] } }
```

A hook runs in the session's folder through the shell, with the environment commands get. `CODEZAL_HOOK_INPUT`
names a JSON file with the event, the session id, the folder, and for tool events the tool's name and input (and
after it, its output and whether it failed); `CODEZAL_HOOK_EVENT`, `CODEZAL_TOOL_NAME` and `CODEZAL_SESSION_ID` say
the same in short. `match` names tools with `|` between them and `*` for any text, all tools when left out. Exit 2
is the hook speaking, with what it wrote as its words: before a prompt it refuses the prompt; before a tool it
refuses the call, and the model is told why; after a tool what it wrote is added to the result; after a turn it is
given to the model as a new message and the turn goes on (three times in a turn at most). What a `beforePrompt` hook
writes with exit 0 is added to the prompt, as it is to a message sent while the model works; other output of exit 0 is ignored. Any other exit, or a hook that runs
past its `timeout` (60 seconds by default), is logged and passed over, so a broken hook does not stop work. Hooks
run one after another, in the order given; the first to exit 2 ends the rest. `beforePrompt` hooks also see the news
a turn the agent starts on its own begins with (a background command ended, an alarm went off) and may refuse it.
Hooks do not run in subagents' prompts or turns, nor for the subagent call itself; the tools a subagent calls do have
them.

**Terminal UI settings** go under `tui` in `~/.codezal/config.json`: its colours (`theme`), its keys (`keys`) and
when it tells you it waits for you (`notifications`).
A mistake there is said in the transcript and leaves that setting at its default; the UI starts all the same.

```json
{ "tui": {
    "theme": { "base": "dark", "colors": { "accent": "#88c0d0", "user": "#1e293b" }, "code": "base16-eighties.dark" },
    "keys":  { "historySearch": "ctrl+f", "newline": ["shift+enter", "alt+enter"], "sessions": "f2" },
    "notifications": "auto" } }
```

`theme` is `"auto"` (the default: `dark` or `light` by the terminal's background, as the terminal reports it or
`COLORFGBG` says), `"dark"`, `"light"`, or an object with a `base` of those, `colors` for some of its roles, and
`code`, the theme code blocks are coloured with. A colour is `"#rrggbb"`, a name (`red`, `lightcyan`, `darkgray`,
`default` for the terminal's own) or a number of the 256-colour palette; colours are brought down to what the
terminal takes, and `NO_COLOR` turns them all off. The roles:

| Role | Used for | `dark` / `light` |
|---|---|---|
| `text` | ordinary text | the terminal's own |
| `dim` | hints, borders, thoughts, line numbers | dark gray |
| `accent` | headings, group names in lists | cyan |
| `link` | links | blue |
| `code` | inline code, and code blocks in a language that is not coloured | yellow |
| `success` | finished calls, notes that something worked | green |
| `error` | errors, failed calls | red |
| `warning` | calls still running, notes in lists | yellow |
| `user` | background of your messages and of a list's selected row | `#1e293b` / `#e2e8f4` |
| `panel` | background of the command list | `#2c2e36` / `#e8e8ec` |
| `added`, `removed` | lines a change adds and removes | green, red |
| `selection` | background of text selected with the mouse | reverse video |
| `permission` | frame of a permission request | yellow |

`code` is one of the bundled code themes: `base16-ocean.dark` (`dark`'s), `base16-eighties.dark`,
`base16-mocha.dark`, `base16-ocean.light`, `InspiredGitHub` (`light`'s), `Solarized (dark)` and
`Solarized (light)`.

`keys` gives actions other keys: a key, or a list of keys, replaces the action's own (`[]` leaves it without one),
and a key given to one action is taken from the defaults of the others. A key is modifiers `ctrl`, `alt` and
`shift` and a key name joined by `+`: `a` to `z`, `0` to `9`, `enter`, `esc`, `tab`, `backspace`, `space`, `up`,
`down`, `left`, `right`, `pageup`, `pagedown`, `home`, `end`, `f1` to `f12`. Not every terminal tells every key
apart: most send Shift+Enter as Enter, and Ctrl+I as Tab. The keys apply on the transcript and its input; those
that edit the text (arrows, Ctrl+W, Ctrl+A and the like), and those of pickers, permission requests and the views
of subagents and background commands, stay as they are; only `scrollBottom` goes to the latest in those views too.
Scrolled up, a "Jump to latest" bar names its key, and a click on the bar goes there as well.

| Action | Default | What it does |
|---|---|---|
| `send` | `enter`, `ctrl+enter` | send; during a turn, add to it |
| `queue` | `tab` | during a turn, send after it |
| `newline` | `ctrl+j`, `alt+enter`, `shift+enter` | new line |
| `historySearch` | `ctrl+r` | find an earlier message by its words (again: an older one) |
| `openEditor` | `ctrl+g` | write the message in `$VISUAL` or `$EDITOR` |
| `pastePicture` | `ctrl+v` | paste a picture from the clipboard |
| `cycleMode` | `shift+tab` | next mode: full access, auto, ask, plan |
| `stop` | `esc` | stop the turn, or clear the input; twice on an empty input, go back |
| `interrupt` | `ctrl+c` | stop the turn, clear the input, or quit |
| `quit` | `ctrl+d` | quit when the input is empty |
| `pageUp`, `pageDown` | `pageup`, `pagedown` | scroll the transcript a page |
| `scrollTop`, `scrollBottom` | `ctrl+home`, `ctrl+end` (and `ctrl+l` first on macOS, which has no End key) | the oldest, the latest of the transcript |
| `toggleDetails` | `ctrl+o` | show every call and its whole output, and thoughts whole |
| `toggleThoughts` | `ctrl+t` | show thoughts whole, or on one line each |
| `sessions`, `models`, `rewind` | none | open `/sessions`, `/model`, `/rewind` |

`notifications` says when the UI notifies that codezal waits for you: a turn ended by itself (finished, failed or
stopped by a limit, but not one you stopped), a permission request, or the question whether to carry out a plan.
`"auto"` (the default) notifies only while the terminal is out of focus: the UI asks the terminal to report
focus, and one that never does gets no notices. `"always"` notifies whatever the focus, `"off"` never. One wait
sends one notice until you are back (a key, or the terminal in focus again). The notice names the folder and,
for a permission request, the start of the call's title; nothing of your messages.

The object form also picks how: `{ "when": "auto", "method": "osc9" }`. `method` is `"auto"` (the default),
`"osc9"`, `"osc777"` or `"bell"`. `auto` sends OSC 9, which iTerm2, WezTerm, Ghostty, kitty and Windows Terminal
show as a desktop notification, and the bell everywhere else, which Terminal.app shows as a badge and a bounce of
its Dock icon. Inside tmux the notice goes through tmux's passthrough, which reaches the terminal only with
`set -g allow-passthrough on`, and a bell follows it, which tmux handles itself in any case; tmux tells codezal
about focus only with `set -g focus-events on`. Inside GNU screen it is wrapped for screen to pass on.

`CODEZAL_HOME` moves the whole home folder (default `~/.codezal`).

## Behaviour worth knowing

- **Tools.** The model gets four tools and a plan: `read` (a file, 2000 lines or 50 KB at a time, or a PNG, JPEG,
  GIF or WebP picture, which goes to the model as an image), `bash` (a command, with a timeout in seconds), `edit`
  (exact replacements, each unique in the file) and `write` (a new file or a whole rewrite), plus `update_plan`.
  `question` lets the model ask you what only you can decide (an unclear requirement, a choice between
  approaches): up to four questions, each with two to six choices, and you may answer in your own words instead.
  It never needs permission and works in every mode, plan mode included. In the terminal UI the questions come one
  after another: a number or ↑↓ and Enter takes a choice, Space marks several where the model allows it, the last
  row takes typed text, and Esc dismisses them, which the model is told. `codezal exec` has no one to answer, so
  the model is told at once to decide itself and say what it assumed.
  Three read-only tools search without asking in either mode: `grep` (contents, by regex or literal text), `find`
  (paths, by glob) and `ls`. The first two skip what `.gitignore` ignores and binary files, and all three cap
  their output.
  Long command output keeps its end, where errors and results are, and the whole output is saved to a temporary
  file readable only by you, whose path the model is given. `"imageInput": false` in the config turns pictures off
  for models that cannot take them. A request carries the newest pictures that fit in 4 MB, and for DeepSeek's
  models, which take four at most, the newest four; a note stands in for each older one, so a session full of
  screenshots is not refused at every later request. `read` also gives the model a PDF whole, pages and all, up to 10 MB and 100
  pages, as does a PDF attached to a message; a request carries the newest PDFs that fit in 100 pages. A model
  gets PDFs when models.dev's list, which codezal comes with, says it reads them (on OpenCode Go, for example,
  some models do and others do not); a model the list does not have gets them only on Anthropic's and OpenAI's
  own APIs. `"pdfInput": true` sends PDFs to every model and `"pdfInput": false` to none. A model that takes none
  is told the PDF is not shown, even one switched to after the PDF was read.
- **Prompt caching.** Anthropic requests mark the system prompt and the end of the conversation for the cache, as
  do Claude models on OpenRouter; OpenAI requests carry the session id as `prompt_cache_key` so a session's turns
  reach the same cache. The TUI's status line shows how much input came from the cache. An entry lives five minutes
  from the last request that used it, so a reply after a pause writes the whole context again. `"keepCacheWarm": 30`
  in the config keeps it for 30 minutes after a turn: every four minutes the turn's last request is sent again for
  nothing but its prompt (`max_tokens: 0`), which reads the cache for a small part of a write. It stops at the next
  turn, and at the first such request that fails or finds the cache gone. An ACP client can ask per turn in
  `_meta.codezal.keepCacheWarm` of `session/prompt` (minutes, `0` for none), say for a turn it scheduled itself.
  Inside a turn the cache is kept the same way while a tool runs longer than four minutes (waiting on a person,
  another agent or a long command), for up to 30 minutes, whatever the turn asked: the call after it is certain.
  Anthropic's API only; each such request is in the usage ledger.
- **Reasoning.** Anthropic models' reasoning blocks are kept in the session and sent back unchanged, so the model
  keeps its line of thought across tool calls. If the API refuses them (the conversation before them changed, or
  the model did), the history is sent once more without them.
- **Compaction.** When the context passes the model's context window (see Context windows above) minus a reserve, or
  the provider refuses a request as too long, the older part of the conversation is replaced by notes and about the
  newest 20k tokens are kept as they are. The context is what the last call measured plus an estimate of the tool
  output added since. The reserve is 15% of the window or a full answer plus 4096 tokens, whichever is larger.
  Before a summary, the output of older tool calls is cleared, each replaced by a line naming the call, which the
  model can run again; when that leaves room enough, no summary is made and no model call is paid for. The latest
  five results, errors and results with pictures or documents stay whole. The summariser gets the old part as a
  transcript and updates the notes of an earlier compaction rather than summarising them again; a request still
  being worked on is kept word for word, and the files read and changed with `read`, `write` and `edit` are listed
  after the notes, carried from one compaction to the next. `/compact` compacts at once;
  words after it tell the summariser what to concentrate on (`/compact keep the migration plan`). `compaction` in the
  config changes this: `{"auto": false, "reserveTokens": 50000, "keepRecentTokens": 8000}` (with `auto` off it still
  happens when a request is refused as too long). `limitTokens` compacts by that size at the latest, whatever the
  window: every call pays for the whole context, so on a 1M window `{"limitTokens": 200000}` keeps calls cheaper.
- **`/init`** asks the model to explore the project (how to build, test and lint it, its layout and conventions,
  what an agent must know) and write `AGENTS.md` at the repository's root, or in the working folder outside a
  repository. An `AGENTS.md` already there is improved rather than replaced, and what a `CLAUDE.md`,
  `.cursorrules` or `.github/copilot-instructions.md` says is taken into account; words after it add to the
  instructions (`/init the release steps`). It is an ordinary turn, asked about as any other.
- **`/review [target]`** asks the model to review changes and report findings by severity, with file and line, or
  to say that nothing blocks. With no target it reviews the uncommitted changes (staged, unstaged and untracked);
  a branch reviews what HEAD has since it left that branch (`/review main`), a commit reviews that commit
  (`/review HEAD~1`), and other words say what to focus on (`/review main the error paths`). For that turn alone,
  and its subagents, `write` and `edit` are refused and commands are treated as in plan mode: one that only reads
  runs, any other is asked about, also in full access. The session's mode does not change.
- **`/goal <text>`** sets a goal the model keeps working toward: when it ends an answer without saying the goal
  is reached (`[GOAL_DONE]` on a line of its own) or that it cannot go on without you (a line starting with
  `[GOAL_BLOCKED]`), the turn goes on with a short note sending it back, up to 30 times. `/goal pause`, `/goal
  resume` and `/goal stop` hold, take up and drop it; stopping the turn drops it too. The goal is kept with the
  session, so it stands when the session is opened again.
- **Answers that stop short.** When the model ends a turn with an empty answer, or with steps of the task list it
  kept in that turn still open, it is sent back once with a note saying so, which clients show as the agent's,
  not yours. Some providers end a run of tool calls with an empty message, and an unfinished list is easily taken
  for finished work. A model that stops again after the note is let stop.
- **Rewind.** Before each of your messages and when its turn ends, the files of the project are recorded, so
  `/rewind` (or Esc twice on an empty input) can take you back to an earlier message: choose "Conversation and
  files" to put back what the turns since then changed, or "Conversation only" to keep the files. What you or
  another session changed between turns stays as it is. The conversation from that message on is removed and the
  message goes back into the input, to send again or change. `/redo` undoes the last rewind, files included,
  until you send the next message. Files are recorded only inside a git repository (not in your home folder or
  `/`), in a separate git store under `~/.codezal/snapshots/` that leaves your repository's own history, index and
  stash alone; what the repository ignores (`.gitignore`, `.git/info/exclude`) is not recorded, nor are changes
  outside the repository. Recordings are kept 30 days. A recording that fails or takes longer than 20 seconds
  turns recording off for the rest of the session, and the conversation can still be rewound. Subagents record
  nothing, and a rewind is refused while a turn is running.
- **Branches.** `/branch` lists your messages; choosing one starts a new session with the conversation before it,
  opens it, and puts the message in the input to send again or change. The conversation you branched from stays as
  it was, and `/branches` lists every branch of the conversation as a tree to switch between; `/sessions` marks
  them too. Switching closes the session left, as opening any session does, so its background commands stop. Branching and switching change the conversation only, never your files: what is on disk is what the
  last turn of any branch left, and `/rewind` is the way to put files back. In a branch, the messages it copied
  cannot take the files back (their recordings belong to the other conversation), and its subagents can be
  looked at but not continued. A branch starts its own cost at zero, and deleting the conversation it came from
  leaves the branch.
- **Modes.** `full-access` (the default) runs tools without asking. `ask` asks before shell commands, file writes and
  MCP tool calls; a declined call fails and the model carries on. "Always allow" (`a`) is kept for the project (see
  Permission rules below), so the next session there does not ask again. For a file
  or MCP tool it covers that tool; for a shell command it covers commands that start with the same words, which the
  question shows: `git push origin main` gives `git push *`, `ls -la` gives `ls *`, and `cargo build && cargo test`
  needs both `cargo build *` and `cargo test *`. An interpreter's rule names its script or module:
  `python3 manage.py migrate` gives `python3 manage.py *` and `python3 -m pytest` gives `python3 -m pytest *`, so
  one approved script never lets any code run; code given inline (`python3 -c`, `node -e`) or behind another flag is
  asked about every time. A command whose words may not say what it runs is asked about
  every time and is never offered "always": substitutions such as `$(...)`, subshells, heredocs, redirects into
  files, variables or assignments in front of the program, and programs that run another command (`sudo`, `env`,
  `xargs`, `sh -c`, `find`).
  `ask` also asks before any tool reaches outside the working folder and the repository it is in, since what is read
  goes to the model provider: `read`, `grep`, `find` and `ls` on another path, an edit there, or a command whose
  arguments name one (`cat ~/.ssh/config`, `ls ../other`, `cp x /tmp`). Paths are compared after following links
  and `..`; the skill folders and the folder of saved command output count as inside. "Always" then also covers
  that path's repository, or its folder when it is in none, and is not offered when that would be the home folder
  or the root; an argument that names a place through a variable (`$HOME/x`) is asked about every time.
  `auto` asks about the same calls as `ask`, but first shows each to a reviewer, the session's own model, which
  sees what you wrote in the session and the call, not the agent's reasoning or what tools returned. A call it judges
  an ordinary step toward your request runs without a question; one that deletes or overwrites work, pushes,
  publishes, touches secrets, changes the system, runs downloaded code or goes beyond what you asked is put to you
  as in `ask`, as is every call when the review fails or its answer is unclear. The question then says why it is
  asked: the reviewer's reason, or that every mode asks about it. Its yes is never remembered, and each
  review is a model call that is paid for. A repository's own config may not choose it, since it asks less than
  `ask`.
  `sandbox` (macOS only, for now) runs commands without asking inside the system's sandbox (`sandbox-exec`). A
  command there may write in the project and its git folder (a worktree's too), the temporary folders and the
  package managers' caches, and nowhere else; it cannot read Codezal's own folder, where the API keys are, or the
  usual credential folders (`~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.kube`, `~/.docker`, `~/.netrc`, `~/.config/gh`),
  however a path to them is spelled, nor change the repository's settings, hooks and pointers (`.git/config`,
  `.git/hooks`, `.git/commondir`), which `git` follows outside the sandbox. The sandbox shuts writing, not reading,
  so a command naming a path outside the project and the places it may write is asked about as in `ask` (redirects
  and substitutions included, a path through a variable not); allowed, it still runs in the sandbox. What the
  project holds stays writable, so a build script or a nested repository's settings changed there are not guarded:
  they take effect when you, or a tool outside the sandbox, run them later. Edits inside the project run unasked
  too, except in a git folder, and so does `fetch` while commands may use the network; anything else is asked about
  as in `ask`, as is what every mode asks about. When the sandbox refuses part of a command (it says "Operation not
  permitted"), you are asked whether to run it again outside the sandbox, with that reason shown; a command you were
  asked about for another reason (a deletion outside the project, an upload) and allowed runs outside it. More
  folders to write in, and whether commands may reach the network (they may unless told otherwise; this machine
  stays reachable either way), go in the config:

  ```json
  { "sandbox": { "writableRoots": ["~/.gradle", "/opt/build-cache"], "network": false } }
  ```

  A command started in the background is not asked about when the sandbox refuses it; its output shows the refusal.
  Nor is a connection shut with the network off, which programs report as their own connection error (`curl: (7)
  Couldn't connect`), not as the sandbox's. A repository's own config may not choose this mode or change these
  settings.
  `plan` is for working out what to do before anything is changed. The model is told to look around, ask about
  choices that are yours, and end with a plan between `<proposed_plan>` lines. `write` and `edit` are refused, as
  is the to-do list. A shell command runs unasked only when every command in it only reads (`ls`, `cat`, `rg`,
  `git log`, `git diff` and the like, with arguments that cannot make them write or run another program). Any
  other command, a build or a test included, is asked about as in `ask`. Subagents take the mode of the session
  that started them. In the terminal UI, Shift+Tab goes through the modes, and once a turn ends with a plan you are
  asked whether to carry it out: in the mode you were in before planning, in another one, or not yet.
  In every mode a recursive or forced `rm` (`-r`, `-R`, `-f`, also through `sudo`, `sh -c`, `$(...)` or `xargs`) is
  asked about each time, never with "always", unless every path it names lies inside the working folder or its
  repository, or inside the temporary folder: `rm -rf target`, `rm -rf */dist` and `cd app && rm -rf dist` run
  (a relative path after `cd` is judged from every folder the command may be in), while `rm -rf ~`, `rm -rf .`,
  `rm -rf *`, `rm -rf ../other`, `rm -rf .git`, `rm -rf $DIR` and a relative path after `cd $X` are asked about.
  `codezal exec` has no one to ask and declines them. This catches mistakes, not a determined script: a deletion
  made by a program or a script file is not seen.
  In every mode, too, a call that reaches the file holding the API keys typed into a client (`~/.codezal/auth.json`),
  the Codezal folder itself or a pattern in it (`~/.codezal/*`) is asked about each time, never with "always", since
  what a tool reads goes to the model provider; `codezal exec` declines it. A command that searches a folder above
  it (`grep -r key ~`) is not caught.
- **Permission rules** allow or refuse calls beyond one session. The config file's `permissions` hold everywhere:

  ```json
  "permissions": {
    "allow": ["edit", "bash(cargo test *)", "web_fetch(docs.rs)"],
    "deny": ["bash(git push *)", "bash(rm -rf *)", "folder(/Users/me/secrets)"]
  }
  ```

  A rule is a tool's name (`edit`, `write`, an MCP tool's name), a shell command's first words in `bash(…)` (ending
  in ` *` for any arguments, without it for that command alone), a site in `web_fetch(…)`, or a folder in
  `folder(…)`. A refusal holds in every mode, full access included: the call fails without a question and the
  model is told a rule refused it. A command refuses when any of its parts matches (`cargo test && git push`), and
  one whose parts cannot be told apart is asked about while any command is refused. A permission spares the
  question in `ask`. "Always allow" and "Never allow" (`d`, offered for a single tool, command or site) are kept in
  `~/.codezal/permissions.json` under the project's folder (its repository, or the folder outside one), where they
  can be read and removed. A project's `.codezal/config.json` may add refusals under `permissions.deny`, but a
  repository is opened, not trusted, so its `allow` is left out; your own `projects` entry for it may set both (see
  Project settings).
- **Sessions** are JSON Lines files in `~/.codezal/sessions/`. They hold the conversation only: API keys and MCP
  headers stay out of them. Keys typed into the terminal UI are in `~/.codezal/auth.json`, readable only by you; a
  tool call that reaches it is asked about each time (see Modes). A session that stopped while a tool ran gets a
  placeholder result for that call when it is opened again.
- **Commands** run in their own process group with secrets removed from their environment (variables that look
  like keys, tokens or passwords). `GITHUB_TOKEN` and `GH_TOKEN` are among them, so a tool such as `gh` uses the
  login it stored itself (`gh auth login`). If Codezal is killed, a small watchdog process stops the commands it
  started.
- **Instructions.** Each folder from the repository root down to the working folder contributes its `AGENTS.md`, or
  its `CLAUDE.md` if it has no `AGENTS.md` (outside a repository, only the working folder's own). The global file is
  `~/.codezal/AGENTS.md`, or `~/.claude/CLAUDE.md` without one. When the agent reads a file in a subfolder, that
  subfolder's instruction file comes with the result, once per session.
- **Skills** are folders with a `SKILL.md` (YAML front matter with `name` and `description`) under `.agents/skills/`
  or `.claude/skills/` in any folder from the working folder up to the repository root, and under
  `~/.codezal/skills/`, `~/.agents/skills/` and `~/.claude/skills/`; the nearest wins when names clash. The model
  sees their names and descriptions and reads one when a task calls for it. `/skill:<name> <request>` runs one
  directly; `disable-model-invocation: true` keeps a skill for that use only. A skill named in `"off"` of
  `~/.codezal/skills.json` stays on disk but is neither offered nor run.
- **Memory.** The agent keeps what it learns about you and your projects across sessions as Markdown notes:
  `~/.codezal/memory/global/` for everything and `~/.codezal/memory/projects/<project>/` for the repository a
  session works in (its folder outside one). A note has front matter (`name`, `description`, `type`: `user`,
  `feedback`, `project` or `reference`) and the fact as its body; each folder's `MEMORY.md` lists the notes, one
  line each. Every session's system prompt says where the folders are and holds both `MEMORY.md` files (8 KB of
  each at most), so the model reads a note when it is relevant and saves one when you tell it something worth
  keeping or ask it to remember. It saves with `write` and `edit`, so the mode decides as for any file outside the
  project: plan mode refuses, `ask` asks each time. The notes are plain files to read, change or delete; `"memory": false` in `config.json`
  leaves all of it out of the prompt.
- **Background commands.** `bash` with `run_in_background` starts a command that keeps running, such as a dev
  server or a watcher, and answers at once with its id (`bg1`) and the file its output goes to. `bash_output` reads
  what it wrote since the last read, and can wait until it ends or until a text appears in it (`until: "ready"`);
  `bash_kill` stops it and everything it started. At most eight run at once. When one ends, the model is told so
  before its next call; when it ends on its own after the turn is over, the TUI starts a turn to tell the model,
  without anyone typing (one stopped by the model or the person does not). The news shows dimmed, as it is not the
  person's message. A turn the person stopped is not followed by one for news from before the stop, which goes with
  their next message instead; and after 24 such turns in a row with no message from them, the session is not woken
  until they write, so a model that keeps itself going does not run up cost unwatched. They stop when the session
  is closed or deleted, or the agent exits. In the TUI the status line counts the running ones; `/jobs` lists them,
  Enter shows one's output as it grows, and Ctrl+D in the list, or Esc twice in its output, stops it.
- **Alarms.** `schedule_wakeup` (`delay` in seconds, 30 to a day, and a `note`) sets an alarm that wakes the model
  once its turn is over: when it goes off, a turn starts with the note, or the running turn gets it. A session has
  one alarm; setting another replaces it and `cancel: true` takes it back. It lasts while the session is open and is
  not stored. Only a client that can start a turn by itself lets the model set one: in the TUI it does, and the
  status line shows when it goes off (with the day when not today); `/jobs` lists it first, where Ctrl+D takes it
  back. `codezal exec` and other
  ACP clients tell the model no alarm can be set. Subagents do not get the tool. Where the client wakes, the system
  prompt asks the model to wait for something outside (CI, a publish, a deploy) this way rather than sleeping or
  polling in a command that holds the turn: a polling loop in the background, whose end wakes it, or an alarm.
- **Web pages.** `web_fetch` reads an `http://` or `https://` address and gives the model HTML as Markdown,
  without scripts and styles (`format: "html"` keeps the HTML), in the character set the page names. It follows
  up to ten redirects on the same site and says where it landed; a redirect to another site is given back to the
  model, which fetches there with a call of its own. It reads at most 5 MB within 30 seconds (`timeout` up to
  120) and refuses pictures, PDFs and other files that are not text. Past 50 KB the model gets the start and the
  path of a file with the whole text. It is asked about in every mode but full access, since an address can carry
  what the model has read to another server, and "always allow" covers the site asked about (`docs.rs`, with or
  without `www.`), not every address. What a page, a web search or an MCP server gives back reaches the model
  between markers that say it was written by others and is data, not instructions; each block's markers carry an
  id of their own, so the text cannot end the block early, and invisible characters (zero-width, direction
  overrides, Unicode tags), which hide words from a reader but not from the model, are taken out. The terminal UI
  and editors show the content alone.
- **Web search.** `web_search` asks the model provider to search the web with its own search, in a request of its
  own to the same model, and gives the model the answer with the pages it came from. Only the Anthropic
  (`anthropic`) and OpenAI Responses (`_openai-responses`) APIs have one, and the tool is offered on their own
  endpoints (`api.anthropic.com`, `api.openai.com`). Other services speaking those APIs often leave the search out,
  so they get the tool only with `"webSearch": true` in the config; `"webSearch": false` turns it off everywhere.
  Chat Completions providers (`openai`) have no search of their own, so they get the tool only from a search engine
  in the config (below). Each search is a model request and a search the provider charges for (Anthropic: at
  most five searches a call), so it is asked about in every mode but full access, and "always allow" covers later
  searches. The tokens it uses are not counted in the session's usage.

  A search engine in the config takes the provider's place, for every provider, including those without a search;
  `"webSearch": false` still turns searching off. The model then gets a numbered list of pages (title, address,
  snippet; at most ten) instead of an answer, and reads a page with `web_fetch`:

  ```json
  "searchEngine": {"engine": "searxng", "url": "http://localhost:8888"}
  "searchEngine": {"engine": "brave"}
  ```

  A SearXNG instance must have `json` in `search.formats` of its `settings.yml`; most public instances leave it
  out. Brave's Search API takes its key from `BRAVE_SEARCH_API_KEY` or `BRAVE_API_KEY`, from the variable
  `apiKeyEnv` names, or from what `apiKeyCommand` prints. Only your own `config.json`, or a SearXNG address picked
  under Settings › Connection in the desktop app (kept in `~/.codezal/state.json`), can name an engine, not a
  project's settings, which could otherwise send every search to a server of their own; `config.json` wins.
- **Advisor.** With `"advisorModel": "provider::model"` in the config (or a model of the provider in use), the
  model gets an `advisor` tool that asks that model, usually a stronger one, for advice on its work. The call has
  no arguments: the session's conversation goes to the advisor as a transcript, with the agent's instructions
  (AGENTS.md and the rest), fitted to the advisor's context window, oldest parts shortened first. The advisor has
  no tools; its answer is the call's result, and its tokens are counted in the session's cost. Only your own
  config, or a pick under Settings › Model in the desktop app, names the model, since the whole conversation goes
  there; unset, there is no advisor.
- **Subagents.** With the `subagent` tool the model hands a task to another agent, which works in a session of its
  own and returns only its final answer: a long search stays out of the main conversation, and several subagent
  calls in one response run at the same time (four at once). A subagent starts with an empty history and the
  normal system prompt plus its agent's instructions; it has the session's tools except `subagent`, asks in the
  session's mode, and stops when you press Esc. A subagent works as long as a turn may; `subagentMaxIterations`
  in the config, or `steps` in its definition, gives it fewer model calls. It is told how many, and on its last
  one, as on the last a turn allows, it is told to answer with what it found, with no more tools. The answer ends with the subagent's `session_id`, which
  the model can pass to continue it. In the TUI each subagent is one row, those called together in one list, with
  its state, how long it has worked and how many calls it made (each one's calls under it with Ctrl+O); one waiting
  for a free place says so. A click on the row, `/agents`, or ↓ in an empty input past the last message typed
  shows its whole work, followed as it goes. There ← and → go to the other subagents, ↑ goes back, ↓ lists them
  all, and Esc twice stops that one subagent, waiting or working, while the turn and the others go on; it answers
  as cancelled with what it wrote so far. Its permission questions are asked one at a time. Its session
  is saved but not listed.

  With `"isolation": "worktree"` a subagent works in a git worktree of its own, under `.codezal/worktrees/` at the
  repository's root (ignored by the repository through a `.gitignore` there), on a branch `codezal/subagent-…`
  made from the last commit: changes not committed yet are not in it. Its answer names the branch and the files it
  changed; nothing is brought over by itself, so the model merges with its ordinary tools, which ask as the mode
  says. A worktree whose subagent changed nothing is removed with its branch. A follow-up with the `session_id`
  works in the same worktree. A worktree is not made in plan mode or in a review, and needs a repository with a
  commit.

  With `"background": true` the call returns at once and the subagent works while the turn goes on or ends; at
  most four run in the background per session. When one finishes, its answer comes to the model as news,
  `[Background subagent finished: …]`, which wakes the session as a background command's end does (in a client
  that wakes; elsewhere, as in `codezal exec`, the subagent runs in the foreground and the model is told so). No
  one can be asked for it, so what would need permission is refused and it says what is left. Its work is not
  shown under the call; its session holds it. It stops when the session is closed, when the session is stopped
  while no turn runs, when the session goes to plan mode, or alone with `_codezal/session/stop_subagent`.

  Two agents are built in: `general`, with all tools, and `explore`, which can only read and search. More are
  Markdown files under `.agents/agents/` or `.claude/agents/` (from the working folder up to the repository root)
  or `~/.codezal/agents/`, `~/.agents/agents/` and `~/.claude/agents/`, nearest first:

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

  `description` is required. `tools` (all tools when left out) also takes the names other agents' definition
  files use, such as `Read`, `Glob` or `Bash`. `model` is used when it is the default model or listed in
  `models`; otherwise the session's model is. `steps` gives it its own number of model calls, at most
  a turn's `maxIterations` (200 by default). A file can replace a built-in agent by taking its name.
- **MCP.** Servers listed under `mcpServers` in `~/.codezal/config.json` join every session, in the TUI, in
  `codezal exec` and in editors; an ACP client can name more in `session/new`, and its own wins when a name is taken
  twice. Their tools appear as `mcp__<server>__<tool>`. A server is a program to start or a streamable HTTP
  endpoint; `${VAR}` in `env` and `headers` is filled in from the environment, so tokens stay out of the file, and
  a server whose variable is not set is left out with a warning. `"enabled": false` (or `"disabled": true`) turns
  one off, and `cwd` starts a program in another folder, relative to the session's. A server written wrong, that
  fails to start within 20 seconds, or whose tools cannot be listed is left out on its own: the session still
  starts, and the TUI shows why as an error line (the log has it too).

  `enabledTools` and `disabledTools` (names, `*` for any text) choose which of a server's tools the model gets; a
  name that matches none of its tools is shown as a problem, since it is most likely a typo. `startupTimeout` and
  `toolTimeout` give, in seconds, how long it may take to start and list its tools (20 by default) and how long one
  call may take (600 by default). A server's prompts become commands, `/mcp:<server>:<prompt>` (anything but letters,
  digits, `-` and `_` in a name turned into `_`): `name=value` words fill arguments by name and the rest of the line
  fills the others in order, the last taking all that is left; a missing required argument fails the message and
  says what the prompt takes. The server's messages replace the command line, an assistant's marked as such. When
  servers offer resources, the model gets `list_mcp_resources` and `read_mcp_resource`, asked about as MCP tools are;
  binary contents are named, not given, and a read gives at most 100,000 characters.

  Every tool's definition goes with every request, and a few servers can bring hundreds of tools that would fill
  much of the context before the conversation starts. So once the servers' tools would take more than about 20k
  tokens (or a tenth of a smaller window), they are held back: the model gets `tool_search`, whose description names each held tool by server and
  whose result gives the definitions of the tools it finds, and `call_tool`, which runs one of them by name, with
  the tool's own permission questions. The tool list stays the same for the whole session, since a provider caches
  a request's start and a changed list would make it write the whole context again. `"toolSearch": true` holds
  them back always, `false` never. An ACP client can name tools that are always declared in
  `_meta.codezal.directTools` of `session/new` and `session/resume` (full names, `*` for any text).

  `codezal mcp add <name> -- <command> [args]` (with `--env NAME=VALUE` and `--cwd`) or `codezal mcp add <name>
  --url <url>` (with `--header "Name: value"`) adds a server to every session; `--force` replaces one added before.
  These are kept in `~/.codezal/mcp.json`, owner-only, so `config.json` stays as you wrote it, and a name there wins
  over the same name in `mcp.json`. `codezal mcp list` shows the servers a session in the current folder could use,
  where each is named and why one is not used, with the names of its variables and headers but not their values;
  `codezal mcp remove <name>` removes one added with `add`.

  An HTTP server that wants a sign-in answers 401, and the session says so. `codezal mcp login <name>` signs in as
  MCP's authorization asks: it finds the authorization server from the server's metadata, registers codezal there,
  opens the browser (and prints the address) for you to sign in, and takes the token through a page on
  `127.0.0.1`. The token is kept in `~/.codezal/mcp-auth.json`, owner-only and for that URL alone; sessions send it
  and renew it when it runs out. `codezal mcp logout <name>` forgets it. An authorization server that does not let
  clients register themselves is not supported yet, and a server's own `Authorization` header wins over a sign-in.

  A repository can list servers in a `.mcp.json` at its root, in the same format. They are not started until you
  allow them: when the TUI opens in that repository it lists them, with the command each runs, and asks once. The
  answer is kept in `~/.codezal/trusted-mcp.json` with the file's exact contents, so any change to `.mcp.json`
  asks again. Editors and `codezal exec` use the project's servers only after they were allowed in the TUI. A
  project server takes the place of one with the same name in `config.json`.

  ```json
  {
    "mcpServers": {
      "github": { "command": "github-mcp-server", "args": ["stdio"], "env": { "GITHUB_TOKEN": "${GITHUB_TOKEN}" } },
      "docs": { "url": "https://example.com/mcp", "headers": { "Authorization": "Bearer ${DOCS_TOKEN}" } }
    }
  }
  ```
- **Code in answers.** A fenced code block is coloured by the language its fence names (`rust`, `py`, `ts`,
  `sh`, `json`, `diff` and the other languages of the bundled grammars; TypeScript is coloured as JavaScript) once
  its closing fence has arrived; until then, and in a language without a grammar, it is drawn in the plain code
  colour. The colours come from the theme's `code` theme, on the terminal's own background.
- **Network.** Codezal sends no telemetry; it talks to the model provider and the MCP servers you configure, and the
  terminal UI asks npm for a newer release at each start and hourly (`"checkForUpdates": false` stops it).

## ACP

`codezal acp` implements ACP v1: `initialize`, `session/new`, `session/load` (replays the history),
`session/resume`, `session/list`, `session/close`, `session/delete`, `session/prompt`, `session/cancel`,
`session/set_mode`, `session/set_config_option` (`model`, `mode`, and `thinking`, of the `thought_level` category:
`default` or one of the `thinking` levels above, for the session until it is opened again, its subagents included;
a session opened later starts with the level picked last, kept in `~/.codezal/state.json` beside the model, unless
its project names one),
`session/request_permission`, and the provider
methods `providers/set`, `providers/list` and `providers/disable`. Rewind uses `_codezal/session/checkpoints`
(`{sessionId}` → your messages, each with whether its files can be restored), `_codezal/session/rewind`
(`{sessionId, index, files}` → the message text and the paths put back) and `_codezal/session/redo` (→ the paths
put back); the last two replay the history as `session/update`s before they answer. `_codezal/session/fork`
(`{sessionId, index}` → `{sessionId, text}`) starts a branch with the conversation before that message, for the
client to open with `session/load`; `session/list` names the session a branch came from in
`_meta.codezal.branchOf`. `_codezal/session/rename` (`{sessionId, title}`) gives a session a title in place of
the one taken from its first message, and says so in a `session_info_update`. A new session is titled by its
first message's first line at once; after the model's first answer, the session's model writes a title of a few
words from that message and the answer, sent in another `session_info_update` unless the session was renamed
meanwhile. That is one more small model call per session; `"autoTitle": false` in the config leaves the first
line, and an unattended client (`codezal exec`) never asks for it. `_codezal/settings` gives four settings a client may
pick (`autoTitle`, `advisorModel`, `searxngUrl` and `defaultMode`), each `{value, fixed}`, and
`_codezal/settings/set` (`{key, value}`, null to forget) picks one; picks are kept in `~/.codezal/state.json` under
`settings`, as `config.json` is never rewritten, and the same setting in `config.json` wins (`fixed`). A pick holds
for sessions opened after it, and for the advisor and the search engine from the next turn. `_codezal/session/goal` (`{sessionId, action}`, action
`pause`, `resume` or `stop`) changes the goal without a turn; `session_info_update`'s `_meta.codezal.goal`
(`{text, iter, maxIter, paused}`, or null with `goalEnded`: `done`, `blocked`, `maxIter` or `stopped`) tells each
change, and the goal again when a session is opened. `_codezal/session/side` (`{sessionId}` → `{sessionId}`) starts a side chat: a
new session holding the conversation as it is now, a running turn's included, to ask about it without touching it.
It runs in plan mode and is not listed; a session keeps one, so starting another deletes the one before, and
deleting the session deletes it. `_codezal/session/promote` (`{sessionId}`) makes it a session of its own, listed
and in the mode new sessions start in. `_codezal/session/review` (`{sessionId}` → `{review}`) has the files
the last five turns wrote or edited, ten at most, reviewed by the built-in read-only agent in a subagent session
the client is not told of; `review` is `{id, at, files, findings}`, each finding `{id, class: bug | risk | nit,
title, description, file, line, evidence}`, or null when those turns changed no file. Reviews are kept in
`reviews.jsonl` in the Codezal home: `_codezal/session/reviews` (`{sessionId}` → `{review}`) gives a session's
last one again, and `_codezal/review/verdict` (`{sessionId, findingId, verdict: real | falsePositive}`) records
what the person said of a finding, which it then carries as `verdict`. `_codezal/memory/list` (`{cwd}` →
`{enabled, global, project}`, each `{dir, notes}`, a note `{file, name, description, type, body}`),
`_codezal/memory/save` (`{cwd, scope: global | project, file?, name, description, type, body}` → `{note}`; with
`file` it changes that note) and `_codezal/memory/remove` (`{cwd, scope, file}`) show and change the memory's
notes for a working folder. `_codezal/skills/list` (`{cwd}` → `{dir, skills}`, a skill `{name, description,
path, scope: project | codezal | user, enabled, commandOnly}`) lists the skills found for a working folder, and
`_codezal/skills/set` (`{name, enabled}`) turns one off or on again; open sessions then announce their commands
again. `_codezal/usage` (`{days?}` → `{today, month, monthStart, days, models}`) sums the usage ledger in the
machine's local days: `days` holds each of the last `days` days (30 when left out), `models` the calendar month by
model, and every sum is `{calls, input, output, cacheRead, cacheWrite, usd, unpriced}`, where `usd` leaves out the
`unpriced` calls. A `subagent` tool call carries
`_meta.codezal.subagent: true`, and `subagentSessionId` once its session is known; `_codezal/session/history`
(`{sessionId, subagentId}` → `{updates}`) returns that subagent's history as the updates that replay it, while it
runs and after. `_codezal/session/stop_subagent` (`{sessionId, toolCallId}` → `{}`) stops the subagent of one
call of the running turn, one still waiting for a place included, and leaves the turn going. A `bash` call whose
commands only look around, a `cd` among them aside, carries `_meta.codezal.looksOnly: true`, for a client to show it
with the reads; it changes nothing about when the call is asked about.
`_codezal/session/jobs` (`{sessionId}` → `{jobs}`, each with `id`, `command`, `path`, `seconds`, `bytes`, and
`ended` once it has) lists the session's background commands, and `_codezal/session/stop_job` (`{sessionId, id}` →
`{ended}`) stops one; `jobs` also gives the `alarm` while it waits (`{seconds, note}`), and
`_codezal/session/cancel_alarm` (`{sessionId}` → `{}`) takes it back. A client that says `_meta.codezal.wake: true`
in `initialize`'s `clientCapabilities` (advertised in `agentCapabilities._meta.codezal.wake`) gets the notification
`_codezal/session/wakeup` (`{sessionId}`) when a session with no turn running has news for the model (a
background command ended on its own, or the alarm went off), and answers with the request `_codezal/session/wake`
(`{sessionId}` → what `session/prompt` gives) when it can take a turn: the news goes in as a message, shown to the
client as a `user_message_chunk` with `_meta.codezal.news: true` (as is news in a history `session/load` replays),
and with none left the turn ends at once and its answer says `_meta.codezal.woke: false`. Mid-turn messages use `_session/steering`
(`{sessionId, prompt}` → `{outcome: "injected"}`), advertised in `agentCapabilities._meta.steering.supported`.
`session/new`, `session/load` and `session/resume` take instructions for the system prompt in
`_meta.codezal.instructions` (a string, added after the instruction files and not stored, so send them each time the
session is opened), advertised in `agentCapabilities._meta.codezal.instructions`. A
provider that rejects the key ends the prompt with error `-32000` and `data.reason: "provider_auth"`.
`usage_update` carries the session's `cost` so far once a model with a known price was used; `session/load` and
`session/resume` send one before they answer. The answers to `session/new`, `session/load` and `session/resume`
list in `_meta.codezal.instructionFiles` the instruction files the system prompt holds and in
`_meta.codezal.mcpServers` each MCP server with its `name`, `state` (`connected` or `failed`), `tools` and an
`error` when there is one. `available_commands_update` announces `compact`, `init`, `review`, the skills and the
MCP servers' prompts, each with a description and an input hint.
The `question` tool asks a client that says `_meta.codezal.question: true` in `initialize`'s `clientCapabilities`
with the agent-to-client request `_codezal/session/question` (`{sessionId, toolCallId, questions}`, each question
with `question`, an optional `header`, `options` of `{label, description?}` and `multiple` → `{outcome:
"answered", answers}`, an answer per question with the `selected` labels and the person's own `text`, or `{outcome:
"cancelled"}`); the agent advertises it in `agentCapabilities._meta.codezal.question`. Any other client, or one that
answers that request with an error, is asked each question with `session/request_permission`: one `allow_once`
option per choice and a `reject_once` one to skip it, so only one choice and no typed answer can be given there. A
client that says `_meta.codezal.interactive: false` runs unattended and is not asked at all.

### Driving another ACP agent

The terminal UI can drive another ACP agent in place of Codezal's own. `/providers` lists, between the providers
connected and those not, the subscriptions: Claude, ChatGPT and Gemini, each through the vendor's own program, which
signs in with its own login under its own terms (`claude-agent-acp` with Claude Code's, `codex-acp` with Codex's,
`agy acp` with Antigravity's). Choosing one starts that program and opens a new session with it; the agent in use is
kept until it answers. A program that is not installed is named with the command that installs it and the one that
signs in to it; Codezal installs neither itself, since the program is of no use before its sign-in. Codezal's
providers stay listed there while another agent is in use: picking one goes back to Codezal for it. The agent picked there is the one the next `codezal`
starts with, unless `--agent`, `--model` or `--resume` asks for another; when it does not start, Codezal's own
starts in its place and says why. Codezal never signs in for these programs, reads no
token of theirs and asks for no password.

Other agents are named in `agents` in `~/.codezal/config.json`, with the program to start, its arguments and any
variables to set for it; `/providers` lists them under the subscriptions. An entry named `claude`, `chatgpt` or
`gemini` takes that subscription's place. `codezal --agent <name>` starts the UI on one of them, or on a
subscription (the desktop app takes the same `--agent <name>`, for new chats). The desktop app runs Codezal's own
agent always and another beside it: its home screen's model list holds Codezal's providers and every installed
subscription and configured agent, and picking a model of one starts the new chat there. Each chat stays on the agent
it started on and is listed with Codezal's own; the window keeps which chats are another agent's in
`~/.codezal/desktop-chats.json`, since that agent lists every session of its program. The agent picked last is the
one new chats start on, also set under Settings › Connection › Subscriptions; the desktop's own choice, kept apart
from the terminal UI's:

```json
{
  "agents": {
    "example": { "command": "example-agent-acp", "args": ["--stdio"], "env": { "EXAMPLE_LOG": "1" } }
  }
}
```

Only your own config file can name an agent; a repository's `.codezal/config.json` cannot, since an entry is a
program to run. The agent's stderr goes to `~/.codezal/logs/agent-<name>.log`. An agent that does not answer
`initialize` within two minutes, or answers for another version of ACP than 1, is stopped with the reason.

That agent does the work with its own tools, settings and account, so Codezal's modes, guards, rewinding, background
commands and providers do not apply, and the status line shows the agent's name. The UI offers what the agent said it
has in `initialize`: the commands only Codezal's agent carries out (`/rewind`, `/redo`, `/branch`, `/branches`,
`/rename`, `/jobs`, `/agents`) are left out, and so are `/sessions` and `/resume` when it cannot list
or open stored sessions. `/model` lists the models from the session's options, or from its `models` for an agent
that lists them there and switches with `session/set_model`. `/thinking` sets the option of category `thought_level`,
whatever the agent calls it. `/help` stays the UI's own, with the agent's commands
among the rest. A message sent during a turn waits for the turn's end unless the agent takes `_session/steering`,
and pictures are left out of messages when it takes none. Codezal never signs in on the agent's behalf: when the agent asks to be signed in (error `-32000`), the UI
shows the ways the agent lists, to be done in the agent's own program, under that program's terms.

## Development

```bash
cargo test -p codezal-core          # one crate
cargo test -p codezal --test conformance
```

The end-to-end tests need `python3`, and fail without it; `CODEZAL_SKIP_PYTHON_TESTS=1` skips them. The rewind tests
need `git` in the same way, and `CODEZAL_SKIP_GIT_TESTS=1` skips them. `tools/acp-record` holds scripted providers
and a recorder that runs fixed scenarios against an ACP agent; `fixtures/` holds recordings of two other ACP agents.
The conformance test runs the same scenarios against `codezal acp` and checks that the order of messages, tool status
changes, stop reasons, errors and session replay match what those agents do.

`rust-toolchain.toml` pins the Rust that builds and lints Codezal, here and in CI, so clippy finds the same things
in both. `git config core.hooksPath .githooks` turns on a pre-push hook that runs CI's lint before a branch is
pushed: formatting, clippy, the version check, and clippy for Windows on the crates that build for it on another
system, once `rustup target add x86_64-pc-windows-msvc` has added that target. The tests stay in CI.

| Path | What |
| --- | --- |
| `crates/protocol` | JSON-RPC framing and ACP v1 types |
| `crates/exec` | Shell commands in their own process groups, the watchdog, environment scrubbing |
| `crates/providers` | Chat Completions, Responses and Anthropic Messages clients over one history format |
| `crates/store` | Session files |
| `crates/tools` | Built-in tools and the MCP client |
| `crates/core` | Sessions, the turn loop and the ACP server |
| `crates/client` | ACP client that runs `codezal acp` as a child |
| `crates/tui` | Terminal UI |
| `apps/codezal` | The `codezal` binary |
| `npm/` | npm launcher and packaging scripts |

### Releasing

The command line tool and the desktop app share one version, from 2.2.0 on.

1. Set the version in `Cargo.toml` (`[workspace.package]`), in `apps/desktop/Cargo.toml`, and in
   `npm/codezal/package.json` with its `optionalDependencies`. `node npm/scripts/check-versions.mjs` fails while any of
   them differ; the pre-push hook and CI's lint job run it. Commit to `main`.
2. Run the `release-build` workflow from `main` with "publish" ticked. It builds the five platform packages and the
   main package, then publishes them to npm. npm trusts this workflow for every Codezal package (trusted
   publishing), so no npm token or one-time password is involved, and each package gets a provenance statement.
   A version already on npm is skipped, so a run that fails halfway can be run again.
3. Tag the commit `v<version>` and open its GitHub release.
4. Make the macOS disk image with `apps/desktop/scripts/package-macos.sh` on a Mac with a Developer ID certificate
   and a notarytool keychain profile (`xcrun notarytool store-credentials codezal-notary --team-id <team>`, once).
   It builds the window and the `codezal` agent from the same checkout, puts the agent inside `Codezal.app`, signs
   and notarizes both the app and its disk image, and leaves `apps/desktop/dist/Codezal-<version>-<arch>.dmg`.
   Attach it to the release.
5. Run the `desktop` workflow by hand with `release` set to the tag. It builds the Windows zip and the Linux
   tar.gz and AppImage, each with the agent beside the window, and attaches them to the release. These packages
   are not signed yet, so the workflow adds a line saying so to the release notes.

The desktop app looks for a newer release among both `v<version>` tags and the older `desktop-v<version>` tags, and
offers the package for its own system. A `v*` release without a window package is passed over.

Every version has one release, holding the npm notes and every desktop package. 2.2.0 is the one exception to the
tag: the window up to 2.1.0 looks only at `desktop-v*` tags, so 2.2.0 is released as `desktop-v2.2.0` alone. From
2.3.0 on releases are tagged `v<version>`.

## License

MIT License, see [LICENSE](LICENSE) and [NOTICE](NOTICE).

## Trademark

The name "Codezal" and the Codezal logo are trademarks of Esmworks and are not licensed under the MIT License.
Forks and redistributions must use a different name and logo.
