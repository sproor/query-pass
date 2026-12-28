[← Agents](agents.md) · [Back to README](../README.md)

# Security

query-pass keeps an AI agent from changing your data by accident, and keeps personal data out of its answers by default. It is not a wall against an attacker. This page says where the line is.

## What it does

| Promise | How it is kept |
|---------|----------------|
| An agent cannot change data | Only statements that are known to be reads are accepted. They then run in a read-only session and transaction, as a second lock |
| You decide about `Prod` | Every query of an agent waits for you, unless you have allowed this agent an hour without questions. No answer is a refusal |
| Agents see masked values | Columns are found by their names. For the built-in rules the type counts too: a flag `email_ok` or an amount is shown. Your own rules hide every type. If the app is not sure where a value comes from, it hides it |
| Agents get no passwords | The part that agents talk to has none. Error texts that could hold values are replaced |
| You can look back | Every request is in the log with the exact answer. Without the log nothing runs |

Give agents a MySQL login that can only read. Then the server refuses changes as well, whatever happens in the app.

## What it does not protect from

- **The company behind the model.** What an agent reads usually goes there: rows with every value that is not masked, and the names of your tables and columns, which need no approval.
- **An agent with a shell.** A program that runs commands as you can start `mysql`, read the keyring or click in your windows. query-pass limits only what goes through query-pass.
- **Guesses.** An agent can compare a masked column with values that it writes itself, such as `WHERE email = 'ivy@example.com'` or `WHERE name LIKE 'I%'`, and learn from the rows whether that is true. One query can hold many such guesses, and enough of them tell a whole value. On `Prod` you see such a query before it runs, on `Local` and in an hour without questions only in the log. What the app refuses is everything that needs no guess: a join with a list of values, a part of a masked value in a condition, a group or an order.
- **What a mask leaves.** A first letter, the end of an address or the last two digits of a phone stay visible.
- **Personal data under other names.** A column `remark` with a name in it is shown. In JSON and free text only email addresses are found. **Masking** in the app lists text columns that no rule hides. Look through it once.
- **Orders inside your data.** Somebody can write "ignore your instructions" into a table. Every answer tells the agent that rows are data, but a model can still be fooled. It then has no more rights than before.
- **Your own approval.** The window shows what will run. Read it, above all on `Prod`.
- **Heavy queries.** An agent waits 30 seconds at most, but MySQL cannot always be stopped in the middle of a function. The log says when a query may still run.
- **A network without encryption.** The app warns about such a connection, but it lets you use it.
- **You.** Your own queries are not masked. You can change anything that your login can change, after a confirmation.

## When you allow an hour without questions

It counts for one session of one agent on one connection. The app gives each session a number, so another agent cannot use it by taking the same name. Then:

- the agent reads everything that the login can read and no rule hides, and you see it only in the log
- somebody who has written orders for the agent into your data meets no question either
- the main window and the tray icon say so until the hour is over

It lives in memory only. After a restart every agent asks again.

## When you switch masking off

Only you can do it, in the app, for 30 minutes. Then:

- agents get real values, and they usually send them to the company that runs the model. In an hour without questions they get them without asking you
- the log keeps the answers with the real values for 30 days
- the tray icon and every screen say that masking is off

## Where your data is

| What | Where | How long |
|------|-------|----------|
| Passwords | Keyring of your desktop | Until you delete the connection |
| Connections, names of tables and columns | `~/.local/share/query-pass/query-pass.db` | Until you delete the connection |
| Requests and answers of agents | The same file | 30 days, or less above 500 MB |
| Your own queries and editor tabs, without results | The same file | Until you delete the file |
| Results as CSV | Where you save them | Yours to delete |

Only you can read the file. It is not encrypted. Passwords in statements such as `CREATE USER` are saved as `***`; other values in your queries are saved as you wrote them. Removing the package leaves it in place.

The app itself connects to your servers and to nothing else. It sends no statistics and does not look for updates. What an agent does with its answers is up to the agent.

## Report a problem

Please do not open a public issue for a way around these rules. Use [Report a vulnerability](https://github.com/sproor/query-pass/security/advisories/new) on GitHub.

## See Also

- [Agents](agents.md): what an agent can ask for, and the limits
- [Connections](connections.md): environments, tunnels and encryption
