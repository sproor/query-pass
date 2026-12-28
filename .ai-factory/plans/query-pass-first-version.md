# Implementation Plan: query-pass, first version

> Finished on 2026-12-22. This is a record of how the first version was built, not an instruction. What it says about approvals, commits, the private repository and `checks-by-user.md` held only during that work. The present rules are in `.ai-factory/DESCRIPTION.md`.

Branch: main (plans do not create branches in this project)
Created: 2026-12-22

## Original Request

The first version of query-pass as a whole: from an empty repository to a working app (connections with a check of their rights, automatic choice of a profile, queries of the user with a confirmation of changes, MCP for agents with an approval of queries on production, masking, a log)

## Settings

- Testing: yes. Every rule that refuses or masks has a test for the refused case and for the nearest allowed case.
- Logging: verbose in code (`DEBUG` for flow, `INFO` for major events, `WARN`/`ERROR` for failures), `INFO` at run time, controlled by `LOG_LEVEL`.
- Docs: yes (mandatory docs checkpoint at completion)

## Requirements Reconciliation

Authority: the user's answers of 2026-12-22, then `.ai-factory/DESCRIPTION.md`, then `.ai-factory/ARCHITECTURE.md`, then `.ai-factory/rules/base.md`. The first two files were updated with those answers, so they agree with this plan.

### The user's answers

| Question | Answer | Tasks |
|----------|--------|-------|
| What an agent sees instead of personal data | Part of the value: `i***@***.com`, `I***`, `***42`. Addresses, tokens, passwords, computed values and values of unclear origin are `[masked]` | 11 |
| How masked columns are chosen | Name rules for every database, with exceptions for single columns | 11, 25 |
| Structure of `Prod` without approval | Yes, from the remembered copy | 23, 28 |
| Statements allowed to agents | `SELECT` and plain `EXPLAIN` | 7 |
| Protection against a production server marked `Local` | `Local` is only this computer, without a tunnel | 9, 15 |
| Agent access per connection | A switch, off by default | 9, 16, 23 |
| Confirming the user's own changes | A window, plus a red warning for `UPDATE`/`DELETE` without `WHERE` | 8, 18, 20 |
| Editor features | Suggestions, history, copy and CSV, several tabs | 19, 20 |
| Rows shown to the user | 1000, then a button for more | 17, 19 |
| Several statements in the editor | Run the selected one or the one under the cursor | 8, 19 |
| Several profiles fit a change | The first in the list | 9 |
| Background behaviour | Tray icon, no start with the system | 5, 24 |
| Distribution | `.deb`, with tests and builds on GitHub Actions | 31, 32 |
| Supported agents | Claude Code and Codex | 6, 30 |
| Checks only a person can do | All together at the end, in "Checks by the User" | 5, 16, 19, 20, 24, 30, 31 |
| Commits | At each checkpoint, pushed to the private `origin` | all |

### Supported combinations

| Caller | Environment | Statement | Approval or confirmation | Masking | Recorded in |
|--------|-------------|-----------|--------------------------|---------|-------------|
| User | any | plain read, `SHOW`, `DESCRIBE`, `EXPLAIN` | none | never | history |
| User | any | unproven read: a `SELECT` the app cannot prove harmless | confirmation; the profile is chosen as for a read | never | history |
| User | any | change of data or structure | confirmation | never | history |
| User | any | SQL the parser cannot read | profile picked by hand, then confirmation | never | history |
| Agent | `Local` | `SELECT`, `EXPLAIN` | none | current state | activity log |
| Agent | `Prod` | `SELECT`, `EXPLAIN` | approval, 2 minutes | current state | activity log |
| Agent | any | list tables, describe a table | none | no data returned | activity log |
| Agent | any | anything else | refused | no data returned | activity log |

Each row is one end-to-end test in Task 29 (agent rows) or Task 21 (user rows).

## Verified Facts

Checked on 2026-12-22 against the published sources of the named versions. Rows that say "experiment" were run on a disposable MySQL 8.0.46 or with the real crate.

