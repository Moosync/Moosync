load("@rpmpack//:def.bzl", "pkg_tar2rpm")
load("@rules_appimage//appimage:defs.bzl", "appimage")
load("@rules_pkg//pkg:deb.bzl", "pkg_deb")
load("@rules_pkg//pkg:mappings.bzl", "pkg_attributes", "pkg_files")
load("@rules_pkg//pkg:tar.bzl", "pkg_tar")
load("@rules_pkg//pkg:zip.bzl", "pkg_zip")
load("//:version.bzl", "APP_NAME", "RELEASE", "VERSION")

pkg_files(
    name = "moosync_binary",
    srcs = ["//ui/slint:slint_app"],
    attributes = pkg_attributes(mode = "0755"),
    prefix = "/usr/bin",
    renames = {
        "//ui/slint:slint_app": "//ui/slint:moosync",
    },
)

pkg_files(
    name = "moosync_desktop",
    srcs = ["moosync.desktop"],
    attributes = pkg_attributes(mode = "0644"),
    prefix = "/usr/share/applications",
)

pkg_files(
    name = "moosync_webview_lib",
    srcs = ["//core/oauth:moosync_webview"],
    attributes = pkg_attributes(mode = "0644"),
    prefix = "/usr/lib/moosync",
)

pkg_tar(
    name = "moosync_filesystem_tar",
    srcs = [
        ":moosync_binary",
        ":moosync_desktop",
        ":moosync_webview_lib",
    ],
    deps = ["//package:moosync_icons_tar"],
)

pkg_tar2rpm(
    name = "moosync_rpm_raw",
    arch = select({
        "@platforms//cpu:arm64": "aarch64",
        "@platforms//cpu:x86_64": "x86_64",
        "//conditions:default": "x86_64",
    }),
    data = ":moosync_filesystem_tar",
    pkg_name = "moosync",
    release = RELEASE,
    requires = [
        "openssl",
        "pulseaudio-libs",
    ],
    version = VERSION,
)

pkg_deb(
    name = "moosync_deb_raw",
    architecture = select({
        "@platforms//cpu:arm64": "arm64",
        "@platforms//cpu:x86_64": "amd64",
        "//conditions:default": "amd64",
    }),
    built_using = "bazel",
    data = ":moosync_filesystem_tar",
    depends = [
        "libssl3",
        "libpulse0",
    ],
    description = "Moosync",
    maintainer = "Sahil Gupte <ovenoboyo@gmail.com>",
    package = "moosync",
    version = VERSION,
)

appimage(
    name = "moosync_appimage_raw",
    binary = "//ui/slint:slint_app",
)

genrule(
    name = "portable_marker",
    outs = [".moosync-portable"],
    cmd = "echo 'portable=1' > $@",
)

pkg_files(
    name = "moosync_portable_binary",
    srcs = ["//ui/slint:slint_app"],
    attributes = pkg_attributes(mode = "0755"),
    renames = {
        "//ui/slint:slint_app": "//ui/slint:moosync",
    },
)

pkg_files(
    name = "moosync_portable_webview",
    srcs = ["//core/oauth:moosync_webview"],
    attributes = pkg_attributes(mode = "0644"),
)

pkg_files(
    name = "moosync_portable_marker_file",
    srcs = [":portable_marker"],
    attributes = pkg_attributes(mode = "0644"),
)

pkg_zip(
    name = "moosync_portable_raw",
    srcs = [
        ":moosync_portable_binary",
        ":moosync_portable_marker_file",
        ":moosync_portable_webview",
    ],
    out = "moosync-portable.zip",
)

genrule(
    name = "rename_x64",
    srcs = [
        ":moosync_rpm_raw",
        ":moosync_deb_raw",
        ":moosync_appimage_raw",
        ":moosync_portable_raw",
    ],
    outs = [
        "{}-{}-{}.x86_64.rpm".format(APP_NAME, VERSION, RELEASE),
        "{}-{}-{}.amd64.deb".format(APP_NAME, VERSION, RELEASE),
        "{}-{}-{}.x86_64.AppImage".format(APP_NAME, VERSION, RELEASE),
        "{}-{}-{}.x86_64-portable.zip".format(APP_NAME, VERSION, RELEASE),
    ],
    cmd = """
    cp $(location :moosync_rpm_raw) $(location {name}-{ver}-{rel}.x86_64.rpm) && \
    cp $(location :moosync_deb_raw) $(location {name}-{ver}-{rel}.amd64.deb) && \
    cp $(location :moosync_appimage_raw) $(location {name}-{ver}-{rel}.x86_64.AppImage) && \
    cp $(location :moosync_portable_raw) $(location {name}-{ver}-{rel}.x86_64-portable.zip)
    """.format(
        name = APP_NAME,
        rel = RELEASE,
        ver = VERSION,
    ),
)

genrule(
    name = "rename_arm64",
    srcs = [
        ":moosync_rpm_raw",
        ":moosync_deb_raw",
        ":moosync_appimage_raw",
        ":moosync_portable_raw",
    ],
    outs = [
        "{}-{}-{}.aarch64.rpm".format(APP_NAME, VERSION, RELEASE),
        "{}-{}-{}.arm64.deb".format(APP_NAME, VERSION, RELEASE),
        "{}-{}-{}.aarch64.AppImage".format(APP_NAME, VERSION, RELEASE),
        "{}-{}-{}.aarch64-portable.zip".format(APP_NAME, VERSION, RELEASE),
    ],
    cmd = """
    cp $(location :moosync_rpm_raw) $(location {name}-{ver}-{rel}.aarch64.rpm) && \
    cp $(location :moosync_deb_raw) $(location {name}-{ver}-{rel}.arm64.deb) && \
    cp $(location :moosync_appimage_raw) $(location {name}-{ver}-{rel}.aarch64.AppImage) && \
    cp $(location :moosync_portable_raw) $(location {name}-{ver}-{rel}.aarch64-portable.zip)
    """.format(
        name = APP_NAME,
        rel = RELEASE,
        ver = VERSION,
    ),
)

filegroup(
    name = "linux_release",
    srcs = select({
        "@platforms//cpu:arm64": [":rename_arm64"],
        "//conditions:default": [":rename_x64"],
    }),
    visibility = ["//visibility:public"],
)
