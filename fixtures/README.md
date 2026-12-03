# Fixtures

Recorded ACP sessions of existing agents, made with `tools/acp-record`. Each line is
`{"t": <ms since start>, "dir": "client->agent" | "agent->client", "msg": <JSON-RPC message>}`.

The model behind every recording is the scripted fake provider, so the content is fixed; what matters is the shape
and order of the messages. Paths are replaced with `/fixture/work` (the session's working directory) and
`/fixture/iso`.

| Directory | Agent | Recorded |
| --- | --- | --- |
| `opencode-2.4.3/` | `opencode acp` 2.4.3 (Homebrew, macOS arm64) | 4 Dec 2026 |
| `claude-agent-acp-0.114.0/` | `@agentclientprotocol/claude-agent-acp` 0.114.0 driving Claude Code 2.1.336, session mode set to `default` | 4 Dec 2026 |

The two fake models differ in one place: the Claude recordings run `touch marker.txt && echo codezal-fixture`,
because Claude Code approves read-only commands such as a bare `echo` without asking.

Scenarios: `basic` (text turn, then a shell tool call with permission granted), `permission-reject`, `cancel`
(`session/cancel` while text streams, then a new turn), `steering` (the agent's `_session/steering` extension during a
streaming turn), `provider-401`, `load` (`session/list`, `session/load` with history replay, a new turn), `resume`
(`session/resume`, a turn, `session/close`).
