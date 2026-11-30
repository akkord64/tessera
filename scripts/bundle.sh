#!/bin/bash
# Builds the release binary, wraps it in Tessera.app and code-signs it.
# Identity: $SIGN_IDENTITY, else a "Developer ID Application" certificate, else "Apple Development".
# Notarization (only possible with a Developer ID certificate):
#   NOTARY_PROFILE=<keychain profile from `xcrun notarytool store-credentials`> scripts/bundle.sh
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release -p tessera-app

OUT=target/bundle
APP="$OUT/Tessera.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/tessera "$APP/Contents/MacOS/Tessera"

cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Tessera</string>
  <key>CFBundleDisplayName</key><string>Tessera</string>
  <key>CFBundleIdentifier</key><string>io.github.akkord64.tessera</string>
  <key>CFBundleExecutable</key><string>Tessera</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.0.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
PLIST

IDS=$(security find-identity -v -p codesigning)
if [ -z "${SIGN_IDENTITY:-}" ]; then
  SIGN_IDENTITY=$(echo "$IDS" | sed -n 's/.*"\(Developer ID Application:[^"]*\)".*/\1/p' | head -1)
fi
if [ -z "${SIGN_IDENTITY:-}" ]; then
  SIGN_IDENTITY=$(echo "$IDS" | sed -n 's/.*"\(Apple Development:[^"]*\)".*/\1/p' | head -1)
  echo "warning: no Developer ID Application certificate found; signing with: $SIGN_IDENTITY (runs on this Mac, cannot be notarized)" >&2
fi
[ -n "$SIGN_IDENTITY" ] || { echo "no signing identity found" >&2; exit 1; }

codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP"
codesign --verify --strict --verbose=2 "$APP"
echo "signed: $APP with $SIGN_IDENTITY"

if [ -n "${NOTARY_PROFILE:-}" ]; then
  ditto -c -k --keepParent "$APP" "$OUT/Tessera.zip"
  xcrun notarytool submit "$OUT/Tessera.zip" --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple "$APP"
  spctl --assess --type execute --verbose "$APP"
fi
