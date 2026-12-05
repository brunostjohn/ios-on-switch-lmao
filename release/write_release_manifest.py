#!/usr/bin/env python3
"""Generates release-manifest.json for switch-ios-installer self-update checks."""

import argparse
import hashlib
import json
import os
import sys

REPO = 'brunostjohn/ios-on-switch-lmao'

STANDALONE_ASSETS = {
    'macos-arm64': 'switch-ios-installer-macos-arm64',
    'macos-x86_64': 'switch-ios-installer-macos-x86_64',
    'linux-x86_64': 'switch-ios-installer-linux-x86_64',
    'linux-arm64': 'switch-ios-installer-linux-arm64',
    'windows-x86_64': 'switch-ios-installer-windows-x86_64.exe',
    'windows-arm64': 'switch-ios-installer-windows-arm64.exe',
}

BUNDLE_ASSETS = {
    'macos-universal-app': 'Switch-iPadOS-Installer-macos-universal.app.zip',
    'linux-x86_64-appimage': 'Switch-iPadOS-Installer-linux-x86_64.AppImage',
    'linux-arm64-appimage': 'Switch-iPadOS-Installer-linux-arm64.AppImage',
}


def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for chunk in iter(lambda: f.read(1 << 20), b''):
            h.update(chunk)
    return h.hexdigest()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument('--version', required=True)
    ap.add_argument('--dist', required=True)
    ap.add_argument('--out', required=True)
    ap.add_argument('--base-url', default=None)
    args = ap.parse_args()

    base_url = (
        args.base_url.rstrip('/') if args.base_url else f'https://github.com/{REPO}/releases/download/{args.version}'
    )

    assets = {}
    for key, filename in STANDALONE_ASSETS.items():
        path = os.path.join(args.dist, filename)
        if not os.path.isfile(path):
            print(f'error: missing standalone installer asset: {path}', file=sys.stderr)
            return 1
        assets[key] = {
            'name': filename,
            'url': f'{base_url}/{filename}',
            'sha256': sha256_file(path),
            'size': os.path.getsize(path),
        }

    bundles = {}
    for key, filename in BUNDLE_ASSETS.items():
        path = os.path.join(args.dist, filename)
        if os.path.isfile(path):
            bundles[key] = {
                'name': filename,
                'url': f'{base_url}/{filename}',
                'sha256': sha256_file(path),
                'size': os.path.getsize(path),
            }

    manifest = {
        'schema_version': 1,
        'version': args.version,
        'assets': assets,
        'bundles': bundles,
    }
    with open(args.out, 'w', encoding='utf-8') as f:
        json.dump(manifest, f, indent=2)
        f.write('\n')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
