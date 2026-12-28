# query-pass

## Overview

query-pass is a local Linux desktop app for running SQL against several MySQL servers and logins. The user adds connections once; for each query the app works out which login can reach the tables involved and uses it. A bundled MCP server gives AI agents read-only access to the same databases, under limits the user controls.

It solves two problems:

1. Access is split across logins, roles and SSH tunnels, so the user has to remember which login can read which table.
2. Agents are useful for querying data, but must never be able to change it by accident.

## Core Features

### Connections

- A connection has a server, login, password, environment (`Prod` or `Local`) and an optional SSH tunnel.
- `Local` is accepted only for a server on this computer, reached without a tunnel. Everything else is `Prod`.
- Each connection has an "available to agents" switch, off by default.
- The user sets the order of the list. The order breaks ties in automatic selection.
- On save, the app connects, activates the login's roles, reads its grants, and remembers which tables it can read and which it can write, with their columns. A button repeats the check.
- The app records whether the server itself is read-only.
- Passwords are stored in the system keyring only.
- Every connection is added by the user. None is built into the code.

### Manual queries

- The user picks the environment. The profile defaults to **Auto**; picking a profile by hand turns automatic selection off.
- Auto considers only connections in the chosen environment that cover every table in the query.
- When several connections fit a read, one on a read-only server wins, then the first in the list. For a change, the first in the list wins.
- When no single connection covers every table, the app lists which tables each one is missing.
- Table names without a database are resolved from the remembered tables. If more than one database matches, the app asks instead of guessing.
- Statements that change data or structure are allowed on both `Prod` and `Local`, after a confirmation that shows the server, the profile and the full SQL. `UPDATE` and `DELETE` without `WHERE` get a separate red warning.
- A `SELECT` the app cannot prove harmless, for example one that calls an unknown function or reads a table that the app does not know yet, also needs a confirmation. All other reads run in a read-only session. The profile of a `SELECT` is chosen as for a read, so it can run on a read-only server.
- One statement runs at a time: the selected one, or the one under the cursor. The server itself confirms that it is one before anything runs.
- Results show the first 1000 rows, with a button to load more. Cells can be copied and a result saved as CSV.
- The editor has several tabs that survive a restart, SQL highlighting, and table and column suggestions.
- The user's own queries are kept in a history: text, time, profile and outcome, without results. Passwords in statements are replaced by `***`, there and in the saved tabs.

### MCP server for agents

- Works without the main window open.
- Read-only in every environment, whatever the login's own grants allow. Agents may run `SELECT` and plain `EXPLAIN`.
- Agents reach only the connections switched on for them.
- Agents can list tables and columns, with types and keys, in both environments without approval. The answer comes from the remembered structure, not from the server.
- The agent names the environment in every call.
- `Local` queries run at once. Every `Prod` query waits for the user in a small approval window that shows the SQL, the server, the tables and the masking state. Characters that cannot be seen are written out, and a long statement has to be scrolled to its end. No answer within 2 minutes is a refusal.
- In the approval window the user can also stop the questions for 1 hour. This counts for one session of one agent on one connection and the server behind it, with masking on or off, and also for what waits already. Saving or deleting the connection ends it. Rules, masks, limits and the memory of refusals stay as they are, and the log says that the user did not approve the query itself. The main window and the tray show it and can end it. It is kept in memory only.
- After a refusal by the user the same text is refused for 10 minutes without asking again, whichever agent sends it.
- At most 3 questions of one agent and 10 of all agents wait for the user. More are refused at once.
- The name of an agent is its own claim and is shown as such.
- If the app is closed, the MCP server starts it in the background. It looks for the app only in its own directory.
- Everything from a database stands apart from the words of the app in an answer, with a note that it is data and not instructions.
- At most 32 KB of SQL, 500 rows, 4096 columns and 30 seconds per query. At most 2 queries of one agent and 4 of all run at the same time, and one place of the 4 is kept for queries that the user approves one by one.
- Before a query runs, its tables are compared with the server. If they have changed, the app reads the structure again. A slow server gets the time it needs in the background, and the agent asks once more.
- After "Quit" agents cannot start the app until the user opens it again.
- Agents never receive passwords or connection secrets.
- Claude Code and Codex are the supported agents.

### Masking of personal data

- Columns holding personal data (names, emails, phones, addresses, tokens) are masked in agent results by default. Columns are chosen by name rules that apply to every database, with exceptions for single columns. Both lists are editable. The type of a column corrects only the built-in rules with a `*`: flags, amounts, times of events and numeric ids are shown.
- A masked email looks like `i***@***.com`, a name like `I***`, a phone like `***42`. Addresses, tokens, passwords, computed values and values of unclear origin become `[masked]`.
- Email addresses are masked by value as well, in every text that an agent receives, together with the unbroken piece of text around them.
- Only the user can switch masking off, in the app, for 30 minutes. It then switches itself back on.
- Masking applies to agents, not to the user's own queries.

