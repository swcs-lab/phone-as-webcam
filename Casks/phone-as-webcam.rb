cask "phone-as-webcam" do
  version "0.5.1"
  sha256 "820fffa140099d6becd915683342e63ed74b23fa131aefa0df7e2db840043767"

  url "https://github.com/swcs-lab/phone-as-webcam/releases/download/v#{version}/phone-as-webcam-#{version}-macos-universal.dmg"
  name "phone-as-webcam"
  desc "Use an Android phone as a webcam and microphone over local Wi-Fi or USB"
  homepage "https://github.com/swcs-lab/phone-as-webcam"

  depends_on macos: ">= :monterey"

  # The release DMG is not Apple-notarized, so Homebrew's quarantine flag would
  # make Gatekeeper block the app. This installer copies the app and HAL plug-in
  # itself and clears com.apple.quarantine from the installed copies.
  generated_script "install-cask.sh", content: <<~'SH'
    #!/bin/bash
    set -euo pipefail
    SRC_DIR="$(cd "$(dirname "$0")" && pwd)"
    APP_SRC="$SRC_DIR/phone-as-webcam.app"
    HAL_SRC="$SRC_DIR/PhoneAsWebcamMic.driver"
    APP_DST="/Applications/phone-as-webcam.app"
    HAL_DST="/Library/Audio/Plug-Ins/HAL/PhoneAsWebcamMic.driver"

    if [[ ! -d "$APP_SRC" ]]; then
      echo "error: $APP_SRC not found in the staged DMG" >&2
      exit 1
    fi

    rm -rf "$APP_DST"
    cp -R "$APP_SRC" "$APP_DST"
    chown -R root:wheel "$APP_DST" 2>/dev/null || true
    xattr -dr com.apple.quarantine "$APP_DST" 2>/dev/null || true

    if [[ -d "$HAL_SRC" ]]; then
      mkdir -p "/Library/Audio/Plug-Ins/HAL"
      rm -rf "$HAL_DST"
      cp -R "$HAL_SRC" "$HAL_DST"
      chown -R root:wheel "$HAL_DST" 2>/dev/null || true
      xattr -dr com.apple.quarantine "$HAL_DST" 2>/dev/null || true
      killall coreaudiod 2>/dev/null || true
    else
      echo "warning: $HAL_SRC not found; skipping virtual microphone plug-in" >&2
    fi
  SH

  generated_script "uninstall-cask.sh", content: <<~'SH'
    #!/bin/bash
    set -euo pipefail
    rm -rf "/Applications/phone-as-webcam.app"
    rm -rf "/Library/Audio/Plug-Ins/HAL/PhoneAsWebcamMic.driver"
    killall coreaudiod 2>/dev/null || true
  SH

  installer script: {
    executable: "#{staged_path}/install-cask.sh",
    sudo: true,
  }

  uninstall script: {
    executable: "#{staged_path}/uninstall-cask.sh",
    sudo: true,
  }

  zap :not_required

  caveats <<~EOS
    phone-as-webcam and its microphone plug-in are installed system-wide.
    On first launch, approve the camera extension in System Settings -> Privacy & Security
    and grant Local Network access so the app can find your phone.
    The camera extension requires a Developer ID signed build to activate; the app,
    preview, host CLI and microphone work without it.
    Uninstall with: brew uninstall --cask phone-as-webcam
  EOS
end
