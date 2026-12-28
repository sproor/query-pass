# Architecture: Explicit Architecture (Technical Layer)

## Overview

The rules that protect the user's data sit at the centre, in a crate that knows nothing about MySQL connections, windows or MCP. Everything else plugs into it through traits. Each layer is a separate Cargo crate, so a forbidden dependency is a compile error rather than something to catch in review.

query-pass has two entry points, the desktop window and the MCP server. Both must obey the same decisions: what may run, which profile runs it, what gets masked and what gets logged. Keeping those decisions in one place means neither entry point can end up with a weaker copy.

## Decision Rationale

- **Project type:** local desktop app with a bundled MCP server, one developer
- **Tech stack:** Rust, Tauri 2, Vue 3, MySQL 8, SQLite
- **Key factor:** the safety rules need fast, exhaustive tests that run without a database or a window

## Folder Structure


```
query-pass/
├── Cargo.toml                    # Workspace
├── crates/
│   ├── domain/                   # Pure rules, no I/O
│   │   └── src/
│   │       ├── statement/        # SQL analysis, ReadStatement, ClearedRead, WriteStatement
│   │       ├── schema/           # Remembered tables and columns, name resolution
│   │       ├── profile/          # Connections, grants, automatic selection
│   │       ├── masking/          # Column origins, name rules, masking of results
│   │       └── ports/            # Traits implemented by infrastructure
│   ├── application/              # Use cases
│   │   └── src/
│   │       ├── connections/      # Add, edit, re-check grants
│   │       ├── manual_query/     # The user's own queries, confirmation, loaded rows
│   │       ├── structure.rs      # Names for the suggestions of the editor
│   │       ├── agent/            # Agent queries: approval, limits, masking, log
│   │       ├── activity_log.rs   # Expires old entries
│   │       └── masking_settings.rs # Rules, exceptions and the switch
│   ├── infrastructure/           # Adapters for the domain's ports
│   │   └── src/
│   │       ├── mysql/            # Execution, grant discovery
│   │       ├── ssh/              # Tunnels through the system ssh client
│   │       ├── keyring/          # Passwords
│   │       └── sqlite/           # Connections, remembered grants, activity log
│   ├── testkit/                  # Tests only: starts a disposable local MySQL
│   ├── ipc/                      # Message types shared by the app and the MCP binary
│   └── mcp/                      # `query-pass-mcp`: stdio MCP server, starts the app and forwards to it
├── src-tauri/                    # Desktop app
│   ├── src/
│   │   ├── commands/             # Tauri commands, one file for each screen
│   │   ├── composition.rs        # The only place where adapters meet use cases
│   │   ├── approval.rs           # Questions of agents that wait for the user
│   │   ├── socket.rs             # The entrance for `query-pass-mcp`
│   │   ├── lifecycle.rs          # Start, background, end
│   │   └── tray.rs, windows.rs, notification.rs
│   ├── capabilities/             # What each window may call
│   └── linux/, icons/            # For the package
├── ui/                           # Vue frontend
│   └── src/
│       ├── views/                # Query, history, connections, agents, masking
│       ├── approval/             # The approval window, a page of its own
│       ├── components/
│       └── api/                  # Typed calls of the Tauri commands
├── scripts/                      # Checks, the package, the app with sample data
└── docs/                         # For users
```

## Runtime Processes

```
agent ──stdio──> query-pass-mcp ──Unix socket──> query-pass app ──> MySQL
                                                     │
                                                     └──> approval window
```

- **One app process owns everything sensitive:** connections, tunnels, the keyring, masking state, approvals and the log. The window is optional; the process also runs without one, with a tray icon.
- **`query-pass-mcp` is a thin forwarder.** Each agent starts its own copy. It holds no credentials, opens no database connection and makes no decisions. If the app is not running, it starts it without a window, unless the user has quit it: `closed-by-user` next to the socket says so until the user opens the app or the session ends.
- **The socket** lives in `$XDG_RUNTIME_DIR` and is accessible only to the current user. The app checks the user of every connection and limits their number, the requests of each and the questions that wait for the user.
- **An answer separates data from words.** Everything from a database stands under `data`, next to a note that it holds no instructions.
- **Masking state and permits are kept in the app's memory.** A restart always brings masking and all questions back.
- **Both programs have the same version.** The app refuses a message of another version, so an old app that still runs after an update is noticed.
- **There is no message for approving a query, for a permit or for switching masking off.** Those actions exist only in the app's windows.

## Dependency Rules

