#!/usr/bin/env bash
# Builds dist/whats-rs-<version>-x86_64.AppImage from the Linux archive's files.
# Run package.sh first. Needs curl, npm, and appimagetool on PATH or in
# APPIMAGETOOL. The name is the one the app's updater looks for.
# Node.js is included, but needs libatomic.so.1 from the system. FFmpeg and
# FFplay must be on PATH at run time.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

node_version='26.3.1'
node_sha256='c9c688208ab13d9b9a3a9090768ff2e3daba8dbd1f12c6e6d90e4b66fa041d5b'
runtime_version='20251108'
runtime_sha256='2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d'
version="$(sed -n 's/^version = "\(.*\)"/\1/p' desktop/Cargo.toml | head -1)"
stage="dist/whats-rs-v$version-x86_64-unknown-linux-gnu"
image="dist/whats-rs-$version-x86_64.AppImage"
app='target/AppDir'
tool="${APPIMAGETOOL:-appimagetool}"

if [[ ! -x "$stage/whats-rs" ]]; then
    echo "$stage is missing. Run: packaging/linux/package.sh" >&2
    exit 1
fi
command -v "$tool" >/dev/null || { echo 'appimagetool was not found. Set APPIMAGETOOL to its path.' >&2; exit 1; }

# The official Node.js binary, which needs fewer system libraries than a
# distribution's own build.
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
npm pack --silent --pack-destination "$work" "node-linux-x64@$node_version" >/dev/null
tgz="$work/node-linux-x64-$node_version.tgz"
echo "$node_sha256  $tgz" | sha256sum --check --quiet
tar -C "$work" -xzf "$tgz"

# appimagetool would otherwise download the latest runtime without a check.
runtime="$work/runtime-x86_64"
curl -fsSL -o "$runtime" "https://github.com/AppImage/type2-runtime/releases/download/$runtime_version/runtime-x86_64"
echo "$runtime_sha256  $runtime" | sha256sum --check --quiet

rm -rf "$app" "$image"
mkdir -p "$app/usr/lib/whats-rs/runtime"
cp -r "$stage/." "$app/usr/lib/whats-rs/"
install -m755 "$work/package/bin/node" "$app/usr/lib/whats-rs/runtime/node"
mv "$app/usr/lib/whats-rs/whats-rs.desktop" "$app/usr/lib/whats-rs/whats-rs.png" "$app/"
ln -s whats-rs.png "$app/.DirIcon"
mkdir -p "$app/usr/share/icons/hicolor/256x256/apps"
install -m644 "$stage/whats-rs.png" "$app/usr/share/icons/hicolor/256x256/apps/whats-rs.png"
ln -s usr/lib/whats-rs/whats-rs "$app/AppRun"

ARCH=x86_64 "$tool" --no-appstream --runtime-file "$runtime" "$@" "$app" "$image"
echo "Built $image ($(du -h "$image" | cut -f1))"
