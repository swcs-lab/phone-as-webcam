#!/usr/bin/env bash
# Builds the P.A.W. CoreMediaIO camera system extension with swiftc (no Xcode
# project required). Run on macOS 12.3+ with the Command Line Tools installed:
#
#   bash build.sh
#
# Environment:
#   PAW_TEAM_ID               Team ID prefix for the Mach service name and the
#                             app-group entitlement. When set, the built
#                             Info.plist gets "$PAW_TEAM_ID.dev.phoneaswebcam.camera".
#   PAW_ARCHS                 Space-separated architectures (default: host arch,
#                             e.g. "arm64", "x86_64" or "arm64 x86_64").
#   PAW_MARKETING_VERSION     CFBundleShortVersionString (default 0.1.0).
#   PAW_BUILD_NUMBER          CFBundleVersion (default 1). Bump it for every
#                             replacement install; macOS will not swap an
#                             extension with the same CFBundleVersion.
#   PAW_BUILD_DIR             Output directory (default ./build).
#   PAW_DEBUG=1               Build with -Onone -g instead of -O.
#   PAW_CODESIGN_IDENTITY     Optional codesign identity (e.g. "Developer ID
#                             Application: Name (TEAMID)"). Without it the
#                             bundle is left unsigned.
#   PAW_CODESIGN_TIMESTAMP=0  Omit --timestamp from codesign (offline dev).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

BUNDLE_ID="dev.phoneaswebcam.camera-extension"
EXECUTABLE_NAME="PhoneAsWebcamCameraExtension"
APP_GROUP_BASE="dev.phoneaswebcam.camera"
MIN_MACOS="12.3"

VERSION="${PAW_MARKETING_VERSION:-0.1.0}"
BUILD_NUMBER="${PAW_BUILD_NUMBER:-1}"
BUILD_DIR="${PAW_BUILD_DIR:-$SCRIPT_DIR/build}"
OUT_BUNDLE="$BUILD_DIR/$BUNDLE_ID.systemextension"

if [[ -n "${PAW_TEAM_ID:-}" ]]; then
  MACH_SERVICE_NAME="${PAW_TEAM_ID}.${APP_GROUP_BASE}"
  TEAM_PREFIX="${PAW_TEAM_ID}."
else
  MACH_SERVICE_NAME="${APP_GROUP_BASE}"
  TEAM_PREFIX=""
fi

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
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/paw-camera-extension.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

BINARIES=()
for ARCH in $ARCHS; do
  OUT_BIN="$TMP_DIR/${EXECUTABLE_NAME}-${ARCH}"
  echo "Compiling ${EXECUTABLE_NAME} for ${ARCH} (macOS ${MIN_MACOS})..."
  "${SWIFTC[@]}" \
    -target "${ARCH}-apple-macos${MIN_MACOS}" \
    "${SWIFT_FLAGS[@]}" \
    -framework CoreMediaIO \
    -framework CoreMedia \
    -framework CoreVideo \
    -framework CoreFoundation \
    -framework Foundation \
    -framework Accelerate \
    -framework CoreGraphics \
    -framework CoreText \
    -framework IOKit \
    -o "$OUT_BIN" \
    "${SOURCES[@]}"
  BINARIES+=("$OUT_BIN")
done

# Assemble the system-extension bundle. The bundle filename MUST equal the
# bundle identifier ("<id>.systemextension") for OSSystemExtensionRequest and
# sysextd to find it.
rm -rf "$OUT_BUNDLE"
mkdir -p "$OUT_BUNDLE/Contents/MacOS"
if [[ ${#BINARIES[@]} -gt 1 ]]; then
  lipo -create "${BINARIES[@]}" -output "$OUT_BUNDLE/Contents/MacOS/$EXECUTABLE_NAME"
else
  cp "${BINARIES[0]}" "$OUT_BUNDLE/Contents/MacOS/$EXECUTABLE_NAME"
fi
chmod 755 "$OUT_BUNDLE/Contents/MacOS/$EXECUTABLE_NAME"

PLIST="$OUT_BUNDLE/Contents/Info.plist"
cp "$SCRIPT_DIR/Info.plist" "$PLIST"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$PLIST"
plutil -replace CFBundleVersion -string "$BUILD_NUMBER" "$PLIST"
plutil -replace CMIOExtension.CMIOExtensionMachServiceName -string "$MACH_SERVICE_NAME" "$PLIST"
plutil -lint "$PLIST" >/dev/null

if [[ -n "${PAW_CODESIGN_IDENTITY:-}" ]]; then
  if [[ -z "${PAW_TEAM_ID:-}" ]]; then
    echo "warning: PAW_TEAM_ID is unset; the Mach service name and app group are not team-prefixed and sysextd may reject the extension." >&2
  fi
  ENTITLEMENTS="$TMP_DIR/$BUNDLE_ID.entitlements"
  sed "s/\$(TeamIdentifierPrefix)/${TEAM_PREFIX}/g" \
    "$SCRIPT_DIR/$BUNDLE_ID.entitlements" > "$ENTITLEMENTS"
  plutil -lint "$ENTITLEMENTS" >/dev/null
  CODESIGN_ARGS=(--force --options runtime --entitlements "$ENTITLEMENTS" --sign "$PAW_CODESIGN_IDENTITY")
  if [[ "${PAW_CODESIGN_TIMESTAMP:-1}" != "0" ]]; then
    CODESIGN_ARGS+=(--timestamp)
  fi
  echo "Signing ${OUT_BUNDLE} as '${PAW_CODESIGN_IDENTITY}'..."
  codesign "${CODESIGN_ARGS[@]}" "$OUT_BUNDLE"
  codesign --verify --strict --verbose=2 "$OUT_BUNDLE"
else
  if command -v codesign >/dev/null 2>&1; then
    echo "Ad-hoc signing ${OUT_BUNDLE} (does not grant system-extension activation; use PAW_CODESIGN_IDENTITY with a real team/provisioning profile for that)."
    codesign --force --sign - "$OUT_BUNDLE" || \
      echo "warning: ad-hoc codesign failed for ${OUT_BUNDLE}" >&2
  else
    echo "Not signing (set PAW_CODESIGN_IDENTITY to sign the extension bundle)."
  fi
fi

echo "Built: $OUT_BUNDLE"
echo "Mach service name: $MACH_SERVICE_NAME (embed in future install/activation scripts; not read at runtime)"
