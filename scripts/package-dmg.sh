#!/usr/bin/env bash
set -euo pipefail

# Packages macos/build/LATO.app into a compressed DMG.
# Performs Developer ID signing & notarization ONLY when real Apple credentials
# are supplied via environment variables — never fakes signing or notarization.

APP_PATH="${1:-macos/build/LATO.app}"
DMG_PATH="${2:-dist/LATO-arm64.dmg}"

if [[ ! -d "${APP_PATH}" ]]; then
  echo "ERROR: ${APP_PATH} not found. Build LATO.xcodeproj with full Xcode first." >&2
  exit 1
fi

mkdir -p "$(dirname "${DMG_PATH}")"

if [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]]; then
  echo "Signing ${APP_PATH} with Hardened Runtime..."
  codesign --deep --force --verify --options runtime \
    --sign "${APPLE_SIGNING_IDENTITY}" \
    "${APP_PATH}"
else
  echo "NOTICE: APPLE_SIGNING_IDENTITY not set; producing UNSIGNED DMG."
fi

hdiutil create -volname "LATO" -srcfolder "${APP_PATH}" -ov -format UDZO "${DMG_PATH}"

if [[ -n "${APPLE_NOTARY_PROFILE:-}" ]]; then
  echo "Submitting ${DMG_PATH} for notarization..."
  xcrun notarytool submit "${DMG_PATH}" --keychain-profile "${APPLE_NOTARY_PROFILE}" --wait
  xcrun stapler staple "${DMG_PATH}"
else
  echo "NOTICE: APPLE_NOTARY_PROFILE not set; DMG is NOT notarized."
fi

shasum -a 256 "${DMG_PATH}"
