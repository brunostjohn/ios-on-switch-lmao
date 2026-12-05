"""The downloads the desktop toolchains (bazel/desktop) add to Rust 1.98.0 and @llvm, each pinned by sha256: the
`desktop_toolchains` module extension in MODULE.bazel.

@desktop_rust_std   rust-std 1.98.0 for the targets the build's own Rust toolchain repositories don't carry.
@desktop_linux_gnu  Debian 11 (bullseye) glibc 2.31 sysroot (headers, crt objects, glibc/libgcc, static libstdc++,
                    and libxkbcommon/libxcb runtime libraries) for x86_64 and aarch64.
@desktop_msvc       the MSVC CRT and the Windows SDK for x86_64 and aarch64, which xwin fetches from Microsoft's
                    servers. Microsoft's Visual Studio and Windows SDK licences are accepted for every build machine.
"""

RUST_STD_VERSION = "1.98.0"

# channel-rust-1.98.0.toml's xz_hash values (rules_rust 0.75.0's known_shas.bzl).
RUST_STD = {
    "aarch64-pc-windows-msvc": "df28cbf39697dfbfac0633814b56c1ca6f07fd32a70ab2074cb095f3871ae338",
    "aarch64-unknown-linux-gnu": "a36f7ac98af20ef0ba6368aace0345efabbebaef7962eba99f47190fd256162d",
    "x86_64-apple-darwin": "8923fa9d0e0407b8a492e59d568e7aceff75949e1eee2e3e1b60e174373890cb",
    "x86_64-pc-windows-msvc": "81d123f834111ebeaf8b1eed0e93b0b66ea4bcf4cc1d3836d9a0314d4ea94a73",
    "x86_64-unknown-linux-gnu": "f5022e6c95a5ad23cca2513dc8281200f585fa188de6370aa37b128a43f876a3",
}

# Debian 11 (bullseye) is archived on archive.debian.org so its packages are immutable. Linking against glibc 2.31
# lets the shipped Linux binaries and AppImages run on Ubuntu 20.04+, Debian 11+, Fedora 32+, Arch and SteamOS, while
# statically linking libstdc++.a avoids any host GLIBCXX_* floor.
_DEBIAN_ARCHIVE = "https://archive.debian.org/debian/"

