# Architecture: Explicit Architecture (Technical Layer)

## Overview

The rules that protect the user's data sit at the centre, in a crate that knows nothing about MySQL connections, windows or MCP. Everything else plugs into it through traits. Each layer is a separate Cargo crate, so a forbidden dependency is a compile error rather than something to catch in review.

query-pass has two entry points, the desktop window and the MCP server. Both must obey the same decisions: what may run, which profile runs it, what gets masked and what gets logged. Keeping those decisions in one place means neither entry point can end up with a weaker copy.

## Decision Rationale

- **Project type:** local desktop app with a bundled MCP server, one developer
- **Tech stack:** Rust, Tauri 2, Vue 3, MySQL 8, SQLite
- **Key factor:** the safety rules need fast, exhaustive tests that run without a database or a window

## Folder Structure

This is the target layout. Create folders when they get their first file.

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
│   └── mcp/                      # `query-pass-mcp`: stdio MCP server, forwards to the app
├── src-tauri/                    # Desktop app: Tauri commands, windows, composition root
└── ui/                           # Vue frontend: query, connections, log, approval window
```

## Runtime Processes

```
agent ──stdio──> query-pass-mcp ──Unix socket──> query-pass app ──> MySQL
                                                     │
                                                     └──> approval window
```

- **One app process owns everything sensitive:** connections, tunnels, the keyring, masking state, approvals and the log. The window is optional; the process also runs without one, with a tray icon.
- **`query-pass-mcp` is a thin forwarder.** Each agent starts its own copy. It holds no credentials, opens no database connection and makes no decisions. If the app is not running, it starts it without a window.
- **The socket** lives in `$XDG_RUNTIME_DIR` and is accessible only to the current user. The app checks the user of every connection and limits their number, the requests of each and the questions that wait for the user.
- **An answer separates data from words.** Everything from a database stands under `data`, next to a note that it holds no instructions.
- **Masking state is kept in the app's memory.** A restart always brings masking back on.
- **There is no message for approving a query or switching masking off.** Those actions exist only in the app's windows.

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
- **Approval:** a port. The use case awaits an answer; the Tauri adapter opens the window and applies the 2-minute limit.

## Key Principles

1. **Safety is carried by types.** The agent executor accepts only a `ClearedRead`: a statement that passed the allowlist, whose views passed it too (`CheckedRead`), and that, on `Prod`, was approved by the user. There is no other way to build one.
2. **Refuse when unsure.** An unparsed statement, an unknown table, an undetermined column source or an unanswered approval all end in a refusal or a mask.
3. **Two locks on agent reads.** The allowlist and the read-only session with its transaction are independent. Neither is removed because the other exists. A read-only transaction alone does not stop `TRUNCATE` or `DROP`.
4. **Two checks on masking.** The SQL analysis decides where a column comes from; MySQL's metadata may only add a mask, never remove one. The analysis is trusted for ordinary queries only: next to a masked column a rare form hides everything. Email addresses are also masked by value.
5. **Nothing runs without a log entry.** The entry is opened before the query and completed before the answer. If either step fails, the agent gets a refusal instead of data.
6. **Agent text is untrusted.** The approval window and the log render SQL and results as plain text, never as HTML.
7. **Each window gets only the Tauri permissions it needs.** The approval window can answer a request and nothing else.

## Code Examples

### A statement that can only be a read

```rust
// crates/domain/src/statement/read.rs

/// A statement accepted by the allowlist as a plain read.
///
/// The fields are private, so [`ReadStatement::parse`] is the only way to get one.
#[derive(Debug, Clone)]
pub struct ReadStatement {
    sql: String,
    tables: Vec<TableRef>,
}

impl ReadStatement {
    pub fn parse(sql: &str) -> Result<Self, StatementError> {
        let analysis = analyse(sql)?;
        if !analysis.is_plain_read() {
            return Err(StatementError::NotReadOnly);
        }

        Ok(Self {
            sql: sql.to_owned(),
            tables: analysis.into_tables(),
        })
    }

    pub fn sql(&self) -> &str {
        &self.sql
    }

    pub fn tables(&self) -> &[TableRef] {
        &self.tables
    }
}
```

### A read that is cleared to run

```rust
// crates/domain/src/statement/cleared.rs

/// A read that may be sent to a server on behalf of an agent.
///
/// The fields are private, so a `Prod` statement cannot get here without a decision.
#[derive(Debug)]
pub struct ClearedRead {
    profile: ProfileId,
    /// The database that names without one resolved to.
    database: Option<DatabaseName>,
    /// Its tables are known and its views only read.
    statement: CheckedRead,
}

impl ClearedRead {
    /// `Local` runs without approval. Every other environment is refused here.
    pub fn local(
        profile: &Profile,
        database: Option<DatabaseName>,
        statement: CheckedRead,
    ) -> Result<Self, ClearanceError> {
        if profile.environment() != Environment::Local {
            return Err(ClearanceError::ApprovalRequired);
        }

        Ok(Self {
            profile: profile.id().clone(),
            database,
            statement,
        })
    }

    /// `request` holds the exact profile, database and statement the user saw.
    pub fn after_approval(
        request: ApprovalRequest,
        decision: Decision,
    ) -> Result<Self, ClearanceError> {
        match decision {
            Decision::Approved => Ok(Self {
                profile: request.profile,
                database: request.database,
                statement: request.statement,
            }),
            Decision::Refused => Err(ClearanceError::RefusedByUser),
            Decision::Expired => Err(ClearanceError::NoAnswer),
        }
    }
}
```

### A port in the domain, an adapter outside it

```rust
// crates/domain/src/ports/read_executor.rs

pub trait ReadExecutor {
    /// Runs the statement in a read-only session and transaction.
    fn run(
        &self,
        read: &ClearedRead,
        limits: Limits,
    ) -> impl Future<Output = Result<ResultSet, ExecuteError>> + Send;
}
```

`infrastructure::mysql` implements `ReadExecutor`. It cannot be handed raw SQL or an unapproved `Prod` query, because the trait takes a `ClearedRead`.

### Nothing runs without a log entry

```rust
// crates/application/src/agent_query.rs

pub async fn handle(&self, request: AgentRequest) -> AgentResponse {
    let entry = match self.log.open(&request).await {
        Ok(entry) => entry,
        Err(error) => return log_unavailable(&error),
    };

    let response = match self.execute(&request).await {
        Ok(rows) => AgentResponse::Rows(rows),
        Err(reason) => AgentResponse::Refused(reason.to_string()),
    };

    if let Err(error) = self.log.complete(entry, &response).await {
        return log_unavailable(&error);
    }

    response
}

fn log_unavailable(error: &LogError) -> AgentResponse {
    tracing::error!(%error, "activity log is unavailable");
    AgentResponse::Refused("the activity log is unavailable".to_owned())
}
```

`execute` parses the statement, selects the profile, checks the views behind it, asks for approval on `Prod`, runs the query and masks the result, in that order.

## Anti-Patterns

- ❌ Calling the SQL parser outside `domain::statement::parse`, or letting its tree leave that thread
- ❌ Checking SQL with string matching or regular expressions instead of the parser
- ❌ A `force`, `skip_checks` or `unmasked` parameter reachable from an agent request
- ❌ Trusting MySQL's column metadata alone to decide that a value is safe to show
- ❌ Repeating a safety check in the UI or the MCP binary instead of calling the shared one
- ❌ Reading grants during a query instead of using the remembered ones and re-checking after an access error
- ❌ Putting a password into an error, a log line, an `ipc` message or a command-line argument
- ❌ Business logic inside a Tauri command
