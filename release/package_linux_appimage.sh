#!/usr/bin/env bash
# Builds a self-contained Type-2 Linux AppImage from a staged AppDir support tar and installer ELF binary.
set -euo pipefail

RUNTIME_TAG="20251108"
RUNTIME_SHA256_X86_64="2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d"
RUNTIME_SHA256_AARCH64="00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444"

arch=""
binary=""
support_tar=""
runtime_cache=""
out=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --arch)
            arch="$2"
            shift 2
            ;;
        --binary)
            binary="$2"
            shift 2
            ;;
        --support-tar)
            support_tar="$2"
            shift 2
            ;;
        --runtime-cache)
            runtime_cache="$2"
            shift 2
            ;;
        --out)
            out="$2"
            shift 2
            ;;
        *)
            echo "Unknown option: $1" >&2
            exit 2
            ;;
    esac
done

case "$arch" in
    x86_64)
        runtime_name="runtime-x86_64"
        expected_sha="$RUNTIME_SHA256_X86_64"
        ;;
    arm64 | aarch64)
        runtime_name="runtime-aarch64"
        expected_sha="$RUNTIME_SHA256_AARCH64"
        ;;
    *)
        echo "Unsupported --arch: $arch (expected x86_64 or arm64)" >&2
        exit 2
        ;;
esac

if [[ -z $binary || -z $support_tar || -z $out ]]; then
    echo "Required: --arch, --binary, --support-tar, --out" >&2
    exit 2
fi

if ! command -v mksquashfs >/dev/null 2>&1; then
    echo "mksquashfs not found (install squashfs-tools)" >&2
    exit 1
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cache_dir="${runtime_cache:-$work/runtime-cache}"
mkdir -p "$cache_dir"
runtime_path="$cache_dir/${runtime_name}-${RUNTIME_TAG}"

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}

cached_sha=""
if [[ -f $runtime_path ]]; then
    cached_sha="$(sha256_of "$runtime_path")"
fi
if [[ $cached_sha != "$expected_sha" ]]; then
    url="https://github.com/AppImage/type2-runtime/releases/download/${RUNTIME_TAG}/${runtime_name}"
    tmp_rt="$work/$runtime_name"
    curl -fsSL --retry 3 "$url" -o "$tmp_rt"
    got_sha="$(sha256_of "$tmp_rt")"
    if [[ $got_sha != "$expected_sha" ]]; then
        echo "SHA-256 mismatch for $url: got $got_sha, expected $expected_sha" >&2
        exit 1
    fi
    mv "$tmp_rt" "$runtime_path"
fi

appdir="$work/AppDir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/lib"
tar -xf "$support_tar" -C "$appdir"
cp -L "$binary" "$appdir/usr/bin/switch-ios-installer"
chmod 0755 "$appdir/AppRun" "$appdir/usr/bin/switch-ios-installer"

sqfs="$work/appdir.squashfs"
if mksquashfs "$appdir" "$sqfs" -root-owned -noappend -comp zstd >/dev/null 2>&1; then
    :
else
    mksquashfs "$appdir" "$sqfs" -root-owned -noappend -comp gzip >/dev/null
fi

mkdir -p "$(dirname "$out")"
cat "$runtime_path" "$sqfs" >"$out"
chmod 0755 "$out"