LINUX_GNU_DEBS = {
    "x86_64": [
        ("libc6", "pool/main/g/glibc/libc6_2.31-13+deb11u11_amd64.deb", "05f7264da867b37f4c5ce49266b558ea1e81e05a9464f623152fca70f3550282"),
        ("libc6-dev", "pool/main/g/glibc/libc6-dev_2.31-13+deb11u11_amd64.deb", "e7f7b45d9c5cfcf37609f0b6efd3c645272c812144703af89dfd32218fcb0fd3"),
        ("linux-libc-dev", "pool/main/l/linux/linux-libc-dev_5.10.223-1_amd64.deb", "e3be603bd12377bb90fcfb0f2048ca3a81c886e49d6f09945b82159d1c54f7b2"),
        ("libgcc-s1", "pool/main/g/gcc-10/libgcc-s1_10.2.1-6_amd64.deb", "e478f2709d8474165bb664de42e16950c391f30eaa55bc9b3573281d83a29daf"),
        ("libgcc-10-dev", "pool/main/g/gcc-10/libgcc-10-dev_10.2.1-6_amd64.deb", "3b711374092b84e732c4e73cf33e02cff02e34a5f105eb6467de8d9038e4cd9d"),
        ("libstdc++-10-dev", "pool/main/g/gcc-10/libstdc++-10-dev_10.2.1-6_amd64.deb", "20b1f56863dcc5f187d6cb53b2aa6149bd013be4ec67e10c2c31a22fda619a01"),
        ("libxkbcommon0", "pool/main/libx/libxkbcommon/libxkbcommon0_1.0.3-2_amd64.deb", "d74d0b9f0a6641b44c279644c7ac627fa7a9b92350b7c6ff37da94352885bcfc"),
        ("libxkbcommon-dev", "pool/main/libx/libxkbcommon/libxkbcommon-dev_1.0.3-2_amd64.deb", "1202d8c64e670876b58f5b3d3f797b1848ec462f7caeef8b1e597ecea18570b6"),
        ("libxkbcommon-x11-0", "pool/main/libx/libxkbcommon/libxkbcommon-x11-0_1.0.3-2_amd64.deb", "c786f80d1a5405e96167ebbebdd7d100b356c0a3ae0f87fb6f65f05f2e723f72"),
        ("libxkbcommon-x11-dev", "pool/main/libx/libxkbcommon/libxkbcommon-x11-dev_1.0.3-2_amd64.deb", "e6a6eecf10c2c43c3dbb8703ae6b748d9721ac19878bdadecdc6ebfadd9c7b83"),
        ("libxcb1", "pool/main/libx/libxcb/libxcb1_1.14-3_amd64.deb", "d5e0f047ed766f45eb7473947b70f9e8fddbe45ef22ecfd92ab712c0671a93ac"),
        ("libxcb-xkb1", "pool/main/libx/libxcb/libxcb-xkb1_1.14-3_amd64.deb", "91d9359576312d2d868114b49d4fddeb264542fe98d5dbb7bd0b7f61cec86562"),
        ("libxau6", "pool/main/libx/libxau/libxau6_1.0.9-1_amd64.deb", "679db1c4579ec7c61079adeaae8528adeb2e4bf5465baa6c56233b995d714750"),
        ("libxdmcp6", "pool/main/libx/libxdmcp/libxdmcp6_1.1.2-3_amd64.deb", "ecb8536f5fb34543b55bb9dc5f5b14c9dbb4150a7bddb3f2287b7cab6e9d25ef"),
        ("libbsd0", "pool/main/libb/libbsd/libbsd0_0.11.3-1+deb11u1_amd64.deb", "6ec5a08a4bb32c0dc316617f4bbefa8654c472d1cd4412ab8995f3955491f4a8"),
        ("libmd0", "pool/main/libm/libmd/libmd0_1.0.3-3_amd64.deb", "9e425b3c128b69126d95e61998e1b5ef74e862dd1fc953d91eebcc315aea62ea"),
    ],
    "aarch64": [
        ("libc6", "pool/main/g/glibc/libc6_2.31-13+deb11u11_arm64.deb", "baaa9aa184e2f21738c5819055e6740cc5b22f198e3f416e33f82b40ff6933d8"),
        ("libc6-dev", "pool/main/g/glibc/libc6-dev_2.31-13+deb11u11_arm64.deb", "28d478134722dcd4b0bd2045a199301d18713bf95947b9fce66634e7aeacab2e"),
        ("linux-libc-dev", "pool/main/l/linux/linux-libc-dev_5.10.223-1_arm64.deb", "8b6374a64412d33eac61d74f77b8f932da4b8a707ea8a614791e2a35b8917618"),
        ("libgcc-s1", "pool/main/g/gcc-10/libgcc-s1_10.2.1-6_arm64.deb", "e2fcdb378d3c1ad1bcb64d4fb6b37aab44011152beca12a4944f435a2582df1f"),
        ("libgcc-10-dev", "pool/main/g/gcc-10/libgcc-10-dev_10.2.1-6_arm64.deb", "80fc73d339ada2e194175afe83cd89014565242153b6e3c2128849d8817da367"),
        ("libstdc++-10-dev", "pool/main/g/gcc-10/libstdc++-10-dev_10.2.1-6_arm64.deb", "cee7ca63613b50a8a51cc670db385c7e6d1181b72c94148fc8b7992e4570782d"),
        ("libxkbcommon0", "pool/main/libx/libxkbcommon/libxkbcommon0_1.0.3-2_arm64.deb", "91c19f642af34ae8cb909d00d08bc83f0b4f8e87ddde6984bd8bff0f7bf83204"),
        ("libxkbcommon-dev", "pool/main/libx/libxkbcommon/libxkbcommon-dev_1.0.3-2_arm64.deb", "704aa9acb1643344c7ecd237f6d93efd96d6067fa5e9ec41ca2aba4b88a92f06"),
        ("libxkbcommon-x11-0", "pool/main/libx/libxkbcommon/libxkbcommon-x11-0_1.0.3-2_arm64.deb", "ed8c0a151b8b72df26906009b9035c6b31fd4cc47652219e8d3da605dcceb73f"),
        ("libxkbcommon-x11-dev", "pool/main/libx/libxkbcommon/libxkbcommon-x11-dev_1.0.3-2_arm64.deb", "45f7eb9413e989f87fe4e38ba9d14aace577a3d1e6309ccd1aa07f854455354f"),
        ("libxcb1", "pool/main/libx/libxcb/libxcb1_1.14-3_arm64.deb", "48f82b65c93adb7af7757961fdd2730928316459f008d767b7104a56bc20a8f1"),
        ("libxcb-xkb1", "pool/main/libx/libxcb/libxcb-xkb1_1.14-3_arm64.deb", "9f5e691887706ab67611ae76db2e619f8fad491d672a9c10c4be98ac7022d26f"),
        ("libxau6", "pool/main/libx/libxau/libxau6_1.0.9-1_arm64.deb", "36c2bf400641a80521093771dc2562c903df4065f9eb03add50d90564337ea6c"),
        ("libxdmcp6", "pool/main/libx/libxdmcp/libxdmcp6_1.1.2-3_arm64.deb", "e92569ac33247261aa09adfadc34ced3994ac301cf8b58de415a2d5dbf15ccfc"),
        ("libbsd0", "pool/main/libb/libbsd/libbsd0_0.11.3-1+deb11u1_arm64.deb", "614d36d41b670955a75526865bd321703f2accb6e0c07ee4c283fbba12e494df"),
        ("libmd0", "pool/main/libm/libmd/libmd0_1.0.3-3_arm64.deb", "3c490cdcce9d25e702e6587b6166cd8e7303fce8343642d9d5d99695282a9e5c"),
    ],
}

