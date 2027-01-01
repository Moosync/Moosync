#!/bin/bash
# Assembles an unsigned Moosync.app and zips it.
# Usage: bundle.sh <binary> <Info.plist> <Contents.json of the asset catalog> <version> <release> <iphoneos|iphonesimulator> <output.zip>
set -euo pipefail

binary=$1
info_plist=$2
catalog=$(dirname "$3")
version=$4
release=$5
sdk=$6
output=$PWD/$7

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/Moosync.app"
mkdir "$app"

platform=iPhoneOS
if [ "$sdk" = iphonesimulator ]; then
    platform=iPhoneSimulator
fi

xcrun strip -x -o "$app/Moosync" "$binary"
chmod 755 "$app/Moosync"
sed -e "s/{{VERSION}}/$version/" -e "s/{{RELEASE}}/$release/" -e "s/{{PLATFORM}}/$platform/" \
    "$info_plist" > "$app/Info.plist"

# actool does not follow the symlinks that Bazel uses for inputs.
cp -RL "$catalog" "$work/Assets.xcassets"
chmod -R u+w "$work/Assets.xcassets"
if ! xcrun actool "$work/Assets.xcassets" --compile "$app" --platform "$sdk" \
    --minimum-deployment-target 17.0 --target-device iphone --app-icon AppIcon \
    --output-partial-info-plist "$work/icon.plist" > "$work/actool.log" 2>&1; then
    cat "$work/actool.log" >&2
    exit 1
fi
/usr/libexec/PlistBuddy -c "Merge $work/icon.plist" "$app/Info.plist"
plutil -convert binary1 "$app/Info.plist"

(cd "$work" && zip -qry "$output" Moosync.app)
