#!/bin/bash
# Run scenarios against `opencode acp` with an isolated home and the fake provider.
# Usage: run-opencode.sh <out_dir> <scenario>...
# Scenarios: basic permission-reject cancel steering provider-401 load resume
# Then: python3 sanitize.py <out_dir> ../../fixtures/opencode-<version>
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
OUT="$1"; shift
# The isolated tree lives outside the home directory: agents look for instruction files (CLAUDE.md, AGENTS.md)
# and git state in every parent directory of the working directory.
ISO="$(mktemp -d)"
mkdir -p "$OUT"
echo "$ISO" > "$OUT/.iso"
mkdir -p "$ISO/home" "$ISO/work" "$ISO/tmp"
rm -f "$HERE/requests.jsonl" "$HERE/state.json"

python3 -I "$HERE/fake_provider.py" 0 > "$HERE/port.txt" &
FAKE=$!
trap 'kill $FAKE 2>/dev/null; rm -rf "$ISO"' EXIT
# A cold Python on a CI machine can take several seconds to start. Without a port every request would go to
# port 80 and fail as a network error, so stop here instead.
for _ in $(seq 300); do [ -s "$HERE/port.txt" ] && break; sleep 0.1; done
PORT=$(cat "$HERE/port.txt")
[ -n "$PORT" ] || { echo "the fake provider did not start within 30 s" >&2; exit 1; }

CONFIG=$(cat <<EOF
{
  "\$schema": "https://opencode.ai/config.json",
  "model": "fake/fake-model",
  "small_model": "fake/fake-model",
  "autoupdate": false,
  "share": "disabled",
  "permission": {"bash": "ask", "edit": "ask"},
  "provider": {
    "fake": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "Fake",
      "options": {"baseURL": "http://127.0.0.1:$PORT/v1", "apiKey": "test-key"},
      "models": {"fake-model": {"name": "Fake Model", "tool_call": true}}
    }
  }
}
EOF
)

env -i PATH="$PATH" \
  HOME="$ISO/home" \
  XDG_CONFIG_HOME="$ISO/home/.config" XDG_DATA_HOME="$ISO/home/.local/share" \
  XDG_CACHE_HOME="$ISO/home/.cache" XDG_STATE_HOME="$ISO/home/.local/state" \
  TMPDIR="$ISO/tmp/" LANG=C.UTF-8 \
  OPENCODE_CONFIG_CONTENT="$CONFIG" \
  OPENCODE_DISABLE_AUTOUPDATE=1 OPENCODE_DISABLE_MODELS_FETCH=1 \
  OPENCODE_DISABLE_CLAUDE_CODE=1 OPENCODE_DISABLE_FREE_MODELS=1 \
  REC_WORKDIR="$ISO/work" \
  timeout 600 python3 -I "$HERE/record.py" "$OUT" "$@"
