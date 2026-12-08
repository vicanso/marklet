#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

SKIP_REAL_DB="${SKIP_REAL_DB:-0}"
for arg in "$@"; do
  case "$arg" in
    --no-real-db) SKIP_REAL_DB=1 ;;
    *)
      echo "Unknown option: $arg" >&2
      echo "Usage: $0 [--no-real-db]" >&2
      exit 2
      ;;
  esac
done

TMP_DIR=""
cleanup() {
  if [[ -n "$TMP_DIR" && -d "$TMP_DIR" ]]; then
    rm -rf "$TMP_DIR"
  fi
}
trap cleanup EXIT

LIVE_DB="${HOME}/.marklet/state.db"
if [[ "$SKIP_REAL_DB" != "1" && -f "$LIVE_DB" ]]; then
  TMP_DIR="$(mktemp -d)"
  COPY_DB="$TMP_DIR/state.db"
  if command -v sqlite3 >/dev/null 2>&1 && sqlite3 -cmd ".timeout 500" "$LIVE_DB" ".backup '$COPY_DB'" 2>/dev/null; then
    :
  else
    rm -f "$COPY_DB" "${COPY_DB}-wal" "${COPY_DB}-shm"
    cp "$LIVE_DB" "$COPY_DB"
    [[ -f "${LIVE_DB}-wal" ]] && cp "${LIVE_DB}-wal" "${COPY_DB}-wal"
    [[ -f "${LIVE_DB}-shm" ]] && cp "${LIVE_DB}-shm" "${COPY_DB}-shm"
  fi
  export MARKLET_BENCH_DB="$COPY_DB"
else
  unset MARKLET_BENCH_DB || true
fi

cargo run --release -p marklet-core --example perf_bench
echo ""
cargo run --release -p marklet-daemon --example api_bench