_MULTIARCH = {
    "x86_64": "x86_64-linux-gnu",
    "aarch64": "aarch64-linux-gnu",
}

# Rewrites absolute symlinks inside a Debian sysroot into relative symlinks so Bazel's sandbox never rejects dangling
# host-root links, removes unused docs/binaries/shared libstdc++.so (forcing static libstdc++.a), and prunes any
# dangling symlinks left from unextracted optional libraries (e.g. libasan.so, libgomp.so).
_NORMALIZE_SYSROOT_PERL = """
use strict;
use warnings;
use File::Find;
use File::Spec;
use Cwd qw(abs_path);

my $root = abs_path($ARGV[0]) or die "bad root";
my @links;
find({
    wanted => sub {
        push @links, $File::Find::name if -l $_;
    },
    no_chdir => 1,
}, $root);

for my $link (@links) {
    my $target = readlink($link);
    next unless defined $target;
    if ($target =~ m{^/}) {
        my $abs_target = $root . $target;
        my ($vol, $dir, undef) = File::Spec->splitpath($link);
        my $rel = File::Spec->abs2rel($abs_target, $dir);
        unlink($link) or die "unlink $link: $!";
        symlink($rel, $link) or die "symlink $rel -> $link: $!";
    }
}

for my $link (@links) {
    next unless -l $link;
    if (!-e $link) {
        unlink($link);
    }
}
"""

# xwin 0.10.0 as Homebrew builds it: xwin's own releases stopped shipping macOS binaries after 0.6.5.
XWIN = struct(
    url = "https://ghcr.io/v2/homebrew/core/xwin/blobs/sha256:bede9a47eb9d801ef267bb4f6f6348a200132785da7a2684daeac45ba8a34957",
    sha256 = "bede9a47eb9d801ef267bb4f6f6348a200132785da7a2684daeac45ba8a34957",
    binary = "xwin/0.10.0/bin/xwin",
)

# Visual Studio 17.14.45's channel manifest (https://aka.ms/vs/17/release/channel on 25 Nov 2026) and the package
# manifest it names. xwin checks every package against the package manifest's sha256s, but not the package manifest
# itself: the sha256 the channel gives for it never matches what Microsoft serves (xwin's src/manifest.rs). So it is
# pinned here and put where xwin's cache looks for it, under the name xwin gives it.
VS_CHANNEL = struct(
    url = "https://download.visualstudio.microsoft.com/download/pr/95995f57-8355-4ff5-8d90-a7e1669fb3b3/a788dfa3e6f50a33f7dee8396fd40d2946c69a776c0cfa5208f56d461fd1a825/VisualStudio.17.Release.chman",
    sha256 = "44a3e7dc44486c945abdc1fae97e7e22de4d05e80f03b00e9302ba4b72c3e0e3",
    packages_url = "https://download.visualstudio.microsoft.com/download/pr/95995f57-8355-4ff5-8d90-a7e1669fb3b3/da49c304df0fff4e75c20849171840a06840e845ce814104d709dfb5cd461668/VisualStudio.vsman",
    packages_sha256 = "d1d8109899558618035724949673f69f8c1b5704f542a2e76f31d87e425d5710",
    packages_cache_name = "pkg_manifest_da49c304df0fff4e75c20849171840a06840e845ce814104d709dfb5cd461668.vsman",
    crt_version = "14.44.17.14",
    sdk_version = "10.0.26100",
)

