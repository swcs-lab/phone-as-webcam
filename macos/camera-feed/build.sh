#!/usr/bin/env bash
# Builds paw-camera-feed with swiftc (no Xcode project required). Run on
# macOS 12.3+ with the Command Line Tools installed:
#
#   bash build.sh
#
# Environment:
#   PAW_ARCHS        Space-separated architectures (default: host arch, e.g.
#                    "arm64", "x86_64" or "arm64 x86_64").
#   PAW_BUILD_DIR    Output directory (default ./build).
#   PAW_DEBUG=1      Build with -Onone -g instead of -O.
#   PAW_SWIFTC       Override the Swift compiler command (default:
#                    "xcrun --sdk macosx swiftc").
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

EXECUTABLE_NAME="paw-camera-feed"
MIN_MACOS="12.3"
BUILD_DIR="${PAW_BUILD_DIR:-$SCRIPT_DIR/build}"
mkdir -p "$BUILD_DIR"

ARCHS="${PAW_ARCHS:-$(uname -m)}"
SWIFT_FLAGS=(-O)
if [[ "${PAW_DEBUG:-0}" == "1" ]]; then
  SWIFT_FLAGS=(-Onone -g)
fi

if [[ -n "${PAW_SWIFTC:-}" ]]; then
  read -r -a SWIFTC <<< "$PAW_SWIFTC"
else
  SWIFTC=(xcrun --sdk macosx swiftc)
fi

SOURCES=("$SCRIPT_DIR"/Sources/*.swift)
BRIDGING_HEADER="$SCRIPT_DIR/Sources/paw_atomic.h"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/paw-camera-feed.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

BINARIES=()
for ARCH in $ARCHS; do
  OUT_BIN="$TMP_DIR/${EXECUTABLE_NAME}-${ARCH}"
  echo "Compiling ${EXECUTABLE_NAME} for ${ARCH} (macOS ${MIN_MACOS})..."
  "${SWIFTC[@]}" \
    -target "${ARCH}-apple-macos${MIN_MACOS}" \
    "${SWIFT_FLAGS[@]}" \
    -import-objc-header "$BRIDGING_HEADER" \
    -framework CoreMediaIO \
    -framework CoreMedia \
    -framework CoreVideo \
    -framework CoreFoundation \
    -framework Foundation \
    -framework Accelerate \
    -o "$OUT_BIN" \
    "${SOURCES[@]}"
  BINARIES+=("$OUT_BIN")
done

OUT_BIN="$BUILD_DIR/$EXECUTABLE_NAME"
if [[ ${#BINARIES[@]} -gt 1 ]]; then
  lipo -create "${BINARIES[@]}" -output "$OUT_BIN"
else
  cp "${BINARIES[0]}" "$OUT_BIN"
fi
chmod 755 "$OUT_BIN"
if command -v codesign >/dev/null 2>&1; then
  codesign --force --sign - "$OUT_BIN" >/dev/null 2>&1 || \
    echo "warning: ad-hoc codesign failed for $OUT_BIN" >&2
fi
echo "Built: $OUT_BIN"
