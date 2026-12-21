#!/usr/bin/env bash
# Build the native Outpaw Webcam.app (AppKit front-end) for macOS.
#
# Usage:
#   bash macos/app/build.sh [--output "/path/to/Outpaw Webcam.app"]
#
# Output (default): macos/build/Outpaw Webcam.app
#   Contents/Info.plist
#   Contents/MacOS/OutpawWebcam          (Swift/AppKit front-end, this directory)
#   Contents/MacOS/phone-as-webcam       (Rust host CLI, copied when available)
#   Contents/Resources/OutpawWebcam.icns (generated from brand/web/icon-512.png when possible)
#
# Environment:
#   APP_OUT           Output .app path (default: $BUILD_DIR/Outpaw Webcam.app)
#   BUILD_DIR         Scratch/build directory (default: macos/build)
#   HOST_BINARY       Explicit path to a prebuilt `phone-as-webcam` host binary
#                     to embed. When unset the script tries, in order:
#                       target/release/phone-as-webcam
#                       $BUILD_DIR/host/phone-as-webcam
#                       macos/host/phone-as-webcam
#                     and otherwise keeps an already embedded host binary.
#   SWIFTC            Swift compiler (default: swiftc)
#   MACOS_MIN         Deployment target (default: 12.3)
#   CODESIGN_IDENTITY Optional codesign identity; when set, the host binary (if
#                     present) and the app bundle are signed with it.
#
# The top-level macos/build.sh builds the Rust host and helper binaries and may
# call this script (or copy its own binaries into the assembled bundle).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MACOS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$MACOS_DIR/.." && pwd)"

BUILD_DIR="${BUILD_DIR:-$MACOS_DIR/build}"
APP_OUT="${APP_OUT:-$BUILD_DIR/Outpaw Webcam.app}"

while [ $# -gt 0 ]; do
    case "$1" in
        -o|--output)
            if [ $# -lt 2 ]; then
                echo "error: $1 needs a path" >&2
                exit 2
            fi
            APP_OUT="$2"
            shift 2
            ;;
        -h|--help)
            sed -n '2,30p' "$0"
            exit 0
            ;;
        *)
            echo "error: unknown argument: $1 (try --help)" >&2
            exit 2
            ;;
    esac
done

SWIFTC="${SWIFTC:-swiftc}"
MACOS_MIN="${MACOS_MIN:-12.3}"
EXECUTABLE_NAME="OutpawWebcam"
ARCH="$(uname -m)"
TARGET="${ARCH}-apple-macos${MACOS_MIN}"

CONTENTS="$APP_OUT/Contents"
MACOS_CONTENTS="$CONTENTS/MacOS"
RESOURCES="$CONTENTS/Resources"

if ! command -v "$SWIFTC" >/dev/null 2>&1; then
    echo "error: $SWIFTC not found. Install Xcode Command Line Tools (xcode-select --install)." >&2
    exit 1
fi

mkdir -p "$MACOS_CONTENTS" "$RESOURCES"

# ---- 1. Compile the Swift/AppKit front-end ---------------------------------
# The bridging header (paw_atomic.h, which includes paw_nv12.h) supplies the
# C atomic helpers and the NV12 -> BGRA converter.
SOURCES=(
    "$SCRIPT_DIR/main.swift"
    "$SCRIPT_DIR/AppDelegate.swift"
    "$SCRIPT_DIR/HostProcess.swift"
    "$SCRIPT_DIR/HostStatus.swift"
    "$SCRIPT_DIR/Discovery.swift"
    "$SCRIPT_DIR/ShmFrameSource.swift"
    "$SCRIPT_DIR/PreviewView.swift"
    "$SCRIPT_DIR/SystemExtension.swift"
)

for source in "${SOURCES[@]}"; do
    if [ ! -f "$source" ]; then
        echo "error: missing source file: $source" >&2
        exit 1
    fi
done

echo "[app] compiling $EXECUTABLE_NAME ($TARGET)"
"$SWIFTC" \
    -O \
    -swift-version 5 \
    -target "$TARGET" \
    -import-objc-header "$SCRIPT_DIR/paw_atomic.h" \
    -framework AppKit \
    -framework Foundation \
    -framework CoreGraphics \
    -framework QuartzCore \
    -framework SystemExtensions \
    -o "$MACOS_CONTENTS/$EXECUTABLE_NAME" \
    "${SOURCES[@]}"
chmod +x "$MACOS_CONTENTS/$EXECUTABLE_NAME"

