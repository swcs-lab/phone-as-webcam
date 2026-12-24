#!/usr/bin/env bash
# Build all macOS phone-as-webcam components and assemble the app bundle.
#
# Requirements (on macOS 12.3+ with Xcode Command Line Tools + Rust):
#   - xcrun/swiftc, clang++, lipo, codesign, plutil, sips/iconutil (optional)
#   - cargo + rustup targets for the requested architecture(s)
#
# Environment:
#   CODESIGN_IDENTITY       Optional codesign identity (passes through to the
#                           extension/helper/app); empty = ad-hoc signing (`-`).
#   PAW_TEAM_ID             Optional Apple Team ID (prefixes Mach service name
#                           and app-group entitlements for the extension).
#   PAW_ARCHS               Optional arch list (e.g. "arm64", "x86_64" or
#                           "arm64 x86_64"); default is the host arch. Multiple
#                           slices are lipo'd into a universal build.
#   PAW_MARKETING_VERSION   CFBundleShortVersionString for app, extension and
#                           HAL plug-in (default 0.1.0).
#   PAW_BUILD_NUMBER        CFBundleVersion for app and extension (default 1).
#   PAW_BUILD_DIR           Output directory (default macos/build).
#   PAW_ADB_BINARY          Optional adb executable to embed at
#                           Contents/MacOS/adb for USB discovery.
#   PAW_APP_ENTITLEMENTS    Optional entitlements plist for signing the app
#                           (e.g. with com.apple.developer.system-extension.install).
#   PAW_SKIP_RUST=1         Reuse an existing target/release host binary.
#   CARGO_TARGET_DIR        Optional Cargo target directory.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BUILD_DIR="${PAW_BUILD_DIR:-$SCRIPT_DIR/build}"
CARGO_TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
HOST_ARCH="$(uname -m)"
ARCHS="${PAW_ARCHS:-$HOST_ARCH}"
CODESIGN_IDENTITY="${CODESIGN_IDENTITY:-}"
PAW_TEAM_ID="${PAW_TEAM_ID:-}"
MARKETING_VERSION="${PAW_MARKETING_VERSION:-0.1.0}"
BUILD_NUMBER="${PAW_BUILD_NUMBER:-1}"

echo "[build] repo: $ROOT"
echo "[build] output: $BUILD_DIR"
echo "[build] archs: $ARCHS"
echo "[build] version: $MARKETING_VERSION ($BUILD_NUMBER)"
mkdir -p "$BUILD_DIR"

# ---------------------------------------------------------------------------
# 1. Rust workspace host binary (one or more arch slices, lipo'd if needed)
# ---------------------------------------------------------------------------
HOST_BIN="$BUILD_DIR/host/phone-as-webcam"
mkdir -p "$BUILD_DIR/host"
if [[ "${PAW_SKIP_RUST:-0}" == "1" ]]; then
  for candidate in "$CARGO_TARGET/release/phone-as-webcam" "$SCRIPT_DIR/host/phone-as-webcam"; do
    if [[ -x "$candidate" ]]; then
      cp "$candidate" "$HOST_BIN"
      break
    fi
  done
