#!/usr/bin/env bash
# Generates latest.json (matching nsh-updater Manifest schema) from packaged
# Marklet release archives inside <assets-dir>.
#
# Usage: scripts/generate-update-manifest.sh <assets-dir> <tag-vX.Y.Z> <output-latest.json> [notes-file]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd -P)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"

ASSETS_DIR="${1:?usage: generate-update-manifest.sh <assets-dir> <tag-vX.Y.Z> <output-latest.json> [notes-file]}"
TAG="${2:?usage: generate-update-manifest.sh <assets-dir> <tag-vX.Y.Z> <output-latest.json> [notes-file]}"
OUT_PATH="${3:?usage: generate-update-manifest.sh <assets-dir> <tag-vX.Y.Z> <output-latest.json> [notes-file]}"
NOTES_FILE="${4:-}"

if [ ! -d "$ASSETS_DIR" ]; then
  echo "missing assets directory: $ASSETS_DIR" >&2
  exit 1
fi

VERSION="${TAG#v}"
if ! printf '%s\n' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$'; then
  echo "invalid semver tag: $TAG" >&2
  exit 1
fi

APP_ID="$(python3 -c 'import json, sys; data = json.load(open(sys.argv[1])); app_id = str(data.get("id", "")).strip(); assert app_id, "missing id in nsh.json"; print(app_id)' "${REPO_ROOT}/nsh.json")"
REPO="${GITHUB_REPOSITORY:-vicanso/marklet}"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"

sha256_of() {
  local file="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$file" | awk '{print tolower($1)}'
  else
    shasum -a 256 "$file" | awk '{print tolower($1)}'
  fi
}

require_archive() {
  local name="$1"
  local path="${ASSETS_DIR}/${name}"
  if [ ! -s "$path" ]; then
    echo "missing or empty release archive: $path" >&2
    exit 1
  fi
}

MAC_UNIVERSAL="marklet-macos-universal.tar.gz"
LINUX_X64="marklet-linux-x86_64.tar.gz"
LINUX_ARM64="marklet-linux-aarch64.tar.gz"
WIN_X64="marklet-windows-x86_64.zip"
WIN_ARM64="marklet-windows-aarch64.zip"

for archive in "$MAC_UNIVERSAL" "$LINUX_X64" "$LINUX_ARM64" "$WIN_X64" "$WIN_ARM64"; do
  require_archive "$archive"
done

MAC_SHA="$(sha256_of "${ASSETS_DIR}/${MAC_UNIVERSAL}")"
MAC_SIZE="$(wc -c < "${ASSETS_DIR}/${MAC_UNIVERSAL}" | tr -d ' ')"

LINUX_X64_SHA="$(sha256_of "${ASSETS_DIR}/${LINUX_X64}")"
LINUX_X64_SIZE="$(wc -c < "${ASSETS_DIR}/${LINUX_X64}" | tr -d ' ')"

LINUX_ARM64_SHA="$(sha256_of "${ASSETS_DIR}/${LINUX_ARM64}")"
LINUX_ARM64_SIZE="$(wc -c < "${ASSETS_DIR}/${LINUX_ARM64}" | tr -d ' ')"

WIN_X64_SHA="$(sha256_of "${ASSETS_DIR}/${WIN_X64}")"
WIN_X64_SIZE="$(wc -c < "${ASSETS_DIR}/${WIN_X64}" | tr -d ' ')"

WIN_ARM64_SHA="$(sha256_of "${ASSETS_DIR}/${WIN_ARM64}")"
WIN_ARM64_SIZE="$(wc -c < "${ASSETS_DIR}/${WIN_ARM64}" | tr -d ' ')"

mkdir -p "$(dirname "$OUT_PATH")"

python3 - "$APP_ID" "$VERSION" "$BASE_URL" "$OUT_PATH" "$NOTES_FILE" \
  "$MAC_UNIVERSAL" "$MAC_SHA" "$MAC_SIZE" \
  "$LINUX_X64" "$LINUX_X64_SHA" "$LINUX_X64_SIZE" \
  "$LINUX_ARM64" "$LINUX_ARM64_SHA" "$LINUX_ARM64_SIZE" \
  "$WIN_X64" "$WIN_X64_SHA" "$WIN_X64_SIZE" \
  "$WIN_ARM64" "$WIN_ARM64_SHA" "$WIN_ARM64_SIZE" <<'PY'
import json
import os
import sys

(
    app_id,
    version,
    base_url,
    out_path,
    notes_file,
    mac_name,
    mac_sha,
    mac_size,
    linux_x64_name,
    linux_x64_sha,
    linux_x64_size,
    linux_arm64_name,
    linux_arm64_sha,
    linux_arm64_size,
    win_x64_name,
    win_x64_sha,
    win_x64_size,
    win_arm64_name,
    win_arm64_sha,
    win_arm64_size,
) = sys.argv[1:]

notes = ""
if notes_file and os.path.isfile(notes_file):
    with open(notes_file, "r", encoding="utf-8") as fh:
        notes = fh.read().strip()

def entry(name: str, sha: str, size: str) -> dict:
    return {
        "url": f"{base_url}/{name}",
        "sha256": sha,
        "size": int(size),
    }

manifest = {
    "id": app_id,
    "version": version,
    "platforms": {
        "linux-aarch64": entry(linux_arm64_name, linux_arm64_sha, linux_arm64_size),
        "linux-x86_64": entry(linux_x64_name, linux_x64_sha, linux_x64_size),
        "macos-aarch64": entry(mac_name, mac_sha, mac_size),
        "macos-x86_64": entry(mac_name, mac_sha, mac_size),
        "windows-aarch64": entry(win_arm64_name, win_arm64_sha, win_arm64_size),
        "windows-x86_64": entry(win_x64_name, win_x64_sha, win_x64_size),
    },
}
if notes:
    manifest["notes"] = notes

with open(out_path, "w", encoding="utf-8") as fh:
    json.dump(manifest, fh, indent=2, ensure_ascii=False)
    fh.write("\n")
PY

echo "Wrote update manifest -> $OUT_PATH (id=$APP_ID, version=$VERSION)"