_ALL_FILES = """\
package(default_visibility = ["//visibility:public"])
"""

def _rust_std_impl(rctx):
    build = [
        'load("@rules_rust//rust:toolchain.bzl", "rust_stdlib_filegroup")',
        _ALL_FILES,
    ]
    for triple, sha256 in RUST_STD.items():
        archive = "rust-std-{}-{}".format(RUST_STD_VERSION, triple)
        rctx.download_and_extract(
            url = "https://static.rust-lang.org/dist/{}.tar.xz".format(archive),
            sha256 = sha256,
            stripPrefix = "{}/rust-std-{}".format(archive, triple),
        )
        build.append("""rust_stdlib_filegroup(
    name = "{triple}",
    srcs = glob(["lib/rustlib/{triple}/lib/**"]),
)
""".format(triple = triple))
    rctx.file("BUILD.bazel", "\n".join(build))
    return rctx.repo_metadata(reproducible = True)

_rust_std = repository_rule(implementation = _rust_std_impl)

def _linux_gnu_impl(rctx):
    build = [_ALL_FILES]
    for arch, pkgs in LINUX_GNU_DEBS.items():
        multiarch = _MULTIARCH[arch]
        rctx.file(arch + "/SYSROOT", "")
        for name, rel_url, sha256 in pkgs:
            deb = "{}-{}.deb".format(arch, name)
            rctx.download(url = _DEBIAN_ARCHIVE + rel_url, output = deb, sha256 = sha256)
            result = rctx.execute([
                "/bin/sh",
                "-eu",
                "-c",
                """
                deb="$1"
                dest="$2"
                member=$(/usr/bin/ar t "$deb" | /usr/bin/grep '^data\\.tar\\.' | /usr/bin/head -n 1)
                case "$member" in
                    *.xz) /usr/bin/ar p "$deb" "$member" | /usr/bin/tar -xJf - -C "$dest" ;;
                    *.gz) /usr/bin/ar p "$deb" "$member" | /usr/bin/tar -xzf - -C "$dest" ;;
                    *) echo "unsupported deb data member: $member" >&2; exit 1 ;;
                esac
                """,
                "--",
                deb,
                arch,
            ])
            if result.return_code:
                fail("extracting {} ({}): {}".format(name, arch, result.stderr))
            rctx.delete(deb)

        for unused in [
            "etc",
            "sbin",
            "usr/bin",
            "usr/sbin",
            "usr/share",
            "usr/lib/{}/gconv".format(multiarch),
            "usr/lib/{}/audit".format(multiarch),
            "usr/lib/gcc/{}/10/libstdc++.so".format(multiarch),
        ]:
            rctx.delete("{}/{}".format(arch, unused))

        # Runtime packages ship versioned SONAMEs; create unversioned relative symlinks so ld.lld resolves -l<name>.
        for link_name, target_soname in [
            ("libxkbcommon.so", "libxkbcommon.so.0"),
            ("libxkbcommon-x11.so", "libxkbcommon-x11.so.0"),
            ("libxcb.so", "libxcb.so.1"),
            ("libxcb-xkb.so", "libxcb-xkb.so.1"),
            ("libXau.so", "libXau.so.6"),
            ("libXdmcp.so", "libXdmcp.so.6"),
            ("libbsd.so", "libbsd.so.0"),
        ]:
            result = rctx.execute([
                "/bin/ln",
                "-sf",
                target_soname,
                "{}/usr/lib/{}/{}".format(arch, multiarch, link_name),
            ])
            if result.return_code:
                fail("linking {} ({}): {}".format(link_name, arch, result.stderr))

        result = rctx.execute(["/usr/bin/perl", "-e", _NORMALIZE_SYSROOT_PERL, arch])
        if result.return_code:
            fail("normalizing sysroot ({}): {}".format(arch, result.stderr))

        build.append("""exports_files(["{arch}/SYSROOT"])

filegroup(
    name = "{arch}",
    srcs = glob(
        [
            "{arch}/lib/**",
            "{arch}/lib64/**",
            "{arch}/usr/include/**",
            "{arch}/usr/lib/**",
        ],
        allow_empty = True,
    ),
)

filegroup(
    name = "{arch}_cxx_libs",
    srcs = [
        "{arch}/usr/lib/gcc/{multiarch}/10/libstdc++.a",
        "{arch}/usr/lib/gcc/{multiarch}/10/libsupc++.a",
    ],
)

filegroup(
    name = "{arch}_appimage_libs",
    srcs = glob([
        "{arch}/usr/lib/{multiarch}/libxkbcommon.so.0*",
        "{arch}/usr/lib/{multiarch}/libxkbcommon-x11.so.0*",
        "{arch}/usr/lib/{multiarch}/libxcb.so.1*",
        "{arch}/usr/lib/{multiarch}/libxcb-xkb.so.1*",
        "{arch}/usr/lib/{multiarch}/libXau.so.6*",
        "{arch}/usr/lib/{multiarch}/libXdmcp.so.6*",
        "{arch}/usr/lib/{multiarch}/libbsd.so.0*",
        "{arch}/lib/{multiarch}/libmd.so.0*",
        "{arch}/usr/lib/{multiarch}/libmd.so.0*",
    ], allow_empty = True),
)
""".format(arch = arch, multiarch = multiarch))
    rctx.file("BUILD.bazel", "\n".join(build))
    return rctx.repo_metadata(reproducible = True)

