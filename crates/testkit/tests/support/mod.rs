//! Runs statements the way an agent's statements are run, and reads the structure of the server.

#![allow(dead_code, reason = "every test file uses its own part")]
#![allow(clippy::unwrap_used, reason = "helpers of tests")]

pub mod attacks;

use std::collections::BTreeSet;

use mysql_async::{Conn, OptsBuilder, Row, prelude::Queryable};
use query_pass_domain::{
    masking::{Analysis, ColumnRef, Origin, analyse},
    result::{ResultColumn, Value},
    schema::{Catalog, Column, Database, ServerInfo, Table, TableNames, View},
    statement::{CheckedRead, ReadStatement, Right},
};
use query_pass_testkit::{MySql, fixtures};

pub async fn connect(server: &MySql) -> Conn {
    let options = OptsBuilder::default()
        .ip_or_hostname(server.host())
        .tcp_port(server.port())
        .user(Some(fixtures::DIRECT.user))
        .pass(Some(fixtures::DIRECT.password))
        .prefer_socket(false);
    let mut conn = Conn::new(options).await.unwrap();
    conn.query_drop("USE app_db").await.unwrap();
    conn
}

/// The structure of every database the login can see.
pub async fn read_catalog(conn: &mut Conn) -> Catalog {
    let columns: Vec<(String, String, String, String, String)> = conn
        .query(
            "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, EXTRA, GENERATION_EXPRESSION \
             FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA NOT IN ('information_schema', 'performance_schema') \
             ORDER BY TABLE_SCHEMA, TABLE_NAME, ORDINAL_POSITION",
        )
        .await
        .unwrap();
    let views: Vec<(String, String, String)> = conn
        .query("SELECT TABLE_SCHEMA, TABLE_NAME, VIEW_DEFINITION FROM information_schema.VIEWS")
        .await
        .unwrap();

    let mut databases: Vec<Database> = Vec::new();
    for (database, table, column, extra, expression) in columns {
        if databases.last().is_none_or(|last| last.name != database) {
            databases.push(Database {
                name: database.clone(),
                rights: [].into(),
                tables: Vec::new(),
            });
        }
        let tables = &mut databases.last_mut().unwrap().tables;
        if tables.last().is_none_or(|last| last.name != table) {
            let view = views
                .iter()
                .find(|view| view.0 == database && view.1 == table);
            tables.push(Table {
                name: table,
                view: view.map(|(_, _, definition)| View {
                    definition: Some(definition.clone()).filter(|text| !text.is_empty()),
                }),
                rights: [].into(),
                has_hidden_columns: false,
                columns: Vec::new(),
            });
        }
        tables.last_mut().unwrap().columns.push(Column {
            name: column,
            invisible: extra.contains("INVISIBLE"),
            generated: Some(expression).filter(|text| !text.is_empty()),
            data_type: "varchar(100)".to_owned(),
            rights: [Right::Select].into(),
            ..Column::default()
        });
    }
    Catalog {
        table_names: TableNames::CaseSensitive,
        read_only: false,
        server: ServerInfo::default(),
        databases,
    }
}

/// `None` if the rules refuse the statement.
pub fn check(sql: &str, catalog: &Catalog) -> Option<(Analysis, bool)> {
    check_or_reason(sql, catalog).ok()
}

pub fn check_or_reason(sql: &str, catalog: &Catalog) -> Result<(Analysis, bool), String> {
    let statement = ReadStatement::parse(sql).map_err(|reason| reason.to_string())?;
    let is_explain = statement.is_explain();
    let read = CheckedRead::new(statement, catalog, Some("app_db"));
    let read = read.map_err(|reason| reason.to_string())?;
    Ok((analyse(&read, catalog), is_explain))
}

pub enum Failure {
    /// The server refused the statement.
    Refused { code: u16, message: String },
    /// The connection is gone, and maybe the server with it.
    Lost,
}

pub type Answer = (Vec<ResultColumn>, Vec<Vec<Value>>);

pub async fn run(conn: &mut Conn, sql: &str) -> Result<Answer, Failure> {
    let answer = async {
        let mut result = conn.exec_iter(sql, ()).await?;
        let columns = result.columns_ref().iter().map(|column| ResultColumn {
            name: column.name_str().into_owned(),
            database: column.schema_str().into_owned(),
            table: column.org_table_str().into_owned(),
            column: column.org_name_str().into_owned(),
            ..ResultColumn::default()
        });
        let columns = columns.collect();
        let rows: Vec<Row> = result.collect().await?;
        result.drop_result().await?;
        Ok((columns, rows))
    };
    let (columns, rows): (_, Vec<Row>) = match answer.await {
        Ok(answer) => answer,
        Err(mysql_async::Error::Server(error)) => {
            return Err(Failure::Refused {
                code: error.code,
                message: error.message,
            });
        }
        Err(_) => return Err(Failure::Lost),
    };
    let text = |value| match value {
        mysql_async::Value::NULL => Value::Null,
        mysql_async::Value::Bytes(bytes) => {
            Value::Text(String::from_utf8_lossy(&bytes).into_owned())
        }
        other => Value::Text(other.as_sql(true).trim_matches('\'').to_owned()),
    };
    let rows = rows
        .into_iter()
        .map(|row| row.unwrap().into_iter().map(text).collect());
    Ok((columns, rows.collect()))
}

