#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/.." && pwd)"
widget_root="${repo_root}/macos/MarkletWidgets"

arch=""
out_bundle="${repo_root}/.nsh/macos/MarkletWidgets.appex"

while [ $# -gt 0 ]; do
  case "$1" in
    --arch)
      arch="${2:-}"
      shift 2
      ;;
    --out)
      out_bundle="${2:-}"
      shift 2
      ;;
    *)
      echo "Usage: $0 [--arch arm64|x86_64|universal] [--out path/to/MarkletWidgets.appex]" >&2
      exit 1
      ;;
  esac
done

if [ -z "$arch" ]; then
  host_m="$(uname -m)"
  if [ "$host_m" = "arm64" ]; then
    arch="arm64"
  else
    arch="x86_64"
  fi
fi

sdk="$(xcrun --show-sdk-path --sdk macosx)"
swiftc_bin="$(xcrun --find swiftc)"
toolchain_dir="$(cd "$(dirname "$swiftc_bin")/../.." && pwd)"
xcode_ver="$(xcodebuild -version | awk '/Build version/ {print $3; exit}')"

sources=(
  "${widget_root}/Sources/SnapshotModels.swift"
  "${widget_root}/Sources/WidgetIntents.swift"
  "${widget_root}/Sources/WidgetViewsCommon.swift"
  "${widget_root}/Sources/BuiltInWidgets.swift"
  "${widget_root}/Sources/CustomCardWidget.swift"
  "${widget_root}/Sources/MarkletWidgetBundle.swift"
)

tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/marklet-widgets-build.XXXXXX")"
trap 'rm -rf "$tmp_dir"' EXIT

build_slice() {
  local slice_arch="$1"
  local slice_dir="${tmp_dir}/${slice_arch}"
  local target_triple="${slice_arch}-apple-macos14.0"
  mkdir -p "$slice_dir"

  xcrun --sdk macosx swiftc \
    -c \
    -parse-as-library \
    -whole-module-optimization \
    -O \
    -target "$target_triple" \
    -sdk "$sdk" \
    -module-name MarkletWidgets \
    -Xfrontend -const-gather-protocols-file -Xfrontend "${widget_root}/protocols.json" \
    -emit-const-values-path "${slice_dir}/MarkletWidgets.swiftconstvalues" \
    -emit-localized-strings \
    -emit-localized-strings-path "$slice_dir" \
    "${sources[@]}" \
    -o "${slice_dir}/MarkletWidgets.o"

  xcrun --sdk macosx swiftc \
    -target "$target_triple" \
    -sdk "$sdk" \
    -Xlinker -e -Xlinker _NSExtensionMain \
    -framework AppIntents \
    -framework WidgetKit \
    -framework SwiftUI \
    -framework Foundation \
    "${slice_dir}/MarkletWidgets.o" \
    -o "${slice_dir}/MarkletWidgets"
}

stage_bundle="${tmp_dir}/MarkletWidgets.appex"
mkdir -p "${stage_dir:=${stage_bundle}}"
mkdir -p "${stage_bundle}/Contents/MacOS" "${stage_bundle}/Contents/Resources"

case "$arch" in
  arm64|x86_64)
    build_slice "$arch"
    cp "${tmp_dir}/${arch}/MarkletWidgets" "${stage_bundle}/Contents/MacOS/MarkletWidgets"
    meta_arch="$arch"
    ;;
  universal)
    build_slice arm64
    build_slice x86_64
    lipo -create \
      "${tmp_dir}/arm64/MarkletWidgets" \
      "${tmp_dir}/x86_64/MarkletWidgets" \
      -output "${stage_bundle}/Contents/MacOS/MarkletWidgets"
    meta_arch="arm64"
    ;;
  *)
    echo "Unsupported --arch value: ${arch} (expected arm64, x86_64, or universal)" >&2
    exit 1
    ;;
esac
chmod 755 "${stage_bundle}/Contents/MacOS/MarkletWidgets"

meta_dir="${tmp_dir}/${meta_arch}"
printf '%s\n' "${sources[@]}" > "${tmp_dir}/sources.list"
printf '%s\n' "${meta_dir}/MarkletWidgets.swiftconstvalues" > "${tmp_dir}/consts.list"

stringsdata_args=()
if [ -f "${meta_dir}/MarkletWidgets.stringsdata" ]; then
  stringsdata_args+=(--stringsdata-file "${meta_dir}/MarkletWidgets.stringsdata")
fi

xcrun appintentsmetadataprocessor \
  --output "${stage_bundle}/Contents/Resources" \
  --toolchain-dir "$toolchain_dir" \
  --module-name MarkletWidgets \
  --sdk-root "$sdk" \
  --xcode-version "$xcode_ver" \
  --platform-family macOS \
  --deployment-target 14.0 \
  --target-triple "${meta_arch}-apple-macos14.0" \
  --source-file-list "${tmp_dir}/sources.list" \
  --swift-const-vals-list "${tmp_dir}/consts.list" \
  ${stringsdata_args[@]+"${stringsdata_args[@]}"} \
  --compile-time-extraction >/dev/null

cp "${widget_root}/Info.plist" "${stage_bundle}/Contents/Info.plist"

rm -rf "$out_bundle"
mkdir -p "$(dirname "$out_bundle")"
ditto "$stage_bundle" "$out_bundle"

codesign \
  --force \
  --sign - \
  --timestamp=none \
  --entitlements "${widget_root}/MarkletWidgets.entitlements" \
  "$out_bundle"

echo "Built ${out_bundle} (arch=${arch})"
