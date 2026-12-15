# The terminal UI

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