# ---- 2. Info.plist and PkgInfo ---------------------------------------------
echo "[app] writing Info.plist"
cp "$SCRIPT_DIR/Info.plist" "$CONTENTS/Info.plist"
printf 'APPL????' > "$CONTENTS/PkgInfo"

# ---- 3. App icon (best effort, from the Outpaw brand PNG master) -----------
ICON_SRC="$REPO_ROOT/brand/web/icon-512.png"
if command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1 && [ -f "$ICON_SRC" ]; then
    ICONSET="$BUILD_DIR/OutpawWebcam.iconset"
    rm -rf "$ICONSET"
    mkdir -p "$ICONSET"
    icon_ok=1
    for entry in \
        "16:icon_16x16.png" "32:icon_16x16@2x.png" "32:icon_32x32.png" "64:icon_32x32@2x.png" \
        "128:icon_128x128.png" "256:icon_128x128@2x.png" "256:icon_256x256.png" \
        "512:icon_256x256@2x.png" "512:icon_512x512.png" "1024:icon_512x512@2x.png"; do
        size="${entry%%:*}"
        name="${entry#*:}"
        if ! sips -z "$size" "$size" "$ICON_SRC" --out "$ICONSET/$name" >/dev/null 2>&1; then
            icon_ok=0
            break
        fi
    done
    if [ "$icon_ok" = 1 ] && iconutil -c icns "$ICONSET" -o "$RESOURCES/OutpawWebcam.icns" >/dev/null 2>&1; then
        echo "[app] generated OutpawWebcam.icns from brand/web/icon-512.png"
    else
        echo "[app] note: could not generate OutpawWebcam.icns; the app will use the generic icon"
        rm -f "$RESOURCES/OutpawWebcam.icns"
    fi
    rm -rf "$ICONSET"
fi

# ---- 4. Embed the Rust host binary when one is available -------------------
HOST_DST="$MACOS_CONTENTS/phone-as-webcam"
HOST_SRC=""
if [ -n "${HOST_BINARY:-}" ]; then
    HOST_SRC="$HOST_BINARY"
else
    for candidate in \
        "$REPO_ROOT/target/release/phone-as-webcam" \
        "$BUILD_DIR/host/phone-as-webcam" \
        "$MACOS_DIR/host/phone-as-webcam"; do
        if [ -f "$candidate" ] && [ -x "$candidate" ]; then
            HOST_SRC="$candidate"
            break
        fi
    done
fi

if [ -n "$HOST_SRC" ]; then
    if [ ! -f "$HOST_SRC" ]; then
        echo "error: HOST_BINARY '$HOST_SRC' does not exist" >&2
        exit 1
    fi
    echo "[app] embedding host binary: $HOST_SRC"
    cp "$HOST_SRC" "$HOST_DST"
    chmod +x "$HOST_DST"
elif [ -x "$HOST_DST" ]; then
    echo "[app] no fresh host binary found; keeping existing Contents/MacOS/phone-as-webcam"
else
    echo "[app] warning: host binary not found; Contents/MacOS/phone-as-webcam is missing." >&2
    echo "[app]          Build it (cargo build --release -p phone-as-webcam-host), copy it next to" >&2
    echo "[app]          OutpawWebcam, set HOST_BINARY, or use the top-level macos/build.sh." >&2
fi

# ---- 5. Optional signing ----------------------------------------------------
if [ -n "${CODESIGN_IDENTITY:-}" ]; then
    if ! command -v codesign >/dev/null 2>&1; then
        echo "error: CODESIGN_IDENTITY is set but codesign was not found" >&2
        exit 1
    fi
    if [ -f "$HOST_DST" ]; then
        echo "[app] signing host binary with $CODESIGN_IDENTITY"
        codesign --force --sign "$CODESIGN_IDENTITY" "$HOST_DST"
    fi
    echo "[app] signing $APP_OUT with $CODESIGN_IDENTITY"
    ENTITLEMENTS="$SCRIPT_DIR/OutpawWebcam.entitlements"
    if [ -f "$ENTITLEMENTS" ]; then
        # Contains a TEAMID placeholder for the camera system extension's
        # application group; the top-level macos/build.sh may re-sign with the
        # real Team ID substituted.
        codesign --force --entitlements "$ENTITLEMENTS" --sign "$CODESIGN_IDENTITY" "$APP_OUT"
    else
        codesign --force --sign "$CODESIGN_IDENTITY" "$APP_OUT"
    fi
fi

echo "[app] built: $APP_OUT"
echo "[app] run:   open \"$APP_OUT\""
