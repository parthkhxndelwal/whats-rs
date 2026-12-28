#!/usr/bin/env bash
# Builds a Linux archive: dist/whats-rs-linux-<arch>.tar.gz.
# The bridge must already be built (cd bridge; npm ci; npm run build).
# Node.js, FFmpeg and FFplay are not included and must be on PATH at run time.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

if [[ ! -f bridge/dist/bridge.mjs ]]; then
    echo 'bridge/dist/bridge.mjs is missing. Run: cd bridge; npm ci; npm run build' >&2
    exit 1
fi

# An embedded runtime would take precedence over the files laid out below.
env -u WHATS_RS_BUNDLE_ZIP cargo build --release --locked --target-dir target

# Config::locate looks for bridge/ beside the executable.
name="whats-rs-linux-$(uname -m)"
stage="dist/$name"
rm -rf "$stage" "$stage.tar.gz" "$stage.tar.gz.sha256"
mkdir -p "$stage"
install -m755 target/release/dak "$stage/whats-rs"
cp -r bridge/dist "$stage/bridge"
cp -r licenses LICENSE THIRD_PARTY_NOTICES.md "$stage/"
install -m644 packaging/linux/whats-rs.desktop "$stage/whats-rs.desktop"
install -m644 crates/dak/assets/icon.png "$stage/whats-rs.png"

tar -C dist --owner=0 --group=0 -czf "$stage.tar.gz" "$name"
(cd dist && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "Built $stage.tar.gz ($(du -h "$stage.tar.gz" | cut -f1))"
