# Connect an AI agent

Agents reach your servers through `query-pass-mcp`, a small program next to `query-pass`. It holds no passwords. Every request goes to the app, and the app decides.

Checked with Claude Code 2.1.334 and Codex 0.179.0.

## Before you start

1. Open query-pass and add a connection.
2. Tick "Available to AI agents, for reading only" in its settings. Agents do not see other connections.

In the commands below, replace `/path/to` with the directory that holds both programs. They must stay together: `query-pass-mcp` looks for the app only in its own directory.

## Claude Code

```bash
claude mcp add --scope user query-pass -- /path/to/query-pass-mcp
```

Check it:

```bash
claude mcp list
```

## Codex

Add this to `~/.codex/config.toml`:

```toml
[mcp_servers.query-pass]
command = "/path/to/query-pass-mcp"
tool_timeout_sec = 180
env_vars = ["DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "XDG_DATA_HOME", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE"]
```

- `tool_timeout_sec` gives you the full 2 minutes to approve a query.
- `env_vars` lets the agent start the app when it is closed. Codex does not pass these variables on by itself. Without them everything works while query-pass is open.

## What an agent can do

| Tool | What it does | Needs your approval |
|------|--------------|---------------------|
| `list_tables` | Names of tables and views | No |
| `describe_table` | Names of columns, and which of them are masked | No |
| `query` on `local` | One `SELECT` or `EXPLAIN` on this computer | No |
| `query` on `prod` | One `SELECT` or `EXPLAIN` on a production server | Yes, every time |

An agent can never change data, approve a query or switch masking off.

If the app is closed, the first request starts it in the background, with an icon in the tray.

## When an agent asks

A small window shows the statement, the server and the tables, and says whether personal data is hidden.

- You have 2 minutes. No answer is a refusal.
- Closing the window refuses everything in it.
- The name of the agent is only what it calls itself. Look at the statement, not at the name.
- `\u202e` and similar signs on red stand for characters that you would not see. Letters on yellow are not plain Latin ones.

## Limits

- 500 rows, 1 MiB and 30 seconds for each query
- 4 queries of agents at the same time
- 3 questions from one agent waiting for you, 10 from all agents together

An agent that asks for more is refused at once.

## If something does not work

| What the agent says | What to do |
|---------------------|------------|
| "this agent does not know the graphical session" | Open query-pass yourself, or add `env_vars` for Codex |
| "its program is not in the directory of query-pass-mcp" | Keep both programs in one directory |
| "No Prod connection is available to agents" | Tick "Available to AI agents" in the settings of a connection |
| "No available connection knows these tables" | Press "Check again" on the connection |
| "have different versions" | Quit query-pass from the tray and restart the agent |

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
