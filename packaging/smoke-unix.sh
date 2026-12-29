#!/usr/bin/env bash
# Starts a packaged whats-rs on Linux or macOS without contacting WhatsApp:
# the bundled bridge answers its handshake, then the app starts, accepts a fake
# bridge and stays up.
#
#   packaging/smoke-unix.sh <app executable> <folder with runtime/ and bridge/>
set -euo pipefail
exe="$1"
files="$2"
work="$(mktemp -d)"
app=
trap '[[ -z "$app" ]] || kill "$app" 2>/dev/null || true; rm -rf "$work"' EXIT

"$exe" --version
"$files/runtime/node" --version
mkdir "$work/bridge" "$work/app"
hello='{"id":1,"method":"hello","params":{"protocol":1,"accountProof":{"owner":null,"store":null}}}'
reply="$( (echo "$hello"; sleep 5) | "$files/runtime/node" --no-warnings "$files/bridge/bridge.mjs" "$work/bridge" 2>"$work/bridge.log" | head -1 || true)"
[[ "$reply" == *'"id":1'*'"protocol":1'* ]] || { echo "The bridge did not answer its handshake: $reply" >&2; cat "$work/bridge.log" >&2; exit 1; }
echo 'The bundled bridge answered its handshake.'

cat > "$work/fake.mjs" <<'EOF'
import { writeFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
createInterface({ input: process.stdin }).on('line', line => {
  const { id, method } = JSON.parse(line);
  const ok = method === 'hello' ? { protocol: 1, store: 'smoke', lockedChats: [], account: null } : {};
  process.stdout.write(`${JSON.stringify({ id, ok })}\n`, () => {
    if (method === 'connect') writeFileSync(process.env.SMOKE_READY, process.execPath);
    if (method === 'shutdown') process.exit(0);
  });
});
EOF
SMOKE_READY="$work/ready" DAK_DATA="$work/app" DAK_BRIDGE="$work/fake.mjs" "$exe" > "$work/app.log" 2>&1 &
app=$!
for _ in $(seq 60); do
    [[ ! -f "$work/ready" ]] || break
    kill -0 "$app" 2>/dev/null || break
    sleep 1
done
sleep 5
if [[ ! -f "$work/ready" ]] || ! kill -0 "$app" 2>/dev/null; then
    echo 'The app did not start and connect to its bridge.' >&2
    cat "$work/app.log" >&2
    exit 1
fi
[[ "$(cat "$work/ready")" -ef "$files/runtime/node" ]] || { echo "The app used $(cat "$work/ready") instead of its own Node.js." >&2; exit 1; }
echo 'The app started and connected to its bridge with its own Node.js.'
