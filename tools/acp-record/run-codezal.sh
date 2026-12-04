#!/bin/bash
# Run scenarios against `codezal acp` with an isolated home and the fake provider, configured over ACP with
# providers/set so that path is exercised too.
# Usage: run-codezal.sh <codezal binary> <out_dir> <scenario>...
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
rm -f "$HERE/requests.jsonl" "$HERE/state.json"

python3 -I "$HERE/fake_provider.py" 0 > "$HERE/port.txt" &
FAKE=$!
trap 'kill $FAKE 2>/dev/null; [ -z "${KEEP_ISO:-}" ] && rm -rf "$ISO"' EXIT
for _ in $(seq 50); do [ -s "$HERE/port.txt" ] && break; sleep 0.1; done
PORT=$(cat "$HERE/port.txt")

PROVIDER="{\"providerId\":\"fake\",\"apiType\":\"openai\",\"baseUrl\":\"http://127.0.0.1:$PORT/v1\",\"headers\":{\"Authorization\":\"Bearer test-key\"},\"_meta\":{\"model\":\"fake-model\"}}"

env -i PATH="$PATH" HOME="$ISO/home" TMPDIR="$ISO/tmp/" LANG=C.UTF-8 \
  CODEZAL_HOME="$ISO/home/.codezal" \
  REC_WORKDIR="$ISO/work" REC_AGENT="$BIN acp" REC_MODE=ask REC_PROVIDER="$PROVIDER" \
  timeout 600 python3 -I "$HERE/record.py" "$OUT" "$@"
