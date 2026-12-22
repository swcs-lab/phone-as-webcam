#!/usr/bin/env bash
# Package the assembled phone-as-webcam.app and PhoneAsWebcamMic.driver into a DMG.
#
# Requirements: macOS with hdiutil/lipo.
#
# Environment:
#   PAW_MARKETING_VERSION   Version used in the DMG filename/volume name.
#   PAW_BUILD_DIR           Build output directory (default macos/build).
#   PAW_REQUIRE_UNIVERSAL=1 Fail unless the app, helper and HAL contain both
#                           arm64 and x86_64 slices.
#   CODESIGN_IDENTITY       Optional identity used to sign the DMG itself.
#
# Usage:
#   bash macos/package-dmg.sh [output.dmg]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BUILD_DIR="${PAW_BUILD_DIR:-$SCRIPT_DIR/build}"
APP="$BUILD_DIR/phone-as-webcam.app"
HAL="$SCRIPT_DIR/audio-hal/PhoneAsWebcamMic.driver"
VERSION="${PAW_MARKETING_VERSION:-0.0.0}"
OUT="${1:-$ROOT/dist/phone-as-webcam-${VERSION}-macos-universal.dmg}"

for required in "$APP" "$HAL"; do
  if [[ ! -d "$required" ]]; then
    echo "error: $required not found; run 'bash macos/build.sh' first" >&2
    exit 1
  fi
done

if [[ "${PAW_REQUIRE_UNIVERSAL:-0}" == "1" ]]; then
  for binary in \
    "$APP/Contents/MacOS/PhoneAsWebcam" \
    "$APP/Contents/MacOS/phone-as-webcam" \
    "$APP/Contents/MacOS/paw-camera-feed" \
    "$APP/Contents/Library/SystemExtensions/dev.phoneaswebcam.camera-extension.systemextension/Contents/MacOS/PhoneAsWebcamCameraExtension" \
    "$HAL/Contents/MacOS/PhoneAsWebcamMic"; do
    if [[ ! -f "$binary" ]]; then
      echo "error: expected universal binary missing: $binary" >&2
      exit 1
    fi
    archs="$(lipo -archs "$binary")"
    case " $archs " in
      *" arm64 "*) has_arm64=1 ;;
      *) has_arm64=0 ;;
    esac
    case " $archs " in
      *" x86_64 "*) has_x86_64=1 ;;
      *) has_x86_64=0 ;;
    esac
    if [[ "$has_arm64" != "1" || "$has_x86_64" != "1" ]]; then
      echo "error: $binary is not universal (archs: $archs)" >&2
      exit 1
    fi
  done
  echo "[package] universal check passed (arm64 + x86_64)"
fi

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/paw-dmg.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT

cp -R "$APP" "$STAGE/phone-as-webcam.app"
cp -R "$HAL" "$STAGE/PhoneAsWebcamMic.driver"
cp "$SCRIPT_DIR/install-from-dmg.command" "$STAGE/Install phone-as-webcam.command"
chmod +x "$STAGE/Install phone-as-webcam.command"
cp "$ROOT/LICENSE" "$ROOT/README.md" "$STAGE/"
cat > "$STAGE/HOW TO INSTALL.txt" <<'EOF'
phone-as-webcam for macOS
=========================

1. Double-click "Install phone-as-webcam.command" in this DMG.
   It copies the app to /Applications and the microphone plug-in to
   /Library/Audio/Plug-Ins/HAL, clears macOS quarantine flags on the installed
   copies, restarts coreaudiod and opens the app.

2. If macOS blocks the downloaded .command or app ("Apple could not verify..."),
   open System Settings -> Privacy & Security -> Open Anyway (macOS 15+), or
   right-click -> Open on older macOS versions. You only need to allow it once.

3. Do not double-click phone-as-webcam.app before installing; run the installer
   above so quarantine is cleared.

No-warning free install from Terminal (no Apple Developer account needed):

  curl -fsSL https://raw.githubusercontent.com/swcs-lab/phone-as-webcam/main/macos/install-release.sh | bash

Why? Apple notarization requires a paid Developer Program membership. Files
downloaded with curl are not quarantined, and the installer strips quarantine
from the installed app and driver. Never disable Gatekeeper system-wide.
EOF
ln -s /Applications "$STAGE/Applications"

mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"
hdiutil create \
  -volname "phone-as-webcam $VERSION" \
  -srcfolder "$STAGE" \
  -ov \
  -format UDZO \
  "$OUT"

if [[ -n "${CODESIGN_IDENTITY:-}" ]]; then
  codesign --force --timestamp --sign "$CODESIGN_IDENTITY" "$OUT"
fi

echo "[package] DMG: $OUT"
