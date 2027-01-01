load("@rules_shell//shell:sh_binary.bzl", "sh_binary")
load("//:version.bzl", "RELEASE", "VERSION")

filegroup(
    name = "assets",
    srcs = glob(["Assets.xcassets/**/*"]),
)

# The simulator reads entitlements from the binary instead of the signature, and
# the Keychain refuses apps that have none.
genrule(
    name = "simulator_entitlements_der",
    srcs = ["Simulator.entitlements"],
    outs = ["Simulator.entitlements.der"],
    cmd = "xcrun derq query -f xml -i $< -o $@ --raw",
    tags = ["no-sandbox"],
    target_compatible_with = ["@platforms//os:ios"],
    visibility = ["//ui/slint:__pkg__"],
)

exports_files(
    ["Simulator.entitlements"],
    visibility = ["//ui/slint:__pkg__"],
)

genrule(
    name = "app",
    srcs = [
        "Assets.xcassets/Contents.json",
        "Info.plist",
        ":assets",
        "//ui/slint:slint_app",
    ],
    outs = ["Moosync-unsigned.zip"],
    cmd = "$(location bundle.sh) $(location //ui/slint:slint_app) $(location Info.plist) $(location Assets.xcassets/Contents.json) {version} {release} ".format(
        release = RELEASE,
        version = VERSION,
    ) + select({
        "//:ios_simulator_config": "iphonesimulator",
        "//conditions:default": "iphoneos",
    }) + " $@",
    # Compiles the icon with the installed Xcode.
    tags = ["no-sandbox"],
    target_compatible_with = ["@platforms//os:ios"],
    tools = ["bundle.sh"],
    visibility = ["//visibility:public"],
)

sh_binary(
    name = "install",
    srcs = ["install.sh"],
    args = ["$(rootpath :app)"],
    data = [":app"],
    target_compatible_with = ["@platforms//os:ios"],
)
