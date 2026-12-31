#!/usr/bin/env bash
# Packages the macOS app: GCP Log Explorer.app (the binary and Info.plist), signed ad hoc, zipped as
# gcp-log-explorer-macos-ARCH.zip. ARCH is the binary's: arm64 (Apple Silicon, the default) or x64 (Intel).
#
#   packaging/macos/package.sh BINARY VERSION OUTDIR [arm64|x64]
#
# Needs macOS (lipo, codesign, ditto). Ad hoc signing needs no Apple account, and Apple Silicon
# starts no unsigned binary; the app is not notarized, so a downloaded copy is quarantined until
# `xattr -dr com.apple.quarantine` (the release notes say so).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
binary=$1
version=$2
out=$(mkdir -p "$3" && cd "$3" && pwd)
arch=${4:-arm64}
case "$arch" in
  arm64) cpu=arm64 ;;
  x64) cpu=x86_64 ;;
  *) echo "unknown architecture $arch (arm64 or x64)" >&2; exit 1 ;;
esac
# The asset's name says which Macs the binary runs on: it must be built for that processor.
[[ "$(lipo -archs "$binary")" == "$cpu" ]] || { echo "$binary is $(lipo -archs "$binary"), not $cpu" >&2; exit 1; }
zip=gcp-log-explorer-macos-$arch.zip
app="$out/GCP Log Explorer.app"

rm -rf "$app" "$out/$zip"
mkdir -p "$app/Contents/MacOS"
cp "$binary" "$app/Contents/MacOS/gcp-log-explorer"
chmod 755 "$app/Contents/MacOS/gcp-log-explorer"
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"
plutil -lint "$app/Contents/Info.plist"

codesign --force --sign - "$app"
codesign --verify --strict --verbose=2 "$app"

# No resource forks or extended attributes: they would land as ._ files inside the bundle.
(cd "$out" && ditto -c -k --norsrc --noextattr --noqtn --keepParent "GCP Log Explorer.app" "$zip")
rm -rf "$app"
echo "Packaged $out/$zip"
