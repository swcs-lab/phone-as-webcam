#!/usr/bin/env bash
# Build the native phone-as-webcam.app (AppKit front-end) for macOS.
#
# Usage:
#   bash macos/app/build.sh [--output "/path/to/phone-as-webcam.app"]
#
# Output (default): macos/build/phone-as-webcam.app
#   Contents/Info.plist
#   Contents/MacOS/P.A.W.          (Swift/AppKit front-end, this directory)
#   Contents/MacOS/phone-as-webcam       (Rust host CLI, copied when available)
#   Contents/Resources/PhoneAsWebcam.icns (generated from brand/web/icon-512.png when possible)
#
# Environment:
#   APP_OUT           Output .app path (default: $BUILD_DIR/phone-as-webcam.app)
#   BUILD_DIR         Scratch/build directory (default: macos/build)
#   HOST_BINARY       Explicit path to a prebuilt `phone-as-webcam` host binary
#                     to embed. When unset the script tries, in order:
#                       target/release/phone-as-webcam
#                       $BUILD_DIR/host/phone-as-webcam
#                       macos/host/phone-as-webcam
#                     and otherwise keeps an already embedded host binary.
#   SWIFTC            Swift compiler (default: swiftc)
#   PAW_ARCHS         Space-separated architectures (default: host arch, e.g.
#                     "arm64", "x86_64" or "arm64 x86_64"); multiple slices are
#                     lipo'd into a universal binary.
#   PAW_MARKETING_VERSION  CFBundleShortVersionString override.
#   PAW_BUILD_NUMBER       CFBundleVersion override.
#   MACOS_MIN         Deployment target (default: 12.3)
#   PAW_TEAM_ID       Team ID substituted for TEAMID in the entitlements.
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
APP_OUT="${APP_OUT:-$BUILD_DIR/phone-as-webcam.app}"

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

MACOS_MIN="${MACOS_MIN:-12.3}"
EXECUTABLE_NAME="PhoneAsWebcam"
ARCHS="${PAW_ARCHS:-$(uname -m)}"

if [ -n "${SWIFTC:-}" ]; then
    read -r -a SWIFTC_CMD <<< "$SWIFTC"
elif command -v xcrun >/dev/null 2>&1; then
    SWIFTC_CMD=(xcrun --sdk macosx swiftc)
else
    SWIFTC_CMD=(swiftc)
fi

CONTENTS="$APP_OUT/Contents"
MACOS_CONTENTS="$CONTENTS/MacOS"
RESOURCES="$CONTENTS/Resources"

if ! command -v "${SWIFTC_CMD[0]}" >/dev/null 2>&1; then
    echo "error: ${SWIFTC_CMD[0]} not found. Install Xcode Command Line Tools (xcode-select --install)." >&2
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

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/paw-app.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

BINARIES=()
for ARCH in $ARCHS; do
    TARGET="${ARCH}-apple-macos${MACOS_MIN}"
    OUT_BIN="$TMP_DIR/${EXECUTABLE_NAME}-${ARCH}"
    echo "[app] compiling $EXECUTABLE_NAME ($TARGET)"
    "${SWIFTC_CMD[@]}" \
        -O \
        -swift-version 5 \
        -target "$TARGET" \
        -import-objc-header "$SCRIPT_DIR/paw_atomic.h" \
        -framework AppKit \
        -framework Foundation \
        -framework CoreGraphics \
        -framework QuartzCore \
        -framework SystemExtensions \
        -o "$OUT_BIN" \
        "${SOURCES[@]}"
    BINARIES+=("$OUT_BIN")
done

if [ ${#BINARIES[@]} -gt 1 ]; then
    lipo -create "${BINARIES[@]}" -output "$MACOS_CONTENTS/$EXECUTABLE_NAME"
else
    cp "${BINARIES[0]}" "$MACOS_CONTENTS/$EXECUTABLE_NAME"
fi
chmod +x "$MACOS_CONTENTS/$EXECUTABLE_NAME"

# ---- 2. Info.plist and PkgInfo ---------------------------------------------
echo "[app] writing Info.plist"
cp "$SCRIPT_DIR/Info.plist" "$CONTENTS/Info.plist"
if [ -n "${PAW_MARKETING_VERSION:-}" ]; then
    plutil -replace CFBundleShortVersionString -string "$PAW_MARKETING_VERSION" "$CONTENTS/Info.plist"
fi
if [ -n "${PAW_BUILD_NUMBER:-}" ]; then
    plutil -replace CFBundleVersion -string "$PAW_BUILD_NUMBER" "$CONTENTS/Info.plist"
fi
printf 'APPL????' > "$CONTENTS/PkgInfo"

# ---- 3. App icon (best effort, from the P.A.W. brand PNG master) -----------
ICON_SRC="$REPO_ROOT/brand/web/icon-512.png"
if command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1 && [ -f "$ICON_SRC" ]; then
    ICONSET="$BUILD_DIR/PhoneAsWebcam.iconset"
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
    if [ "$icon_ok" = 1 ] && iconutil -c icns "$ICONSET" -o "$RESOURCES/PhoneAsWebcam.icns" >/dev/null 2>&1; then
        echo "[app] generated PhoneAsWebcam.icns from brand/web/icon-512.png"
    else
        echo "[app] note: could not generate PhoneAsWebcam.icns; the app will use the generic icon"
        rm -f "$RESOURCES/PhoneAsWebcam.icns"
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
    echo "[app]          PhoneAsWebcam, set HOST_BINARY, or use the top-level macos/build.sh." >&2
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
    ENTITLEMENTS="$SCRIPT_DIR/PhoneAsWebcam.entitlements"
    if [ -f "$ENTITLEMENTS" ]; then
        # The template contains a TEAMID placeholder for the camera system
        # extension's application group. Substitute the real Team ID when one
        # is provided; otherwise sign without the template's literal value.
        if [ -n "${PAW_TEAM_ID:-}" ]; then
            ENTITLEMENTS="$TMP_DIR/PhoneAsWebcam.entitlements"
            sed "s/TEAMID/${PAW_TEAM_ID}/g" "$SCRIPT_DIR/PhoneAsWebcam.entitlements" > "$ENTITLEMENTS"
            plutil -lint "$ENTITLEMENTS" >/dev/null
            codesign --force --entitlements "$ENTITLEMENTS" --sign "$CODESIGN_IDENTITY" "$APP_OUT"
        else
            echo "[app] warning: PAW_TEAM_ID is unset; signing without entitlements" >&2
            codesign --force --sign "$CODESIGN_IDENTITY" "$APP_OUT"
        fi
    else
        codesign --force --sign "$CODESIGN_IDENTITY" "$APP_OUT"
    fi
elif command -v codesign >/dev/null 2>&1; then
    # Standard FOSS ad-hoc fallback: seals the bundle and keeps arm64 slices
    # signed, but does not satisfy Gatekeeper/notarization (users use Open
    # Anyway or xattr -cr, or our install scripts that clear quarantine).
    echo "[app] CODESIGN_IDENTITY not set; ad-hoc signing $APP_OUT"
    if [ -f "$HOST_DST" ]; then
        codesign --force --sign - "$HOST_DST" || true
    fi
    codesign --force --deep --sign - "$APP_OUT" || \
        echo "[app] warning: ad-hoc codesign failed" >&2
else
    echo "[app] warning: CODESIGN_IDENTITY not set and codesign not found; app is unsigned" >&2
fi

echo "[app] built: $APP_OUT"
echo "[app] run:   open \"$APP_OUT\""
