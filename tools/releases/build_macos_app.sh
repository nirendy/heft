#!/bin/bash
# Usage: build_macos_app.sh <heft binary> <folder of heft-agent-* helpers> <output folder>
set -euo pipefail
heft=$1 helpers=$2 out=$3
version=$("$heft" --version | awk '{print $2}')
app="$out/Heft.app"

mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/agents"
install -m755 "$heft" "$app/Contents/MacOS/heft"
install -m755 "$helpers"/heft-agent-* "$app/Contents/Resources/agents/"
cp apps/macos/icon/Heft.icns "$app/Contents/Resources/Heft.icns"

plutil -create xml1 "$app/Contents/Info.plist"
set_plist() { plutil -insert "$1" "$2" "$3" "$app/Contents/Info.plist"; }
set_plist CFBundleIdentifier -string io.github.nirendy.heft
set_plist CFBundleName -string Heft
set_plist CFBundleExecutable -string heft
set_plist CFBundlePackageType -string APPL
set_plist CFBundleIconFile -string Heft.icns
set_plist CFBundleShortVersionString -string "$version"
set_plist CFBundleVersion -string "$version"
set_plist LSMinimumSystemVersion -string "$MACOSX_DEPLOYMENT_TARGET"
set_plist NSHighResolutionCapable -bool true

codesign --force --sign - "$app"
codesign --verify --strict "$app"

staging=$(mktemp -d)
cp -R "$app" "$staging/"
ln -s /Applications "$staging/Applications"
hdiutil create -quiet -volname "Heft $version" -srcfolder "$staging" -format UDZO "$out/Heft.dmg"