/// Every value names the table and column it is stored in: `a:id:1`. The columns `k` and `m` hold
/// values that MySQL finds equal in every table, so that joins find something. They differ in
/// case or in an accent, which tells the tables apart: `k~k~1`, `K~k~1`.
pub const LABELLED: &str = "
    GRANT ALL ON app_db.* TO app_user@'%';
    GRANT ALL ON other_db.* TO app_user@'%';
    SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci;
    ALTER DATABASE app_db COLLATE utf8mb4_0900_ai_ci;
    ALTER DATABASE other_db COLLATE utf8mb4_0900_ai_ci;
    CREATE TABLE app_db.a (id VARCHAR(60), k VARCHAR(60), x VARCHAR(60), m VARCHAR(60));
    INSERT INTO app_db.a VALUES
        ('a:id:1', 'k~k~1', 'a:x:1', 'm~m~1'), ('a:id:2', 'k~k~2', 'a:x:2', 'm~m~2');
    CREATE TABLE app_db.b (m VARCHAR(60), y VARCHAR(60), k VARCHAR(60));
    INSERT INTO app_db.b VALUES ('M~m~1', 'b:y:1', 'K~k~1'), ('M~m~3', 'b:y:3', 'K~k~3');
    CREATE TABLE app_db.c (x VARCHAR(60), k VARCHAR(60), z VARCHAR(60));
    INSERT INTO app_db.c VALUES
        ('c:x:1', '\u{1e31}~k~1', 'c:z:1'), ('c:x:4', '\u{1e31}~k~4', 'c:z:4');
    CREATE TABLE app_db.d (
        y VARCHAR(60), e VARCHAR(60) INVISIBLE, k VARCHAR(60), z VARCHAR(60) INVISIBLE,
        id VARCHAR(60)
    );
    INSERT INTO app_db.d (y, e, k, z, id) VALUES
        ('d:y:1', 'd:e:1', '\u{1e35}~k~1', 'd:z:1', 'd:id:1'),
        ('d:y:2', 'd:e:2', '\u{1e35}~k~2', 'd:z:2', 'd:id:2');
    CREATE TABLE other_db.a (x VARCHAR(60), id VARCHAR(60), m VARCHAR(60), k VARCHAR(60));
    INSERT INTO other_db.a VALUES
        ('oa:x:1', 'oa:id:1', '\u{1e41}~m~1', '\u{1e33}~k~1'),
        ('oa:x:2', 'oa:id:2', '\u{1e41}~m~2', '\u{1e33}~k~2');
    CREATE VIEW app_db.v AS SELECT x AS id, CONCAT(id, k) AS x, m AS y FROM app_db.a;
    CREATE VIEW app_db.w (k, z) AS
        SELECT v.id, b.y FROM app_db.v LEFT JOIN app_db.b ON b.m = v.y;
    CREATE VIEW other_db.w AS SELECT id AS k, x AS z FROM app_db.a;
";

/// Which table a variant of the letter k or m stands for. `oa` is `other_db.a`.
const VARIANTS: [(char, &str); 8] = [
    ('k', "a"),
    ('K', "b"),
    ('\u{1e31}', "c"),
    ('\u{1e35}', "d"),
    ('\u{1e33}', "oa"),
    ('m', "a"),
    ('M', "b"),
    ('\u{1e41}', "oa"),
];

/// Tables and columns whose values are somewhere in the text.
pub fn labels(text: &str) -> BTreeSet<(String, String)> {
    let letters: Vec<char> = text.chars().collect();
    let is_word = |c: &char| c.is_ascii_lowercase();
    let mut labels = BTreeSet::new();
    for (index, letter) in letters.iter().enumerate() {
        let (before, after) = (&letters[..index], &letters[index + 1..]);
        if *letter == ':' {
            let table: Vec<_> = before.iter().rev().take_while(|c| is_word(c)).collect();
            let column: String = after.iter().take_while(|c| is_word(c)).collect();
            if !table.is_empty() && !column.is_empty() && after.get(column.len()) == Some(&':') {
                labels.insert((table.into_iter().rev().collect(), column));
            }
        }
        if let ('~', Some(variant), [column @ ('k' | 'm'), '~', ..]) =
            (letter, before.last(), after)
            && let Some((_, table)) = VARIANTS.iter().find(|(known, _)| known == variant)
        {
            labels.insert(((*table).to_owned(), column.to_string()));
        }
    }
    labels
}

/// Whether the analysis said that a value with this label can be here.
pub fn is_expected(origin: &Origin, (table, column): &(String, String)) -> bool {
    let same = |known: &ColumnRef| {
        let prefix = if known.database == "other_db" {
            "o"
        } else {
            ""
        };
        known.column == *column && format!("{prefix}{}", known.table) == *table
    };
    match origin {
        Origin::Direct { column, .. } => same(column),
        Origin::Computed(columns) => columns.iter().any(same),
        Origin::Safe => false,
        Origin::Unknown => true,
    }
}
