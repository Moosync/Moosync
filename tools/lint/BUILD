load("@rules_python//python:defs.bzl", "py_binary")

package(default_visibility = ["//visibility:public"])

py_binary(
    name = "check_instrument",
    srcs = [
        "check_instrument.py",
        "instrument_common.py",
    ],
    legacy_create_init = 0,
    main = "check_instrument.py",
)

py_binary(
    name = "check_git_override",
    srcs = ["check_git_override.py"],
    legacy_create_init = 0,
    main = "check_git_override.py",
)