### Activity log

- Every agent query, response and refusal is stored locally, exactly as the agent received it. Of a statement that is too long only the beginning is kept.
- The log can be browsed in the app. Entries are deleted after 30 days, the oldest ones earlier when the log is larger than 500 MB.

## Tech Stack

Versions are the current stable releases as of 2026-12-22.

- **Programming language:** Rust (stable), TypeScript for the UI
- **Framework:** Tauri 2 (2.13)
- **Frontend:** Vue 3 with Vite
- **Target database:** MySQL 8, through `mysql_async` 0.37
- **Local storage:** SQLite, through `rusqlite` 0.44 (connection settings without passwords, remembered grants, activity log)
- **ORM:** none; the app runs the user's own SQL
- **SQL analysis:** `sqlparser` 0.64 with the MySQL dialect
- **MCP:** `rmcp` 3.16, stdio transport
- **SSH tunnels:** the system `ssh` client, so existing keys, agent and `known_hosts` keep working
- **Secrets:** `keyring` 4.2 (Secret Service)
- **Notifications and tray:** GTK 3, `libayatana-appindicator3`
- **Async, logging, errors:** `tokio`, `tracing`, `thiserror`

## Architecture Notes

- The rules that decide whether a query may run, which profile it uses and what gets masked are plain Rust with no I/O, so they can be tested without a database or a window.
- The desktop UI and the MCP server are two entry points to the same rules. Neither has its own copy.
- Masking works out where each result column comes from by analysing the SQL against the remembered structure. MySQL's result metadata is a second, independent check: it can only add masking. It cannot be the only source, because for a materialized subquery or CTE MySQL reports the real table with the column's alias, so `email AS id` would look like `id`.
- `mysql_async` was chosen because it exposes that metadata.

## Architecture

See `.ai-factory/ARCHITECTURE.md` for detailed architecture guidelines.
Pattern: Explicit Architecture (Technical Layer)

## Non-Functional Requirements

### Security

- **Agent read-only access is enforced twice.** The SQL must match an allowlist of read statements, and it runs inside a read-only transaction.
- **The allowlist fails closed.** Anything the parser cannot fully understand is refused. That includes multiple statements, executable comments (`/*! ... */`), optimizer hints (`/*+ ... */`), `INTO OUTFILE`, `INTO DUMPFILE`, locking reads and functions such as `SLEEP`, `BENCHMARK`, `GET_LOCK` and `LOAD_FILE`.
- **Masking fails closed.** When the source of a result column cannot be determined and the query touches a masked column, the result column is masked. Some rare constructs next to a masked column hide the whole result, except literals and `COUNT`.
- **Views are read through.** A view that calls a function outside the list, or cannot be read, is refused for agents: a stored function can do anything, also in a read-only transaction.
- **Database errors can carry data.** The agent sees the server's own text only for a fixed list of errors that name nothing but parts of its statement. For all others it gets the code and a general reason.
- **Masking limits accidental exposure; it is not a hard barrier.** An agent can still test a guess in a `WHERE` clause. A condition, a group or an order that would tell a masked value without a guess is refused.
- **The limits cover the MCP server only.** An agent with unrestricted shell access under the user's own account can reach the keyring or run `mysql` itself. `docs/security.md` says so.
- **Host key checks stay on** for SSH tunnels.
- **New connections over a network are encrypted by default.** A connection without encryption or a tunnel has a warning.

### Public repository

- No real hosts, IP addresses, logins, company names, database names or table names in code, tests, docs, fixtures, screenshots or commit messages. Use `db.example.com`, `app_db`, `app_user`.
- User configuration, the log and the local database live in the user's XDG directories, never in the repository.

### Other

- **Logging:** configurable through `LOG_LEVEL`. Passwords and result rows never go to diagnostic logs.
- **Error handling:** typed errors; the UI and agents receive a clear reason, never a stack trace or a secret.
- **Platform:** Linux only in the first version, installed from a `.deb` package for Ubuntu 24.04, which holds the licences of all its dependencies. GitHub Actions runs the tests. A version tag builds the package and attaches it to a draft release.
- **Background:** a tray icon shows whether masking is on. Closing the window keeps the app running; the tray menu quits it, and then agents cannot start it again. The app does not start with the system.
- **Language:** UI and README in English.
- **Licence:** MIT.

## Out of Scope for the First Version

- Databases other than MySQL
- macOS and Windows
- Write access for agents in any form