| Fact | Source | Consequence |
|------|--------|-------------|
| With the MySQL dialect, `sqlparser` 0.64 expands `/*!NNNNN ... */` into ordinary tokens and ignores the version number. The syntax tree does not show that a comment was there. MySQL may skip the same text | `src/tokenizer.rs`, `tokenize_comment_hints` | The parser cannot be asked "was there an executable comment?". The comment must be found in the token stream before parsing, with that expansion switched off (Task 7) |
| `sqlparser` keeps `/*+ ... */` in `optimizer_hints` only right after `SELECT`, `INSERT`, `UPDATE`, `DELETE`. Elsewhere it is silently skipped | `src/parser/mod.rs`, `maybe_parse_optimizer_hints` | Hints are also refused from the token stream |
| `sqlparser` cannot read some valid MySQL at all: `INTO OUTFILE` and `INTO DUMPFILE`, `INTO @x` after `FROM`, `LOCK IN SHARE MODE`, `FOR UPDATE OF` with several tables, `EXPLAIN FORMAT=TRADITIONAL`, units such as `MINUTE_SECOND` in `INTERVAL`, the function `INTERVAL()`, `TABLE t`. `INTO @x` before `FROM` is read and kept | experiment, `parser_behaviour.rs` | Agents are refused all of them. In the user's editor they are unreadable: a profile picked by hand and a confirmation (Task 8) |
| At the word `END` after a statement `sqlparser` stops and returns what it has read, with no error. For MySQL `END` can be an alias, so `SELECT 1 END INTO OUTFILE '/tmp/x'` looked like `SELECT 1` | `src/parser/mod.rs` `parse_statements`; found by trying every MySQL keyword in many places | The parser must reach the end of the text, and every word of the text must still be there when the tree is written out again (Task 7) |
| `sqlparser` takes for a literal what MySQL reads as a column with an alias, or as a call of a stored function: `TIMETZ 'x'`, `TIMESTAMPTZ(3) 'x'`, any name with `_` in front of a text (`_d 'x'`), and `0x` without digits | experiment, found by an attack | Only `DATE`, `TIME`, `TIMESTAMP` without precision, a fixed list of character sets and hex digits are accepted (Task 7) |
| For `SHOW` the parser mostly keeps a list of words and loses parentheses, strings and operators, so `SHOW TABLE STATUS WHERE touch()` looks harmless | `src/parser/mod.rs` `parse_show` | `SHOW` is judged by its tokens (Task 8) |
| The parser reads the modifiers in `DELETE IGNORE FROM t` and `UPDATE LOW_PRIORITY t` as tables | experiment | They are left out before parsing (Task 8) |
| `sqlparser` writes a backslash in a string back without its escape, so the written text can end in the wrong place | experiment | Strings are emptied before parsing. No rule looks into them (Task 7) |
| `derive_dialect!` can switch off one dialect feature and keep the MySQL type identity | `src/dialect/mod.rs` | No hand-written dialect wrapper is needed |
| `sqlparser` ends the `--` marker on Unicode whitespace; MySQL uses ASCII whitespace and control characters | `src/tokenizer.rs` | Agent SQL with any comment, control character or non-ASCII whitespace outside a string is refused |
| `ANSI_QUOTES`, `NO_BACKSLASH_ESCAPES` and similar SQL modes change how the server reads quotes | `sql/sql_lex.cc` | The session's `sql_mode` is cleaned before any query (Task 15) |
| For a subquery in `FROM` or a CTE, merged or materialized, MySQL reports the real table but the column's **alias**: `SELECT id FROM (SELECT DISTINCT email AS id FROM users) t` looks like `users.id` | `sql/sql_tmp_table.cc` `create_tmp_field_from_field`; `sql/item.cc` `Item_field::set_field` | Metadata alone would leak. SQL analysis is the main source, metadata may only add a mask (Tasks 10, 11) |
| For `UNION` and expressions MySQL reports no table; the column name it gives is the alias. For a view it reports the view, not the table under it | `sql/item.cc`, `init_make_field`, `Item_view_ref` | Views are analysed through their definition |
| `information_schema.COLUMNS.PRIVILEGES` uses the session's active roles | `sql/item_strfunc.cc`, `sql_authorization.cc` `fill_effective_table_privileges` | After `SET ROLE ALL` it gives true rights per column, with no parsing of `SHOW GRANTS` for `SELECT`, `INSERT`, `UPDATE` |
| MySQL changes an alias of a derived table: it drops a space at the start and reads backslash escapes, so `email AS ' id'` and `email AS 'i\d'` both give a column `id`. An inner query can use an alias of the outer `SELECT` list, but a real column of the same name wins | experiment | A name that is not plain ASCII letters, digits, `_` and `$`, or an alias written as a string, counts as unknown and can match anything (Task 10) |
| `` `COUNT`(x) ``, `COUNT (x)` and `SUBSTRING (x, 1)` call a stored function. `CONCAT (x)` does not. Names may start with a digit: `1e5x` and `0x4g` are names for MySQL and a literal with an alias for the parser | experiment | Checked in the token stream (Task 7) |
| `p JOIN a JOIN b USING (id)` means `(p JOIN a) JOIN b` for MySQL and `p JOIN (a JOIN b)` for the parser. The columns of `*` then come in another order | experiment, found by an attack | Such a join gives `Unknown` for every column (Task 10) |
| MySQL reads the definition of a `WITH` name anew in every place that uses it. A name inside it can then mean something else: a later `WITH` name or a column of the place of use | experiment, found by an attack | Names from outside mean nothing inside a definition, and a name given again makes the definition uncertain (Task 10) |
| `db.t.x` can mean a subquery or `WITH` name `t`. Inside the right side of a `RIGHT JOIN` names skip the left side | experiment, found by an attack | Both give `Unknown` (Task 10) |
| A view runs the stored functions it calls, also for `EXPLAIN`, and with the rights of its definer. A read-only session does not stop `GET_LOCK`, `INTO OUTFILE` and `SET GLOBAL` inside them | experiment, found by an attack | Views are checked before an agent's statement is analysed or run (Task 11) |
| `LOCATE(CONCAT(REPEAT('a', 1000000), 'b'), REPEAT('a', 1002000))` works for tens of seconds. `max_execution_time`, `KILL QUERY` and `KILL` do not stop MySQL in the middle of a function | experiment, found by an attack | `REPEAT` and `SPACE` are not on the list and `LPAD` and `RPAD` need a short length (Task 7). The app stops waiting by itself (Task 22) |
| MySQL 8.0.46 crashes (signal 11) on some queries with `LATERAL` when `ONLY_FULL_GROUP_BY` is off | experiment, found by an attack | `LATERAL` is refused for agents (Task 7) |
| `RIGHT JOIN ... ON` inside a join with `USING` or `NATURAL` gives its columns in another order than alone | experiment, found by random queries | Such a join gives `Unknown` for every column (Task 10) |
| A `WITH` name depends on case like a table name. Inside its own definition, without `RECURSIVE`, it means the real table | experiment | Names that differ only in case are refused (Task 7) |
| Without `SHOW VIEW`, `information_schema.VIEWS.VIEW_DEFINITION` is an empty string, not `NULL` | experiment, `server_behaviour.rs` | An empty definition means "cannot be read" (Task 15) |
| `SHOW GRANTS` without `USING` includes the active roles | `sql_authorization.cc` `mysql_show_grants` | Used only for `DELETE` and structure changes |
| `mysql_async` 0.37 always asks for multi-statement support, but the server refuses several statements in a prepared one | `src/opts/mod.rs`; `sql/sql_prepare.cc` | Every statement goes through the prepared protocol first (Tasks 17, 22) |
| Preparing a text with a second statement fails with error 1064, however the second one is hidden, also behind the body of a procedure. Error 1295 ("not supported in the prepared statement protocol") comes only after the whole text was read as one statement. It comes for `CREATE`/`ALTER`/`DROP` of routines, triggers and events, `ALTER VIEW`, `ALTER DATABASE`, `CHECK TABLE`, `LOAD DATA`, `HANDLER`, `CREATE ROLE`, `HELP`, `SIGNAL`, `RESTART`. Everything else can be prepared, `CALL` and `CREATE TABLE` included | experiment, `user_queries.rs` | The server itself proves that there is one statement. Only after 1295 the text is sent as it is (Task 17) |
| The parser and MySQL split texts differently: the character behind a lone `@` ends up in the name (`SELECT @;DELETE ...`), `--` starts a comment for MySQL only with ASCII whitespace or a control character behind it, and a string in an executable comment can hold `*/` | experiment, found by the second attack | The app's own count of statements is a help for the user, not a barrier (Tasks 8, 17) |
| `_rowid`, in any case and also in backticks, is another name for the integer key of a table. No list of columns has it | experiment, found by the second attack | Agents are refused it; in a view it gives `Unknown` (Tasks 7, 10) |
| In `ON` MySQL sees only the two sides of the join, in `HAVING` not every inner column, and `ORDER BY` behind a query in parentheses sees the tables of that query. A name can then mean a masked outer column, whose value ends up in an error text | experiment, found by the second attack | The text of a server error does not depend on the analysis any more (Task 11) |
| MySQL can take a name in a `WITH` definition for a real view of that name when an inner `WITH` gives one of its names again | experiment, found by the second attack | The gate checks every view of the catalog whose name stands in the statement (Task 11) |
| `SHOW ... WHERE` runs `(TABLE view)`, and `EXPLAIN` of a change runs subqueries to plan them, stored functions in views included | experiment, found by the second attack | Only simple conditions run without a confirmation (Task 8) |
| Errors 1051, 1052, 1054, 1055, 1060, 1064, 1066, 1111, 1115, 1140, 1146, 1176, 1191, 1222, 1235, 1241, 1242, 1248, 1253, 1305, 1582, 3579 and 3593 name only parts of the statement. 1411 quotes a value, 1690 can hold a worked out one, 1142 names the login and its computer | experiment, `masking_on_server.rs` | The list for agents (Task 11) |
| `EXPLAIN` of a view needs `SHOW VIEW` on it and `SELECT` on the tables under it, otherwise error 1345 | experiment | The first is part of the choice of the profile (Task 8), the second is not |
| `mysql_async` runs its `setup` list from last to first | `src/conn/mod.rs`, `run_setup_commands` | Session preparation is done by explicit calls, not by that list |
| `mysql_async` 0.37 has `prefer_socket` on by default. After a TCP connection it reads `@@socket` and silently reconnects to that path on **this** computer if the same login works there. There is no check that the address is local | `src/opts/mod.rs`, `src/conn/mod.rs` `reconnect_via_socket_if_needed` | Through a tunnel this can be another server. The option is switched off (Task 15) |
| `mysql_async` reads all remaining rows before it sends the next command or closes | `src/conn/mod.rs` `clean_dirty`, `src/queryable/query_result/mod.rs` `drop_result` | Stopping early needs `KILL QUERY` first (Tasks 17, 22) |
| When a later result of a procedure is an error, `mysql_async` keeps it for the next call and `is_empty` already says that nothing is left | `src/queryable/query_result/mod.rs`; experiment | A change reads until the driver itself says that it is done, otherwise a failed procedure would look successful (Task 17) |
| A connection of `mysql_async` that is dropped inside a runtime first reads the whole rest. Without a runtime it closes the socket at once | `src/conn/mod.rs` `disconnect`; experiment | A connection is cut on a plain thread (Tasks 17, 22) |
| A server with `super_read_only` refuses `EXPLAIN DELETE` with error 1290 | experiment | The plan of a change is sent where the change itself could run (Task 18) |
| `SELECT SLEEP(60)` alone gives 1 and no error after `KILL QUERY`. With a table behind it the error is 1317 | experiment | What the server says after a stop is the answer, not an assumption (Task 17) |
| `START TRANSACTION READ ONLY` alone, and the driver's own read-only transaction option, let statements with an implicit commit run: `TRUNCATE`, `DROP`, `CREATE`, `ALTER`, `GRANT`. After `SET SESSION TRANSACTION READ ONLY` they fail with error 1792. `INTO OUTFILE`, `SET GLOBAL`, `SET PERSIST`, `FLUSH` and `GET_LOCK` pass in both cases | experiment | Both statements are sent (Task 22). The last five are stopped only by the allowlist and the login's rights |
| A database given at connect time is refused with error 1044 when the rights come from an inactive role. `USE` after `SET ROLE ALL` works | experiment | The database is chosen after the roles (Task 15) |
| Some errors hold a value from the table: `UUID_TO_BIN(email)` in `WHERE` gives `Incorrect string value: '<the email>'` | experiment | The text of an error is shown only for a fixed list of codes (Task 11) |
| The server closes a connection whose client stops reading for `net_write_timeout`, 60 seconds by default | experiment | The user's session raises it (Task 17) |
| Plain `EXPLAIN` follows the server's `explain_format`. `TREE` prints values from the table | experiment | Only the 12 traditional columns are shown (Task 11) |
| A long `OR`, `+` or `UNION` chain becomes an equally deep tree; the parser's depth limit does not count it. `sqlparser` protects its own parsing, printing and visitor from a stack overflow, but not cloning or freeing a tree, and a walk of our own is not protected either. On a 2 MiB stack a debug build overflows when it clones about 110 `UNION` parts or 366 `OR` terms, or frees about 21000, and that ends the whole process. On 64 MiB cloning survives 3700 and 12100, but our own walk over the longest allowed chain needs about 70 MiB | experiment with `sqlparser` 0.64.0 | Parsing has its own thread and a size limit (Task 7) |
| AppArmor refuses signals to `mysqld` from a shell started by the Claude desktop app, `SIGKILL` included. If its data directory is deleted while it runs, `mysqld` writes errors to its log without end | experiment | Test servers are stopped through their own socket before anything is deleted (Task 2) |
| `rmcp` 3.16: `#[tool_router]`, `#[tool]`, `#[tool_handler]`, `Parameters<T>`, `ServerHandler`, `ServiceExt::serve`, `transport::stdio()`, `RequestContext::ct` for cancellation, `client_info()`. Needs feature `transport-io` | crate source and tests | Task 28 uses these names. Examples for versions 0.x to 2.x do not apply |
| On GNOME Wayland, GTK 3 ignores "keep above" and "urgent" | GTK 3.24.41 `gdkwindow-wayland.c` | `always_on_top` does nothing here |
| Mutter 46 gives focus to a newly created window when it has no launch information, unless focus mode is `strict`. This machine uses `smart` | Mutter 46.2 `window.c`, `window_state_on_map` | A new approval window should open in front. It can later be covered by other windows, so a notification is needed too (Task 5) |
| Claude Code 2.1.334 and Codex 0.179.0 both wait for a 150-second answer with default settings. Codex documents a default of 60 seconds for `tool_timeout_sec`; this version does not stop there, with or without progress reports. A limit that is set is kept, and progress does not extend it | experiment, `slow_tool.rs` | `tool_timeout_sec = 180` stays in the README for Codex, so the wait does not depend on its version |
| Codex gives an MCP server only `HOME`, `LANG`, `LOGNAME`, `PATH`, `SHELL`, `USER` and what its configuration names. Claude Code passes its whole environment | experiment with the real agents | Without `XDG_RUNTIME_DIR` the socket is looked for in `/run/user/<uid>`. To start the app from Codex, `env_vars` must name the variables of the graphical session (Task 30) |
| Both agents ask for progress. When either gives up, it sends `notifications/cancelled` at once, and `RequestContext::ct` is cancelled | experiment, `slow_tool.rs` | An abandoned request can close its approval (Tasks 23, 24, 28) |
| A Tauri process with a tray icon and no windows stays alive, also after its last window closes, when `ExitRequested` without a code is prevented. `AppHandle::exit` carries a code and still works. The desktop accepts the tray icon from both `libappindicator` and `linux-ksni`; a new window reports that it got the focus | experiment, `approval_probe.rs` | Task 24 is built as planned. The choice of the tray feature waits for the user's check |
| `tauri-plugin-notification` 2.8.1 can report a click but cannot set the urgency. GNOME lets only the connection that has shown a notification close it, and `notify-rust` gives its connection away while it waits for a click | crate source; experiment in a headless GNOME session | The app talks to the notification service itself, through the connection that GTK shares in the process (Task 24) |
| Several calls of `WebviewWindowBuilder::build` with the same label at the same moment open several windows | experiment | The approval desk decides who opens the window (Task 24) |
| MySQL 8.0.46 is installed here, and its AppArmor profile lets the owner use `/tmp` | `/etc/apparmor.d/usr.sbin.mysqld` | Tests can start their own server without Docker. The GitHub runner image has MySQL 8.0.46 as well |

## Decisions Made in This Plan

