#!/bin/bash
# Builds the Apple silicon disk image: dist/whats-rs-v<version>-macos-arm64.dmg.
#
#   desktop/packaging/macos/package.sh
#
# BRIDGE_DIST names an already built bridge; without it the bridge is built
# from the current source. Node.js is copied from PATH. Needs pwsh for the
# notices. The app is signed ad hoc and not notarized, so macOS asks before the
# first launch.
set -euo pipefail
cd "$(dirname "$0")/../../.."

version="$(sed -n 's/^version = "\(.*\)"/\1/p' desktop/Cargo.toml | head -1)"
target=aarch64-apple-darwin
[ "$(uname -m)" = arm64 ] || { echo 'Build this on Apple silicon.' >&2; exit 1; }

bridge="${BRIDGE_DIST:-}"
if [ -z "$bridge" ]; then
    (cd bridge && npm ci && npm run build)
    bridge=bridge/dist
fi
[ -f "$bridge/node_modules/@node-datachannel/darwin-arm64/node_datachannel.node" ] \
    || { echo "The bridge in $bridge was not built for Apple silicon." >&2; exit 1; }

export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --release --locked --manifest-path desktop/Cargo.toml --bin whats-rs

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
pwsh -NoProfile -File packaging/desktop-notices.ps1 -OutputDirectory "$work/notices"
node scripts/release/crate-licenses.mjs "$target" "$work/notices/desktop-crates"

mkdir -p dist "$work/image"
BRIDGE_DIST="$bridge" NODE_BINARY="$(node -p process.execPath)" NOTICES="$work/notices" \
    desktop/packaging/macos/bundle.sh desktop/target/release/whats-rs "$work/image/whats-rs.app" "$version"
ln -s /Applications "$work/image/Applications"
image="dist/whats-rs-v$version-macos-arm64.dmg"
rm -f "$image"
hdiutil create -volname whats-rs -srcfolder "$work/image" -fs HFS+ -format UDZO "$image"
echo "Built $image"
