# Running codezal from scripts

`codezal exec` is for scripts and CI too. `--json` prints every event of the turn as a line of JSON on stdout
instead of the answer: `session` (its `sessionId`), `text` and `thought` as they stream, `tool_call` (`id`, `title`,
`kind`, `input`) and `tool_result` (`id`, `status`, `output`, the files it `changed`), with `parent` naming the
subagent call a call belongs to, `plan`, `usage`, `declined` for a call no one was there to allow, and last `done`
(`stopReason`, the last answer as `text`, `usage`) or `error`. `-o <file>` also writes the last answer to a file.
`--continue` (`-c`) goes on with the working folder's most recent session and `--resume <id>` with that one, so a
script can ask in steps. With `--ask`, calls that would be asked about are declined.