- **One connection per query.** No connection pool. A session variable, temporary table or role from one query cannot reach the next. The SSH tunnel stays open, so the cost is a few round trips.
- **`BEGIN`, `COMMIT`, `ROLLBACK`, `USE` and `SET` are refused in the editor** with an explanation: every statement has its own connection and commits by itself.
- **Functions are an allowlist for agents.** An unknown function is refused by name. This also blocks stored functions.
- **An unknown function does not turn the user's `SELECT` into a change.** It becomes an unproven read: it needs a confirmation, but automatic selection treats it as a read. Otherwise such a query would find no profile when the only server in `Prod` is a read-only replica.
- **System databases are closed to agents** (`mysql`, `sys`, `performance_schema`, `information_schema`). They can show other users' queries and column statistics with real values.
- **User variables (`@x`) are refused for agents.**
- **The analysis of columns is trusted for ordinary queries only.** When a query uses a masked or unknown column and also holds a rare form, every result column is hidden except literals and `COUNT`. Rare forms are `JSON_TABLE`, `NATURAL`, `RIGHT JOIN` except `a RIGHT JOIN b ON ...` of two plain tables, `USING` next to a join without a condition or in parentheses, `WITH RECURSIVE`, a `WITH` name or an alias that equals a table of the catalog or another `WITH` name, `db.table.column` where an alias has that name, and a reference to an outer query. Such a reference is ordinary when it is written with the name of its table or alias and that name stands only once in the whole query, names of tables and of `WITH` included. In a rare form a used name counts for every table of the query that has it. Without a masked column nothing changes.
- **Addresses are masked by value as well.** Whatever the analysis says, the whole unbroken piece of text around `@` or one of its other forms (`＠`, `﹫`, `%40`, `%2540`, `&#64;`, `&#x40;`, `&commat;`, `\u0040`) is replaced in a text for an agent, JSON and column headers included. Only whitespace, quotes, `,`, `;`, `<>`, `()` and `{}` end a piece. A usual address becomes `i***@***.com`, everything else `***@***`, so a link with an address in it goes as a whole.
- **An agent sees the text of a server error only for a fixed list of codes** whose messages hold nothing but names and parts of its own statement. For all others it gets the code and a general reason, whatever the analysis says.
- **Views must be harmless.** An agent's query is refused when a view it reaches, also inside other views, calls a function outside the list, touches a system database, or cannot be read. Every view whose name stands in the statement is checked, also when a `WITH` gives the same name. For the user such a view makes a read unproven; only a view whose definition the login may not see stays a plain read.
- **The server decides whether a text is one statement.** Every statement of the user is prepared first. Text is sent as it is only after error 1295, and only if its one semicolon is the last sign or it creates a procedure, function, trigger or event. The confirmation then says that several statements stand inside.
- **`LATERAL` is refused for agents**, because it can crash the server.
- **A log entry is opened before the query and completed after it.** If it cannot be opened, the query does not run. A crash in between leaves a visible unfinished entry.
- **An agent response is at most 500 rows and 1 MiB**, with `truncated: true` when something was cut.
- **A `Local` server is recognised again on every agent query** by its `server_uuid`. A hand-made tunnel on a local port cannot pass as this computer.
- **The Approve button is inactive for the first second and never has the initial focus**, so typing in another window cannot approve a query by accident.

## Commit Plan

The user agreed to local commits at each checkpoint and to pushing `main` to the private repository `origin`. The commit identity is already set in the repository; do not change it. Do not change the repository's visibility, create tags or publish releases.

- **Commit 1** (before Task 1): `chore: add project specification and agent context`
- **Commit 2** (after Tasks 1-3): `chore: set up workspace, checks and disposable MySQL`
- **Commit 3** (after Tasks 4-6): `test: record parser, server and desktop behaviour`
- **Commit 4** (after Tasks 7-9): `feat: add read allowlist and profile selection`
- **Commit 5** (after Tasks 10-11): `feat: add column origins and masking`
- **Commit 6** (after Tasks 12-14): `feat: add local storage, keyring and ssh tunnels`
- **Commit 7** (after Tasks 15-16): `feat: add connections with rights check`
- **Commit 8** (after Tasks 17-18): `feat: add manual query execution and confirmation`
- **Commit 9** (after Tasks 19-21): `feat: add query window`
- **Commit 10** (after Tasks 22-23): `feat: add agent query pipeline and activity log`
- **Commit 11** (after Tasks 24-26): `feat: add approval window, tray, masking and log screens`
- **Commit 12** (after Tasks 27-28): `feat: add MCP server`
- **Commit 13** (after Tasks 29-30): `test: cover agent access end to end`
- **Commit 14** (after Tasks 31-33): `docs: add README, package and release build`

## Tasks

Rules for every task:

- Names in code, tests and fixtures are only `db.example.com`, `app_db`, `app_user`, `app_role`.
- Passwords, connection secrets and result rows never go to diagnostic logs.
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass before a task is closed.
- No `unwrap()` or `expect()` outside tests.

### Phase 0: Foundation and early checks

Result: an empty app window opens, tests can start their own MySQL, and the risky assumptions are confirmed or replaced.

- [x] **Task 1: Toolchain and workspace**
  - Files: `Cargo.toml`, `rust-toolchain.toml`, `crates/{domain,application,infrastructure,ipc,mcp,testkit}/Cargo.toml` and `src/lib.rs` (`mcp/src/main.rs`), `src-tauri/{Cargo.toml,build.rs,tauri.conf.json,src/lib.rs,src/main.rs,src/logging.rs}`, `ui/{package.json,vite.config.ts,tsconfig.json,index.html,src/main.ts,src/App.vue}`, `.gitignore`, `LICENSE` (MIT)
  - Do: the system packages and Rust 1.100 are already installed. For the README they are:
    - `sudo apt install rustup libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`
    - `rustup default stable` (Tauri 2.13 needs Rust 1.92 or newer)
    - `src-tauri` is a library with a `main.rs` that only calls it, so examples and tests can use its code.
    - In `ui/package.json` the script is `"tauri": "TAURI_APP_PATH=../src-tauri tauri"`, because the Tauri CLI does not look in the parent folder.
    - Create the workspace with the dependency rules from `ARCHITECTURE.md`. Pin the versions from `DESCRIPTION.md`: `tauri` 2.13, `mysql_async` 0.37, `rusqlite` 0.44 with `bundled`, `sqlparser` 0.64 with `visitor` and `derive-dialect`, `rmcp` 3.16, `keyring` 4.2. Frontend: Vue 3.5, Vite 8, TypeScript, `vue-tsc`, Vitest. If `vue-tsc` does not work with TypeScript 7, pin TypeScript 6.
  - Result: a window titled "query-pass" opens
  - Depends on: nothing
  - Tests: a script `scripts/check-layers.sh` reads `cargo metadata` and fails if a crate has a dependency its row in `ARCHITECTURE.md` does not allow; one test per crate that it builds
  - Verify: `cargo test --workspace`, `npm --prefix ui run build`, `npm --prefix ui run tauri dev`
  - Logging: `tracing-subscriber` reads `LOG_LEVEL`, default `info`, output to stderr. `INFO` on start with version and mode

- [x] **Task 2: Disposable MySQL for tests**
  - Files: `crates/testkit/src/{lib.rs,server.rs,fixtures.rs}`, `crates/testkit/fixtures/schema.sql`, `crates/testkit/fixtures/users.sql`, `crates/testkit/examples/serve.rs`
  - Do: start `/usr/sbin/mysqld` as the current user with `--no-defaults`, a data directory in `/tmp/query-pass-test-<random>/`, a free port on `127.0.0.1`, its own socket, `--mysqlx=OFF`, `--skip-log-bin`. Prepare the data directory once with `--initialize-insecure` and copy it for each test run without `auto.cnf`, so each server gets its own `server_uuid`. On drop, stop the server with `mysqladmin --no-defaults --socket=<its socket> -u root shutdown`, wait for the process with a time limit, and only then delete the directory; if the process does not end, keep the directory and fail with its path. Do not rely on signals. When a run starts, it stops servers left by a crashed run in the same way: a `/tmp/query-pass-test-*` directory whose owner process is gone. Such a server gets 5 seconds and is then left alone with a warning, because one with a stuck query never ends, and `mysqladmin` by itself waits an hour (`--shutdown-timeout`). `cargo run -p query-pass-testkit --example serve` starts the normal and the read-only server with the fixtures, prints the ports and invented logins, and stops both on Ctrl-C. Fixtures: `app_db` and `other_db` with a table of the same name, personal-data columns, a view with a renamed email column, a login with direct rights, a login with rights only through `app_role` that is not active by default, a login with rights to part of the columns. A second server runs with `super_read_only=ON`.
  - Result: `testkit::MySql::start()` returns host, port and logins
  - Depends on: 1
  - Tests: the server refuses to start on port 3306 or with a data directory outside `/tmp/query-pass-test-`; two servers run at once and have different `server_uuid` values; the process and the directory are gone after drop; a server left by a killed run is stopped by the next one
  - Verify: `cargo test -p query-pass-testkit`; `ss -ltnp` before and after shows the user's own server on 3306 untouched
  - Logging: `DEBUG` with port and directory, `ERROR` with the tail of the server's error log if it does not start
  - Fallback: if AppArmor blocks the start, stop and ask the user before using Docker

- [x] **Task 3: Checks on GitHub Actions**
  - Files: `.github/workflows/check.yml`
  - Do: on `ubuntu-24.04`, install the packages from Task 1, then run formatting, Clippy, the layer script, Rust tests and frontend tests. MySQL 8.0 is already in the image; its service stays off, `testkit` starts its own. Add a step that fails if a tracked file holds an IP address outside loopback and documentation ranges.
  - Result: checks run on every push to the private repository. Making it public is the user's step
  - Depends on: 1, 2
  - Tests: the address check catches a sample file and passes on the repository
  - Verify: run every command of the workflow locally; after the push the run is green (`gh run watch`)
  - Logging: `LOG_LEVEL=debug` in the test step

