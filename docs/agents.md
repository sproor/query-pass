[← Connections](connections.md) · [Back to README](../README.md) · [Security →](security.md)

# Agents

Agents reach your servers through `query-pass-mcp`, a small program next to `query-pass`. It holds no passwords. Every request goes to the app, and the app decides.

Checked with Claude Code 2.1.334 and Codex 0.179.0.

## Before you start

1. Open query-pass and add a connection.
2. Tick "Available to AI agents, for reading only" in its settings. Agents do not see other connections.
3. Open **Masking** and read the list **Text that no rule hides**. Agents get these columns as they are. Hide what is personal.

The package puts both programs into `/usr/bin`. If you built them yourself, use your own path below and keep them in one directory: `query-pass-mcp` looks for the app only next to itself.

## Claude Code

```bash
claude mcp add --scope user query-pass -- /usr/bin/query-pass-mcp
```

Check it:

```bash
claude mcp list
```

## Codex

Add this to `~/.codex/config.toml`:

```toml
[mcp_servers.query-pass]
command = "/usr/bin/query-pass-mcp"
tool_timeout_sec = 180
env_vars = ["DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "XDG_DATA_HOME", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE"]
```

- `tool_timeout_sec` gives you the full 2 minutes to approve a query.
- `env_vars` lets the agent start the app when it is closed. Codex does not pass these variables on by itself. Without them everything works while query-pass is open.

## What an agent can do

| Tool | What it does | Needs your approval |
|------|--------------|---------------------|
| `list_tables` | Names of tables and views | No |
| `describe_table` | Columns with their types and keys, and which of them are masked | No |
| `query` on `local` | One `SELECT` or `EXPLAIN` on this computer | No |
| `query` on `prod` | One `SELECT` or `EXPLAIN` on a production server | Yes, unless you have [allowed an hour without questions](#an-hour-without-questions) |

An agent can never change data, approve a query or switch masking off.

If the app is not running, the first request starts it in the background, with an icon in the tray. After **Quit** in the tray menu agents cannot start it: open query-pass yourself when you want them back.

## When an agent asks

A small window shows the statement, the server and the tables, and says whether personal data is hidden.

- You have 2 minutes. No answer is a refusal.
- Closing the window refuses everything in it.
- After a refusal the same statement is refused for 10 minutes without a window. If you refused by mistake, restart query-pass or let the agent write the query a little differently.
- The name of the agent is only what it calls itself. Look at the statement, not at the name.
- `\u202e` and similar signs on red stand for characters that you would not see. Letters on yellow are not plain Latin ones.

### An hour without questions

**Approve and don't ask for 1 hour** approves the query and everything else that the same agent asks on the same connection, also what waits in the window already.

It ends after an hour, or earlier:

- when you press **Ask me again** in the app, or **Ask me about every query again** in the tray menu
- when the agent ends its session or you quit query-pass
- when you save or delete the connection

It also ends when another server answers at the same address, and it never covers a query that you have refused in the last 10 minutes.

Only the question is gone. The agent still cannot change anything, the limits below stay, and every query is in the tab "Agents". Its answer has a note that you did not approve it yourself. A new session of the agent, another agent and another connection ask as before.

Masking is then all that keeps personal data from the agent. Look through **Text that no rule hides** in **Masking** first, and read [what masks do not stop](security.md#what-it-does-not-protect-from). If you switch masking off during the hour, the agent gets real values without a question.

## Limits

- 32 KB of SQL, 500 rows, 4096 columns, 1 MiB and 30 seconds for each query
- 2 queries of one agent at the same time, 4 of all agents together. One of the 4 places is kept for queries that you approve one by one
- 3 questions from one agent waiting for you, 10 from all agents together

What happens above a limit:

- a longer result is cut, and the agent is told so
- a query without a free place waits a few seconds and is then refused
- one question too many, or too much SQL, is refused at once

## If something does not work

| What the agent says | What to do |
|---------------------|------------|
| "this agent does not know the graphical session" | Open query-pass yourself, or add `env_vars` for Codex |
| "its program is not in the directory of query-pass-mcp" | Keep both programs in one directory |
| "No Prod connection is available to agents" | Tick "Available to AI agents" in the settings of a connection |
| "No available connection knows these tables" | Press "Check again" on the connection |
| "the user has closed query-pass" | Open query-pass. You ended it with **Quit** |
| "have changed on the server" | Nothing. The agent only has to ask again. If it stays so, press "Check again" on the connection |
| "have different versions" | After an update, quit query-pass from its tray icon and restart the agent |

To see what the app wrote when an agent started it:

```bash
journalctl --user -t query-pass
```

Every request and the exact answer are in the app, in the tab "Agents".

## Try it without a real server

```bash
scripts/try-app.sh
```

It opens the app with a disposable MySQL and invented data, and prints the commands to connect Claude Code and Codex to it.

## See Also

- [Security](security.md): what query-pass does not protect from
- [Connections](connections.md): environments and rights