_linux_gnu = repository_rule(implementation = _linux_gnu_impl)

def _msvc_impl(rctx):
    rctx.download_and_extract(url = XWIN.url, sha256 = XWIN.sha256, output = "xwin", type = "tar.gz", headers = {
        # ghcr's anonymous token, the one Homebrew sends.
        "Authorization": "Bearer QQ==",
    })
    rctx.download(url = VS_CHANNEL.url, output = "channel.chman", sha256 = VS_CHANNEL.sha256)
    rctx.download(
        url = VS_CHANNEL.packages_url,
        output = "cache/dl/" + VS_CHANNEL.packages_cache_name,
        sha256 = VS_CHANNEL.packages_sha256,
    )
    result = rctx.execute([
        "xwin/" + XWIN.binary,
        "--accept-license",
        "--log-level=warn",
        "--manifest=channel.chman",
        "--arch=x86_64,aarch64",
        "--variant=desktop",
        "--crt-version=" + VS_CHANNEL.crt_version,
        "--sdk-version=" + VS_CHANNEL.sdk_version,
        "--cache-dir=cache",
        "splat",
        # The build runs on case-insensitive APFS, where xwin's case-fixing symlinks collide with their targets.
        "--disable-symlinks",
        "--output=.",
    ], timeout = 1800, quiet = False)
    if result.return_code:
        fail("xwin splat: " + result.stderr)

    # xwin leaves a `10.0.26100 -> .` link in sdk/include and sdk/lib even with --disable-symlinks, and a glob follows
    # it forever. rm, not rctx.delete, so only the link goes.
    result = rctx.execute(["/bin/rm", "sdk/include/" + VS_CHANNEL.sdk_version, "sdk/lib/" + VS_CHANNEL.sdk_version])
    if result.return_code:
        fail("removing xwin's version links: " + result.stderr)
    for path in ["cache", "xwin", "channel.chman", "sdk/include/winrt", "sdk/include/cppwinrt"] + [
        "crt/lib/{}/enclave".format(arch)
        for arch in ("x86_64", "aarch64")
    ]:
        rctx.delete(path)
    rctx.file("SYSROOT", "")
    rctx.file("BUILD.bazel", _ALL_FILES + """
exports_files(["SYSROOT"])

filegroup(
    name = "headers",
    srcs = glob(["crt/include/**", "sdk/include/**"]),
)
""" + "".join(["""
filegroup(
    name = "{arch}_libs",
    srcs = glob(["crt/lib/{arch}/**", "sdk/lib/um/{arch}/**", "sdk/lib/ucrt/{arch}/**"]),
)
""".format(arch = arch) for arch in ("x86_64", "aarch64")]))
    return rctx.repo_metadata(reproducible = True)

_msvc = repository_rule(implementation = _msvc_impl)

def _desktop_toolchains_impl(module_ctx):
    _rust_std(name = "desktop_rust_std")
    _linux_gnu(name = "desktop_linux_gnu")
    _msvc(name = "desktop_msvc")
    return module_ctx.extension_metadata(reproducible = True)

desktop_toolchains = module_extension(implementation = _desktop_toolchains_impl)