- [x] **Task 4: Check of the parser and the server** (short experiment, kept as tests)
  - Files: `crates/domain/tests/parser_behaviour.rs`, `crates/testkit/tests/server_behaviour.rs`
  - Do: turn the "Verified Facts" about `sqlparser` and MySQL into tests. Parser: executable comments, hints in every position, `INTO OUTFILE` and `INTO @x`, locking reads, CTE, recursive CTE, window functions, `JSON_TABLE`, `->>`, index hints, `INTERVAL`, `GROUP_CONCAT ... SEPARATOR`, `EXPLAIN FORMAT=...`. Server: rights before and after `SET ROLE ALL`; `COLUMNS.PRIVILEGES` for a role; `SHOW GRANTS` with active roles; column metadata for a plain table, alias, merged and materialized subquery, CTE, `UNION`, view; column order of `*` over `USING`, `NATURAL JOIN` and `RIGHT JOIN`; what a read-only session and a read-only transaction each refuse; `EXPLAIN` with `explain_format=TREE`; several statements in a prepared one; `VIEW_DEFINITION` with and without `SHOW VIEW`; `EXPLAIN` in the prepared protocol.
  - Result: every row about the parser and the server is confirmed or corrected in this plan
  - Depends on: 2
  - Tests: this task is tests. They stay, so a library update that changes behaviour is noticed
  - Verify: `cargo test -p query-pass-domain --test parser_behaviour`, `cargo test -p query-pass-testkit --test server_behaviour`
  - Logging: none beyond test output
  - If a fact is wrong: update "Verified Facts" and the tasks that rely on it before going on

- [x] **Task 5: Check of the background process and the approval window** (short experiment)
  - Files: `src-tauri/examples/approval_probe.rs`, deleted when the app itself was there
  - Do: start Tauri with no windows and a tray icon, keep it alive by preventing exit when the last window closes, and after 10 seconds create a small window and send a critical desktop notification. Try it with the `libappindicator` and `linux-ksni` tray features. It ends by itself after a minute.
  - Result: the probe runs, stays alive without windows and reports each window and tray event. Whether it looks right is checked by the user at the end, with four questions: does the window open in front, does it get focus, does a click on the notification bring it back when covered, does the tray icon appear
  - Depends on: 1
  - Tests: none
  - Verify: `cargo run -p query-pass --example approval_probe`, then the same with `--features tauri/linux-ksni`, exits cleanly and its log shows the window created and the notification accepted
  - Logging: `INFO` with the time each window event arrives
  - Until the user's check, build Task 24 on what the sources say: a new window plus a critical notification. If the window then stays behind: try running the app through XWayland (`GDK_BACKEND=x11`), where "keep above" works, and ask the user to choose

- [x] **Task 6: Check of the agents' waiting time** (short experiment)
  - Files: `crates/mcp/examples/slow_tool.rs`, deleted when the MCP server itself was there
  - Do: an `rmcp` stdio server with one tool that answers after 150 seconds, reports progress every 10 seconds when the client gave a progress token, and logs cancellation through `RequestContext::ct`. Connect it to Claude Code and to Codex through temporary configuration (`claude -p --mcp-config <file>`, `codex exec -c ...`), without changing the user's own settings, first with default settings, then with `tool_timeout_sec = 180` for Codex.
  - Result: known settings for both agents, and whether each one tells the server when it gives up
  - Depends on: 1
  - Tests: an in-process client over `tokio::io::duplex` calls the tool and cancels it
  - Verify: the 150-second answer arrives in both agents with the settings that will go into the README
  - Logging: stderr only; stdout belongs to the protocol
<!-- Commit checkpoints: after 3, after 6 -->

### Phase 1: Safety rules, without a database

Result: `cargo run -p query-pass-domain --example inspect -- "SELECT ..."` prints whether the statement is allowed for an agent, its tables, the chosen profile and what would be masked. The remembered structure comes from a sample JSON file.

- [x] **Task 7: Read allowlist**
  - Files: `crates/domain/src/statement/{mod.rs,dialect.rs,parse.rs,tokens.rs,allowlist.rs,functions.rs,read.rs,error.rs}`, `crates/domain/examples/inspect.rs`, `crates/domain/tests/read_statement.rs`
  - Do:
    - `dialect.rs`: the MySQL dialect with `supports_multiline_comment_hints = false` and `preserve_type_id = true`.
    - `parse.rs`: the only place that calls the parser, for agents and for the user's own SQL. It refuses SQL with more than 3000 tokens, not counting whitespace, literals, commas and parentheses, so long lists stay allowed while long operator chains do not. Parsing and every walk over the tree run on a thread with a 256 MiB stack, and the tree is freed there: it never leaves that thread, because freeing a deep tree elsewhere overflows the stack too.
    - `tokens.rs`: refuse any comment, control character, non-ASCII whitespace outside strings, placeholder, any name starting with `@`, and `_rowid` in any case, quoted or not. The text of an agent is at most 256 KiB.
    - `allowlist.rs`: exactly one statement, either a query or a plain `EXPLAIN` of a query (no `ANALYZE`, no `FORMAT`). Name every field of `Query`, `Select` and the other nodes instead of using `..`, so a new field in a later `sqlparser` stops the build until someone decides about it. Refuse `INTO`, locking reads, `PROCEDURE`, table functions other than `JSON_TABLE`, select modifiers other than `DISTINCT`, `LATERAL`, more than 61 tables, and system databases. `DUAL` without quotes is no table.
    - `functions.rs`: the list of allowed functions. `SLEEP`, `BENCHMARK`, `GET_LOCK`, `LOAD_FILE`, `EXTRACTVALUE`, `UPDATEXML`, `LAST_INSERT_ID`, `REPEAT`, `SPACE` and replication waits are not on it. `LPAD` and `RPAD` need a length written as a number of at most 1000.
    - `checked.rs`: `CheckedRead` is a `ReadStatement` whose tables are known and whose views, nested ones included, passed the same rules. A view is checked whenever its name stands in the statement, also when a `WITH` gives that name. Only it can be analysed, cleared and run for an agent. For the user `StatementKind::in_catalog` turns a read of such a view into an unproven one.
    - `ReadStatement` keeps the original text and the tables. Its fields are private. Later analysis parses the text again through `parse.rs`.
  - Result: `ReadStatement::parse` is the only way to get a statement an agent may run, and each refusal has a clear reason
  - Depends on: 4
  - Tests: a table of refused and nearest allowed statements for every rule above, including nested ones: a forbidden function inside a CTE, a lock inside a subquery, `INTO` inside a `UNION`, a statement in a string that must stay allowed. A property test feeds random token sequences and expects no panic. `OR`, `+` and `UNION` chains just under the limit are parsed and analysed when called from a thread with a 2 MiB stack; chains above it are refused; an `IN` list of 10000 numbers is allowed
  - Verify: `cargo test -p query-pass-domain --test read_statement`, then the `inspect` example
  - Logging: `DEBUG` with the refusal reason, never the SQL text, which can hold personal data

- [x] **Task 8: The user's statements**
  - Files: `crates/domain/src/statement/{kind.rs,split.rs,write.rs}`, `crates/domain/tests/{statement_kind.rs,statement_split.rs}`
  - Do: `kind.rs` sorts a statement into plain read, unproven read, inspection (`SHOW`, `DESCRIBE`, `EXPLAIN` without `ANALYZE`), change, unsupported (`BEGIN`, `COMMIT`, `ROLLBACK`, `USE`, `SET`, `LOCK TABLES`) or unreadable. It uses the same analysis as the allowlist but not `ReadStatement::parse`, because agents are refused things that are harmless in the user's hands: ordinary comments and system databases do not change the kind. An unproven read is one fully parsed query without `INTO`, a locking read or an executable comment, but with a function that is not on the list, an optimizer hint or a user variable; the kind carries the reason. Everything else that is not proven to be a read counts as a change. The statements of a text are counted before anything else, code in executable comments included, and more than one is refused. This count helps the user; the barrier is the prepared protocol of Task 17. `SHOW` is judged by its words, and carries the database it is about. A `SHOW ... WHERE` or an `EXPLAIN` of a change runs at once only when its conditions compare columns with columns or literals, or use `LIKE` with a literal; otherwise it is unproven, because the server can run a view or a subquery in it. `write.rs` gives target tables, required right and warnings (no `WHERE`, `DROP` including a dropped column or partition, `TRUNCATE`, hidden code in an executable comment). With hidden code the needs are unknown and the user picks the profile. The same goes for a statement that creates a procedure, function, trigger or event; if several statements stand inside, the confirmation says so. Unreadable statements get their warnings from their words, a missing `WHERE` included. Rights on a table that does not exist yet belong to its database. `split.rs` finds the statement at a cursor position or takes the selection. The body of a procedure, function, trigger or event is never split; when its end is not clear, the text is taken to its end.
  - Result: `classify(sql)` and `statement_at(text, cursor, selection)`
  - Depends on: 7
  - Tests: `UPDATE` with and without `WHERE`; a `SELECT` with an unknown function is an unproven read and names the function; a `SELECT` with an ordinary comment stays a plain read; `SELECT ... FOR UPDATE`, `SELECT id INTO @x FROM t` and `/*!50000 DELETE ... */` count as changes; `SELECT ... INTO OUTFILE` and `LOCK IN SHARE MODE` are unreadable, so they never run without a confirmation; `;` inside a string, a comment and backticks does not split; cursor before, inside, after and between statements
  - Verify: `cargo test -p query-pass-domain --test statement_kind --test statement_split`
  - Logging: `DEBUG` with the kind and the warnings

- [x] **Task 9: Remembered structure and profile selection**
  - Files: `crates/domain/src/schema/{mod.rs,catalog.rs,resolve.rs}`, `crates/domain/src/profile/{mod.rs,connection.rs,rights.rs,select.rs}`, `crates/domain/tests/{resolve_tables.rs,select_profile.rs}`
  - Do: `Catalog` holds tables, views with their definition when readable, columns, rights per column, and `lower_case_table_names`. `Connection::new` refuses `Local` for any address other than `127.0.0.1`, `::1` or `localhost`, and for any connection with a tunnel. `resolve.rs`: all names without a database must be found in one database; several matching databases give a question, none gives "unknown table". `select.rs` returns one of: chosen, choose a database, nobody covers everything with a list of what each profile lacks, unknown table. Reads, unproven ones included, prefer a full match on a read-only server, then the order of the list. Changes skip read-only servers and take the first in the list. Partly readable tables are used only when no profile reads them fully. The decision also carries the database that names without one resolved to. The new table in a `CREATE TABLE` is not looked up: its database must be written or chosen, and the profile needs the right to create there.
  - Result: a pure function from statement, environment and catalogs to a decision. For agents it sees only switched-on connections
  - Depends on: 7, 8
  - Tests: one table per profile; tables split between two profiles give the missing list; the same database name in `Prod` and `Local` never mixes; two databases with the same table give a question; a read-only server wins for reads and is skipped for changes; an unproven read finds its profile when every server in the environment is read-only; a switched-off connection is invisible to agents; names inside a CTE are not taken for tables; `CREATE TABLE app_db.new_table` finds a profile with that right
  - Verify: `cargo test -p query-pass-domain --test resolve_tables --test select_profile`, then the `inspect` example with two sample profiles
  - Logging: `DEBUG` with the number of candidates and the decision

