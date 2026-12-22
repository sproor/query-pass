[Back to README](../README.md) · [Agents →](agents.md)

# Connections

A connection is one login on one server. Add as many as you need. The app remembers what each of them can read and change, and picks one for every query.

## Settings

| Field | What to enter |
|-------|---------------|
| Name | Any name. You see it with every result |
| Host and Port | The server, as seen from the end of the tunnel if you use one |
| Login and Password | The MySQL user. The password goes to the keyring of your desktop |
| Environment | **Prod**, or **Local** for a server on this computer without a tunnel |
| Connect through an SSH tunnel | A host, or a name from `~/.ssh/config` |
| Encryption | **Off**, **Required**, or **Required** with your own certificate authority |
| Available to AI agents | Off by default. Agents do not see other connections |

**Check and save** connects once and reads the rights of the login, its roles included. Press **Check again** after somebody has changed rights or tables.

`Prod` and `Local` never mix. A query on `Prod` cannot end up on a `Local` server, or the other way round.

## SSH tunnels

The app uses the `ssh` program of your system with your keys, your agent and your `known_hosts`. It cannot answer questions of `ssh`, so connect once in a terminal first:

```bash
ssh user@gate.example.com
```

A tunnel works if this succeeds without a password, a passphrase or a question about the host key. A key in the agent of your desktop is fine.

## How a login is chosen

With **Auto** the app looks for a connection that can run the whole query:

1. Only connections of the chosen environment count.
2. The login must have the rights for every table in the query.
3. For a read, a read-only server comes first. Otherwise the first in your list wins. The arrows in **Connections** change the order.

The line above the result says which connection was used and why. If no login has all the rights, the app shows what each of them lacks. You can always pick a connection yourself.

## Changes need a confirmation

Before a statement changes data or structure, the app shows the server, the login and the full SQL. An `UPDATE` or `DELETE` without `WHERE` gets a red warning.

Every statement has its own connection and is committed at once. There are no transactions across several statements, so `BEGIN` and `SET` are refused.

## Messages of the app

The app writes to its standard error. Set `LOG_LEVEL` to `error`, `warn`, `info` or `debug`. The default is `info`.

```bash
LOG_LEVEL=debug query-pass
```

If an agent has started the app, look in the journal:

```bash
journalctl --user -t query-pass
```

Passwords and rows are never written there.

## Build from source

You need Rust through [rustup](https://rustup.rs), Node.js 24, an installed MySQL 8 server for the tests, and some packages. This installs them with `sudo`:

```bash
scripts/install-build-packages.sh
```

Build the package:

```bash
scripts/build-deb.sh
```

It prints where the `.deb` file is. The tests start a MySQL of their own and never touch the one on your computer:

```bash
cargo test --workspace
```

## See Also

- [Agents](agents.md): let Claude Code or Codex read through a connection
- [Security](security.md): where passwords and history are kept
