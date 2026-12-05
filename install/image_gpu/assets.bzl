"""gpu_assets(): IPSW-free format-2 GPU stage tar from //gpu:base."""

def _gpu_assets_impl(ctx):
    dirs = [f for f in ctx.files.base if f.is_directory]
    if len(dirs) != 1:
        fail("{} must produce one directory".format(ctx.attr.base.label))
    base = dirs[0]
    out = ctx.actions.declare_file(ctx.attr.name + ".tar")
    args = ctx.actions.args()
    args.add("--base", base.path)
    args.add("--out", out)
    ctx.actions.run(
        executable = ctx.executable._tool,
        arguments = [args],
        inputs = [base],
        outputs = [out],
        mnemonic = "SwitchGpuAsset",
        progress_message = "Packing %{label} format-2 GPU release asset",
    )
    return [DefaultInfo(files = depset([out]))]

gpu_assets = rule(
    implementation = _gpu_assets_impl,
    doc = "Deterministic format-2 GPU stage tar (gpu.stage + ngpu/ bundle files), free of IPSW bytes.",
    attrs = {
        "base": attr.label(mandatory = True, doc = "//gpu:base"),
        "_tool": attr.label(
            default = "//install/image_gpu:pack_gpu_asset",
            executable = True,
            cfg = "exec",
        ),
    },
)
