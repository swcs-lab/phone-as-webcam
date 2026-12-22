#!/usr/bin/env bash
# Free, one-command macOS installer for phone-as-webcam releases.
#
#   curl -fsSL https://raw.githubusercontent.com/swcs-lab/phone-as-webcam/main/macos/install-release.sh | bash
#
# It downloads the latest universal DMG from GitHub Releases with `curl`,
# mounts it, runs the bundled installer, and strips the browser quarantine
# attribute from the installed app and HAL plug-in. Files fetched with `curl`
# are not quarantined, so Gatekeeper does not show the "not opened" warning on
# first launch. This avoids the paid Apple Developer Program / notarization
# requirement without disabling Gatekeeper globally.
#
# Environment overrides:
#   PAW_VERSION=0.5.1   Install a specific release tag instead of latest.
#   PAW_REPO=owner/repo Override the GitHub repository (for forks/testing).
#   PAW_DMG=/path.dmg   Install a local DMG instead of downloading one.
set -euo pipefail

REPO="${PAW_REPO:-swcs-lab/phone-as-webcam}"
VERSION="${PAW_VERSION:-}"
DMG_OVERRIDE="${PAW_DMG:-}"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/paw-install.XXXXXX")"
MNT="$WORK/mnt"
DMG="$WORK/phone-as-webcam.dmg"
MOUNTED=0

cleanup() {
  if [[ "$MOUNTED" == "1" ]]; then
    hdiutil detach "$MNT" -quiet >/dev/null 2>&1 || true
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

if [[ -n "$DMG_OVERRIDE" ]]; then
  if [[ ! -f "$DMG_OVERRIDE" ]]; then
    echo "error: PAW_DMG '$DMG_OVERRIDE' does not exist" >&2
    exit 1
  fi
  DMG="$DMG_OVERRIDE"
else
  if [[ -n "$VERSION" ]]; then
    VERSION="${VERSION#v}"
    URL="https://github.com/$REPO/releases/download/v$VERSION/phone-as-webcam-$VERSION-macos-universal.dmg"
  else
    echo "[install] looking up the latest macOS release ..."
    API_JSON="$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest")"
    URL="$(printf '%s\n' "$API_JSON" \
      | sed -n 's/.*"browser_download_url"[[:space:]]*:[[:space:]]*"\([^"]*macos-universal\.dmg\)".*/\1/p' \
      | head -n 1)"
    if [[ -z "$URL" ]]; then
      echo "error: no *-macos-universal.dmg asset found in the latest release of $REPO" >&2
      echo "Set PAW_VERSION=<tag> or download a DMG manually from GitHub Releases." >&2
      exit 1
    fi
  fi
  echo "[install] downloading $URL"
  curl -fsSL --retry 3 --retry-delay 2 -o "$DMG" "$URL"
  # Curl normally does not set this; clear it defensively in case an external
  # wrapper/network filter added it.
  xattr -d com.apple.quarantine "$DMG" 2>/dev/null || true
fi

if [[ "$DMG" != "$WORK/phone-as-webcam.dmg" ]]; then
  cp "$DMG" "$WORK/phone-as-webcam.dmg"
  DMG="$WORK/phone-as-webcam.dmg"
fi

mkdir -p "$MNT"
echo "[install] mounting DMG ..."
hdiutil attach -nobrowse -readonly -mountpoint "$MNT" "$DMG" >/dev/null
MOUNTED=1

INSTALLER="$MNT/Install phone-as-webcam.command"
if [[ ! -f "$INSTALLER" ]]; then
  # Fallback for a DMG built with an older naming scheme.
  INSTALLER="$(find "$MNT" -maxdepth 1 -name '*.command' -print -quit)"
fi
if [[ -z "$INSTALLER" || ! -f "$INSTALLER" ]]; then
  echo "error: installer command not found inside the DMG at $MNT" >&2
  exit 1
fi

echo "[install] running the DMG installer (sudo password may be required) ..."
bash "$INSTALLER"

echo "[install] done. The app and HAL microphone are installed with quarantine removed."
echo "[install] If the camera extension is not yet active, open phone-as-webcam from"
echo "[install] /Applications and approve it in System Settings -> Privacy & Security."
