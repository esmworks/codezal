# Running codezal from scripts

`codezal exec` is for scripts and CI too. This page covers its `--json` output, the file option `-o`, and the options
that go on with an earlier session.

## JSON output

`--json` prints every event of the turn as a line of JSON on stdout instead of the answer. The events:

| Event | Fields and notes |
|---|---|
| `session` | its `sessionId` |
| `text`, `thought` | as they stream |
| `tool_call` | `id`, `title`, `kind`, `input` |
| `tool_result` | `id`, `status`, `output`, the files it `changed` |
| `plan` | |
| `usage` | |
| `declined` | for a call no one was there to allow |
| `done` | last: `stopReason`, the last answer as `text`, `usage` |
| `error` | last |

`parent` names the subagent call a call belongs to.

## Writing the answer to a file

`-o <file>` also writes the last answer to a file.

## Going on with a session

`--continue` (`-c`) goes on with the working folder's most recent session and `--resume <id>` with that one, so a
script can ask in steps.

## Calls that would be asked about

With `--ask`, calls that would be asked about are declined.
