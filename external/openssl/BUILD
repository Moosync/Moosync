"""An openssl build file based on a snippet found in the github issue:
https://github.com/bazel-contrib/rules_foreign_cc/issues/337

Note that the $(PERL) "make variable" (https://docs.bazel.build/versions/main/be/make-variables.html)
is populated by the perl toolchain provided by rules_perl.
"""

load("@rules_foreign_cc//foreign_cc:defs.bzl", "configure_make", "configure_make_variant")

# Read https://wiki.openssl.org/index.php/Compilation_and_Installation

CONFIGURE_OPTIONS = [
    "no-comp",
    "no-idea",
    "no-weak-ssl-ciphers",
    "no-tests",
    "no-shared",
]

LIB_NAME = "openssl"

MAKE_TARGETS = [
    "build_libs",
    "install_dev",
]

config_setting(
    name = "msvc_compiler",
    flag_values = {
        "@bazel_tools//tools/cpp:compiler": "msvc-cl",
    },
    visibility = ["//visibility:public"],
)

alias(
    name = "openssl",
    actual = select({
        "//external/openssl:msvc_compiler": ":openssl_msvc",
        "@platforms//os:windows": ":openssl_mingw",
        "//conditions:default": "openssl_default",
    }),
    visibility = ["//visibility:public"],
)

configure_make_variant(
    name = "openssl_msvc",
    build_data = [
        "@nasm//:nasm",
    ],
    configure_command = "Configure",
    configure_in_place = True,
    configure_options = CONFIGURE_OPTIONS + [
        "VC-WIN64A",
        "AR=\"lib\"",
        "CC=\"cl\"",
        # Unset Microsoft Assembler (MASM) flags set by built-in MSVC toolchain,
        # as NASM is unsed to build OpenSSL rather than MASM
        "ASFLAGS=\" \"",
        "LD=\"link\"",
        "--libdir=lib",
    ],
    configure_prefix = "$$PERL",
    env = {
        "PATH": "$$(dirname $(execpath @nasm//:nasm))",
        "PERL": "$$EXT_BUILD_ROOT$$/$(PERL)",
        "CXXFLAGS": " ",
        "LDFLAGS": " ",
    },
    lib_name = LIB_NAME,
    lib_source = "@openssl//:all_srcs",
    out_static_libs = [
        "libssl.lib",
        "libcrypto.lib",
    ],
    postfix_script = """
        mkdir -p $$INSTALLDIR/lib/pkgconfig

        cat <<EOF > $$INSTALLDIR/lib/pkgconfig/libcrypto.pc
prefix=$$INSTALLDIR
exec_prefix=\\$${prefix}
libdir=\\$${prefix}/lib
includedir=\\$${prefix}/include

Name: OpenSSL-libcrypto
Description: OpenSSL cryptography library
Version: 3.0.0
Libs: -L\\$${libdir} -llibcrypto
Libs.private: -lcrypt32 -lws2_32 -ladvapi32 -luser32
Cflags: -I\\$${includedir}
EOF

        cat <<EOF > $$INSTALLDIR/lib/pkgconfig/libssl.pc
prefix=$$INSTALLDIR
exec_prefix=\\$${prefix}
libdir=\\$${prefix}/lib
includedir=\\$${prefix}/include

Name: OpenSSL-libssl
Description: Secure Sockets Layer and cryptography libraries
Version: 3.0.0
Requires: libcrypto
Libs: -L\\$${libdir} -llibssl
Cflags: -I\\$${includedir}
EOF

        cat <<EOF > $$INSTALLDIR/lib/pkgconfig/openssl.pc
prefix=$$INSTALLDIR
exec_prefix=\\$${prefix}
libdir=\\$${prefix}/lib
includedir=\\$${prefix}/include

Name: OpenSSL
Description: Secure Sockets Layer and cryptography libraries
Version: 3.0.0
Requires: libssl libcrypto
EOF
    """,
    targets = MAKE_TARGETS,
    toolchain = "@rules_foreign_cc//toolchains:preinstalled_nmake_toolchain",
    toolchains = ["@rules_perl//perl:current_exec_toolchain"],
)

configure_make(
    name = "openssl_mingw",
    args = ["-j"],
    configure_command = "Configure",
    configure_in_place = True,
    configure_options = CONFIGURE_OPTIONS + [
        "mingw64",
        "no-asm",
        "--libdir=lib",
    ],
    env = {
        "PERL": "$$EXT_BUILD_ROOT$$/external/$(PERL_RLOCATIONPATH)",
    },
    lib_name = LIB_NAME,
    lib_source = "@openssl//:all_srcs",
    out_static_libs = [
        "libssl.a",
        "libcrypto.a",
    ],
    targets = MAKE_TARGETS,
    toolchains = ["@rules_perl//perl:current_exec_toolchain"],
)

configure_make(
    name = "openssl_default",
    args = select({
        "@platforms//os:ios": [],
        "@platforms//os:macos": [],
        "//conditions:default": ["-j"],
    }),
    configure_command = select({
        "//:android_x86_64_config": "Configure",
        "//:android_arm64_config": "Configure",
        "@platforms//os:ios": "Configure",
        "//conditions:default": "config",
    }),
    configure_in_place = True,
    configure_options = CONFIGURE_OPTIONS + [
        "--libdir=lib",
    ] + select({
        "//:android_x86_64_config": ["linux-generic64"],
        "//:android_arm64_config": ["linux-generic64"],
        # The toolchain's ARFLAGS are for libtool, not for ar.
        "//:ios_device_config": [
            "ios64-xcrun",
            "ARFLAGS=qc",
        ],
        "//:ios_simulator_config": [
            "iossimulator-arm64-xcrun",
            "ARFLAGS=qc",
        ],
        "//conditions:default": [],
    }),
    env = select({
        "@platforms//os:ios": {
            "AR": "",
            "PERL": "$$EXT_BUILD_ROOT$$/$(PERL)",
        },
        "@platforms//os:macos": {
            "AR": "",
            "PERL": "$$EXT_BUILD_ROOT$$/$(PERL)",
        },
        "//conditions:default": {
            "PERL": "$$EXT_BUILD_ROOT$$/$(PERL)",
        },
    }),
    lib_name = LIB_NAME,
    lib_source = "@openssl//:all_srcs",
    # Note that for Linux builds, libssl must come before libcrypto on the linker command-line.
    # As such, libssl must be listed before libcrypto
    out_lib_dir = "lib",
    out_static_libs = [
        "libssl.a",
        "libcrypto.a",
    ],
    targets = MAKE_TARGETS,
    toolchains = ["@rules_perl//perl:current_exec_toolchain"],
)

filegroup(
    name = "gen_dir",
    srcs = [":openssl"],
    output_group = "gen_dir",
    visibility = ["//visibility:public"],
)