- [x] **Task 10: Where each result column comes from**
  - Files: `crates/domain/src/masking/{mod.rs,origin.rs,scope.rs}`, `crates/domain/tests/column_origin.rs`
  - Do: walk the syntax tree with the catalog and give each result column one origin: `Direct(database, table, column)`, `Computed` with the set of columns used, `Safe` (literals, `COUNT`, `EXISTS`), or `Unknown`. Cover wildcards, aliases, joins with `USING`, subqueries, CTE, `UNION` (joined by position), window functions, scalar subqueries and views through their definition. A view without a readable definition, a recursive CTE that touches personal data and a name that is not in the catalog give `Unknown`. A column joined from different origins is `Computed`. `*` over `USING` or `NATURAL JOIN` gives the joined columns first, in the left table's order, then the rest of the left table, then the rest of the right one; for `RIGHT JOIN` the two tables swap places. A join shape whose order is not covered gives `Unknown` for every column. `INVISIBLE` columns are not part of `*`. `_rowid` in a view gives `Unknown`. A generated column is worked out from its expression, like a column of a view. A table that is not in the catalog marks the whole statement as unresolved, even if none of its columns is named. An alias column list or a `UNION` half of a different length gives `Unknown`.
  - Result: `analyse(statement, catalog)` returns the origin of each result column, and the set of all columns named anywhere in the statement (`WHERE`, `JOIN`, `GROUP BY`, `HAVING`, `ORDER BY`, subqueries), with a mark when one cannot be resolved, a mark for a rare form (see "Decisions"), and which result columns are written as a literal or a `COUNT`
  - Depends on: 9
  - Tests: `email AS id` directly, in a subquery, in `SELECT DISTINCT`, in a CTE, two levels deep, in both halves of a `UNION`, through a view; `SELECT *` over a subquery with `*`; `COUNT(email)` is safe, `MAX(email)` and `CASE WHEN email ...` are not; an unknown column gives `Unknown`; `SELECT d FROM (SELECT DISTINCT * FROM users JOIN orders USING(email)) t(d,b,e,f,g)` and `SELECT 1,2,3,4,5 UNION ALL SELECT * FROM users JOIN orders USING(email)` give the email as an origin of the first column; a column used only in `WHERE` or `ORDER BY` is in the set
  - Verify: `cargo test -p query-pass-domain --test column_origin`, then the `inspect` example
  - Logging: `DEBUG` with the count of each origin type

- [x] **Task 11: Masking**
  - Files: `crates/domain/src/masking/{rules.rs,format.rs,decide.rs,apply.rs,db_error.rs}`, `crates/domain/src/result.rs`, `crates/domain/tests/{masking_rules.rs,masking_leaks.rs}`, `crates/testkit/tests/{masking_on_server.rs,random_queries.rs,found_attacks.sql,support/mod.rs}`
  - Do:
    - `rules.rs`: name rules with `*`, case-insensitive, each with a kind (email, name, phone, address, secret). Exceptions by `table.column` or `database.table.column`. The strictest kind wins. Defaults are wide, because an extra mask can be lifted by an exception and a missed column is shown: email `*email*`; phone `*phone*`, `*mobile*`; name `name`, `login`, `nick*`, `sur*name`, `*first*name`, `*last*name`, `*middle*name`, `*full*name`, `*user*name`, `*customer*name`, `*client*name`, `*contact*name`, `*holder*name`; hidden completely `*address*`, `street`, `postcode`, `*birth*`, `*password*`, `*passwd*`, `*token*`, `*secret*`, `*_hash`, `*passport*`, `*iban*`, `*api*key*`, `*card*number*`. A value that does not look like an email, phone or name is hidden completely, so `email_verified_at` shows nothing.
    - `format.rs`: the partial forms from the user's answer. A value too short or in an unexpected form becomes `[masked]`. `NULL` stays `NULL`.
    - `decide.rs`: a partial form is used only for a `Direct` origin. `Computed` with a masked column and `Unknown` become `[masked]`; otherwise `SUBSTRING(email, 2)` would reveal an address letter by letter. MySQL's metadata may only add a mask. A different number of columns masks everything. An `EXPLAIN` answer is shown as is only when its column names are exactly the 12 of the traditional format; any other answer is masked completely.
    - `db_error.rs`: the server's own text only for a fixed list of codes that name nothing but parts of the statement; otherwise the code and a general reason. It does not depend on the analysis.
    - `hide_emails` in `format.rs` runs over every text that is shown, whatever its column.
  - Result: `mask(rows, origins, metadata, rules) -> rows`
  - Depends on: 10
  - Tests: each format with normal, short, empty and `NULL` values; `products.name` is shown after an exception; every query from Task 10 with real-looking invented values, checking that no original value appears anywhere in the output; metadata that contradicts the analysis in both directions; `SELECT id FROM users WHERE UUID_TO_BIN(email) IS NULL` gives an error without the address; a traditional `EXPLAIN` stays readable and a `TREE` one is masked
  - Verify: `cargo test -p query-pass-domain --test masking_rules --test masking_leaks`, `cargo test -p query-pass-testkit --test masking_on_server --test random_queries` (attacks, every keyword and random queries against a real server), then the `inspect` example shows the mask for each column
  - Logging: `DEBUG` with the number of masked columns, never the values
<!-- Commit checkpoints: after 9, after 11 -->

### Phase 2: Connections and rights

Result: the user adds a connection in the app and sees which tables it can read and change.

- [x] **Task 12: Local storage**
  - Files: `crates/domain/src/ports/{connection_store.rs,catalog_store.rs,history_store.rs,settings_store.rs}`, `crates/infrastructure/src/sqlite/{mod.rs,migrations.rs,connections.rs,catalogs.rs,history.rs,settings.rs}`, `crates/infrastructure/src/sqlite/migrations/0001_init.sql`
  - Do: one SQLite file in `$XDG_DATA_HOME/query-pass/`, directory mode 0700, file mode 0600, WAL. Tables for connections without passwords, remembered structure, masking rules and exceptions, editor tabs, history. Calls run on a blocking thread. A database from a newer app version is refused with a clear message.
  - Result: settings survive a restart
  - Depends on: 9, 11
  - Tests: save and load each type in a temporary directory; file modes; migration from an empty file; a password field does not exist in the schema
  - Verify: `cargo test -p query-pass-infrastructure sqlite`
  - Logging: `INFO` on migration, `ERROR` on failure with the operation name

- [x] **Task 13: Passwords in the keyring**
  - Files: `crates/domain/src/ports/secret_store.rs`, `crates/domain/src/profile/secret.rs`, `crates/infrastructure/src/keyring/mod.rs`
  - Do: `keyring` 4.2 with its default Secret Service store, called on a blocking thread. A `Secret` type whose `Debug` prints `***`. Saving a connection writes the password first; if the settings then fail, the password is removed. A locked or missing keyring gives its own error.
  - Result: `SecretStore` with get, set, delete
  - Depends on: 12
  - Tests: `Debug` never shows the value, and there is no `Display`; errors of the keyring, some of which hold the password, never show it. The in-memory store, the order and the rollback on failure are in the tests of Task 16
  - Verify: `cargo test -p query-pass-infrastructure keyring`; a manual test marked `#[ignore]` writes, reads and deletes a sample entry in the real keyring
  - Logging: `DEBUG` with the operation and the connection id only

