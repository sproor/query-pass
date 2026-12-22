# Project Base Rules

> The repository had no code when this file was written, so these are starting conventions, not detected ones. Update them once real code sets a pattern.

## Naming Conventions

- Files: `snake_case.rs` for Rust, `PascalCase.vue` for Vue components, `camelCase.ts` for other TypeScript
- Variables: `snake_case` in Rust, `camelCase` in TypeScript
- Functions: `snake_case` in Rust, `camelCase` in TypeScript
- Types, traits, enums: `PascalCase`
- Tests: a sentence describing the behaviour, such as `refuses_select_into_outfile`

## Module Structure

- Follow `.ai-factory/ARCHITECTURE.md`. Query rules (allowlist, profile selection, masking) stay free of I/O.

## Error Handling

- Return `Result` with typed `thiserror` errors. No `unwrap()` or `expect()` outside tests.
- When a safety check cannot decide, refuse.
- Error messages never contain passwords or result rows.

## Control Flow

- Prefer flat, readable control flow over deeply nested conditionals. Use guard clauses, early `return`/`continue`, small named helper methods, or explicit classification logic when they make the code easier to follow. Handle edge cases and irrelevant branches early so the main path stays visible.

## Logging

- Use `tracing`, with the level taken from `LOG_LEVEL`.
- The MCP process writes diagnostics to stderr only; stdout belongs to the protocol.
- Never log passwords, connection secrets or result rows.

## Testing

- Every rule that refuses or masks something has a test for the refused case and one for the nearest allowed case.
- Tests that need a server use a disposable local MySQL, never a real one.

## Public Repository

- Use placeholders only: `db.example.com`, `app_db`, `app_user`. This covers code, tests, fixtures, docs, screenshots and commit messages.
