#!/usr/bin/env bash
# Fails if a crate has a dependency that its row in .ai-factory/ARCHITECTURE.md does not allow.
# Reads `cargo metadata`, or the file given as the first argument.
set -euo pipefail
cd "$(dirname "$0")/.."

metadata=${1:-}
if [[ -z $metadata ]]; then
    metadata=$(mktemp)
    trap 'rm -f "$metadata"' EXIT
    cargo metadata --format-version 1 --no-deps >"$metadata"
fi

# `own`: crates of this workspace, in every dependency section.
# `only`: the complete list of allowed outside libraries. `never`: refused outside libraries.
rules='{
  "query-pass-domain":         {"own": [], "only": ["serde", "sqlparser", "thiserror", "tracing"]},
  "query-pass-application":    {"own": ["query-pass-domain"], "only": ["serde", "serde_json", "thiserror", "tracing"]},
  "query-pass-infrastructure": {"own": ["query-pass-domain"], "never": ["tauri", "rmcp"]},
  "query-pass-ipc":            {"own": [], "only": ["serde", "serde_json", "thiserror"]},
  "query-pass-mcp":            {"own": ["query-pass-ipc"], "only": ["rmcp", "schemars", "serde", "serde_json", "thiserror", "tokio", "tracing", "tracing-subscriber"]},
  "query-pass-testkit":        {"any": true},
  "query-pass":                {"own": ["query-pass-domain", "query-pass-application", "query-pass-infrastructure", "query-pass-ipc"], "never": ["rmcp"]}
}'

violations=$(jq -r --argjson rules "$rules" '
  [.packages[].name] as $workspace
  | .packages[]
  | .name as $crate
  | $rules[$crate] as $rule
  | if $rule == null then "\($crate) has no rule in scripts/check-layers.sh"
    elif $rule.any then empty
    else
      .dependencies[]
      | .name as $name
      | (.kind == "dev") as $dev
      | (if ($workspace | index($name)) then
           (($rule.own | index($name)) or ($dev and $name == "query-pass-testkit"))
         elif $dev then true
         elif $rule.only then ($rule.only | index($name))
         else ($rule.never | index($name) | not)
         end) as $allowed
      | select($allowed | not)
      | "\($crate) must not depend on \($name)"
    end
' "$metadata")

if [[ -n $violations ]]; then
    printf '%s\n' "$violations" >&2
    exit 1
fi
echo "layers: ok"
