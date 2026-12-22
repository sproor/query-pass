#!/usr/bin/env bash
# Shows that check-addresses.py and check-layers.sh still catch what they are for.
set -euo pipefail
cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

expect() { # expect pass|fail, then a command
    local expected=$1 actual=pass
    shift
    "$@" >"$work/output" 2>&1 || actual=fail
    if [[ $actual != "$expected" ]]; then
        echo "expected to $expected: $*" >&2
        cat "$work/output" >&2
        exit 1
    fi
}

address() { # The text around an address. Real-looking ones are put together here, not written out.
    printf 'host = "%s"\n' "$2" >"$work/sample"
    expect "$1" scripts/check-addresses.py "$work/sample"
}
address fail "$(printf '%s.' 10 20 30)40"
address fail "$(printf '%s.' 8 8 8)8:3306"
address fail "$(printf '%s:' 2a00 1450 4001):200e"
address fail "tcp:$(printf '%s.' 10 20 30)40."
address pass "127.0.0.1:3306"
address pass "203.0.113.7"
address pass "::1"
address pass "2001:db8::1"
address pass "version 8.0.46, std::fs::read, 10:52:59"

cargo metadata --format-version 1 --no-deps >"$work/metadata.json"
dependency() { # dependency pass|fail <crate> <new dependency> <null|"dev">
    jq --arg crate "$2" --arg name "$3" --argjson kind "$4" \
        '(.packages[] | select(.name == $crate).dependencies) += [{name: $name, kind: $kind}]' \
        "$work/metadata.json" >"$work/changed.json"
    expect "$1" scripts/check-layers.sh "$work/changed.json"
}
dependency pass query-pass-domain sqlparser null
dependency fail query-pass-domain mysql_async null
dependency pass query-pass-application query-pass-domain null
dependency fail query-pass-application rusqlite null
dependency fail query-pass-mcp query-pass-domain '"dev"'
dependency pass query-pass-infrastructure query-pass-testkit '"dev"'
dependency fail query-pass-infrastructure query-pass-testkit null
dependency fail query-pass rmcp null

echo "checks: ok"
