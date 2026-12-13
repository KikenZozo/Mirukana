#!/usr/bin/env bash
# Packages the release build into desktop/dist/. TARGET (rust target triple) and NAME come from the environment.
#   Windows : <NAME>.zip   = Mirukana.exe + libmpv-2.dll + mirukana_vocab.sqlite3 + LICENSE
#   macOS   : <NAME>.tar.gz = Mirukana.app (binary + dictionary + Info.plist + libmpv in Contents/Frameworks, from scripts/fetch_libmpv_macos.sh)
set -euo pipefail
: "${TARGET:?}"; : "${NAME:?}"
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)"/\1/')
BIN="target/$TARGET/release/mirukana"
mkdir -p dist
case "$TARGET" in
  *windows*)
    D="dist/$NAME"; rm -rf "$D"; mkdir -p "$D"
    cp "$BIN.exe" "$D/Mirukana.exe"
    cp libmpv/libmpv-2.dll libmpv/LIBMPV-NOTICE.txt "$D/"
    cp mirukana_vocab.sqlite3 LICENSE "$D/"
    (cd dist && 7z a -tzip "$NAME.zip" "$NAME" >/dev/null 2>&1 || powershell -Command "Compress-Archive -Force -Path '$NAME' -DestinationPath '$NAME.zip'")
    rm -rf "$D"
    ;;
  *apple-darwin*)
    APP="dist/Mirukana.app"; rm -rf "$APP"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
    cp "$BIN" "$APP/Contents/MacOS/Mirukana"
    cp mirukana_vocab.sqlite3 LICENSE "$APP/Contents/Resources/"
    # libmpv and its libraries travel inside the bundle (the application looks in ../Frameworks next to its binary)
    mkdir -p "$APP/Contents/Frameworks"
    cp libmpv-mac/*.dylib "$APP/Contents/Frameworks/"
    cp libmpv-mac/LIBMPV-NOTICE.txt "$APP/Contents/Resources/"
    cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Mirukana</string>
<key>CFBundleDisplayName</key><string>Mirukana</string>
<key>CFBundleIdentifier</key><string>dev.mirukana.app</string>
<key>CFBundleExecutable</key><string>Mirukana</string>
<key>CFBundleVersion</key><string>$VERSION</string>
<key>CFBundleShortVersionString</key><string>$VERSION</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSHighResolutionCapable</key><true/>
<key>LSMinimumSystemVersion</key><string>11.0</string>
</dict></plist>
PLIST
    # ad-hoc signature: required for the binary to start on recent macOS; it is NOT a developer signature
    codesign --force --deep -s - "$APP" || true
    tar -C dist -czf "dist/$NAME.tar.gz" Mirukana.app
    rm -rf "$APP"
    ;;
  *) echo "unsupported target $TARGET" >&2; exit 1 ;;
esac
ls -la dist
