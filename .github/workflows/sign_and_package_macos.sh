#!/usr/bin/env bash
set -euo pipefail

# Shared macOS codesign, DMG creation, Apple notarization, and stapler helper
# for Marklet (`Marklet.app` and optional standalone universal `marklet` CLI).
#
# Subcommands:
#   --preflight   Validate signing & notary environment variables and Apple credentials
#   --package     Verify universal .app (+ optional CLI), sign, build DMG, notarize, staple, stage assets
#   --cleanup     Remove temporary certificate, archive, and signing keychain

mode="${1:-}"
if [ -z "$mode" ]; then
  echo "Usage: $0 <--preflight|--package|--cleanup>" >&2
  exit 1
fi

require_env() {
  local name="$1"
  if [ -z "${!name:-}" ]; then
    echo "::error::Missing required environment variable: ${name}" >&2
    exit 1
  fi
}

trim_var() {
  local name="$1"
  local val="${!name:-}"
  val="${val//$'\r'/}"
  val="${val//$'\n'/}"
  val="$(printf '%s' "$val" | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//')"
  printf -v "$name" '%s' "$val"
}

validate_notary_creds() {
  trim_var AC_USERNAME
  trim_var AC_PASSWORD
  trim_var AC_TEAM_ID
  require_env AC_USERNAME
  require_env AC_PASSWORD
  require_env AC_TEAM_ID
  case "$AC_USERNAME" in
    *@*.*) ;;
    *)
      echo "::error::AC_USERNAME does not look like an Apple ID email address (expected user@example.com)" >&2
      exit 1
      ;;
  esac
}

codesign_with_retry() {
  local attempt
  for attempt in 1 2 3 4 5; do
    if codesign "$@"; then
      echo "codesign succeeded on attempt ${attempt}"
      return 0
    fi
    if [ "$attempt" -eq 5 ]; then
      echo "::error::codesign still failing after ${attempt} attempts" >&2
      return 1
    fi
    echo "codesign attempt ${attempt} failed (timestamp server?); retrying in 15s..."
    sleep 15
  done
}

staple_with_retry() {
  local target="$1"
  local attempt
  for attempt in 1 2 3; do
    if xcrun stapler staple "$target"; then
      echo "stapled ${target} on attempt ${attempt}"
      return 0
    fi
    if [ "$attempt" -eq 3 ]; then
      echo "::error::xcrun stapler staple failed for ${target} after ${attempt} attempts" >&2
      return 1
    fi
    echo "stapler attempt ${attempt} for ${target} failed (propagation?); retrying in 15s..."
    sleep 15
  done
}

preflight() {
  require_env MACOS_CERTIFICATE
  require_env MACOS_CERTIFICATE_PWD
  validate_notary_creds

  xcrun notarytool history \
    --apple-id "$AC_USERNAME" \
    --password "$AC_PASSWORD" \
    --team-id "$AC_TEAM_ID" >/dev/null
  echo "Notary credentials OK"
}

cleanup() {
  local tmp_root="${RUNNER_TEMP:-/tmp}"
  local keychain_path="${KEYCHAIN_PATH:-${tmp_root}/app-signing.keychain-db}"
  rm -f \
    "${tmp_root}/certificate.p12" \
    "${tmp_root}/marklet-cli-notarize.zip"
  security delete-keychain "$keychain_path" >/dev/null 2>&1 || rm -f "$keychain_path"
}

verify_universal_archs() {
  local bin="$1"
  local label="$2"
  local archs
  archs="$(lipo -archs "$bin" 2>/dev/null || true)"
  case "$archs" in
    *arm64*x86_64*|*x86_64*arm64*)
      echo "Verified universal ${label} architectures: ${archs}"
      ;;
    *)
      echo "::error::Expected universal arm64+x86_64 ${label}, got: ${archs}" >&2
      exit 1
      ;;
  esac
}

