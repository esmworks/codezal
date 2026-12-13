#!/bin/bash
# Run scenarios against `codezal acp` with an isolated home and the fake provider, configured over ACP with
# providers/set so that path is exercised too.
# Usage: run-codezal.sh <codezal binary> <out_dir> <scenario>...
# FAKE_API=anthropic uses the Anthropic Messages fake instead of the Chat Completions one.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
BIN="$1"; shift
OUT="$1"; shift
# The isolated tree lives outside the home directory: agents look for instruction files (AGENTS.md) and git
# state in parent directories of the working directory.
ISO="$(mktemp -d)"
mkdir -p "$OUT"
echo "$ISO" > "$OUT/.iso"
mkdir -p "$ISO/home" "$ISO/work" "$ISO/tmp"

if [ "${FAKE_API:-}" = anthropic ]; then
  python3 -I "$HERE/fake_anthropic.py" 0 > "$OUT/port.txt" &
else
  python3 -I "$HERE/fake_provider.py" 0 > "$OUT/port.txt" &
fi
FAKE=$!
trap 'kill $FAKE 2>/dev/null; [ -z "${KEEP_ISO:-}" ] && rm -rf "$ISO"' EXIT
# A cold Python on a CI machine can take several seconds to start. Without a port every request would go to
# port 80 and fail as a network error, so stop here instead.
for _ in $(seq 300); do [ -s "$OUT/port.txt" ] && break; sleep 0.1; done
PORT=$(cat "$OUT/port.txt")
[ -n "$PORT" ] || { echo "the fake provider did not start within 30 s" >&2; exit 1; }

if [ "${FAKE_API:-}" = anthropic ]; then
  PROVIDER="{\"providerId\":\"fake\",\"apiType\":\"anthropic\",\"baseUrl\":\"http://127.0.0.1:$PORT\",\"headers\":{\"x-api-key\":\"test-key\"},\"_meta\":{\"model\":\"fake-model\"}}"
else
  PROVIDER="{\"providerId\":\"fake\",\"apiType\":\"openai\",\"baseUrl\":\"http://127.0.0.1:$PORT/v1\",\"headers\":{\"Authorization\":\"Bearer test-key\"},\"_meta\":{\"model\":\"fake-model\"}}"
fi

# Older macOS has no timeout(1); GNU coreutils installs it as gtimeout. Without either the run is not limited.
LIMIT=""
if command -v timeout >/dev/null; then LIMIT="timeout 600"; elif command -v gtimeout >/dev/null; then LIMIT="gtimeout 600"; fi

env -i PATH="$PATH" HOME="$ISO/home" TMPDIR="$ISO/tmp/" LANG=C.UTF-8 \
  CODEZAL_HOME="$ISO/home/.codezal" CODEZAL_AUTO_TITLE=0 \
  REC_WORKDIR="$ISO/work" REC_AGENT="$BIN acp" REC_MODE=ask REC_PROVIDER="$PROVIDER" REC_STATE="$OUT/state.json" \
  $LIMIT python3 -I "$HERE/record.py" "$OUT" "$@"
