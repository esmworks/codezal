# acp-record

Records the stdio exchange of an existing ACP agent so the protocol's actual behaviour (event order, cancellation,
permission flow, errors, session replay) is pinned down by data rather than by reading the schema. The recordings in
`fixtures/` serve as conformance targets for Codezal's agent and as a scripted fake agent for the terminal client
before the agent exists.

- `fake_provider.py`: a scripted OpenAI-compatible Chat Completions server; `fake_anthropic.py`: the same for the
  Anthropic Messages API. Recordings need no API key and are repeatable. The reply depends on keywords in the last
  user message (`hello`, `shell`, `slow`, `fail401`).
- `record.py`: an ACP client that runs fixed scenarios, answers permission requests and writes both directions.
- `run-opencode.sh`, `run-claude.sh`: start one agent against its fake server with an isolated `HOME` and config
  directories in a temporary directory outside the home directory, so the user's own configuration, sessions and
  instruction files are neither read nor changed.
- `sanitize.py`: copies recordings into `fixtures/`, replacing machine-specific paths.
- `run-codezal.sh`: runs the same scenarios against `codezal acp`, giving it the fake provider with `providers/set`.
- `compare.py`: compares recordings with the fixtures on what clients depend on (order of requests and responses,
  tool status sequences, stop reasons, error codes, what `session/load` replays). Codezal's conformance test runs
  `run-codezal.sh` and `compare.py`.

```bash
./run-opencode.sh out-opencode basic permission-reject cancel steering provider-401 load resume
python3 sanitize.py out-opencode ../../fixtures/opencode-$(opencode --version | awk '{print $2}' | tr -d v)

npm install --prefix /tmp/claude-acp --omit=optional --ignore-scripts @agentclientprotocol/claude-agent-acp@0.114.0
ADAPTER=/tmp/claude-acp ./run-claude.sh out-claude basic permission-reject cancel steering provider-401 load resume
python3 sanitize.py out-claude ../../fixtures/claude-agent-acp-0.114.0
```

```bash
cargo build -p codezal
./run-codezal.sh ../../target/debug/codezal out-codezal basic permission-reject cancel steering provider-401 load resume
python3 compare.py out-codezal ../../fixtures/opencode-2.4.3 ../../fixtures/claude-agent-acp-0.114.0
```

`provider-401` takes about three minutes with Claude Code, which retries the request before giving up.
