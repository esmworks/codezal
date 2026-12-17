# How the agent works

This page covers the tools the model gets, how requests use the prompt cache, how reasoning blocks are kept,
compaction of long conversations, what happens when an answer stops short, where sessions are stored, and how code in
answers is coloured.

## Tools

The model gets four tools and a plan:

| Tool | What it does |
| --- | --- |
| `read` | Reads a file, 2000 lines or 50 KB at a time, or a PNG, JPEG, GIF or WebP picture, which goes to the model as an image. |
| `bash` | Runs a command, with a timeout in seconds. |
| `edit` | Makes exact replacements, each unique in the file. |
| `write` | Writes a new file or a whole rewrite. |

Plus `update_plan`.

### Questions

`question` lets the model ask you what only you can decide (an unclear requirement, a choice between approaches): up
to four questions, each with two to six choices, and you may answer in your own words instead. It never needs
permission and works in every mode, plan mode included.

- In the terminal UI the questions come one after another: a number or ↑↓ and Enter takes a choice, Space marks
  several where the model allows it, the last row takes typed text, and Esc dismisses them, which the model is told.
- `codezal exec` has no one to answer, so the model is told at once to decide itself and say what it assumed.

### Search tools

Three read-only tools search without asking in either mode:

- `grep` searches contents, by regex or literal text.
- `find` searches paths, by glob.
- `ls`.

The first two skip what `.gitignore` ignores and binary files, and all three cap their output.

### Long output

Long command output keeps its end, where errors and results are, and the whole output is saved to a temporary file
readable only by you, whose path the model is given.

### Pictures

`"imageInput": false` in the config turns pictures off for models that cannot take them.

A request carries the newest pictures that fit in 4 MB, and for DeepSeek's models, which take four at most, the newest
four. A note stands in for each older one, so a session full of screenshots is not refused at every later request.

### PDFs

`read` also gives the model a PDF whole, pages and all, up to 10 MB and 100 pages, as does a PDF attached to a
message. A request carries the newest PDFs that fit in 100 pages.

- A model gets PDFs when models.dev's list, which codezal comes with, says it reads them (on OpenCode Go, for example,
  some models do and others do not).
- A model the list does not have gets them only on Anthropic's and OpenAI's own APIs.
- `"pdfInput": true` sends PDFs to every model and `"pdfInput": false` to none.
- A model that takes none is told the PDF is not shown, even one switched to after the PDF was read.

## Prompt caching

Anthropic requests mark the system prompt and the end of the conversation for the cache, as do Claude models on
OpenRouter. OpenAI requests carry the session id as `prompt_cache_key` so a session's turns reach the same cache. The
TUI's status line shows how much input came from the cache.

### Keeping the cache warm

An entry lives five minutes from the last request that used it, so a reply after a pause writes the whole context
again.

`"keepCacheWarm": 30` in the config keeps it for 30 minutes after a turn: every four minutes the turn's last request
is sent again for nothing but its prompt (`max_tokens: 0`), which reads the cache for a small part of a write. It
stops at the next turn, and at the first such request that fails or finds the cache gone.

An ACP client can ask per turn in `_meta.codezal.keepCacheWarm` of `session/prompt` (minutes, `0` for none), say for a
turn it scheduled itself (see [ACP](acp.md)).

### An hour of cache

An ACP client can instead ask for the entry to live an hour, in `_meta.codezal.cacheTtl` of `session/prompt` (`"1h"`,
or `"5m"`, the default), on Anthropic's API. Writing it costs twice the input price, against a quarter more for five
minutes, so it pays when the next turn comes after five minutes to an hour; such a turn needs no `keepCacheWarm`.
Subagents keep five minutes, as their calls follow each other.

### Long tool calls

Inside a turn the cache is kept the same way while a tool runs longer than four minutes (waiting on a person, another
agent or a long command), for up to 30 minutes, whatever the turn asked: the call after it is certain.

Anthropic's API only; each such request is in the usage ledger.

## Reasoning

Anthropic models' reasoning blocks are kept in the session and sent back unchanged, so the model keeps its line of
thought across tool calls. If the API refuses them (the conversation before them changed, or the model did), the
history is sent once more without them.

## Compaction

### When it happens

When the context passes the model's context window (see [Context windows](providers.md)) minus a reserve, or the
provider refuses a request as too long, the older part of the conversation is replaced by notes and about the newest
20k tokens are kept as they are.

- The context is what the last call measured plus an estimate of the tool output added since.
- The reserve is 15% of the window or a full answer plus 4096 tokens, whichever is larger.

### What happens first

Before a summary, the output of older tool calls is cleared, each replaced by a line naming the call, which the model
can run again. When that leaves room enough, no summary is made and no model call is paid for. The latest five
results, errors and results with pictures or documents stay whole.

The sizes these decisions weigh are estimates corrected by what the last call measured: text in other languages than
English and long tool definitions take more tokens than their bytes suggest, and clearing or summarising on the bare
estimate can count on room it does not free, then clear again at the next step, each time writing the provider's
cache anew.

### The summary

The summariser gets the old part as a transcript and updates the notes of an earlier compaction rather than
summarising them again. A request still being worked on is kept word for word, and the files read and changed with
`read`, `write` and `edit` are listed after the notes, carried from one compaction to the next.

On a provider that caches the marked prompt (Anthropic's API), when the turn's last call reported a cache and was
sent within its lifetime, the notes are asked at the end of the conversation instead: the request the turn sends, with
the instruction as one more message, so the provider reads the history from its cache rather than charging the whole
of it again. A summary of a 200K-token conversation then costs about a tenth of its input or less. With no cache known
to be there (the first call after a pause, `/compact` between turns), when the answer has none of the notes' headings,
or when the history is too long for the model, the transcript is sent as above.

### `/compact`

`/compact` compacts at once; words after it tell the summariser what to concentrate on
(`/compact keep the migration plan`).

### Settings

`compaction` in the config changes this: `{"auto": false, "reserveTokens": 50000, "keepRecentTokens": 8000}` (with
`auto` off it still happens when a request is refused as too long).

`limitTokens` compacts by that size at the latest, whatever the window: every call pays for the whole context, so on a
1M window `{"limitTokens": 200000}` keeps calls cheaper. Without it, the limit can be picked in the desktop app's
model settings or with `/context-limit 200k` in the terminal (`/context-limit off` for the model's window).

## Answers that stop short

When the model ends a turn with an empty answer, or with steps of the task list it kept in that turn still open, it is
sent back once with a note saying so, which clients show as the agent's, not yours.

Some providers end a run of tool calls with an empty message, and an unfinished list is easily taken for finished
work. A model that stops again after the note is let stop.

## Sessions

Sessions are JSON Lines files in `~/.codezal/sessions/`. They hold the conversation only: API keys and MCP headers
stay out of them.

Keys typed into the terminal UI are in `~/.codezal/auth.json`, readable only by you; a tool call that reaches it is
asked about each time (see [Modes](permissions.md#modes)).

A session that stopped while a tool ran gets a placeholder result for that call when it is opened again.

## Code in answers

A fenced code block is coloured by the language its fence names (`rust`, `py`, `ts`, `sh`, `json`, `diff` and the
other languages of the bundled grammars; TypeScript is coloured as JavaScript) once its closing fence has arrived;
until then, and in a language without a grammar, it is drawn in the plain code colour.

The colours come from the theme's `code` theme, on the terminal's own background.
