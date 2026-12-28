[Back to README](../README.md) · [Agents →](agents.md)

# Connections

A connection is one login on one server. Add as many as you need. The app remembers what each of them can read and change, and picks one for every query.

## Settings

| Field | What to enter |
|-------|---------------|
| Name | Any name. You see it with every result |
| Host and Port | The server, as seen from the end of the tunnel if you use one |
| Login and Password | The MySQL user. The password goes to the keyring of your desktop |
| Environment | **Prod**, or **Local** for a server on this computer without a tunnel. A server in a container counts as another computer, so choose **Prod** |
| Connect through an SSH tunnel | A host, or a name from `~/.ssh/config` |
| Encryption | **Required** for a server on the network, **Off** through a tunnel or on this computer. See below |
| Available to AI agents | Off by default. Agents do not see other connections |

**Check and save** connects once and reads the rights of the login, its roles included. Press **Check again** after somebody has changed rights or tables.

`Prod` and `Local` never mix. A query on `Prod` cannot end up on a `Local` server, or the other way round.

## Encryption

Without encryption or a tunnel, everybody on the way to the server can read your password and data, or answer in its place. The app warns about such a connection.

**Required** checks that the certificate comes from a known authority and names the host. The certificate that MySQL makes for itself does neither. You have three ways:

- use an SSH tunnel
- give the server a certificate from a known authority
- give it one from your own authority, choose **Required** with your own certificate authority, and enter the path of its file. The certificate has to name the host here too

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

Reads run in a read-only session, so the server stops a view that would change something. The app asks first when it cannot tell: for an unknown function, or a table that it has not seen yet.

Every statement has its own connection and is committed at once. There are no transactions across several statements, so `BEGIN` and `SET` are refused.

## Messages of the app

The app writes to its standard error. Set `LOG_LEVEL` to `error`, `warn`, `info` or `debug`. The default is `info`.

```bash
LOG_LEVEL=debug query-pass
```

If an agent has started the app, or you have opened it from the menu, look in the journal:

```bash
journalctl --user -t query-pass -t query-pass.desktop
```

Passwords and rows are never written there.

## Build from source

You need Rust through [rustup](https://rustup.rs), Node.js 24, and an installed MySQL 8 server for the tests and for `scripts/try-app.sh`, for example `sudo apt install mysql-server`. This script installs only the other packages, with `sudo`:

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
