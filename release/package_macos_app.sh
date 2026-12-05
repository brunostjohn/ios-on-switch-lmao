#!/usr/bin/env bash
# Packages Switch iPadOS Installer.app (universal or single-arch) and optionally zips it.
set -euo pipefail

arm64_bin=""
x86_64_bin=""
icon_svg=""
version="0.1.0"
out_app=""
out_zip=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --arm64)
            arm64_bin="$2"
            shift 2
            ;;
        --x86_64)
            x86_64_bin="$2"
            shift 2
            ;;
        --icon)
            icon_svg="$2"
            shift 2
            ;;
        --version)
            version="$2"
            shift 2
            ;;
        --out-app)
            out_app="$2"
            shift 2
            ;;
        --out-zip)
            out_zip="$2"
            shift 2
            ;;
        *)
            echo "Unknown option: $1" >&2
            exit 2
            ;;
    esac
done

if [[ -z $arm64_bin && -z $x86_64_bin ]]; then
    echo "Provide at least one of --arm64 or --x86_64" >&2
    exit 2
fi
if [[ -z $out_app && -z $out_zip ]]; then
    echo "Provide --out-app and/or --out-zip" >&2
    exit 2
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

app_dir="$out_app"
if [[ -z $app_dir ]]; then
    app_dir="$work/Switch iPadOS Installer.app"
fi

rm -rf "$app_dir"
mkdir -p "$app_dir/Contents/MacOS" "$app_dir/Contents/Resources"

exe="$app_dir/Contents/MacOS/switch-ios-installer"
if [[ -n $arm64_bin && -n $x86_64_bin ]]; then
    lipo -create -output "$exe" "$arm64_bin" "$x86_64_bin"
elif [[ -n $arm64_bin ]]; then
    cp -L "$arm64_bin" "$exe"
else
    cp -L "$x86_64_bin" "$exe"
fi
chmod 0755 "$exe"

if [[ -n $icon_svg ]]; then
    base_png="$work/icon_1024.png"
    if command -v rsvg-convert >/dev/null 2>&1; then
        rsvg-convert -w 1024 -h 1024 "$icon_svg" -o "$base_png"
    else
        qlmanage -t -s 1024 -o "$work" "$icon_svg" >/dev/null 2>&1
        mv "$work/$(basename "$icon_svg").png" "$base_png"
    fi

    iconset="$work/AppIcon.iconset"
    mkdir -p "$iconset"
    for sz in 16 32 128 256 512; do
        sips -z "$sz" "$sz" "$base_png" --out "$iconset/icon_${sz}x${sz}.png" >/dev/null
        sz2=$((sz * 2))
        sips -z "$sz2" "$sz2" "$base_png" --out "$iconset/icon_${sz}x${sz}@2x.png" >/dev/null
    done
    iconutil -c icns "$iconset" -o "$app_dir/Contents/Resources/AppIcon.icns"
fi

cat >"$app_dir/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>Switch iPadOS Installer</string>
  <key>CFBundleExecutable</key>
  <string>switch-ios-installer</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>com.brunostjohn.switch.installer</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Switch iPadOS Installer</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${version}</string>
  <key>CFBundleVersion</key>
  <string>${version}</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
</dict>
</plist>
EOF

codesign --force --deep --sign - "$app_dir"

if [[ -n $out_zip ]]; then
    mkdir -p "$(dirname "$out_zip")"
    rm -f "$out_zip"
    ditto -c -k --sequesterRsrc --keepParent "$app_dir" "$out_zip"
fi
