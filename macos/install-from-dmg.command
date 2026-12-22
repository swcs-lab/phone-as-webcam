#!/bin/bash
# Install phone-as-webcam.app and PhoneAsWebcamMic.driver from the mounted DMG.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
APP_SRC="$SCRIPT_DIR/phone-as-webcam.app"
HAL_SRC="$SCRIPT_DIR/PhoneAsWebcamMic.driver"
APP_DST="/Applications/phone-as-webcam.app"
HAL_DST="/Library/Audio/Plug-Ins/HAL/PhoneAsWebcamMic.driver"

if [[ ! -d "$APP_SRC" ]]; then
  echo "error: $APP_SRC not found; run this script from the mounted phone-as-webcam DMG" >&2
  exit 1
fi

echo "Installing $APP_DST ..."
sudo rm -rf "$APP_DST"
sudo cp -R "$APP_SRC" "$APP_DST"
sudo chown -R root:wheel "$APP_DST" 2>/dev/null || true
# The release DMG is not Apple-notarized (that requires a paid Developer
# Program membership). Browsers stamp downloaded files with the quarantine
# flag, so strip it from the installed copies; Gatekeeper only blocks
# quarantined apps.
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

echo "Installed. Launching $APP_DST ..."
open "$APP_DST" 2>/dev/null || true
echo "If the app was already blocked before installing, allow it once in"
echo "System Settings -> Privacy & Security -> Open Anyway (macOS 15+),"
echo "or right-click -> Open on older macOS versions."
echo "If macOS asks, approve the camera system extension in System Settings -> Privacy & Security"
echo "and grant Local Network access for phone discovery."
