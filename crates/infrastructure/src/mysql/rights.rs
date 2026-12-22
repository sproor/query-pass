use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use mysql_async::{Conn, Value};
use query_pass_domain::{
    ports::{ConnectError, RightsReader, Standing, Tunnels},
    profile::{Connection, Secret},
    schema::{Catalog, Column, Database, ServerInfo, Table, TableNames, View},
    statement::{Right, Shape, TableShape},
};
use tokio::time::{error::Elapsed, timeout};

use super::{
    MySql,
    grants::Grants,
    session::{Session, query, query_with, without_panic},
};

/// A server with thousands of tables needs a while, a lost network answers never.
const READ_LIMIT: Duration = Duration::from_secs(60);
/// A few tables only.
const COMPARE_LIMIT: Duration = Duration::from_secs(10);
/// Every login sees the same there, so nothing about it is remembered.
const EVERYBODY: &str = "'information_schema'";

impl<T: Tunnels + Sync> RightsReader for MySql<T> {
    async fn read_rights(
        &self,
        connection: &Connection,
        password: &Secret,
    ) -> Result<Catalog, ConnectError> {
        let started = Instant::now();
        let mut session = self.open(connection, password, None).await?;
        let reading = without_panic(read(&mut session.conn));
        let (catalog, unknown_grants) =
            finished(timeout(READ_LIMIT, reading).await, session).await?;

        let id = connection.id();
        if unknown_grants > 0 {
            tracing::warn!(connection = %id, unknown_grants, "some grants were not understood");
        }
        tracing::info!(
            connection = %id,
            databases = catalog.databases.len(),
            tables = catalog.databases.iter().map(|d| d.tables.len()).sum::<usize>(),
            took = ?started.elapsed(),
            "rights read"
        );
        Ok(catalog)
    }

    async fn compare(
        &self,
        connection: &Connection,
        password: &Secret,
        known: &Shape,
    ) -> Result<Standing, ConnectError> {
        let mut session = self.open(connection, password, None).await?;
        let comparing = without_panic(compare(&mut session.conn, known));
        let standing = finished(timeout(COMPARE_LIMIT, comparing).await, session).await?;
        tracing::debug!(connection = %connection.id(), ?standing, "structure compared");
        Ok(standing)
    }
}

/// Closes the session. A broken one is cut: its server could send rows without an end.
async fn finished<T>(
    result: Result<Result<T, ConnectError>, Elapsed>,
    session: Session,
) -> Result<T, ConnectError> {
    let result = result.unwrap_or(Err(ConnectError::TooSlow));
    if result.is_ok() {
        session.close().await;
    } else {
        session.cut();
    }
    result
}

type TableKey = (String, String);

async fn read(conn: &mut Conn) -> Result<(Catalog, usize), ConnectError> {
    let (server, lower_case, read_only) = read_server(conn).await?;
    let lines: Vec<String> = query(conn, "SHOW GRANTS").await?;
    let grants = Grants::parse(lines.iter().map(String::as_str));
    let mut columns = read_columns(conn, None).await?;
    let mut views = read_views(conn, None).await?;

    let names: Vec<String> = query(
        conn,
        &format!(
            "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA \
             WHERE SCHEMA_NAME <> {EVERYBODY} ORDER BY SCHEMA_NAME"
        ),
    )
    .await?;
    let mut databases: Vec<_> = names
        .into_iter()
        .map(|name| Database {
            rights: grants.in_database(&name),
            name,
            tables: Vec::new(),
        })
        .collect();

    let tables: Vec<TableKey> = query(
        conn,
        &format!(
            "SELECT TABLE_SCHEMA, TABLE_NAME FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA <> {EVERYBODY} ORDER BY TABLE_SCHEMA, TABLE_NAME"
        ),
    )
    .await?;
    for key in tables {
        let Some(database) = databases.iter_mut().find(|known| known.name == key.0) else {
            continue;
        };
        database.tables.push(Table {
            view: views.remove(&key),
            rights: grants.on_table(&key.0, &key.1),
            has_hidden_columns: !grants.sees_whole_table(&key.0, &key.1),
            columns: columns.remove(&key).unwrap_or_default(),
            name: key.1,
        });
    }

    let catalog = Catalog {
        table_names: if lower_case == 0 {
            TableNames::CaseSensitive
        } else {
            TableNames::CaseInsensitive
        },
        read_only,
        server,
        databases,
    };
    Ok((catalog, grants.unknown))
}

