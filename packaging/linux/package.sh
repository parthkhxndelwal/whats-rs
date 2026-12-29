#!/usr/bin/env bash
# Builds the Linux archive: dist/whats-rs-v<version>-x86_64-unknown-linux-gnu.tar.gz.
#
#   packaging/linux/package.sh
#
# BRIDGE_DIST names an already built bridge; without it the bridge is built
# here from the current source, so a stale bridge/dist cannot be packaged.
# Node.js is copied from PATH into runtime/. FFmpeg and FFplay come from the
# person's own system. Needs pwsh for the notices.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

for tool in node pwsh cargo; do
    command -v "$tool" >/dev/null || { echo "$tool was not found on PATH." >&2; exit 1; }
done
arch="$(uname -m)"
case "$arch" in
    x86_64) native_pkg='linux-x64-gnu' ;;
    aarch64) native_pkg='linux-arm64-gnu' ;;
    *) echo "Unsupported architecture: $arch" >&2; exit 1 ;;
esac
target="$arch-unknown-linux-gnu"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' desktop/Cargo.toml | head -1)"

bridge="${BRIDGE_DIST:-}"
if [[ -z "$bridge" ]]; then
    (cd bridge && npm ci && npm run build)
    bridge=bridge/dist
fi
for file in bridge.mjs baileys_voip_bg.wasm wasm/nosimd.wasm wasm/simd.wasm \
    node_modules/node-datachannel/package.json \
    "node_modules/@node-datachannel/$native_pkg/package.json" \
    "node_modules/@node-datachannel/$native_pkg/node_datachannel.node"; do
    [[ -f "$bridge/$file" ]] || { echo "Bridge runtime file is missing: $bridge/$file" >&2; exit 1; }
done

cargo build --release --locked --manifest-path desktop/Cargo.toml --bin whats-rs

# Config::locate looks for runtime/node and bridge/ beside the executable.
name="whats-rs-v$version-$target"
stage="dist/$name"
rm -rf "$stage" "$stage.tar.gz"
mkdir -p dist
pwsh -NoProfile -File packaging/desktop-notices.ps1 -OutputDirectory "$PWD/$stage"
node scripts/release/crate-licenses.mjs "$target" "$stage/desktop-crates"
mkdir -p "$stage/runtime"
install -m755 desktop/target/release/whats-rs "$stage/whats-rs"
install -m755 "$(readlink -f "$(command -v node)")" "$stage/runtime/node"
cp -r "$bridge" "$stage/bridge"
install -m644 packaging/linux/whats-rs.desktop "$stage/whats-rs.desktop"
install -m644 desktop/assets/brand/icon.png "$stage/whats-rs.png"

tar -C dist --owner=0 --group=0 -czf "$stage.tar.gz" "$name"
echo "Built $stage.tar.gz ($(du -h "$stage.tar.gz" | cut -f1))"
