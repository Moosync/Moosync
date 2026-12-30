#!/bin/bash
# Signs Moosync.app with a local development profile and installs it on an iPhone.
# Usage: bazel run --config=ios_arm64 -c opt //package/ios:install -- [device name or UDID]
# MOOSYNC_IOS_PROFILE overrides the provisioning profile that is picked.
set -euo pipefail

archive=$1
device=${2:-}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

ditto -x -k "$archive" "$work"
app="$work/Moosync.app"
bundle_id=$(plutil -extract CFBundleIdentifier raw "$app/Info.plist")

read_profile() { security cms -D -i "$1" -o "$work/profile.plist" 2> /dev/null; }

# Accepts development profiles for this app or for every app of a team.
profile_matches() {
    read_profile "$1" || return 1
    [ "$(plutil -extract Entitlements.get-task-allow raw "$work/profile.plist" 2> /dev/null)" = true ] || return 1
    [[ $(plutil -extract ExpirationDate raw "$work/profile.plist") > $(date -u +%Y-%m-%dT%H:%M:%SZ) ]] || return 1
    local app_id
    app_id=$(plutil -extract Entitlements.application-identifier raw "$work/profile.plist") || return 1
    [ "${app_id#*.}" = "*" ] || [ "${app_id#*.}" = "$bundle_id" ]
}

profile=${MOOSYNC_IOS_PROFILE:-}
if [ -z "$profile" ]; then
    for candidate in \
        "$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles"/*.mobileprovision \
        "$HOME/Library/MobileDevice/Provisioning Profiles"/*.mobileprovision; do
        if [ -f "$candidate" ] && profile_matches "$candidate"; then
            profile=$candidate
            break
        fi
    done
fi
if [ -z "$profile" ]; then
    echo "No development provisioning profile covers $bundle_id. Create one in Xcode first." >&2
    exit 1
fi
read_profile "$profile"
team=$(plutil -extract TeamIdentifier.0 raw "$work/profile.plist")

# Uses the installed identity whose certificate is in the profile.
identity=""
installed=$(security find-identity -v -p codesigning)
count=$(plutil -extract DeveloperCertificates raw "$work/profile.plist")
for ((index = 0; index < count; index++)); do
    hash=$(plutil -extract "DeveloperCertificates.$index" raw "$work/profile.plist" |
        base64 -D | shasum -a 1 | cut -d' ' -f1 | tr '[:lower:]' '[:upper:]')
    if [[ $installed == *"$hash"* ]]; then
        identity=$hash
        break
    fi
done
if [ -z "$identity" ]; then
    echo "No installed signing certificate belongs to $profile." >&2
    exit 1
fi

cat > "$work/entitlements.plist" << PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>application-identifier</key><string>$team.$bundle_id</string>
    <key>com.apple.developer.team-identifier</key><string>$team</string>
    <key>get-task-allow</key><true/>
    <key>keychain-access-groups</key><array><string>$team.$bundle_id</string></array>
</dict>
</plist>
PLIST
cp "$profile" "$app/embedded.mobileprovision"
xattr -cr "$app"
codesign --force --sign "$identity" --entitlements "$work/entitlements.plist" --generate-entitlement-der "$app"
codesign --verify --strict --verbose=2 "$app"

if [ "$device" = --sign-only ]; then
    echo "Signed for team $team."
    exit 0
fi
if [ -z "$device" ]; then
    echo "Pass the name or UDID of the device. Known devices:" >&2
    xcrun devicectl list devices >&2
    exit 1
fi
xcrun devicectl device install app --device "$device" "$app"
xcrun devicectl device process launch --terminate-existing --device "$device" "$bundle_id"
