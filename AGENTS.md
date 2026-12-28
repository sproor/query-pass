# AGENTS.md

> Structural map of the project for AI agents and new developers. Update it when the structure changes significantly.

## Project Overview

query-pass is a local Linux desktop app that runs SQL against several MySQL logins and picks the right one for each query. It includes an MCP server that gives AI agents read-only access. The full specification is in `.ai-factory/DESCRIPTION.md`.

## Tech Stack

- **Programming language:** Rust, TypeScript
- **Framework:** Tauri 2, Vue 3
- **Database:** MySQL 8 (target), SQLite (local storage)
- **ORM:** none

## Project Structure

```
query-pass/
├── crates/
│   ├── domain/           # Pure rules, no I/O
│   ├── application/      # Use cases
│   ├── infrastructure/   # Adapters: MySQL, SQLite, keyring, SSH
│   ├── ipc/              # Messages between the app and the MCP binary
│   ├── mcp/              # `query-pass-mcp`, the stdio MCP server
│   └── testkit/          # Disposable MySQL servers with sample data, for tests only
├── src-tauri/            # Desktop app, its windows, the socket for agents and the package
├── ui/                   # Vue frontend
├── docs/                 # For users, with screenshots of invented data
├── scripts/              # Repository checks, the package, the app with sample data
├── .github/workflows/    # The same checks and all tests; a draft release for a version tag
├── README.md             # For users
├── .ai-factory/          # Project context for AI agents
│   ├── config.yaml       # AI Factory settings
│   ├── DESCRIPTION.md    # Product specification and tech stack
│   ├── ARCHITECTURE.md   # Architecture rules and target folder structure
│   ├── plans/            # Finished plans, kept as a record
│   └── rules/base.md     # Coding conventions
├── .claude/skills/       # Third-party skills, installed locally and not committed
├── skills-lock.json      # Source and exact version of each skill
└── AGENTS.md             # This file
```

After cloning, restore the skills with `npx skills install`.

## Key Entry Points

| Command | What it does |
|---------|--------------|
| `npm --prefix ui run tauri dev` | Starts the app |
| `scripts/try-app.sh` | Opens the app with a disposable MySQL and invented data, sends it requests like an agent, and shows how to connect Claude Code and Codex to it |
| `cargo run -p query-pass --example agent_request -- prod "SELECT 1"` | Sends a request to the running app, as `query-pass-mcp` does |
| `cargo run -p query-pass-testkit --example serve` | Starts two MySQL servers with sample data until Ctrl-C |
| `cargo run -p query-pass-domain --example inspect -- "SELECT ..."` | Shows what the rules make of an agent's statement |
| `cargo test --workspace` | Runs all Rust tests; they start their own MySQL |
| `QUERY_PASS_FUZZ_ROUNDS=15000 QUERY_PASS_FUZZ_SEED=7 cargo test -p query-pass-testkit --test random_queries` | A long comparison of the masking with a real server. Run it on several seeds after a change in `crates/domain/src/masking` |
| `QUERY_PASS_FUZZ_ROUNDS=30000 QUERY_PASS_FUZZ_SEED=7 cargo test -p query-pass-testkit --test same_answers` | Looks for queries that tell a masked value: two servers differ only in such values and must answer the same |
| `scripts/build-deb.sh` | Builds the package and checks its contents |
| `scripts/third-party-licenses.py FILE` | Collects the licence texts of all dependencies in the package |
| `scripts/check-layers.sh` | Checks the dependency rules from `ARCHITECTURE.md` |

## Documentation

| File | Purpose |
|------|---------|
| README.md | What the app is, installation, first steps |
| docs/connections.md | Connections, tunnels, choice of a login, building from source |
| docs/agents.md | Claude Code and Codex, approval, limits |
| docs/security.md | What the app protects from, what it does not, where the data is |

## AI Context Files

| File | Purpose |
|------|---------|
| AGENTS.md | This structural map |
| .ai-factory/DESCRIPTION.md | Product specification, tech stack and security requirements |
| .ai-factory/ARCHITECTURE.md | Architecture pattern, dependency rules and folder structure |
| .ai-factory/rules/base.md | Coding conventions |

## Agent Rules

- This repository is public. Never write real hosts, IP addresses, logins, company names, database names or table names into any file or commit message. Use `db.example.com`, `app_db`, `app_user`.
- Never connect to a real database from tests or while developing. Use a disposable local MySQL.
- Do not weaken the read-only allowlist, the approval step or masking to make a test pass.
- Run shell commands one at a time instead of joining them
  - Wrong: `git checkout main && git pull`
  - Right: first `git checkout main`, then `git pull origin main`
