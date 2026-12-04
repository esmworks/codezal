#!/bin/bash
# Run scenarios against the Claude ACP adapter (`@agentclientprotocol/claude-agent-acp`) with an isolated home and
# Claude config directory and the fake Anthropic server, so no real account or key is involved.
# Usage: ADAPTER=<dir containing node_modules> CLAUDE_BIN=<claude binary> run-claude.sh <out_dir> <scenario>...
# The adapter is installed without its bundled CLI and drives CLAUDE_BIN instead:
#   npm install --prefix <dir> --omit=optional --ignore-scripts @agentclientprotocol/claude-agent-acp@<version>
# Then: python3 sanitize.py <out_dir> ../../fixtures/claude-agent-acp-<version>
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
OUT="$1"; shift
# The isolated tree lives outside the home directory: agents look for instruction files (CLAUDE.md, AGENTS.md)
# and git state in every parent directory of the working directory.
ISO="$(mktemp -d)"
mkdir -p "$OUT"
echo "$ISO" > "$OUT/.iso"
mkdir -p "$ISO/home" "$ISO/work" "$ISO/tmp" "$ISO/claude-config"
rm -f "$HERE/anthropic-requests.jsonl" "$HERE/state.json"
ENTRY="$ADAPTER/node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js"
CLAUDE_BIN="${CLAUDE_BIN:-$(command -v claude)}"

python3 -I "$HERE/fake_anthropic.py" 0 > "$HERE/port.txt" &
FAKE=$!
trap 'kill $FAKE 2>/dev/null; rm -rf "$ISO"' EXIT
# A cold Python on a CI machine can take several seconds to start. Without a port every request would go to
# port 80 and fail as a network error, so stop here instead.
for _ in $(seq 300); do [ -s "$HERE/port.txt" ] && break; sleep 0.1; done
PORT=$(cat "$HERE/port.txt")
[ -n "$PORT" ] || { echo "the fake provider did not start within 30 s" >&2; exit 1; }

env -i PATH="$PATH" \
  HOME="$ISO/home" TMPDIR="$ISO/tmp/" LANG=C.UTF-8 \
  CLAUDE_CONFIG_DIR="$ISO/claude-config" \
  CLAUDE_CODE_EXECUTABLE="$CLAUDE_BIN" \
  CLAUDE_AGENT_ACP_PROTOCOL=v1 \
  REC_MODE=default \
  ANTHROPIC_BASE_URL="http://127.0.0.1:$PORT" ANTHROPIC_API_KEY=test-key \
  CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 DISABLE_AUTOUPDATER=1 DISABLE_TELEMETRY=1 \
  REC_WORKDIR="$ISO/work" REC_AGENT="node $ENTRY" \
  timeout 600 python3 -I "$HERE/record.py" "$OUT" "$@"
