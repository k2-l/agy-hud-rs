#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

echo "Building agy-hud-rs (release)..."
cargo build --release

STAGE="$ROOT/dist-stage/agy-hud-rs"
rm -rf "$STAGE"
mkdir -p "$STAGE/bin"

cp plugin.json config.example.json README.md "$STAGE/"
cp target/release/agy-hud-rs "$STAGE/bin/agy-hud-rs"
chmod 755 "$STAGE/bin/agy-hud-rs"

echo "Staged plugin at: $STAGE"
if command -v agy >/dev/null 2>&1; then
  agy plugin validate "$STAGE" || true
fi
echo ""
echo "To install:"
echo "  agy plugin install \"$STAGE\""
echo "Then inside Antigravity CLI run:"
echo "  /statusline ~/.gemini/config/plugins/agy-hud-rs/bin/agy-hud-rs statusline"