else
  RUST_BINS=()
  for ARCH in $ARCHS; do
    case "$ARCH" in
      arm64) RUST_TARGET="aarch64-apple-darwin" ;;
      x86_64) RUST_TARGET="x86_64-apple-darwin" ;;
      *) RUST_TARGET="${ARCH}-apple-darwin" ;;
    esac
    echo "[build] cargo build --release -p phone-as-webcam-host --target $RUST_TARGET"
    cargo build --release --manifest-path "$ROOT/Cargo.toml" \
      -p phone-as-webcam-host --target "$RUST_TARGET"
    RUST_BINS+=("$CARGO_TARGET/$RUST_TARGET/release/phone-as-webcam")
  done
  if [[ ${#RUST_BINS[@]} -gt 1 ]]; then
    lipo -create "${RUST_BINS[@]}" -output "$HOST_BIN"
  else
    cp "${RUST_BINS[0]}" "$HOST_BIN"
  fi
fi
if [[ ! -x "$HOST_BIN" ]]; then
  echo "error: host binary was not produced at $HOST_BIN" >&2
  exit 1
fi
echo "[build] host binary: $HOST_BIN"

# ---------------------------------------------------------------------------
# 2. Camera system extension (Swift / CoreMediaIO)
# ---------------------------------------------------------------------------
EXT_BUILD_DIR="$BUILD_DIR/camera-extension"
if [[ -n "$CODESIGN_IDENTITY" ]]; then
  PAW_ARCHS="$ARCHS" PAW_BUILD_DIR="$EXT_BUILD_DIR" PAW_TEAM_ID="$PAW_TEAM_ID" \
    PAW_MARKETING_VERSION="$MARKETING_VERSION" PAW_BUILD_NUMBER="$BUILD_NUMBER" \
    PAW_CODESIGN_IDENTITY="$CODESIGN_IDENTITY" \
    bash "$SCRIPT_DIR/camera-extension/build.sh"
else
  PAW_ARCHS="$ARCHS" PAW_BUILD_DIR="$EXT_BUILD_DIR" PAW_TEAM_ID="$PAW_TEAM_ID" \
    PAW_MARKETING_VERSION="$MARKETING_VERSION" PAW_BUILD_NUMBER="$BUILD_NUMBER" \
    bash "$SCRIPT_DIR/camera-extension/build.sh"
fi
EXT_BUNDLE="$EXT_BUILD_DIR/dev.phoneaswebcam.camera-extension.systemextension"
if [[ ! -d "$EXT_BUNDLE" ]]; then
  echo "error: camera extension bundle missing at $EXT_BUNDLE" >&2
  exit 1
fi

# ---------------------------------------------------------------------------
# 3. Camera feeder helper (Swift / CoreMediaIO client)
# ---------------------------------------------------------------------------
FEED_BUILD_DIR="$BUILD_DIR/camera-feed"
PAW_ARCHS="$ARCHS" PAW_BUILD_DIR="$FEED_BUILD_DIR" bash "$SCRIPT_DIR/camera-feed/build.sh"
FEED_BIN="$FEED_BUILD_DIR/paw-camera-feed"
if [[ ! -x "$FEED_BIN" ]]; then
  echo "error: camera feeder missing at $FEED_BIN" >&2
  exit 1
fi

# ---------------------------------------------------------------------------
# 4. HAL audio plug-in (C++ / CoreAudio AudioServerPlugIn)
# ---------------------------------------------------------------------------
if [[ -n "$ARCHS" ]]; then
  CLANG_ARCHS=""
  for ARCH in $ARCHS; do
    CLANG_ARCHS="$CLANG_ARCHS -arch $ARCH"
  done
  ARCHS="$CLANG_ARCHS" PAW_MARKETING_VERSION="$MARKETING_VERSION" \
    PAW_BUILD_NUMBER="$BUILD_NUMBER" CODESIGN_IDENTITY="$CODESIGN_IDENTITY" \
    bash "$SCRIPT_DIR/audio-hal/build.sh"
else
  PAW_MARKETING_VERSION="$MARKETING_VERSION" PAW_BUILD_NUMBER="$BUILD_NUMBER" \
    CODESIGN_IDENTITY="$CODESIGN_IDENTITY" \
    bash "$SCRIPT_DIR/audio-hal/build.sh"
fi
HAL_BUNDLE="$SCRIPT_DIR/audio-hal/PhoneAsWebcamMic.driver"
if [[ ! -d "$HAL_BUNDLE" ]]; then
  echo "error: HAL plug-in missing at $HAL_BUNDLE" >&2
  exit 1
fi

# ---------------------------------------------------------------------------
# 5. Native AppKit app bundle and component assembly
# ---------------------------------------------------------------------------
APP_OUT="$BUILD_DIR/phone-as-webcam.app"
APP_SCRATCH="$BUILD_DIR/app-scratch"
# app/build.sh writes to APP_OUT; pass host binary and scratch dir.
if [[ -n "$CODESIGN_IDENTITY" ]]; then
  BUILD_DIR="$APP_SCRATCH" APP_OUT="$APP_OUT" HOST_BINARY="$HOST_BIN" \
    PAW_ARCHS="$ARCHS" PAW_TEAM_ID="$PAW_TEAM_ID" \
    PAW_MARKETING_VERSION="$MARKETING_VERSION" PAW_BUILD_NUMBER="$BUILD_NUMBER" \
    CODESIGN_IDENTITY="$CODESIGN_IDENTITY" bash "$SCRIPT_DIR/app/build.sh"
else
  BUILD_DIR="$APP_SCRATCH" APP_OUT="$APP_OUT" HOST_BINARY="$HOST_BIN" \
    PAW_ARCHS="$ARCHS" PAW_TEAM_ID="$PAW_TEAM_ID" \
    PAW_MARKETING_VERSION="$MARKETING_VERSION" PAW_BUILD_NUMBER="$BUILD_NUMBER" \
    bash "$SCRIPT_DIR/app/build.sh"
fi

APP_CONTENTS="$APP_OUT/Contents"
mkdir -p "$APP_CONTENTS/MacOS" "$APP_CONTENTS/Library/SystemExtensions" "$APP_CONTENTS/Resources"

# Ensure host/helper/extension are in their final locations.
cp "$HOST_BIN" "$APP_CONTENTS/MacOS/phone-as-webcam"
chmod 755 "$APP_CONTENTS/MacOS/phone-as-webcam"
cp "$FEED_BIN" "$APP_CONTENTS/MacOS/paw-camera-feed"
chmod 755 "$APP_CONTENTS/MacOS/paw-camera-feed"
rm -rf "$APP_CONTENTS/Library/SystemExtensions/dev.phoneaswebcam.camera-extension.systemextension"
cp -R "$EXT_BUNDLE" "$APP_CONTENTS/Library/SystemExtensions/"

# Optional bundled adb for USB discovery (never downloaded automatically).
ADB_SOURCE="${PAW_ADB_BINARY:-}"
if [[ -z "$ADB_SOURCE" ]] && command -v adb >/dev/null 2>&1; then
  ADB_SOURCE="$(command -v adb)"
fi
if [[ -n "$ADB_SOURCE" && -x "$ADB_SOURCE" ]]; then
  cp "$ADB_SOURCE" "$APP_CONTENTS/MacOS/adb"
  chmod 755 "$APP_CONTENTS/MacOS/adb"
  echo "[build] embedded adb: $ADB_SOURCE"
else
  echo "[build] note: no adb binary embedded; USB discovery uses PATH"
fi

# Sign helper and re-sign the assembled app (and nested extension) when an
# identity was supplied. Without an identity, ad-hoc sign everything (`-`) so
# the bundle seal and arm64 signatures are valid; Gatekeeper still requires the
# standard Open Anyway / xattr workaround for quarantined downloads, and the
# camera system extension still cannot activate without a real team/provisioning
# profile.
if [[ -n "$CODESIGN_IDENTITY" ]]; then
  echo "[build] signing assembled app with '$CODESIGN_IDENTITY'"
  codesign --force --sign "$CODESIGN_IDENTITY" "$APP_CONTENTS/MacOS/phone-as-webcam"
  codesign --force --sign "$CODESIGN_IDENTITY" "$APP_CONTENTS/MacOS/paw-camera-feed"
  if [[ -n "$PAW_APP_ENTITLEMENTS" && -f "$PAW_APP_ENTITLEMENTS" ]]; then
    codesign --force --options runtime --entitlements "$PAW_APP_ENTITLEMENTS" \
      --sign "$CODESIGN_IDENTITY" "$APP_OUT"
  else
    codesign --force --sign "$CODESIGN_IDENTITY" "$APP_OUT"
  fi
  codesign --verify --deep --strict "$APP_OUT" || \
    echo "[build] warning: codesign verification reported issues (nested extension may need its own signing)" >&2
else
  if command -v codesign >/dev/null 2>&1; then
    echo "[build] CODESIGN_IDENTITY not set; ad-hoc signing assembled app (codesign --deep --sign -)"
    codesign --force --sign - "$APP_CONTENTS/MacOS/phone-as-webcam"
    codesign --force --sign - "$APP_CONTENTS/MacOS/paw-camera-feed"
    codesign --force --deep --sign - "$APP_OUT"
    codesign --verify --deep --strict "$APP_OUT" || \
      echo "[build] warning: ad-hoc codesign verification reported issues" >&2
  else
    echo "[build] warning: CODESIGN_IDENTITY not set and codesign not found; app is unsigned."
  fi
  echo "[build] Note: ad-hoc signing is not notarization. Friends should use macos/install-release.sh,"
  echo "[build] the Homebrew cask, or the documented Open Anyway / xattr workaround;"
  echo "[build] see macos/README.md. The camera system extension still needs Apple"
  echo "[build] Developer ID signing + provisioning profile to activate; the CLI, preview"
  echo "[build] and HAL microphone work without it."
fi

echo "[build] done: $APP_OUT"
echo "[build] HAL plug-in: $HAL_BUNDLE"
echo "[build] Install with: bash macos/install.sh"
