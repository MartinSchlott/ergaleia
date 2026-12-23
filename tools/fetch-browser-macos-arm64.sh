#!/bin/bash
# Fetches Chrome headless shell from Google and unpacks it as the pack `browser`.
#
# Google builds and signs it; we neither change nor redistribute it.
set -euo pipefail
cd "$(dirname "$0")"

version=159.0.8154.112
sha256=8f64b835cbc04ab0a6f6cf014fcf5b1acd97bc386045e96d5e3d8fddc9714a54
name=chrome-headless-shell-mac-arm64
url=https://storage.googleapis.com/chrome-for-testing-public/$version/mac-arm64/$name.zip

mkdir -p build dist/macos-arm64
zip=build/$name-$version.zip
check() { echo "$sha256  $zip" | shasum -a 256 -c - >/dev/null; }
if [ ! -f "$zip" ]; then
  curl -fL --retry 3 -o "$zip.part" "$url"
  mv "$zip.part" "$zip"
fi
check || { echo "$zip is not the expected file" >&2; exit 1; }

target=dist/macos-arm64/browser
rm -rf "$target" "build/$name"
unzip -q "$zip" -d build
mv "build/$name" "$target"
echo "browser $version is in tools/$target"
