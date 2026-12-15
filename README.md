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
  (see [ACP](guide/acp.md)).
- **Mistakes can be undone.** In a git repository, `/rewind` takes the conversation and the files back to an earlier
  message, and `/redo` brings them forward again. The recordings live in a store of their own, so your repository's
  history, index and stash are left alone (see [Rewind](guide/commands.md#rewind))).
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
(`python3 -c`, `node -e`). [Modes](guide/permissions.md#modes) has the details; these guards catch mistakes, not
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
codezal --agent <name>                # terminal UI on a subscription or another ACP agent (see "Driving another ACP agent" in guide/acp.md)
```

The terminal UI's keys and commands, `codezal exec`'s options and the rest are in [the guide](#guide).

## Guide

| | |
| --- | --- |
| [The terminal UI](guide/terminal-ui.md) | Sending messages, keys, commands, how a turn is shown, and the UI's settings |
| [Running codezal from scripts](guide/scripts.md) | `codezal exec`, its JSON events and options |
| [Models and providers](guide/providers.md) | Providers, keys, the config file, thinking, context windows and what a session costs |
| [Project settings and hooks](guide/configuration.md) | Settings per project, hooks, and Codezal's home folder |
| [How the agent works](guide/agent.md) | Its tools, prompt caching, reasoning, compaction and sessions |
| [Commands, rewind and branches](guide/commands.md) | `/init`, `/review`, `/goal`, undoing work and trying another way |
| [Modes and permissions](guide/permissions.md) | Full access, ask, auto, sandbox and plan, permission rules, and what leaves the machine |
| [Instructions, skills and memory](guide/context.md) | `AGENTS.md` files, skills and what the agent remembers |
| [Background commands, the web, subagents and MCP](guide/tools.md) | Commands that keep running, alarms, web pages and search, the advisor, subagents and MCP servers |
| [ACP](guide/acp.md) | `codezal acp`, its methods and extensions, and driving another ACP agent |
| [Development](guide/development.md) | Building, testing and releasing codezal |

## License

MIT License, see [LICENSE](LICENSE) and [NOTICE](NOTICE).

## Trademark

The name "Codezal" and the Codezal logo are trademarks of Esmworks and are not licensed under the MIT License.
Forks and redistributions must use a different name and logo.