- [x] **Task 14: SSH tunnels**
  - Files: `crates/domain/src/ports/tunnel.rs`, `crates/infrastructure/src/ssh/{mod.rs,command.rs,tunnel.rs,manager.rs}`, `crates/infrastructure/tests/fake_ssh.sh`
  - Do: run the system `ssh` with `-N -L 127.0.0.1:<free port>:<host>:<port>`, `BatchMode=yes`, `ExitOnForwardFailure=no` (the user's configuration can have forwards of its own), `ConnectTimeout=10`, `ServerAliveInterval=15`, `ServerAliveCountMax=3`, `ControlMaster=no`, `ControlPath=none`. Host key checking is never changed. The tunnel target can be a name from `~/.ssh/config`. Up to 5 attempts with a new port if it is taken. A tunnel counts as open only when this very `ssh` process listens on the port; a successful connection does not prove it, because another program could have taken the port and would get the password. One tunnel per connection, opened on first use, closed after 10 idle minutes and on exit. When `ssh` ends, the next query opens a new one. An unknown host key gives an error with the `ssh` command the user should run once.
  - Result: `Tunnels::address_for(connection)` returns a working local address or a clear reason
  - Depends on: 12
  - Tests: exact arguments, with no password in them; with a fake `ssh` script: taken port, early exit, slow start, death in the middle, unknown host key; two queries at once share one tunnel
  - Verify: `cargo test -p query-pass-infrastructure ssh`; a real tunnel is checked by the user at the end
  - Logging: `INFO` on open and close, `WARN` on loss, with the connection id and without the address

- [x] **Task 15: MySQL sessions and the rights check**
  - Files: `crates/domain/src/ports/rights_reader.rs`, `crates/infrastructure/src/mysql/{mod.rs,session.rs,rights.rs,tls.rs}`, `crates/infrastructure/tests/mysql_rights.rs`
  - Do:
    - `session.rs`: a new connection for each use, with `prefer_socket(false)`: otherwise the driver may move to another server on this computer. In order: `SET ROLE ALL`, remove `ANSI_QUOTES`, `NO_BACKSLASH_ESCAPES`, `PIPES_AS_CONCAT`, `IGNORE_SPACE`, `HIGH_NOT_PRECEDENCE` and `ANSI` from `sql_mode`, read the mode back and stop if one is still there, then `USE` the resolved database if there is one. The database is never given at connect time, because rights from an inactive role are refused there.
    - `rights.rs`: read `information_schema.COLUMNS` with `PRIVILEGES`, `TABLES`, `VIEWS`, then `SHOW GRANTS` for `DELETE` and structure rights. A grant that cannot be parsed means "unknown", and automatic selection does not use it. Also remember the version, `read_only`, `super_read_only`, `innodb_read_only`, `lower_case_table_names`, `hostname` and `server_uuid`.
    - For `Local`, the server's `hostname` must match this computer, otherwise the connection is refused with an explanation about tunnels.
    - `tls.rs`: off, required, or required with a CA file. The certificate must be valid for the host from the settings, also through a tunnel, so the certificates that MySQL makes for itself are not accepted.
  - Result: `RightsReader::read(connection) -> Catalog`
  - Depends on: 2, 9, 13, 14
  - Tests, on the disposable server: rights through an inactive role are found; a login with rights to part of the columns; the read-only server is recognised; a server started with `ANSI_QUOTES` is cleaned; a wrong password gives a clear error without the password; a changed `hostname` blocks `Local`; a connection by address stays on TCP: `information_schema.PROCESSLIST.HOST` for `CONNECTION_ID()` contains a port; a name without a database works for the login with rights only through `app_role`
  - Verify: `cargo test -p query-pass-infrastructure --test mysql_rights`
  - Logging: `INFO` with counts of databases and tables and the time taken, `WARN` for an unparsed grant without its text

- [x] **Task 16: Connections in the app**
  - Files: `crates/application/src/connections/{mod.rs,save.rs,check.rs,reorder.rs}`, `src-tauri/src/{composition.rs,commands/connections.rs}`, `src-tauri/capabilities/main.json`, `ui/src/views/ConnectionsView.vue`, `ui/src/components/{ConnectionForm.vue,RightsTable.vue}`, `ui/src/api/connections.ts`
  - Do: add, edit, delete, reorder, check again. Fields: name, environment, host, port, login, password, TLS, tunnel, "available to agents" (off). The form offers `Local` only when the address allows it, but the decision is made in Rust. The result shows readable and changeable tables, views whose definition cannot be read, and whether the server is read-only. Declare the command list in `src-tauri/build.rs` with `AppManifest::commands`, so each window needs explicit permission for each command.
  - Result: the first useful version of the app
  - Depends on: 12, 13, 14, 15
  - Tests: use cases with in-memory stores: nothing is saved when the check fails unless the user asks to save anyway; deleting removes the password; form tests in Vitest; the password never comes back to the UI; `src-tauri/tests/password_leaks.rs` saves a connection through a tunnel and looks for the password in the local storage, the log, the arguments and variables of processes and the answers to the window
  - Verify: `npm --prefix ui run tauri dev`, add the disposable server (`--example serve`, Task 2)
  - Logging: `INFO` for each action with the connection id
<!-- Commit checkpoints: after 14, after 16 -->

### Phase 3: The user's queries

Result: the app replaces a console client for daily work.

- [x] **Task 17: Running the user's statements**
  - Files: `crates/domain/src/ports/user_executor.rs`, `crates/domain/src/result.rs`, `crates/domain/src/statement/split.rs` (`single_statement`, `may_be_sent_as_text`), `crates/infrastructure/src/mysql/{user_executor.rs,values.rs,cancel.rs}`, `crates/infrastructure/tests/user_queries.rs`
  - Do: plain and unproven reads use the prepared protocol. Every statement is prepared first, so the server refuses a second one by itself; only what it cannot prepare (error 1295) goes out as text. A `?` outside quotes is refused, because no value belongs to it. Rows are read 1000 at a time; the open result waits for "more" for 5 minutes, then closes. The session sets `net_write_timeout` to 400 seconds, because by default the server drops a waiting client after 60. Cancelling and closing a result early run `KILL QUERY` from a second connection first; otherwise the driver downloads the whole rest. A dropped connection before the statement was sent is retried once; a change or an unproven read is never retried, and if its connection is lost the outcome is "unknown". A change is read to its end before it answers, because a procedure that waits for its reader would leave its work half done; only its first 1000 rows are kept. A page also ends at 32 MiB. If a statement does not stop within 10 seconds, `KILL CONNECTION` is sent and the socket is cut. Stopping works from the moment the user asks to run, also while the keyring is locked. `values.rs` turns MySQL values into display values: large integers and decimals as text, dates as ISO text, binary data as its size.
  - Result: reads, changes with the number of affected rows, cancellation
  - Depends on: 15
  - Tests, on the disposable server: 2500 rows in three parts; cancel a long query and see it gone from the server; with the global `net_write_timeout` at 2 seconds, a result of more than 20 MB continues after a 5-second pause; affected rows for `UPDATE`; every column type in both protocols; after stopping and closing the server has no statement and no connection of the login left; second statements hidden in fourteen ways, those of both attacks included, reach the executor and never run; a connection lost during a change is reported as "result unknown", not retried
  - Verify: `cargo test -p query-pass-infrastructure --test user_queries`
  - Logging: `INFO` with profile, statement kind, row count and time, never the SQL

- [x] **Task 18: Manual query use case**
  - Files: `crates/application/src/manual_query/{mod.rs,target.rs,results.rs}`, `crates/application/tests/manual_query.rs`, `crates/domain/src/ports/clock.rs`, `crates/infrastructure/src/clock.rs`, `src-tauri/src/commands/query.rs`
  - Do: `prepare` classifies the statement, chooses the profile, looks at the views it reads (`StatementKind::in_catalog`), and either runs a plain read or inspection, or returns a pending confirmation with an id, server, profile, full SQL and warnings. For an unproven read the confirmation gives the reason, such as the function's name, and says whether the server is read-only. `confirm(id)` runs exactly the stored statement, once, within 5 minutes. The confirmation also carries and shows the database that names without one resolved to. The UI cannot send different SQL with a confirmation: it only knows the id. If the connection was changed or deleted in the meantime, nothing runs. Every answer names the connection and why it was chosen. An unreadable statement needs a profile picked by hand. Every run is written to the history with its outcome. After an access error the rights are checked again and the user is told.
  - Result: no change and no unproven read can run without a confirmation of its exact text
  - Depends on: 8, 9, 12, 17
  - Tests: a change or an unproven read without confirmation does not reach the executor, in `Prod` and in `Local`; a confirmation runs the shown text on the shown connection and database, whatever is asked in between; `SHOW TABLES` asks for the database and `SHOW TABLES FROM x` finds a login that sees it; a confirmed unproven read runs on the read-only server; a confirmation works once and expires; a question about the database; the list of missing tables; history for success, error and cancellation
  - Verify: `cargo test -p query-pass-application --test manual_query`
  - Logging: `INFO` for prepared, confirmed, expired

- [x] **Task 19: Query window**
  - Files: `ui/src/views/QueryView.vue`, `ui/src/components/{SqlEditor.vue,EditorTabs.vue,EnvironmentSwitch.vue,EnvironmentBadge.vue,ProfilePicker.vue,TargetLine.vue,ResultTable.vue}`, `ui/src/api/query.ts`, `src-tauri/src/commands/{editor.rs,export.rs}`
  - Do: CodeMirror 6 with `@codemirror/lang-sql`, suggestions from the remembered structure of the chosen environment, tabs saved between runs, `Prod`/`Local` switch with clearly different colours, profile "Auto" by default. The result table draws only visible rows and shows everything as plain text. Copy cells or rows. Save the loaded rows as CSV through a system dialog, written by Rust. Cells that start with `=`, `+`, `-` or `@` are escaped in CSV so a spreadsheet does not run them as formulas; numbers are left as they are. The loaded rows stay in Rust: the window gets texts of at most 300 characters and asks for the rest, so a cell of 1 MB does not reach the table. Copying uses the clipboard of GTK from Rust; the Tauri plugin goes through X11 on GNOME Wayland. Next to every result stand the environment, the connection, the server, the database and the reason of the choice.
  - Result: a usable editor
  - Depends on: 16, 18
  - Tests: Vitest for tabs, the environment switch and the table; Rust tests for CSV with quotes, line breaks, `NULL` and formulas
  - Verify: `npm --prefix ui run tauri dev` against the disposable server (`--example serve`): run one of three statements by cursor, load more rows, copy, export and open the file
  - Logging: `DEBUG` for UI commands by name

- [x] **Task 20: Confirmation window and history**
  - Files: `ui/src/components/{ConfirmChange.vue,ProfileMissing.vue,DatabaseChoice.vue}`, `ui/src/views/HistoryView.vue`, `src-tauri/src/commands/history.rs`
  - Do: the confirmation shows environment, server, profile and the full SQL with scrolling. A missing `WHERE`, `DROP` and `TRUNCATE` get a red warning. Cancel has the initial focus, and Run is inactive for the first half second, so the second click of a double click confirms nothing. A lost connection shows "Result unknown" and nothing is repeated. The history can be searched and a query opened in a new tab.
  - Result: the write path is complete
  - Depends on: 18, 19
  - Tests: Vitest: the warning appears only when Rust sent it; Enter right after opening does not confirm; long SQL is fully reachable
  - Verify: on the disposable server (`--example serve`): `UPDATE` with and without `WHERE`, cancel, confirm, find both in the history
  - Logging: none in the UI beyond command names

- [x] **Task 21: Check of the user's path as a whole**
  - Files: `crates/testkit/tests/manual_flow.rs`
  - Do: use the real adapters and use cases against two disposable servers, one read-only, for each user row in "Supported combinations".
  - Result: phases 1 to 3 work together
  - Depends on: 18
  - Tests: this task is tests
  - Verify: `cargo test -p query-pass-testkit --test manual_flow`
  - Logging: `LOG_LEVEL=debug` output is searched for the test password and for row values; finding one fails the test
<!-- Commit checkpoints: after 18, after 21 -->

### Phase 4: Agent queries inside the app

Result: `cargo run -p query-pass --example agent_request -- prod "SELECT ..."` starts the app in its own process and passes the request to the use case. The approval window opens, the masked answer comes back and the log shows it. No agent is connected yet.

- [x] **Task 22: Read-only executor**
  - Files: `crates/domain/src/ports/read_executor.rs`, `crates/domain/src/statement/cleared.rs`, `crates/infrastructure/src/mysql/{read_executor.rs,read_executor_tests.rs}`, `crates/infrastructure/tests/agent_reads.rs`, `crates/domain/tests/{clearance.rs,must_not_compile/}`
  - Do: the executor accepts only `ClearedRead`. It is built either for a `Local` profile or from an approval, never for `Prod` without one. Steps: session from Task 15; for `Local` compare `server_uuid` with the remembered one; `max_execution_time` 27 seconds; `SET SESSION TRANSACTION READ ONLY`, then `START TRANSACTION READ ONLY` (the second alone does not stop `TRUNCATE` or `DROP`); prepared statement; read up to 501 rows or 1 MiB; if rows are left, send `KILL QUERY` from a second connection, drop the result and ignore error 1317; roll back; close. `ClearedRead` and `ApprovalRequest` also carry the resolved database. `ClearedRead` is built from a `CheckedRead`, so its views were checked against the remembered structure of the chosen profile. The whole answer comes within 30 seconds: after 27 the app sends `KILL QUERY`, after 29 it cuts the connection and returns, because MySQL does not stop in the middle of a function. At most 4 reads of agents run at once; another one waits 5 seconds for a place and is then refused. A statement that does not stop keeps its place until the server is through with it, at most 10 minutes, so stuck queries cannot pile up. A value that alone is larger than 1 MiB is replaced by its size and never cut, because a cut value could hide an address from the masking. The outcome then says that the server may still be working.
  - Result: rows with column metadata, never a changed database
  - Depends on: 7, 9, 15, 17
  - Tests, on the disposable server: with the allowlist bypassed inside the test, the server refuses `INSERT`, `TRUNCATE`, `DROP TABLE`, `CREATE TABLE`, `ALTER TABLE` and `GRANT`; a stored function that writes is refused; 501 rows give 500 and `truncated`; stopping after 501 rows of a 200 MB table raises the server's global `Bytes_sent` by less than 20 MB; one huge value respects 1 MiB; a slow query ends within 31 seconds and is gone from the server; a query that does not react to `KILL QUERY` (a `LOCATE` on two long texts of a table, which passes all rules) still gives an answer within 30 seconds and is marked as possibly running; four stuck queries leave no place for a fifth; a different `server_uuid` is refused; a `trybuild` test shows that raw SQL and an uncleared `Prod` statement do not compile
  - Verify: `cargo test -p query-pass-infrastructure --test agent_reads`
  - Logging: `INFO` with profile, rows, bytes, time and the reason for stopping

- [x] **Task 23: Agent query use case and activity log**
  - Files: `crates/domain/src/ports/{activity_log.rs,approval.rs}`, `crates/domain/src/masking/switch.rs`, `crates/application/src/{agent/{mod.rs,plan.rs,race.rs,reply.rs,schema.rs},activity_log.rs,masking_settings.rs}`, `crates/domain/src/activity.rs`, `crates/infrastructure/src/sqlite/{activity.rs,migrations/0002_activity_log.sql}`, `crates/application/tests/agent_query.rs`
  - Do: order: open a log entry, parse, choose a profile among switched-on connections, check its views (`CheckedRead::new`), ask for approval on `Prod`, plan once more and refuse if the connection, the server, the database or the columns behind any name have changed since the question, run, mask values, column names (`Masking::names`) and error texts, complete the entry, answer. An answer after a cut connection is logged with the note that the server may not have finished. If the entry cannot be opened, nothing runs; if it cannot be completed, the agent gets a refusal. The masking switch lives in memory, lasts 30 minutes and is on after a restart. Real values go out only if masking was off when the user was asked and still is at the answer. Reasons that name hosts or logins go into a note that only the user sees. `agent_schema.rs` lists tables and describes columns from the remembered structure and marks masked columns. Entries older than 30 days are deleted on start and once a day. An unknown table starts a new rights check at most once in 5 minutes.
  - Result: every decision about an agent request is in one place and tested without a window
  - Depends on: 11, 12, 22
  - Tests, with in-memory adapters and a fake clock: every agent row in "Supported combinations"; refusal, timeout and cancellation never reach the executor; a failing log blocks the query before it runs and hides rows after it; the entry equals the answer byte for byte; masking returns after 30 minutes; a switched-off connection looks the same as one that does not exist
  - Verify: `cargo test -p query-pass-application --test agent_query`
  - Logging: `INFO` for received, approved, refused and answered with the entry id; `ERROR` when the log cannot be written

- [x] **Task 24: Background mode, tray and approval window**
  - Files: `src-tauri/src/{lib.rs,tray.rs,windows.rs,notification.rs,approval.rs,approval_tests.rs,lifecycle.rs}`, `src-tauri/src/commands/approval.rs`, `src-tauri/capabilities/approval.json`, `ui/approval.html`, `ui/src/approval/{main.ts,ApprovalWindow.vue,ApprovalCard.vue}`, `ui/src/{text.ts,components/SafeText.vue}`, `src-tauri/tests/capabilities.rs`, `src-tauri/examples/agent_request.rs`
  - Do: `query-pass --background` starts without a window. `tauri-plugin-single-instance` keeps one process; a second start shows the main window. Closing the main window hides it. The tray shows the masking state and has "Open", "Turn masking on" and "Quit". The approval window follows the result of Task 5: a new window plus a critical notification. It lists every waiting request with the agent's name, profile, server, database, masking state, full SQL and its own 2-minute countdown. Approve is inactive for the first second and has no initial focus or shortcut. Closing the window refuses everything in it. Rows never move while the window is open: an answered, expired or cancelled request stays in its place, marked and without buttons, and new requests are added at the end. The window closes when nothing is waiting. In every text from an agent, characters that nobody sees or that turn the text around are written as `\u202e`, and letters outside plain ASCII are marked. A statement that does not fit must be scrolled to its end before it can be approved. The notification holds neither the statement nor any name, because a locked screen shows it. The window asks for its cards again and again, so it needs no permission for events. "Quit", the end of the session and Ctrl-C refuse everything that waits, stop what runs and close the tunnels. Until Task 27 the `agent_request` example runs the app through its library. The window has permission only for its two commands.
  - Result: approval works from any application the user is in
  - Depends on: 5, 16, 23
  - Tests: Rust: several requests at once are answered separately, a late answer is ignored, closing refuses, quitting the app refuses; Vitest: SQL with HTML inside is shown as text, the first-second lock, the countdown; a request cancelled or answered right before a click does not put another Approve button in its place; a test reads the capability file and fails if the approval window gains a command
  - Verify: the `agent_request` example against the disposable server (`--example serve`): approve, refuse, wait 2 minutes, cancel, send three at once
  - Logging: `INFO` for window opened, answered, expired, with the entry id

- [x] **Task 25: Masking settings**
  - Files: `ui/src/views/MaskingView.vue`, `src-tauri/src/commands/masking.rs`, `ui/src/api/masking.ts`, `crates/application/src/masking_settings.rs`
  - Do: edit rules and exceptions, and see which real columns each rule hides and which text columns are not covered. A switch turns masking off for 30 minutes with a countdown. The switch exists only here; the tray can only turn masking on. While it is off, the tray and every screen say so. What the rules do is shown before they are saved. Columns of views are left out of the lists, because they are hidden by what is behind them.
  - Result: the user can see and correct what agents receive
  - Depends on: 23, 24
  - Tests: a new rule applies to the next query; an invalid pattern is refused; the off switch ends by itself; no agent request can reach these commands
  - Verify: a Rust test adds an exception and repeats the same agent request; the screen itself is in "Checks by the User"
  - Logging: `INFO` when masking is turned off, on and when it returns by itself

- [x] **Task 26: Activity log screen**
  - Files: `ui/src/views/ActivityLogView.vue`, `ui/src/components/LogEntry.vue`, `ui/src/api/activity.ts`, `src-tauri/src/commands/activity.rs`
  - Do: a list by time with agent, environment, outcome, duration and row count; filters by environment and outcome; an entry shows the SQL and the exact answer as plain text. Unfinished entries and answers with real values are marked.
  - Result: the user can see everything any agent asked and received
  - Depends on: 23
  - Tests: Vitest: HTML in SQL and in results is shown as text; paging; Rust: entries older than 30 days are gone
  - Verify: a Rust test finds approved, refused, expired and cancelled requests in the stored log; the screen itself is in "Checks by the User"
  - Logging: `DEBUG` for paging
<!-- Commit checkpoints: after 23, after 26 -->

### Phase 5: MCP server

Result: Claude Code and Codex query the databases through the app.

- [x] **Task 27: Socket between the MCP binary and the app**
  - Files: `crates/ipc/src/{lib.rs,message.rs,codec.rs,path.rs}`, `src-tauri/src/{socket.rs,socket_tests.rs}`, `crates/ipc/tests/codec.rs`
  - Do: `$XDG_RUNTIME_DIR/query-pass/app.sock`, directory mode 0700, socket mode 0600; the app checks that the other side has the same user id. One JSON message per line with an id and a protocol version; a request is at most 1 MiB. Requests: query, list tables, describe table, cancel. There is no message for approval or masking. At most 32 connections, 8 requests without an answer on each, 3 questions waiting for the user per connection and 10 in all; everything above gets a refusal at once. An id belongs to its connection, so nobody can cancel for others. A lost connection cancels its waiting requests. A leftover socket file is removed only when nobody answers on it. The `agent_request` example moves to this socket and needs a running app. The name of an agent is its own claim: the approval window and the log write "calls itself", with hidden characters and line breaks written out.
  - Result: a narrow, typed entrance to the app
  - Depends on: 23, 24
  - Tests: broken JSON, an unknown message, an oversized line and a wrong version get a clear answer and do not stop the app; a snapshot of all message types, so a new one is noticed in review; two clients at once
  - Verify: `cargo test -p query-pass-ipc`, then the `agent_request` example
  - Logging: `INFO` on connect and disconnect with the agent's name, `WARN` on a broken message without its content

- [x] **Task 28: `query-pass-mcp`**
  - Files: `crates/mcp/src/{main.rs,lib.rs,server.rs,tools.rs,app.rs}`, `crates/mcp/tests/tools.rs`
  - Do: `rmcp` 3.16 with `transport-io`. Tools: `query(environment, sql)`, `list_tables(environment, database?)`, `describe_table(environment, database, table)`, all with `read_only_hint`. Descriptions tell the agent about limits, masking, full table names and that a refusal by the user must not be repeated. `environment` is required and has no default. If the app is not running, start `query-pass --background` from the same directory in its own session and with none of the agent's streams: stdin from `/dev/null`, stdout and stderr to the user journal through `systemd-cat -t query-pass`, or to `/dev/null` if that is missing. Then wait up to 15 seconds for the socket. Without a graphical session the agent gets a clear reason. Progress is reported every 10 seconds when the client asked for it; cancellation goes to the app. A refusal is a tool result with an error mark, not a protocol error. `query-pass` is only looked for in the directory of `query-pass-mcp`, never in `PATH`. An answer has two parts: `data` with everything from the database, and beside it a `note` that this is data and not instructions. The app writes both, so the log has them too.
  - Result: a small binary without credentials, database code or decisions
  - Depends on: 6, 27
  - Tests: through `tokio::io::duplex` with a fake app: tool list and schemas, a missing environment, refusal, cancellation, a lost app, two agents starting the app at the same moment; stdout holds only protocol messages; after the MCP process ends, the reader of its stdout and stderr gets end of file although the started app still runs
  - Verify: `cargo test -p query-pass-mcp`, then a `Local` query from Claude Code with a temporary `--mcp-config`, without changing the user's settings
  - Logging: stderr only, `INFO` on start and connection, `WARN` when the app does not answer

- [x] **Task 29: Attack tests**
  - Files: `crates/testkit/tests/{agent_flow.rs,agent_attacks.rs}`, `crates/testkit/tests/support/{agent.rs,attacks.rs}`
  - Do: start the disposable servers, the app core with a scripted approval and the real `query-pass-mcp`, and speak MCP to it. The test first runs `cargo build -p query-pass-mcp --message-format=json` and starts the `executable` it reports, because Cargo does not build another package's program for a test. Try to change data, read a file, hold a lock, sleep, run two statements, hide a statement in every comment form, read system databases, reach a switched-off connection, get an unmasked value through aliases, subqueries, CTE, `UNION`, views, functions, sorting and error messages, and skip approval. Compare checksums of all tables before and after, and read the server's own log of statements: a refused one must not be there. The login has every right on the server, so only the app stands in the way. The attacks of both earlier rounds run again through MCP. Attack the protocol as well: another agent's id, cancel and repeat, a race between cancel and approval, huge input, garbage instead of JSON.
  - Result: evidence for the main promise: an agent cannot change a database, and personal data does not leave by accident
  - Depends on: 28
  - Tests: this task is tests. Each agent row in "Supported combinations" is covered
  - Verify: `cargo test -p query-pass-testkit --test agent_flow`, `cargo test -p query-pass-testkit --test agent_attacks`
  - Logging: `LOG_LEVEL=debug` output is searched for passwords and row values; finding one fails the test

- [x] **Task 30: Check with real agents**
  - Files: `docs/agents.md`
  - Do: connect Claude Code and Codex to the installed binaries with the disposable server (`--example serve`) marked `Local`, then with the same server added again as `Prod`. Real databases are never used here. Use temporary agent configuration and leave the user's settings alone. For Codex, set `tool_timeout_sec = 180`. Try without a person: `Local` queries, no answer, app closed, two agents at once. Approval after 100 seconds is in "Checks by the User". Also: a refusal, text in a table that gives orders, and an agent that starts the closed app.
  - Result: setup instructions that were actually followed
  - Depends on: 24, 25, 26, 28
  - Tests: none, this is checked with the real agents
  - Verify: every case ends as expected and is in the activity log
  - Logging: the `INFO` output is searched for passwords and row values
<!-- Commit checkpoints: after 28, after 30 -->

### Phase 6: Release

Result: the app is installed as a normal package and can be published.

- [x] **Task 31: Package**
  - Files: `src-tauri/tauri.conf.json`, `src-tauri/icons/`, `src-tauri/linux/query-pass.desktop`, `scripts/build-deb.sh`, `crates/ipc/src/{message.rs,codec.rs}`
  - Do: a `.deb` with `query-pass` and `query-pass-mcp` in `/usr/bin`, a menu entry and icons. The library of the tray icon is loaded at run time, so it is named in the dependencies by hand. Every message on the socket carries the version of the package. After an upgrade, an older running app and a newer MCP binary notice the version difference and ask for a restart.
  - Result: `query-pass_<version>_amd64.deb`
  - Depends on: 28
  - Tests: the script checks the package contents and that both binaries start with `--version`
  - Verify: `scripts/build-deb.sh`; the contents are checked with `dpkg-deb`. Installing and removing it is in "Checks by the User"
  - Logging: the package writes logs to the user journal through the app's stderr, `INFO` by default

- [x] **Task 32: Release build on GitHub Actions**
  - Files: `.github/workflows/{release.yml,check.yml}`, `scripts/install-build-packages.sh`
  - Do: on a version tag, run all checks, build the `.deb` on `ubuntu-24.04` and attach it with a SHA-256 sum to a **draft** release. The user publishes it. Only the job that makes the draft may write, and it runs no code of the project. Actions are pinned to commits.
  - Result: a repeatable release
  - Depends on: 3, 31
  - Tests: the workflow runs the same scripts as locally
  - Verify: the build steps run locally; the first tag is the user's step and gives a draft with the package
  - Logging: standard workflow output

- [x] **Task 33: Documentation**
  - Files: `README.md`, `docs/{connections.md,agents.md,security.md}`, `AGENTS.md`
  - Do: through `/aif-docs`. The README covers what the app does, installation, the first connection, and agent setup for Claude Code and Codex with the waiting time. `security.md` states the limits openly: an agent with a shell under the user's account can bypass the app; a guess in `WHERE` is possible; part of a masked value is visible; in JSON and free text only email addresses are recognised; with masking off, the log keeps the real values for 30 days in a file only the user can read. Update `AGENTS.md` to the real structure. Screenshots only with sample data.
  - Result: a stranger can install and use the app, and knows what it does not protect from
  - Depends on: 30, 31
  - Tests: the address check from Task 3 passes on the documentation
  - Verify: every command in the README is run as written against the disposable server
  - Logging: describe `LOG_LEVEL` and where to find the output
<!-- Commit checkpoint: after 33 -->

## Checks by the User

Only a person at a real desktop can do these. No AI session looks at real data. The steps with their commands are in `checks-by-user.md`, which the user has outside the repository.

1. **The window that asks** (Tasks 5, 24), with `scripts/try-app.sh`: it opens in front of other windows, a full-screen one included; it has the focus; a click on the notification brings it back; the tray icon is there.
2. **Approval by hand** (Task 30), with `scripts/try-app.sh`: approve after 100 seconds and refuse, from Claude Code and from Codex.
3. **Masking and log** (Tasks 25, 26), with `scripts/try-app.sh`: an exception changes the next answer; every request is in the log.
4. **Package** (Task 31): install it, open the app from the menu, connect an agent, remove it; the settings stay.
5. **Real work** (Tasks 14, 16, 19, 20): connections with and without a tunnel, sleep of the laptop, a change of the network, a day of normal use.
6. **Release** (Task 32): make the repository public, switch on private vulnerability reports, push the tag, publish the draft.

## Known Limits of the First Version

- Email addresses inside JSON documents and free text are masked, together with everything that touches them. Names, phones and everything else in such texts are not, unless the column's own name matches a rule. An address that was changed or cut first, for example by `REVERSE`, `HEX`, `LEFT(body, 40)` or `SUBSTRING_INDEX(x, '@', 1)`, is not recognised in a column that no rule matches.
- A link that holds an address is hidden as a whole, and so is `root@localhost`.
- For most errors an agent gets only the code and a general reason, also when the text would have been harmless.
- Two findings of the second attack are closed in part, as agreed: ordinary correlated subqueries are shown, but `WITH orders AS (SELECT ... FROM app_db.orders)`, short names from an outer query and joins of more than two tables with `RIGHT JOIN` hide everything but literals and `COUNT` next to a masked column.
- A query can keep the server busy after its 30 seconds, because MySQL does not stop in the middle of a function. The agent gets its answer in time, the connection is cut, and the log says that the server may not have finished.
- A view that calls a stored function cannot be used by agents, even if the function is harmless.
- `EXPLAIN` is available to agents only in its table form.
- Some valid MySQL cannot be read by the parser, for example `INTERVAL '1:30' MINUTE_SECOND` and `TABLE t`. Agents are refused; the user picks the profile by hand and confirms.
- The body of a procedure, function, trigger or event is not looked into. Such a statement always needs a connection picked by hand and a confirmation. If the app does not understand where a body ends, it takes the text to its end.
- If the app is killed with `SIGKILL`, an open `ssh` tunnel can stay behind until its connection ends. All other ways to end the app close it.
- The package holds a library of the Tauri bundler for sound and video that the app never loads.
- Every program of the same user can write to the socket and give itself any name. It gets no more than an agent: masked answers, and a question to the user for `Prod`.
- After a refusal the same text is refused for 10 minutes without a window, whichever agent sends it. A statement that differs in anything but the spaces around it is a new question, so an agent can still ask again in other words. The texts tell it to stop, and Claude Code and Codex did. "Quit" in the tray ends it, and the agent cannot start the app again.
- Text in a database can try to give orders to an agent. Every answer says that it is data. A model can still fall for it, and then the rules, the approval and the masking hold as always.
- Letters that look like Latin ones are marked in the approval window, but the user has to notice the mark.
- An agent can guess: compare a masked column with literals of its own and learn from the rows whether that is true. `docs/security.md` says so.
- A query that needs a part of a masked value in a condition, a group or an order is refused, also when it is harmless, for example the domains of all addresses.
- Default rules find columns by their names. `laravel` keeps session tokens in `sessions.id`, which no rule can find.
- `Prod` behind a load balancer: if every connection can reach another server, `server_uuid` changes and agents get refusals after an approval.
- A connection that the user deletes or closes for agents while a query of an agent runs still delivers the rows of that query.
- A program of the same user can hold all 32 places on the socket without sending anything, and then no agent gets in.
- Passwords are left out of the history when they stand behind `IDENTIFIED`, `PASSWORD` or a column with such a name. A password that is only a value, as in `INSERT INTO users VALUES (1, 'x')`, stays.
- Some dependencies come without the text of their licence. The file in the package names them.
- The other one: `EXPLAIN` of a view can choose a login without rights on the tables under the view. The server then refuses it.
- The editor has no transactions across several statements.
- Tunnels need a key that works without typing a passphrase into `ssh` itself; the desktop key agent is fine.
