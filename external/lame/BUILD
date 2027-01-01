load("@rules_foreign_cc//foreign_cc:configure.bzl", "configure_make")
load("@rules_foreign_cc//foreign_cc:make.bzl", "make_variant")

make_variant(
    name = "lame_msvc",
    # We can pass the makefile flag directly here
    args = [
        "/f Makefile.MSVC",
        "comp=msvc",
        "ASM=nasm",
        "MACHINE=/MACHINE:X64",
        "MSVCVER=Win64",
    ],
    build_data = [
        "@nasm//:nasm",
    ],
    env = {
        "PATH": "$$(dirname $(execpath @nasm//:nasm))",
    },
    lib_source = "@lame//:all_srcs",
    # Windows ffmpeg tries to find mp3lame.lib not libmp3lame.lib
    out_static_libs = ["mp3lame.lib"],
    # Manual install still required as NMake files don't support 'install'
    postfix_script = "\n".join([
        "mkdir -p $$INSTALLDIR/lib",
        "mkdir -p $$INSTALLDIR/include/lame",
        "find . -name 'libmp3lame*.lib' -exec cp {} $$INSTALLDIR/lib/mp3lame.lib \\; -quit",
        "cp include/lame.h $$INSTALLDIR/include/lame/",
    ]),
    tags = ["manual"],
    toolchain = "@rules_foreign_cc//toolchains:preinstalled_nmake_toolchain",
)

configure_make(
    name = "lame_nix",
    configure_options = [
        "--disable-shared",
        "--enable-static",
        "--disable-frontend",
    ] + select({
        "//:android_x86_64_config": [
            "--host=x86_64-linux-android",
            "CPPFLAGS=--target=x86_64-linux-android31",
        ],
        "//:android_arm64_config": [
            "--host=aarch64-linux-android",
            "CPPFLAGS=--target=aarch64-linux-android31",
        ],
        "@platforms//os:ios": [
            "--host=aarch64-apple-darwin",
            # The toolchain's flags are for libtool, not for ar.
            "AR_FLAGS=cr",
        ],
        "//tools/toolchains/mingw:windows_mingw": [
            "--host=x86_64-w64-mingw32",
        ],
        "//conditions:default": [],
    }),
    env = select({
        "@platforms//os:ios": {
            "AR": "",
        },
        "@platforms//os:macos": {
            "AR": "",
        },
        "//conditions:default": {},
    }),
    lib_name = "lame",
    lib_source = "@lame//:all_srcs",
    out_static_libs = ["libmp3lame.a"],
    tags = ["manual"],
)

alias(
    name = "lame",
    actual = select({
        "//external/openssl:msvc_compiler": ":lame_msvc",
        "//conditions:default": ":lame_nix",
    }),
    visibility = ["//visibility:public"],
)
