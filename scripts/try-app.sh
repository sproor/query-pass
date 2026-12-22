#!/usr/bin/env bash
# Opens the app with a disposable MySQL and invented data, and sends it requests like an agent.
# Nothing of the user's own query-pass is touched: neither its settings nor the keyring.
set -euo pipefail
cd "$(dirname "$0")/.."

[[ -d ui/node_modules ]] || npm --prefix ui ci
npm --prefix ui run build
# The same directory for all programs: `query-pass-mcp` looks for the app next to itself.
cargo build --features tauri/custom-protocol -p query-pass -p query-pass-mcp --bins --examples
exec target/debug/examples/try_app
