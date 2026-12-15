# Modes and permissions

This page covers the permission modes, the permission rules that allow or refuse calls beyond one session, how
commands run and what they can see, and what Codezal sends over the network.

## Modes

There are five modes: `full-access`, `ask`, `auto`, `sandbox` and `plan`.

| Mode | What it does |
| --- | --- |
| `full-access` (the default) | Runs tools without asking. |
| `ask` | Asks before shell commands, file writes and MCP tool calls, and before any tool reaches outside the working folder and its repository. |
| `auto` | Asks about the same calls as `ask`, but first shows each to a reviewer, the session's own model. |
| `sandbox` | macOS only, for now. Runs commands without asking inside the system's sandbox (`sandbox-exec`). |
| `plan` | For working out what to do before anything is changed. |

In the terminal UI, Shift+Tab goes through the modes. Subagents take the mode of the session that started them.

### full-access

`full-access` is the default and runs tools without asking. The guards listed under "Asked about in every mode" below
still apply.

### ask

`ask` asks before shell commands, file writes and MCP tool calls. A declined call fails and the model carries on.

#### Always allow

"Always allow" (`a`) is kept for the project (see [Permission rules](#permission-rules)), so the next session there
does not ask again.

- For a file or MCP tool it covers that tool.
- For a shell command it covers commands that start with the same words, which the question shows:
  - `git push origin main` gives `git push *`.
  - `ls -la` gives `ls *`.
  - `cargo build && cargo test` needs both `cargo build *` and `cargo test *`.
- An interpreter's rule names its script or module: `python3 manage.py migrate` gives `python3 manage.py *` and
  `python3 -m pytest` gives `python3 -m pytest *`, so one approved script never lets any code run. Code given inline
  (`python3 -c`, `node -e`) or behind another flag is asked about every time.

A command whose words may not say what it runs is asked about every time and is never offered "always":

- substitutions such as `$(...)`
- subshells
- heredocs
- redirects into files
- variables or assignments in front of the program
- programs that run another command (`sudo`, `env`, `xargs`, `sh -c`, `find`)

#### Paths outside the working folder

`ask` also asks before any tool reaches outside the working folder and the repository it is in, since what is read
goes to the model provider:

- `read`, `grep`, `find` and `ls` on another path
- an edit there
- a command whose arguments name one (`cat ~/.ssh/config`, `ls ../other`, `cp x /tmp`)

Paths are compared after following links and `..`; the skill folders and the folder of saved command output count as
inside.

"Always" then also covers that path's repository, or its folder when it is in none, and is not offered when that
would be the home folder or the root. An argument that names a place through a variable (`$HOME/x`) is asked about
every time.

### auto

`auto` asks about the same calls as `ask`, but first shows each to a reviewer, the session's own model. The reviewer
sees what you wrote in the session and the call, not the agent's reasoning or what tools returned.

- A call it judges an ordinary step toward your request runs without a question.
- A call that deletes or overwrites work, pushes, publishes, touches secrets, changes the system, runs downloaded code
  or goes beyond what you asked is put to you as in `ask`, as is every call when the review fails or its answer is
  unclear.
- The question then says why it is asked: the reviewer's reason, or that every mode asks about it.
- Its yes is never remembered, and each review is a model call that is paid for.
- A repository's own config may not choose it, since it asks less than `ask`.

### sandbox

`sandbox` (macOS only, for now) runs commands without asking inside the system's sandbox (`sandbox-exec`).

#### What a command can do

- It may write in the project and its git folder (a worktree's too), the temporary folders and the package managers'
  caches, and nowhere else.
- It cannot read Codezal's own folder, where the API keys are, or the usual credential folders (`~/.ssh`, `~/.aws`,
  `~/.gnupg`, `~/.kube`, `~/.docker`, `~/.netrc`, `~/.config/gh`), however a path to them is spelled.
- It cannot change the repository's settings, hooks and pointers (`.git/config`, `.git/hooks`, `.git/commondir`),
  which `git` follows outside the sandbox.

#### What is still asked about

The sandbox shuts writing, not reading, so a command naming a path outside the project and the places it may write is
asked about as in `ask` (redirects and substitutions included, a path through a variable not). Allowed, it still runs
in the sandbox.

What the project holds stays writable, so a build script or a nested repository's settings changed there are not
guarded: they take effect when you, or a tool outside the sandbox, run them later.

Edits inside the project run unasked too, except in a git folder, and so does `fetch` while commands may use the
network. Anything else is asked about as in `ask`, as is what every mode asks about (see
[Asked about in every mode](#asked-about-in-every-mode)).

#### When the sandbox refuses

When the sandbox refuses part of a command (it says "Operation not permitted"), you are asked whether to run it again
outside the sandbox, with that reason shown. A command you were asked about for another reason (a deletion outside
the project, an upload) and allowed runs outside it.

A command started in the background is not asked about when the sandbox refuses it; its output shows the refusal.
Nor is a connection shut with the network off, which programs report as their own connection error (`curl: (7)
Couldn't connect`), not as the sandbox's.

#### Settings

More folders to write in, and whether commands may reach the network (they may unless told otherwise; this machine
stays reachable either way), go in the config:

  ```json
  { "sandbox": { "writableRoots": ["~/.gradle", "/opt/build-cache"], "network": false } }
  ```

A repository's own config may not choose this mode or change these settings.

### plan

`plan` is for working out what to do before anything is changed.

- The model is told to look around, ask about choices that are yours, and end with a plan between `<proposed_plan>`
  lines.
- `write` and `edit` are refused, as is the to-do list.
- A shell command runs unasked only when every command in it only reads (`ls`, `cat`, `rg`, `git log`, `git diff` and
  the like, with arguments that cannot make them write or run another program). Any other command, a build or a test
  included, is asked about as in `ask`.
- In the terminal UI, once a turn ends with a plan you are asked whether to carry it out: in the mode you were in
  before planning, in another one, or not yet.

### Asked about in every mode

#### Recursive or forced `rm`

In every mode a recursive or forced `rm` (`-r`, `-R`, `-f`, also through `sudo`, `sh -c`, `$(...)` or `xargs`) is
asked about each time, never with "always", unless every path it names lies inside the working folder or its
repository, or inside the temporary folder.

| Run without a question | Asked about |
| --- | --- |
| `rm -rf target` | `rm -rf ~` |
| `rm -rf */dist` | `rm -rf .` |
| `cd app && rm -rf dist` | `rm -rf *` |
| | `rm -rf ../other` |
| | `rm -rf .git` |
| | `rm -rf $DIR` |
| | a relative path after `cd $X` |

A relative path after `cd` is judged from every folder the command may be in.

`codezal exec` has no one to ask and declines them. This catches mistakes, not a determined script: a deletion made by
a program or a script file is not seen.

#### The API keys file and the Codezal folder

In every mode, too, a call that reaches the file holding the API keys typed into a client (`~/.codezal/auth.json`),
the Codezal folder itself or a pattern in it (`~/.codezal/*`) is asked about each time, never with "always", since
what a tool reads goes to the model provider; `codezal exec` declines it. A command that searches a folder above it
(`grep -r key ~`) is not caught.

## Permission rules

Permission rules allow or refuse calls beyond one session. The config file's `permissions` hold everywhere:

  ```json
  "permissions": {
    "allow": ["edit", "bash(cargo test *)", "web_fetch(docs.rs)"],
    "deny": ["bash(git push *)", "bash(rm -rf *)", "folder(/Users/me/secrets)"]
  }
  ```

A rule is one of:

- a tool's name (`edit`, `write`, an MCP tool's name)
- a shell command's first words in `bash(…)`, ending in ` *` for any arguments, without it for that command alone
- a site in `web_fetch(…)`
- a folder in `folder(…)`

### Refusals

A refusal holds in every mode, full access included: the call fails without a question and the model is told a rule
refused it. A command refuses when any of its parts matches (`cargo test && git push`), and one whose parts cannot be
told apart is asked about while any command is refused.

### Allowing

A permission spares the question in `ask`.

### Where they are kept

"Always allow" and "Never allow" (`d`, offered for a single tool, command or site) are kept in
`~/.codezal/permissions.json` under the project's folder (its repository, or the folder outside one), where they can
be read and removed.

### Project config

A project's `.codezal/config.json` may add refusals under `permissions.deny`, but a repository is opened, not trusted,
so its `allow` is left out. Your own `projects` entry for it may set both (see
[Project settings](configuration.md)).

## Commands' environment

Commands run in their own process group with secrets removed from their environment (variables that look like keys,
tokens or passwords). `GITHUB_TOKEN` and `GH_TOKEN` are among them, so a tool such as `gh` uses the login it stored
itself (`gh auth login`). If Codezal is killed, a small watchdog process stops the commands it started.

## Network

Codezal sends no telemetry; it talks to the model provider and the MCP servers you configure, and the terminal UI asks
npm for a newer release at each start and hourly (`"checkForUpdates": false` stops it).
