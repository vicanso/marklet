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
  local attempt out
  for attempt in 1 2 3 4 5; do
    if out="$(codesign "$@" 2>&1)"; then
      [ -n "$out" ] && printf '%s\n' "$out"
      echo "codesign succeeded on attempt ${attempt}"
      return 0
    fi
    [ -n "$out" ] && printf '%s\n' "$out" >&2
    case "$out" in
      *"no identity found"*|*"ambiguous"*|*"errSecInternalComponent"*)
        echo "::error::codesign failed with permanent signing identity/keychain error" >&2
        return 1
        ;;
    esac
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

RESOLVED_CERT_ID=""

import_and_resolve_signing_identity() {
  local keychain_path="$1"
  local cert_path="${keychain_path}.p12"

  RESOLVED_CERT_ID=""
  trim_var MACOS_CERTIFICATE_PWD
  trim_var MACOS_CERTIFICATE_NAME
  require_env MACOS_CERTIFICATE
  require_env MACOS_CERTIFICATE_PWD

  # Create an isolated temporary keychain under RUNNER_TEMP (never inside checkout).
  security delete-keychain "$keychain_path" >/dev/null 2>&1 || rm -f "$keychain_path"
  security create-keychain -p "" "$keychain_path"
  security set-keychain-settings -lut 21600 "$keychain_path"
  security unlock-keychain -p "" "$keychain_path"

  rm -f "$cert_path"
  if ! printf '%s' "$MACOS_CERTIFICATE" | tr -d '[:space:]' | base64 --decode > "$cert_path"; then
    rm -f "$cert_path"
    echo "::error::Failed to base64-decode MACOS_CERTIFICATE" >&2
    return 1
  fi
  if [ ! -s "$cert_path" ]; then
    rm -f "$cert_path"
    echo "::error::Decoded MACOS_CERTIFICATE file is empty" >&2
    return 1
  fi

  if ! security import "$cert_path" \
    -k "$keychain_path" \
    -P "$MACOS_CERTIFICATE_PWD" \
    -T /usr/bin/codesign \
    -T /usr/bin/security >/dev/null; then
    rm -f "$cert_path"
    echo "::error::Failed to import MACOS_CERTIFICATE into temporary keychain (check MACOS_CERTIFICATE_PWD and PKCS#12 format)" >&2
    return 1
  fi
  rm -f "$cert_path"

  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "" "$keychain_path" >/dev/null

  local existing_kcs=()
  local kc_line
  while IFS= read -r kc_line; do
    kc_line="$(printf '%s' "$kc_line" | sed -e 's/^[[:space:]]*"\{0,1\}//' -e 's/"\{0,1\}[[:space:]]*$//')"
    if [ -n "$kc_line" ] && [ "$kc_line" != "$keychain_path" ] && [ "$kc_line" != "/Library/Keychains/System.keychain" ]; then
      existing_kcs+=("$kc_line")
    fi
  done < <(security list-keychains -d user)
  security list-keychains -d user -s \
    "$keychain_path" \
    ${existing_kcs[@]+"${existing_kcs[@]}"} \
    /Library/Keychains/System.keychain

  local valid_identities
  valid_identities="$(security find-identity -v -p codesigning "$keychain_path" 2>&1 || true)"

  local matched_sha=""
  if [ -n "${MACOS_CERTIFICATE_NAME:-}" ]; then
    matched_sha="$(printf '%s\n' "$valid_identities" | grep -F "$MACOS_CERTIFICATE_NAME" | awk '{ for (i=1; i<=NF; i++) if (length($i) == 40 && $i ~ /^[0-9A-Fa-f]+$/) { print $i; exit } }' || true)"
    if [ -z "$matched_sha" ]; then
      echo "::warning::MACOS_CERTIFICATE_NAME did not match any valid codesigning identity in MACOS_CERTIFICATE; falling back to 'Developer ID Application:' identity lookup." >&2
    fi
  fi

  if [ -z "$matched_sha" ]; then
    matched_sha="$(printf '%s\n' "$valid_identities" | grep -F '"Developer ID Application:' | awk '{ for (i=1; i<=NF; i++) if (length($i) == 40 && $i ~ /^[0-9A-Fa-f]+$/) { print $i; exit } }' || true)"
  fi

  if [ -z "$matched_sha" ]; then
    local cert_kinds
    cert_kinds="$(security find-certificate -a "$keychain_path" 2>/dev/null | sed -n 's/^[[:space:]]*"labl"<blob>="\([^":]*\).*/\1/p' | paste -sd ',' - || true)"
    echo "::error::No valid 'Developer ID Application' codesigning identity found in MACOS_CERTIFICATE." >&2
    if printf '%s' "$cert_kinds" | grep -qi "Developer ID Installer"; then
      echo "::error::MACOS_CERTIFICATE contains a 'Developer ID Installer' certificate (for .pkg installers only), NOT 'Developer ID Application' (required by codesign for .app/.dmg/CLI)." >&2
    elif [ -n "$cert_kinds" ]; then
      echo "::error::Imported certificate kind(s): ${cert_kinds}" >&2
    fi
    return 1
  fi

  RESOLVED_CERT_ID="$matched_sha"
  echo "Verified Developer ID Application signing identity SHA-1: ${RESOLVED_CERT_ID}"
}

preflight() {
  validate_notary_creds

  (
    tmp_root="${RUNNER_TEMP:-/tmp}"
    preflight_keychain="${tmp_root}/preflight-signing.keychain-db"
    orig_kcs=()
    kc_line=""
    while IFS= read -r kc_line; do
      kc_line="$(printf '%s' "$kc_line" | sed -e 's/^[[:space:]]*"\{0,1\}//' -e 's/"\{0,1\}[[:space:]]*$//')"
      if [ -n "$kc_line" ]; then
        orig_kcs+=("$kc_line")
      fi
    done < <(security list-keychains -d user)

    cleanup_preflight_kc() {
      rm -f "${preflight_keychain}.p12"
      security delete-keychain "$preflight_keychain" >/dev/null 2>&1 || rm -f "$preflight_keychain"
      if [ -n "${orig_kcs[*]:-}" ]; then
        security list-keychains -d user -s "${orig_kcs[@]}" >/dev/null 2>&1 || true
      fi
    }
    trap cleanup_preflight_kc EXIT

    import_and_resolve_signing_identity "$preflight_keychain"
  )

  xcrun notarytool history \
    --apple-id "$AC_USERNAME" \
    --password "$AC_PASSWORD" \
    --team-id "$AC_TEAM_ID" >/dev/null
  echo "Signing & notary preflight OK"
}

cleanup() {
  local tmp_root="${RUNNER_TEMP:-/tmp}"
  local keychain_path="${KEYCHAIN_PATH:-${tmp_root}/app-signing.keychain-db}"
  local preflight_keychain="${tmp_root}/preflight-signing.keychain-db"
  rm -f \
    "${tmp_root}/certificate.p12" \
    "${keychain_path}.p12" \
    "${preflight_keychain}.p12" \
    "${tmp_root}/marklet-cli-notarize.zip"
  security delete-keychain "$keychain_path" >/dev/null 2>&1 || rm -f "$keychain_path"
  security delete-keychain "$preflight_keychain" >/dev/null 2>&1 || rm -f "$preflight_keychain"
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
  local cert_path="${keychain_path}.p12"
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

  local widget_appex="${APP_PATH}/Contents/PlugIns/MarkletWidgets.appex"
  local widget_entitlements="${repo_root}/macos/MarkletWidgets/MarkletWidgets.entitlements"
  if [ -d "$widget_appex" ]; then
    local widget_bin="${widget_appex}/Contents/MacOS/MarkletWidgets"
    if [ ! -f "$widget_bin" ]; then
      echo "::error::Missing widget extension executable at ${widget_bin}" >&2
      exit 1
    fi
    verify_universal_archs "$widget_bin" "widget extension binary"
    if [ ! -f "$widget_entitlements" ]; then
      echo "::error::Missing widget entitlements at ${widget_entitlements}" >&2
      exit 1
    fi
  fi

  # Copy custom icon before signing so it is sealed inside the signature.
  if [ -f "${repo_root}/assets/icon.icns" ] && [ -d "${APP_PATH}/Contents/Resources" ]; then
    cp "${repo_root}/assets/icon.icns" "${APP_PATH}/Contents/Resources/AppIcon.icns"
  fi

  import_and_resolve_signing_identity "$keychain_path"
  local cert_id="$RESOLVED_CERT_ID"

  xattr -cr "$APP_PATH"

  if [ -d "${APP_PATH}/Contents/Frameworks" ]; then
    while IFS= read -r -d '' fw_item; do
      codesign_with_retry \
        --force \
        --verbose \
        --options runtime \
        --timestamp \
        --keychain "$keychain_path" \
        --sign "$cert_id" \
        "$fw_item"
    done < <(find "${APP_PATH}/Contents/Frameworks" -maxdepth 1 \( -name "*.framework" -o -name "*.dylib" \) -print0)
  fi

  if [ -d "$widget_appex" ]; then
    if [ -d "${widget_appex}/Contents/Frameworks" ]; then
      while IFS= read -r -d '' nested_item; do
        codesign_with_retry \
          --force \
          --verbose \
          --options runtime \
          --timestamp \
          --keychain "$keychain_path" \
          --sign "$cert_id" \
          "$nested_item"
      done < <(find "${widget_appex}/Contents/Frameworks" -maxdepth 1 \( -name "*.framework" -o -name "*.dylib" \) -print0)
    fi
    codesign_with_retry \
      --force \
      --verbose \
      --options runtime \
      --timestamp \
      --keychain "$keychain_path" \
      --sign "$cert_id" \
      --entitlements "$widget_entitlements" \
      "$widget_appex"
  fi

  if [ -d "${APP_PATH}/Contents/PlugIns" ]; then
    while IFS= read -r -d '' other_appex; do
      if [ "$other_appex" != "$widget_appex" ]; then
        codesign_with_retry \
          --force \
          --verbose \
          --options runtime \
          --timestamp \
          --keychain "$keychain_path" \
          --sign "$cert_id" \
          "$other_appex"
      fi
    done < <(find "${APP_PATH}/Contents/PlugIns" -maxdepth 1 -name "*.appex" -print0)
  fi

  codesign_with_retry \
    --force \
    --verbose \
    --options runtime \
    --timestamp \
    --keychain "$keychain_path" \
    --sign "$cert_id" \
    "$APP_PATH"
  codesign --verify --deep --strict --verbose=2 "$APP_PATH"
  if [ -d "$widget_appex" ]; then
    if ! codesign -d --entitlements :- "$widget_appex" 2>&1 | grep -q "com.apple.security.app-sandbox"; then
      echo "::error::Widget extension missing com.apple.security.app-sandbox entitlement after signing" >&2
      exit 1
    fi
  fi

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
