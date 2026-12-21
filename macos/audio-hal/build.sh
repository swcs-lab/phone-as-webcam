#!/usr/bin/env bash
# Build the P.A.W. Microphone CoreAudio HAL plug-in bundle.
#
# Requirements: macOS 12.3+ with Xcode Command Line Tools (clang++, xcrun,
# codesign). Run from anywhere:
#
#   ./build.sh
#   ARCHS="-arch arm64" ./build.sh
#   MACOSX_DEPLOYMENT_TARGET=13.0 ./build.sh
#
# Environment:
#   ARCHS              Clang -arch flags (default "-arch arm64 -arch x86_64").
#   PAW_MARKETING_VERSION  CFBundleShortVersionString (default 1.0).
#   PAW_BUILD_NUMBER       CFBundleVersion (default 1.0).
#   CODESIGN_IDENTITY  Optional Developer ID/Apple identity; when unset the
#                      bundle is ad-hoc signed.
#
# Output: macos/audio-hal/PhoneAsWebcamMic.driver (bundle).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${SCRIPT_DIR}"

DRIVER_NAME="PhoneAsWebcamMic.driver"
BUNDLE_DIR="${SCRIPT_DIR}/${DRIVER_NAME}"
CONTENTS_DIR="${BUNDLE_DIR}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
EXECUTABLE="${MACOS_DIR}/PhoneAsWebcamMic"

CXX="${CXX:-clang++}"
ARCHS="${ARCHS:--arch arm64 -arch x86_64}"
MIN_MACOS="${MACOSX_DEPLOYMENT_TARGET:-12.3}"
VERSION="${PAW_MARKETING_VERSION:-1.0}"
BUILD_NUMBER="${PAW_BUILD_NUMBER:-1.0}"
CODESIGN_IDENTITY="${CODESIGN_IDENTITY:-}"

if ! command -v xcrun >/dev/null 2>&1; then
  echo "error: xcrun not found; install Xcode Command Line Tools on macOS" >&2
  exit 1
fi
SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"

rm -rf "${BUNDLE_DIR}"
mkdir -p "${MACOS_DIR}"

# -bundle produces the MH_BUNDLE executable CFPlugIn expects for a .driver.
# shellcheck disable=SC2086
"${CXX}" \
  -std=c++17 \
  -O2 \
  -fPIC \
  -fno-exceptions \
  -fno-rtti \
  -fvisibility=hidden \
  -mmacosx-version-min="${MIN_MACOS}" \
  -isysroot "${SDKROOT}" \
  ${ARCHS} \
  -Wall -Wextra \
  -bundle \
  -framework CoreAudio \
  -framework AudioToolbox \
  -framework CoreFoundation \
  -o "${EXECUTABLE}" \
  PhoneAsWebcamMic.cpp

cp Info.plist "${CONTENTS_DIR}/Info.plist"
plutil -replace CFBundleShortVersionString -string "${VERSION}" "${CONTENTS_DIR}/Info.plist"
plutil -replace CFBundleVersion -string "${BUILD_NUMBER}" "${CONTENTS_DIR}/Info.plist"
chmod +x "${EXECUTABLE}"

# Ad-hoc sign the bundle for local builds; use a Developer ID signature when
# CODESIGN_IDENTITY is provided.
if command -v codesign >/dev/null 2>&1; then
  if [[ -n "${CODESIGN_IDENTITY}" ]]; then
    if ! codesign --force --options runtime --timestamp --sign "${CODESIGN_IDENTITY}" "${BUNDLE_DIR}"; then
      echo "warning: Developer ID codesign failed; coreaudiod may refuse to load the bundle" >&2
    fi
  elif ! codesign --force --sign - "${BUNDLE_DIR}"; then
    echo "warning: ad-hoc codesign failed; coreaudiod may refuse to load the bundle" >&2
  fi
fi

echo "Built ${BUNDLE_DIR}"
echo "Install with:"
echo "  sudo rm -rf \"/Library/Audio/Plug-Ins/HAL/${DRIVER_NAME}\""
echo "  sudo cp -R \"${BUNDLE_DIR}\" \"/Library/Audio/Plug-Ins/HAL/${DRIVER_NAME}\""
echo "  sudo killall coreaudiod"