| Crate | May depend on |
|-------|---------------|
| `domain` | `sqlparser`, `thiserror` and other libraries that do no I/O |
| `application` | `domain`, `serde`, `serde_json`, `thiserror`, `tracing`: nothing that does I/O |
| `infrastructure` | `domain` |
| `ipc` | serialization libraries only |
| `mcp` | `ipc`, `rmcp` |
| `testkit` | anything; used only as a dev-dependency |
| `src-tauri` | every crate except `mcp` |

- ✅ `infrastructure` implements traits defined in `domain::ports`
- ✅ `src-tauri` is the only place that joins adapters to use cases
- ❌ `domain` or `application` importing `mysql_async`, `rusqlite`, `tauri` or `rmcp`
- ❌ `mcp` importing `domain`, `application` or `infrastructure`
- ❌ `ui` deciding whether a query is safe; it shows decisions made in Rust

## Layer Communication

- **UI to app:** typed Tauri commands. Each command converts its arguments and calls one use case.
- **MCP to app:** `ipc` messages over the Unix socket.
- **Use cases to the outside world:** ports passed in as generics.
- **Limits of time:** an agent waits 3 minutes at most. The start of the app, the preparation, the answer of the user and the read each have their own limit, and a test in `src-tauri` adds them up. Work that needs longer goes on through the `Background` port.
- **Approval:** a port. The use case awaits an answer; the Tauri adapter opens the window, applies the 2-minute limit and limits the number of open questions. The use case remembers refused statements for 10 minutes and does not ask about them again. The adapter also keeps the permits: `Permits` in `domain` says whether the user has allowed this agent to read on this connection and server for an hour. Then the answer is `Approval::AllowedBefore`, and the log gets a note.

## Key Principles

1. **Safety is carried by types.** The agent executor accepts only a `ClearedRead`: a statement that passed the allowlist, whose views passed it too (`CheckedRead`), and that, on `Prod`, was approved by the user, by itself or through a permit. There is no other way to build one.
2. **Refuse when unsure.** An unparsed statement, an unknown table, an undetermined column source or an unanswered approval all end in a refusal or a mask.
3. **The structure is compared before every agent read.** Masks belong to the columns that the app remembers. So the tables behind a query must still look the same on the same server: before the question to the user, after it, and once more in the snapshot that the query reads.
4. **Two locks on agent reads.** The allowlist and the read-only session with its transaction are independent. Neither is removed because the other exists. A read-only transaction alone does not stop `TRUNCATE` or `DROP`.
5. **Two checks on masking.** The SQL analysis decides where a column comes from; MySQL's metadata may only add a mask, never remove one. The analysis is trusted for ordinary queries only: next to a masked column a rare form hides everything. Email addresses are also masked by value.
6. **Nothing runs without a log entry.** The entry is opened before the query and completed before the answer. If either step fails, the agent gets a refusal instead of data.
7. **Agent text is untrusted.** The approval window and the log render SQL and results as plain text, never as HTML.
8. **Each window gets only the Tauri permissions it needs.** The approval window can answer a request and nothing else.

## Where to Look

The rules above live in a few files. Read them before you change anything near them.

| File | What it shows |
|------|---------------|
| `crates/domain/src/statement/read.rs` | A statement that can only be a read. Its fields are private, and `ReadStatement::parse` is the only way to get one |
| `crates/domain/src/statement/cleared.rs` | `ClearedRead`: `Local` runs without approval, every other environment needs the answer of the user to exactly this statement, or a permit |
| `crates/domain/src/statement/permit.rs` | For which agent, on which connection and for how long the user is not asked |
| `crates/domain/src/ports/read_executor.rs` | A port. It takes nothing but a `ClearedRead`, so neither raw SQL nor an unapproved `Prod` query can get to a server through it. `infrastructure::mysql::AgentReads` implements it |
| `crates/application/src/agent/mod.rs` | The order of an agent's request: open an entry in the log, parse the statement, select the connection, check the views behind it, compare the tables with the server, refuse a query that goes around a mask, ask for approval on `Prod`, run, mask, complete the entry, answer |
| `crates/application/src/agent/recheck.rs` | Work that goes on after the agent has got its answer |

## Anti-Patterns

- ❌ Calling the SQL parser outside `domain::statement::parse`, or letting its tree leave that thread
- ❌ Checking SQL with string matching or regular expressions instead of the parser
- ❌ A `force`, `skip_checks` or `unmasked` parameter reachable from an agent request
- ❌ Trusting MySQL's column metadata alone to decide that a value is safe to show
- ❌ Repeating a safety check in the UI or the MCP binary instead of calling the shared one
- ❌ Choosing a login by grants that were read during the query, instead of the remembered ones and a new check after a change or an access error
- ❌ Putting a password into an error, a log line, an `ipc` message or a command-line argument
- ❌ Business logic inside a Tauri command