async fn read_server(conn: &mut Conn) -> Result<(ServerInfo, u8, bool), ConnectError> {
    let sql = "SELECT @@version, @@hostname, @@server_uuid, @@lower_case_table_names, \
               @@read_only OR @@super_read_only OR @@innodb_read_only";
    let mut rows: Vec<(String, String, String, u8, bool)> = query(conn, sql).await?;
    let Some((version, hostname, uuid, lower_case, read_only)) = rows.pop() else {
        return Err(ConnectError::Lost("the server gave no answer".to_owned()));
    };
    let server = ServerInfo {
        version,
        hostname,
        uuid,
    };
    Ok((server, lower_case, read_only))
}

/// `PRIVILEGES` counts the active roles, so it holds the true rights to each column. `tables`
/// limits what is read, `None` reads everything.
async fn read_columns(
    conn: &mut Conn,
    tables: Option<&[TableKey]>,
) -> Result<HashMap<TableKey, Vec<Column>>, ConnectError> {
    type Row = (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
    );
    let (filter, values) = only(tables);
    let rows: Vec<Row> = query_with(
        conn,
        &format!(
            "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, PRIVILEGES, EXTRA, \
             GENERATION_EXPRESSION, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY \
             FROM information_schema.COLUMNS WHERE TABLE_SCHEMA <> {EVERYBODY}{filter} \
             ORDER BY TABLE_SCHEMA, TABLE_NAME, ORDINAL_POSITION"
        ),
        values,
    )
    .await?;

    let mut columns: HashMap<TableKey, Vec<Column>> = HashMap::new();
    for (database, table, name, privileges, extra, expression, data_type, nullable, key) in rows {
        let rights = privileges
            .split(',')
            .filter_map(|privilege| match privilege {
                "select" => Some(Right::Select),
                "insert" => Some(Right::Insert),
                "update" => Some(Right::Update),
                _ => None,
            });
        columns.entry((database, table)).or_default().push(Column {
            name,
            invisible: extra.contains("INVISIBLE"),
            generated: Some(expression).filter(|text| !text.is_empty()),
            data_type,
            nullable: nullable == "YES",
            key,
            rights: rights.collect(),
        });
    }
    Ok(columns)
}

async fn read_views(
    conn: &mut Conn,
    tables: Option<&[TableKey]>,
) -> Result<HashMap<TableKey, View>, ConnectError> {
    let (filter, values) = only(tables);
    let rows: Vec<(String, String, String)> = query_with(
        conn,
        &format!(
            "SELECT TABLE_SCHEMA, TABLE_NAME, VIEW_DEFINITION FROM information_schema.VIEWS \
             WHERE TABLE_SCHEMA <> {EVERYBODY}{filter}"
        ),
        values,
    )
    .await?;
    let view = |(database, table, definition): (_, _, String)| {
        // Without the right to read it the server gives an empty text.
        let definition = Some(definition).filter(|text| !text.is_empty());
        ((database, table), View { definition })
    };
    Ok(rows.into_iter().map(view).collect())
}

/// The end of a condition for these tables, with its values.
fn only(tables: Option<&[TableKey]>) -> (String, Vec<Value>) {
    let Some(tables) = tables else {
        return (String::new(), Vec::new());
    };
    let places = vec!["(?, ?)"; tables.len()].join(", ");
    let values = tables
        .iter()
        .flat_map(|(database, table)| [database, table]);
    (
        format!(" AND (TABLE_SCHEMA, TABLE_NAME) IN ({places})"),
        values.map(Value::from).collect(),
    )
}

/// Compares the tables behind a statement with what they were when it was checked.
pub(super) async fn compare(conn: &mut Conn, known: &Shape) -> Result<Standing, ConnectError> {
    let uuid: Option<String> = query(conn, "SELECT @@server_uuid").await?.pop();
    if known.server_uuid.is_empty() || uuid.as_ref() != Some(&known.server_uuid) {
        return Ok(Standing::OtherServer);
    }
    if known.tables.is_empty() {
        return Ok(Standing::Same);
    }
    let keys: Vec<TableKey> = known
        .tables
        .iter()
        .map(|table| (table.database.clone(), table.name.clone()))
        .collect();
    let mut columns = read_columns(conn, Some(&keys)).await?;
    let mut views = read_views(conn, Some(&keys)).await?;
    let is_same = known.tables.iter().zip(keys).all(|(table, key)| {
        let columns = columns.remove(&key).unwrap_or_default();
        *table == TableShape::new(&key.0, &key.1, &columns, views.remove(&key).as_ref())
    });
    Ok(if is_same {
        Standing::Same
    } else {
        Standing::Changed
    })
}
