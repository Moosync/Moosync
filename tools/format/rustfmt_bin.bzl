def _rustfmt_bin_impl(ctx):
    rustfmt_toolchain = ctx.toolchains["@rules_rust//rust/rustfmt:toolchain_type"]
    out = ctx.actions.declare_file(ctx.attr.name)
    ctx.actions.symlink(
        output = out,
        target_file = rustfmt_toolchain.rustfmt,
        is_executable = True,
    )
    return [
        DefaultInfo(
            files = depset([out]),
            executable = out,
            runfiles = ctx.runfiles(
                files = [out],
                transitive_files = rustfmt_toolchain.all_files,
            ),
        ),
    ]

rustfmt_bin = rule(
    implementation = _rustfmt_bin_impl,
    executable = True,
    toolchains = ["@rules_rust//rust/rustfmt:toolchain_type"],
)
