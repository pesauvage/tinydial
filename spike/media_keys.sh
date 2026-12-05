#!/bin/sh
# Tinydial — spike G2: builds spike/media_keys.swift into an app bundle, signed
# ad hoc, so that macOS asks for permissions in its own name.
#
#   sh spike/media_keys.sh OUT_DIR [VERSION]
#   open -n OUT_DIR/KeySpike.app --args listen 40
#   cat OUT_DIR/keyspike.log
#
# Signed ad hoc, the app's designated requirement is its cdhash: a rebuilt app
# loses its permissions. To sign with a stable certificate instead (G2, trial
# 4), make a throwaway code-signing identity in a temporary keychain:
#   openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -keyout key.pem \
#     -out cert.pem -subj "/CN=KeySpike Test Signing" \
#     -addext extendedKeyUsage=critical,codeSigning \
#     -addext keyUsage=critical,digitalSignature -addext basicConstraints=critical,CA:false
#   openssl pkcs12 -export -legacy -inkey key.pem -in cert.pem -out id.p12 -passout pass:spike
#   security create-keychain -p spike "$PWD/spike.keychain-db"
#   security unlock-keychain -p spike "$PWD/spike.keychain-db"
#   security import id.p12 -k "$PWD/spike.keychain-db" -P spike -T /usr/bin/codesign
#   security set-key-partition-list -S apple-tool:,apple: -s -k spike "$PWD/spike.keychain-db"
# then build with SIGN_IDENTITY (the hash from `security find-identity -p
# codesigning KEYCHAIN`) and SIGN_KEYCHAIN set. Two builds with different
# VERSION values keep the same designated requirement.
#
# Remove its permissions afterwards with:
#   tccutil reset Accessibility io.github.pesauvage.tinydial.keyspike
#   tccutil reset ListenEvent io.github.pesauvage.tinydial.keyspike
set -eu
out="${1:?usage: media_keys.sh OUT_DIR [VERSION]}"
version="${2:-1}"
app="$out/KeySpike.app"
mkdir -p "$app/Contents/MacOS"
swiftc -O -o "$app/Contents/MacOS/keyspike" "$(dirname "$0")/media_keys.swift"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>io.github.pesauvage.tinydial.keyspike</string>
  <key>CFBundleName</key><string>KeySpike</string>
  <key>CFBundleExecutable</key><string>keyspike</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSUIElement</key><true/>
</dict>
</plist>
PLIST
if [ -n "${SIGN_IDENTITY:-}" ]; then
  codesign --force --keychain "${SIGN_KEYCHAIN:?set SIGN_KEYCHAIN with SIGN_IDENTITY}" --sign "$SIGN_IDENTITY" "$app"
else
  codesign --force --sign - "$app"
fi
echo "$app"
