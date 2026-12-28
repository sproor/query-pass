# query-pass

> Run SQL against several MySQL logins, and let AI agents read without letting them change anything.

query-pass is a desktop app for Linux. It is for people whose access to MySQL is split between logins, servers and SSH tunnels, and who want Claude Code or Codex to look at the data without changing it.

It works with MySQL 8. MySQL 5.7 and MariaDB are not supported.

- You write a query. The app finds the login that can run it.
- An agent asks for a query. You see it first and approve or refuse it. If you trust it with the task, let it read for an hour without questions.

![The query window with a result](docs/images/query.png)

![The window that asks about a query of an agent](docs/images/approval.png)

## Install

The package is built for Ubuntu 24.04 on a 64-bit PC. Download the `.deb` file from [Releases](https://github.com/sproor/query-pass/releases), then:

```bash
sudo apt install ./query-pass_0.2.0_amd64.deb
```

Open **query-pass** from the menu of applications.

## Add your first connection

1. Open **Connections** and press **Add connection**.
2. Fill in the host, the login and the password.
3. Choose **Prod**, or **Local** for a server on this computer.
4. Press **Check and save**. The app shows which tables the login can read and change.

Now open **Query**, write a statement and press `Ctrl+Enter`. Changes to data need a confirmation first.

## Connect Claude Code

Tick **Available to AI agents, for reading only** in the settings of a connection. Then:

```bash
claude mcp add --scope user query-pass -- /usr/bin/query-pass-mcp
```

Ask Claude something about your data. On `Prod` a window opens for every query until you allow an hour without questions. You have 2 minutes to answer. For Codex, see [Agents](docs/agents.md#codex).

## What agents get

- One `SELECT` or `EXPLAIN` at a time. Nothing that changes data.
- Columns whose names look like a name, an email, a phone, an address or a token are masked, for example `i***@***.com`. All others are shown, and only email addresses in them are hidden. Look through **Masking** in the app first.
- What an agent reads usually goes to the company that runs its model, and so do the names of your tables and columns.
- Only connections that you switched on for them. Never a password.
- Every request and every answer is in a log that you can read in the app.

This protects from accidents, not from a determined attacker. Read [Security](docs/security.md) before you rely on it.

## Try it with invented data

This needs the [tools for building](docs/connections.md#build-from-source), an installed MySQL 8 server among them. It opens the app with a disposable MySQL and invented data:

```bash
scripts/try-app.sh
```

## Documentation

| Guide | What is in it |
|-------|---------------|
| [Connections](docs/connections.md) | Tunnels, encryption, how a login is chosen, building from source |
| [Agents](docs/agents.md) | Claude Code and Codex, approval, limits, problems |
| [Security](docs/security.md) | What the app protects from, what it does not, where your data is |

## Help

Something does not work, or you have a question? [Open an issue](https://github.com/sproor/query-pass/issues/new/choose), with invented data only. For a way around the rules of the app, [report it privately](.github/SECURITY.md).

## License

[MIT](LICENSE). The package holds the licences of the software that it is built with, in
`/usr/share/doc/query-pass/THIRD-PARTY-LICENSES`.
