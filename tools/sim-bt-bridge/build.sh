#!/bin/sh
# Builds "Ferrite Sim Bar.app" into ~/Applications (or the folder given): the menu-bar item for the desktop sim and
# this Mac standing in for the radio's Bluetooth module, for a phone app (main.swift). The app follows the sim of the
# checkout it was built from. Needs only Apple's Command Line Tools (swiftc): no Xcode, no Apple account. Signed ad
# hoc, for this Mac only.
set -e
here=$(cd "$(dirname "$0")" && pwd)
dest="${1:-$HOME/Applications}"
app="$dest/Ferrite Sim Bar.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$here/Info.plist" "$app/Contents/Info.plist"
# the checkout whose target/sim the app reads
/usr/libexec/PlistBuddy -c "Add :FerriteRepo string $(cd "$here/../.." && pwd)" "$app/Contents/Info.plist"
# the icon: the Ferrite icon with the Bluetooth rune (make-icon.swift), at every size macOS asks for
tmp=$(mktemp -d)
swift "$here/make-icon.swift" "$here/../../assets/logo/icon-1024.png" "$tmp/icon-1024.png"
mkdir "$tmp/AppIcon.iconset"
for s in 16 32 128 256 512; do
  sips -z $s $s "$tmp/icon-1024.png" --out "$tmp/AppIcon.iconset/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$tmp/icon-1024.png" --out "$tmp/AppIcon.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$tmp/AppIcon.iconset" -o "$app/Contents/Resources/AppIcon.icns"
rm -rf "$tmp"
swiftc -swift-version 5 -O "$here/main.swift" -o "$app/Contents/MacOS/ferrite-sim-bar"
codesign --force --sign - "$app"
echo "$app"