package_macos() {
  require_env APP_PATH
  require_env STAGE_DIR
  require_env DMG_NAME
  require_env TAR_NAME
  require_env MACOS_CERTIFICATE
  require_env MACOS_CERTIFICATE_PWD
  validate_notary_creds

  local script_dir repo_root
  script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
  repo_root="$(cd "${script_dir}/../.." && pwd)"

  local vol_name="${VOL_NAME:-Marklet Installer}"
  local tmp_root="${RUNNER_TEMP:-/tmp}"
  local keychain_path="${KEYCHAIN_PATH:-${tmp_root}/app-signing.keychain-db}"
  local cert_path="${tmp_root}/certificate.p12"
  local cli_zip="${tmp_root}/marklet-cli-notarize.zip"

  trap 'rm -f "'"$cert_path"'" "'"$cli_zip"'"' EXIT

  if [ ! -d "$APP_PATH" ]; then
    echo "::error::Missing .app bundle at ${APP_PATH}" >&2
    exit 1
  fi

  local app_basename bin_path
  app_basename="$(basename "$APP_PATH")"
  bin_path="${APP_PATH}/Contents/MacOS/${app_basename%.app}"
  if [ ! -f "$bin_path" ]; then
    echo "::error::Missing app executable at ${bin_path}" >&2
    exit 1
  fi
  verify_universal_archs "$bin_path" "app binary"

  # Copy custom icon before signing so it is sealed inside the signature.
  if [ -f "${repo_root}/assets/icon.icns" ] && [ -d "${APP_PATH}/Contents/Resources" ]; then
    cp "${repo_root}/assets/icon.icns" "${APP_PATH}/Contents/Resources/AppIcon.icns"
  fi

  # Create an isolated temporary keychain under RUNNER_TEMP (never inside checkout).
  security delete-keychain "$keychain_path" >/dev/null 2>&1 || rm -f "$keychain_path"
  security create-keychain -p "" "$keychain_path"
  security set-keychain-settings -lut 21600 "$keychain_path"
  security unlock-keychain -p "" "$keychain_path"

  printf '%s' "$MACOS_CERTIFICATE" | base64 --decode > "$cert_path"
  security import "$cert_path" \
    -k "$keychain_path" \
    -P "$MACOS_CERTIFICATE_PWD" \
    -T /usr/bin/codesign \
    -T /usr/bin/security
  rm -f "$cert_path"

  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "" "$keychain_path"
  security list-keychains -d user -s "$keychain_path" /Library/Keychains/System.keychain

  local cert_id="${MACOS_CERTIFICATE_NAME:-}"
  if [ -z "$cert_id" ]; then
    cert_id="$(security find-identity -v -p codesigning "$keychain_path" | awk '/"Developer ID Application:/ { print $2; exit }')"
  fi
  if [ -z "$cert_id" ]; then
    echo "::error::No Developer ID Application signing identity found in temporary keychain" >&2
    security find-identity -v -p codesigning "$keychain_path" >&2 || true
    exit 1
  fi
  echo "Signing identity: $(security find-identity -v -p codesigning "$keychain_path" | grep -F "$cert_id" | head -n 1 || echo "$cert_id")"

  xattr -cr "$APP_PATH"
  codesign_with_retry \
    --force \
    --deep \
    --verbose \
    --options runtime \
    --timestamp \
    --keychain "$keychain_path" \
    --sign "$cert_id" \
    "$APP_PATH"
  codesign --verify --deep --strict --verbose=2 "$APP_PATH"

  if ! codesign -dvv "$APP_PATH" 2>&1 | grep -q "^Timestamp="; then
    echo "::error::No secure timestamp embedded in signed ${APP_PATH}" >&2
    exit 1
  fi

  mkdir -p "$STAGE_DIR"
  local dmg_path="${STAGE_DIR}/${DMG_NAME}"
  local tar_path="${STAGE_DIR}/${TAR_NAME}"
  rm -f "$dmg_path" "$tar_path"

  create-dmg \
    --volname "$vol_name" \
    --window-pos 200 120 \
    --window-size 800 400 \
    --icon-size 100 \
    --icon "$app_basename" 200 190 \
    --hide-extension "$app_basename" \
    --app-drop-link 600 185 \
    "$dmg_path" \
    "$APP_PATH"

  codesign_with_retry \
    --force \
    --verbose \
    --timestamp \
    --keychain "$keychain_path" \
    --sign "$cert_id" \
    "$dmg_path"

  echo "Submitting ${dmg_path} for Apple notarization..."
  xcrun notarytool submit "$dmg_path" \
    --apple-id "$AC_USERNAME" \
    --password "$AC_PASSWORD" \
    --team-id "$AC_TEAM_ID" \
    --wait

  sleep 30
  staple_with_retry "$dmg_path"
  staple_with_retry "$APP_PATH"

  xcrun stapler validate "$dmg_path"
  xcrun stapler validate "$APP_PATH"
  spctl -a -t open --context context:primary-signature -v "$dmg_path"

  # Repackage the signed and stapled .app for archive downloads.
  COPYFILE_DISABLE=1 tar -czf "$tar_path" -C "$(dirname "$APP_PATH")" "$app_basename"

  if [ -n "${CLI_BIN_PATH:-}" ] && [ -n "${CLI_TAR_NAME:-}" ]; then
    if [ ! -f "$CLI_BIN_PATH" ]; then
      echo "::error::Missing standalone CLI binary at ${CLI_BIN_PATH}" >&2
      exit 1
    fi
    verify_universal_archs "$CLI_BIN_PATH" "CLI binary"

    xattr -cr "$CLI_BIN_PATH"
    codesign_with_retry \
      --force \
      --verbose \
      --options runtime \
      --timestamp \
      --keychain "$keychain_path" \
      --sign "$cert_id" \
      "$CLI_BIN_PATH"
    codesign --verify --strict --verbose=2 "$CLI_BIN_PATH"

    if ! codesign -dvv "$CLI_BIN_PATH" 2>&1 | grep -q "^Timestamp="; then
      echo "::error::No secure timestamp embedded in signed ${CLI_BIN_PATH}" >&2
      exit 1
    fi

    rm -f "$cli_zip"
    ditto -c -k "$CLI_BIN_PATH" "$cli_zip"
    echo "Submitting ${CLI_BIN_PATH} for Apple notarization..."
    xcrun notarytool submit "$cli_zip" \
      --apple-id "$AC_USERNAME" \
      --password "$AC_PASSWORD" \
      --team-id "$AC_TEAM_ID" \
      --wait
    rm -f "$cli_zip"

    local cli_tar_path="${STAGE_DIR}/${CLI_TAR_NAME}"
    rm -f "$cli_tar_path"
    COPYFILE_DISABLE=1 tar -czf "$cli_tar_path" -C "$(dirname "$CLI_BIN_PATH")" "$(basename "$CLI_BIN_PATH")"
  fi

  ls -lh "$STAGE_DIR"
}

case "$mode" in
  --preflight) preflight ;;
  --package) package_macos ;;
  --cleanup) cleanup ;;
  *)
    echo "Unknown mode: ${mode}" >&2
    exit 1
    ;;
esac
