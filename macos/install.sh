#!/usr/bin/env bash
# Install phone-as-webcam.app and the PhoneAsWebcamMic HAL plug-in on macOS.
# Run `bash macos/build.sh` first. Requires sudo for /Applications and HAL.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BUILD_DIR="${PAW_BUILD_DIR:-$SCRIPT_DIR/build}"

APP_SRC="$BUILD_DIR/phone-as-webcam.app"
HAL_SRC="$SCRIPT_DIR/audio-hal/PhoneAsWebcamMic.driver"
APP_DST="/Applications/phone-as-webcam.app"
HAL_DST="/Library/Audio/Plug-Ins/HAL/PhoneAsWebcamMic.driver"

if [[ ! -d "$APP_SRC" ]]; then
  echo "error: $APP_SRC not found; run 'bash macos/build.sh' first" >&2
  exit 1
fi

echo "Installing $APP_DST ..."
sudo rm -rf "$APP_DST"
sudo cp -R "$APP_SRC" "$APP_DST"
sudo chown -R root:wheel "$APP_DST" 2>/dev/null || true
sudo xattr -dr com.apple.quarantine "$APP_DST" 2>/dev/null || true

if [[ -d "$HAL_SRC" ]]; then
  echo "Installing $HAL_DST ..."
  sudo mkdir -p "/Library/Audio/Plug-Ins/HAL"
  sudo rm -rf "$HAL_DST"
  sudo cp -R "$HAL_SRC" "$HAL_DST"
  sudo chown -R root:wheel "$HAL_DST" 2>/dev/null || true
  sudo xattr -dr com.apple.quarantine "$HAL_DST" 2>/dev/null || true
  echo "Restarting coreaudiod so P.A.W. Microphone appears ..."
  sudo killall coreaudiod 2>/dev/null || true
else
  echo "warning: $HAL_SRC not found; skipping virtual microphone plug-in" >&2
fi

echo "Installed. Launch with: open \"$APP_DST\""
echo "If macOS asks, approve the camera system extension in System Settings -> Privacy & Security"
echo "and grant Local Network access for phone discovery."
