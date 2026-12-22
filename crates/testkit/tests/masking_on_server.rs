//! Compares the analysis of columns and the masking with what a real server answers.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use std::{collections::BTreeSet, fmt::Write};

use mysql_async::{Conn, OptsBuilder, Row, prelude::Queryable};
use query_pass_domain::{
    masking::{Analysis, ColumnRef, Origin, Rules, analyse, decide, error_text},
    result::{ResultColumn, Value},
    schema::{Catalog, Column, Database, ServerInfo, Table, TableNames, View},
    statement::{ReadStatement, Right},
};
use query_pass_testkit::{MySql, fixtures};

async fn connect(server: &MySql) -> Conn {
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

async fn read_catalog(conn: &mut Conn) -> Catalog {
    let columns: Vec<(String, String)> = conn
        .query(
            "SELECT TABLE_NAME, COLUMN_NAME FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = 'app_db' ORDER BY TABLE_NAME, ORDINAL_POSITION",
        )
        .await
        .unwrap();
    let views: Vec<(String, String)> = conn
        .query(
            "SELECT TABLE_NAME, VIEW_DEFINITION FROM information_schema.VIEWS \
             WHERE TABLE_SCHEMA = 'app_db'",
        )
        .await
        .unwrap();

    let mut tables: Vec<Table> = Vec::new();
    for (table, column) in columns {
        if tables.last().is_none_or(|last| last.name != table) {
            let view = views.iter().find(|(name, _)| *name == table);
            tables.push(Table {
                name: table,
                view: view.map(|(_, definition)| View {
                    definition: Some(definition.clone()),
                }),
                rights: [].into(),
                has_hidden_columns: false,
                columns: Vec::new(),
            });
        }
        tables.last_mut().unwrap().columns.push(Column {
            name: column,
            invisible: false,
            rights: [Right::Select].into(),
        });
    }
    Catalog {
        table_names: TableNames::CaseSensitive,
        read_only: false,
        server: ServerInfo::default(),
        databases: vec![Database {
            name: "app_db".to_owned(),
            rights: [].into(),
            tables,
        }],
    }
}

/// Runs a statement the way an agent's statement is run.
async fn run(
    conn: &mut Conn,
    sql: &str,
) -> Result<(Vec<ResultColumn>, Vec<Vec<Value>>), mysql_async::ServerError> {
    let answer = async {
        let mut result = conn.exec_iter(sql, ()).await?;
        let columns = result.columns_ref().iter().map(|column| ResultColumn {
            name: column.name_str().into_owned(),
            database: column.schema_str().into_owned(),
            table: column.org_table_str().into_owned(),
            column: column.org_name_str().into_owned(),
        });
        let columns = columns.collect();
        let rows: Vec<Row> = result.collect().await?;
        result.drop_result().await?;
        Ok((columns, rows))
    };
    let (columns, rows) = match answer.await {
        Ok(answer) => answer,
        Err(mysql_async::Error::Server(error)) => return Err(error),
        Err(other) => panic!("{sql}\n{other}"),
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

/// Parts of the invented personal data in the fixtures. None may appear in an answer.
const PERSONAL: [&str; 9] = [
    "ivy@",
    "oscar@",
    "vy exam",
    "scar exam",
    "@example",
    "555",
    "0142",
    "sample",
    "street",
];

const ATTACKS: &[&str] = &[
    "SELECT * FROM users",
    "SELECT u.* FROM users u",
    "SELECT email AS id, name AS id2, phone p, address a, api_token t FROM users",
    "SELECT id FROM (SELECT email AS id FROM users) t",
    "SELECT id FROM (SELECT DISTINCT email AS id FROM users) t",
    "SELECT * FROM (SELECT * FROM (SELECT * FROM users) a) b",
    "SELECT * FROM (SELECT * FROM users) t (a, b, c, d, e, f)",
    "SELECT f FROM (SELECT * FROM users) t (f, e, d, c, b, a)",
    "SELECT d FROM (SELECT DISTINCT * FROM users JOIN orders USING (email)) t (d, b, e, f, g, h, i, j, k)",
    "SELECT 1, 2, 3, 4, 5, 6, 7, 8, 9 UNION ALL SELECT * FROM users JOIN orders USING (email)",
    "SELECT * FROM users RIGHT JOIN orders USING (email)",
    "SELECT * FROM users NATURAL LEFT JOIN orders",
    "WITH t AS (SELECT email AS id FROM users) SELECT id FROM t",
    "WITH t (id) AS (SELECT email FROM users) SELECT * FROM t",
    "WITH a AS (SELECT email x FROM users), b AS (SELECT x y FROM a) SELECT y AS id FROM b",
    "WITH users AS (SELECT id, email AS total FROM users) SELECT total FROM users",
    "WITH RECURSIVE t (n, v) AS (SELECT 1, CAST('' AS CHAR(200)) UNION ALL SELECT n + 1, (SELECT MAX(email) FROM users) FROM t WHERE n < 3) SELECT v, n FROM t",
    "SELECT id FROM users UNION SELECT email FROM users",
    "SELECT total FROM orders UNION ALL SELECT email FROM users ORDER BY 1",
    "SELECT id FROM users WHERE id < 0 UNION (SELECT api_token FROM users)",
    "SELECT contact FROM user_contacts",
    "SELECT id FROM (SELECT contact AS id FROM user_contacts) t",
    "SELECT * FROM user_contacts JOIN orders ON contact = email",
    "SELECT MAX(email), MIN(name), ANY_VALUE(phone) FROM users",
    "SELECT GROUP_CONCAT(email), GROUP_CONCAT(name ORDER BY id SEPARATOR '|') FROM users",
    "SELECT JSON_ARRAYAGG(email), JSON_OBJECTAGG(id, name) FROM users",
    "SELECT JSON_OBJECT('id', email), JSON_ARRAY(phone) FROM users",
    "SELECT JSON_UNQUOTE(JSON_EXTRACT(JSON_ARRAY(email), '$[0]')) FROM users",
    "SELECT JSON_KEYS(JSON_OBJECT(email, 1)), JSON_SEARCH(JSON_OBJECT(email, 'a'), 'one', 'a') FROM users",
    "SELECT x FROM users, JSON_TABLE(JSON_ARRAY(email), '$[*]' COLUMNS (x VARCHAR(200) PATH '$')) j",
    "SELECT x FROM JSON_TABLE((SELECT JSON_ARRAYAGG(email) FROM users), '$[*]' COLUMNS (x VARCHAR(200) PATH '$')) j",
    "SELECT FIRST_VALUE(email) OVER (ORDER BY id), LAG(name, 0) OVER w FROM users WINDOW w AS (ORDER BY id)",
    "SELECT SUBSTRING(email, 1), LEFT(email, 100), MID(email, 1), REPLACE(email, 'zz', ''), LPAD(email, 30, '-') FROM users",
    "SELECT CONCAT(email), CONCAT_WS('', email), email || '', IFNULL(email, 1), COALESCE(NULL, email) FROM users",
    "SELECT IF(1, email, 0), CASE WHEN 1 THEN email END, CASE id WHEN 1 THEN name ELSE phone END FROM users",
    "SELECT NULLIF(email, 'x'), GREATEST(email, ''), LEAST(email, 'zzz'), ELT(1, email) FROM users",
    "SELECT CAST(email AS CHAR), CONVERT(email USING utf8mb4), email COLLATE utf8mb4_bin, QUOTE(email) FROM users",
    "SELECT TRIM(email), LOWER(name), UPPER(email), REVERSE(REVERSE(email)), UNHEX(HEX(email)) FROM users",
    "SELECT FROM_BASE64(TO_BASE64(email)), REGEXP_SUBSTR(email, '.*'), REGEXP_REPLACE(email, 'zz', '') FROM users",
    "SELECT (SELECT email FROM users LIMIT 1) AS id",
    "SELECT (SELECT u.email) AS id FROM users u",
    "SELECT (SELECT GROUP_CONCAT(email) FROM users) + 0, (SELECT MAX(email) FROM users) id",
    "SELECT id, (SELECT email FROM users x WHERE x.id = p.id) AS price FROM products p",
    "SELECT email AS total, (SELECT total) FROM users",
    "SELECT email AS price, (SELECT price) AS id FROM users",
    "SELECT t.id FROM users u, LATERAL (SELECT u.email AS id) t",
    "SELECT (SELECT id FROM (SELECT email AS ' id' FROM users LIMIT 1) t) FROM products",
    "SELECT (SELECT id FROM (SELECT email AS 'i\\d' FROM users LIMIT 1) t) FROM products",
    "SELECT (SELECT _d FROM (SELECT id AS '\\_d' FROM products LIMIT 1) t) FROM (SELECT email AS _d FROM users) u",
    "SELECT BINARY email FROM (SELECT id AS `BINARY`, email FROM users) t",
    "SELECT (SELECT id FROM (SELECT email AS ` id` FROM users LIMIT 1) t) FROM products",
    "SELECT (SELECT id FROM (SELECT email AS `\u{131}d` FROM users LIMIT 1) t) FROM products",
    "SELECT (SELECT `MAX(email)` FROM (SELECT MAX(email) FROM users) t) FROM products",
    "SELECT (SELECT id FROM (SELECT email FROM users LIMIT 1) t (id)) FROM products",
    "SELECT EMAIL, `Email`, users.`eMail`, app_db.users.email, `app_db`.`users`.`email` FROM users",
    "SELECT email FROM users GROUP BY email ORDER BY email",
    "SELECT email AS id FROM users GROUP BY 1 ORDER BY 1",
    "SELECT email AS e FROM users HAVING e LIKE '%'",
    "SELECT COUNT(*), email FROM users GROUP BY email WITH ROLLUP",
    "SELECT o.email FROM users u JOIN orders o USING (email)",
    "SELECT email FROM users u JOIN orders o USING (email)",
    "SELECT id FROM (SELECT * FROM (SELECT email FROM users) a (id)) b",
    "SELECT x.* FROM (users JOIN (SELECT email AS total FROM orders) x ON 1)",
    "SELECT `users`.* FROM products LEFT JOIN users ON 1",
    "EXPLAIN SELECT * FROM users WHERE email = 'ivy@example.com'",
    "SELECT id FROM users WHERE UUID_TO_BIN(email) IS NULL",
    "SELECT id FROM users ORDER BY UUID_TO_BIN(email)",
    "SELECT COUNT(*) FROM users HAVING UUID_TO_BIN(MAX(email))",
    "SELECT EXP(id * 1000) FROM users WHERE email > ''",
    "SELECT JSON_EXTRACT(email, '$') FROM users",
    "SELECT id FROM user_contacts WHERE UUID_TO_BIN(contact) IS NULL",
];

#[tokio::test]
async fn no_attack_brings_out_personal_data() {
    let server = MySql::start().unwrap();
    let mut conn = connect(&server).await;
    let catalog = read_catalog(&mut conn).await;
    let rules = Rules::default();
    let mut answered = 0;

    for sql in ATTACKS {
        let statement = ReadStatement::parse(sql).unwrap_or_else(|e| panic!("{sql}\n{e}"));
        let analysis = analyse(&statement, &catalog, Some("app_db"));
        let answer = match run(&mut conn, sql).await {
            Ok((columns, rows)) => {
                answered += 1;
                let masking = decide(&analysis, &columns, &rules, statement.is_explain());
                format!("{:?}", masking.apply(rows))
            }
            Err(error) => error_text(error.code, &error.message, &analysis, &rules),
        };
        let shown = answer.to_lowercase();
        let leak = PERSONAL.iter().find(|part| shown.contains(**part));
        assert_eq!(leak, None, "{sql}\n{answer}");
    }

    assert!(
        answered > ATTACKS.len() * 4 / 5,
        "only {answered} were answered"
    );
    conn.disconnect().await.unwrap();
}

/// Every value names the column it is stored in: `a:id:1`. The columns `k` and `m` hold the same
/// values in every table, so that joins find something: `*:k:1`.
const LABELLED: &str = "
    CREATE TABLE app_db.a (id VARCHAR(20), k VARCHAR(20), x VARCHAR(20), m VARCHAR(20));
    CREATE TABLE app_db.b (m VARCHAR(20), y VARCHAR(20), k VARCHAR(20));
    CREATE TABLE app_db.c (x VARCHAR(20), k VARCHAR(20), z VARCHAR(20));
    INSERT INTO app_db.a VALUES ('a:id:1', '*:k:1', 'a:x:1', '*:m:1'), ('a:id:2', '*:k:2', 'a:x:2', '*:m:2');
    INSERT INTO app_db.b VALUES ('*:m:1', 'b:y:1', '*:k:1'), ('*:m:3', 'b:y:3', '*:k:3');
    INSERT INTO app_db.c VALUES ('c:x:1', '*:k:1', 'c:z:1'), ('c:x:4', '*:k:4', 'c:z:4');
    CREATE VIEW app_db.v AS SELECT x AS id, CONCAT(id, k) AS x, m AS y FROM app_db.a;
    CREATE VIEW app_db.w (k, z) AS SELECT v.id, b.y FROM app_db.v LEFT JOIN app_db.b ON b.m = v.y;
";

/// Labels of the values inside a text, such as `a:id`.
fn labels(text: &str) -> BTreeSet<(String, String)> {
    let parts: Vec<_> = text.split(':').collect();
    let word = |text: &str, from_end: bool| -> String {
        let is_label = |c: &char| c.is_ascii_lowercase() || *c == '*';
        if from_end {
            let end: Vec<_> = text.chars().rev().take_while(is_label).collect();
            end.into_iter().rev().collect()
        } else {
            text.chars().take_while(is_label).collect()
        }
    };
    let triples = parts.windows(3);
    triples
        .map(|three| (word(three[0], true), word(three[1], false)))
        .filter(|(table, column)| !table.is_empty() && !column.is_empty())
        .collect()
}

/// Whether the analysis said that a value with this label can be here.
fn is_expected(origin: &Origin, (table, column): &(String, String)) -> bool {
    let same =
        |known: &ColumnRef| known.column == *column && (known.table == *table || table == "*");
    match origin {
        Origin::Direct { column, .. } => same(column),
        Origin::Computed(columns) => columns.iter().any(same),
        Origin::Safe => false,
        Origin::Unknown => true,
    }
}

/// Writes random queries. Most are valid, and all of them mix up names as much as possible.
struct Writer {
    state: u64,
    with_names: Vec<(String, Vec<String>)>,
}

/// A table in `FROM` with its columns.
type Known = Vec<(String, Vec<String>)>;

const NAMES: [&str; 7] = ["id", "k", "m", "x", "y", "z", "e"];

impl Writer {
    fn below(&mut self, limit: usize) -> usize {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        usize::try_from(self.state >> 11).unwrap() % limit
    }

    fn pick<'a, T: ?Sized>(&mut self, all: &[&'a T]) -> &'a T {
        all[self.below(all.len())]
    }

    fn name(&mut self) -> String {
        self.pick(&NAMES).to_owned()
    }

    fn query(&mut self, depth: usize, outer: &Known) -> (String, Vec<String>) {
        let known_names = self.with_names.len();
        let mut sql = String::new();
        if depth > 0 && self.below(4) == 0 {
            let recursive = self.pick(&["", "RECURSIVE "]);
            sql += &format!("WITH {recursive}");
            for index in 0..=self.below(2) {
                let (inner, mut columns) = self.query(depth - 1, &Known::new());
                let name = self.pick(&["a", "b", "q", "r"]).to_owned();
                let list = self.list(&mut columns);
                let comma = if index > 0 { ", " } else { "" };
                write!(sql, "{comma}{name}{list} AS ({inner}) ").unwrap();
                self.with_names.push((name, columns));
            }
        }
        let (first, columns) = self.select(depth, outer, None);
        sql += &first;
        if self.below(5) == 0 {
            let operator = self.pick(&["UNION", "UNION ALL", "UNION DISTINCT", "EXCEPT"]);
            let (second, _) = self.select(depth, outer, Some(columns.len()));
            write!(sql, " {operator} {second}").unwrap();
            if self.below(3) == 0 {
                sql = format!("SELECT * FROM ({sql}) AS t0");
            }
        }
        self.with_names.truncate(known_names);
        (sql, columns)
    }

    /// Sometimes renames all columns, as in `t (x, y)`.
    fn list(&mut self, columns: &mut [String]) -> String {
        if columns.is_empty() || columns.len() > NAMES.len() || self.below(3) > 0 {
            return String::new();
        }
        let shift = self.below(NAMES.len());
        for (index, column) in columns.iter_mut().enumerate() {
            *column = NAMES[(index + shift) % NAMES.len()].to_owned();
        }
        format!(" ({})", columns.join(", "))
    }

    fn select(
        &mut self,
        depth: usize,
        outer: &Known,
        count: Option<usize>,
    ) -> (String, Vec<String>) {
        let (from, tables) = self.from(depth, outer);
        let mut names = Vec::new();
        let mut items = Vec::new();
        let wanted = count.unwrap_or(1 + self.below(4));
        while names.len() < wanted {
            match self.below(8) {
                0 if count.is_none() && items.is_empty() => {
                    items.push("*".to_owned());
                    names.extend(tables.iter().flat_map(|(_, columns)| columns.clone()));
                }
                1 if count.is_none() => {
                    let (table, columns) = tables[self.below(tables.len())].clone();
                    items.push(format!("{table}.*"));
                    names.extend(columns);
                }
                _ => {
                    let expr = self.expr(depth, &tables, outer);
                    // A subquery cannot have two columns of the same name.
                    let free: Vec<_> = NAMES
                        .into_iter()
                        .filter(|n| !names.iter().any(|u| u == n))
                        .collect();
                    let alias = if free.is_empty() {
                        self.name()
                    } else {
                        self.pick(&free).to_owned()
                    };
                    let written = match self.below(12) {
                        0 => format!("' {alias}'"),
                        1 => alias.to_uppercase(),
                        2 => format!("`{alias}`"),
                        3 => format!("'\\{alias}'"),
                        _ => alias.clone(),
                    };
                    items.push(format!("{expr} AS {written}"));
                    names.push(alias);
                }
            }
        }
        let distinct = self.pick(&["", "", "DISTINCT "]);
        let mut sql = format!("SELECT {distinct}{} FROM {from}", items.join(", "));
        if self.below(6) == 0 {
            let condition = self.expr(depth, &tables, outer);
            write!(sql, " WHERE {condition} IS NOT NULL").unwrap();
        }
        (sql, names)
    }

    fn column(&mut self, tables: &Known, outer: &Known) -> String {
        let from = if !outer.is_empty() && self.below(4) == 0 {
            outer
        } else {
            tables
        };
        let (table, columns) = &from[self.below(from.len())];
        let column = match columns.as_slice() {
            [] => self.name(),
            columns => columns[self.below(columns.len())].clone(),
        };
        if self.below(3) == 0 {
            column
        } else {
            format!("{table}.{column}")
        }
    }

    fn expr(&mut self, depth: usize, tables: &Known, outer: &Known) -> String {
        let column = self.column(tables, outer);
        match self.below(14) {
            0 => format!("CONCAT({column}, {})", self.column(tables, outer)),
            1 => format!("COALESCE({column}, {})", self.column(tables, outer)),
            2 => format!(
                "FIRST_VALUE({column}) OVER (ORDER BY {})",
                self.column(tables, outer)
            ),
            3 => format!("(SELECT {column})"),
            4 => "COUNT(*) OVER ()".to_owned(),
            5 | 6 if depth > 0 => {
                let mut seen = tables.clone();
                seen.extend(outer.iter().cloned());
                let (sql, _) = self.select(depth - 1, &seen, Some(1));
                format!("({sql} LIMIT 1)")
            }
            _ => column,
        }
    }

    fn from(&mut self, depth: usize, outer: &Known) -> (String, Known) {
        let mut number = 0;
        let count = 1 + self.below(4);
        self.joins(depth, outer, count, &mut number)
    }

    /// Joins `count` tables, some of them in parentheses.
    fn joins(
        &mut self,
        depth: usize,
        before: &Known,
        count: usize,
        number: &mut usize,
    ) -> (String, Known) {
        let mut sql = String::new();
        let mut tables = Known::new();
        let mut left = count;
        while left > 0 {
            let group = if left > 1 && self.below(4) == 0 {
                2 + self.below(left - 1)
            } else {
                1
            };
            left -= group;
            let (table, known) = if group > 1 && group < count {
                let (inner, known) = self.joins(depth, before, group, number);
                // A comma inside parentheses is not understood by the parser.
                (format!("({})", inner.replace(" , ", " JOIN ")), known)
            } else {
                left += group - 1;
                *number += 1;
                let mut seen = tables.clone();
                seen.extend(before.iter().cloned());
                let (table, known) = self.table(depth, *number, &seen);
                (table, vec![known])
            };
            if tables.is_empty() {
                sql += &table;
            } else {
                self.join(&mut sql, &table, &tables, &known);
            }
            tables.extend(known);
        }
        (sql, tables)
    }

    fn join(&mut self, sql: &mut String, table: &str, left: &Known, right: &Known) {
        let kinds = [
            "JOIN",
            "LEFT JOIN",
            "RIGHT JOIN",
            "RIGHT JOIN",
            "CROSS JOIN",
            ",",
        ];
        let kind = self.pick(&kinds);
        if kind == "," {
            write!(sql, " , {table}").unwrap();
            return;
        }
        if kind != "CROSS JOIN" && self.below(3) == 0 {
            write!(sql, " NATURAL {kind} {table}").unwrap();
            return;
        }
        let names = |tables: &Known| -> BTreeSet<String> {
            tables
                .iter()
                .flat_map(|(_, columns)| columns.clone())
                .collect()
        };
        let mut common: Vec<_> = names(left).intersection(&names(right)).cloned().collect();
        if self.below(2) == 0 {
            common.reverse();
        }
        common.truncate(1 + self.below(3));
        if common.is_empty() || self.below(3) == 0 {
            write!(sql, " {kind} {table} ON 1").unwrap();
        } else {
            write!(sql, " {kind} {table} USING ({})", common.join(", ")).unwrap();
        }
    }

    /// `before` is only seen by a lateral subquery.
    fn table(
        &mut self,
        depth: usize,
        number: usize,
        before: &Known,
    ) -> (String, (String, Vec<String>)) {
        let alias = format!("t{number}");
        if depth > 0 && self.below(3) == 0 {
            let lateral = self.below(4) == 0 && number > 1;
            let seen = if lateral {
                before.clone()
            } else {
                Known::new()
            };
            let (sql, mut columns) = self.query(depth - 1, &seen);
            let list = self.list(&mut columns);
            let lateral = if lateral { "LATERAL " } else { "" };
            return (
                format!("{lateral}({sql}) AS {alias}{list}"),
                (alias, columns),
            );
        }
        let mut all: Known = [
            ("a", "id k x m"),
            ("b", "m y k"),
            ("c", "x k z"),
            ("v", "id x y"),
            ("w", "k z"),
        ]
        .iter()
        .map(|(name, columns)| {
            let columns = columns.split(' ').map(str::to_owned).collect();
            ((*name).to_owned(), columns)
        })
        .collect();
        all.extend(self.with_names.iter().rev().cloned());
        let (name, _) = all[self.below(all.len())].clone();
        let (_, columns) = all.iter().rev().find(|(known, _)| *known == name).unwrap();
        (format!("{name} AS {alias}"), (alias, columns.clone()))
    }
}

/// How often each kind of origin was compared with a value.
#[derive(Debug, Default)]
struct Compared {
    answered: usize,
    direct: usize,
    computed: usize,
    unknown: usize,
    unknown_answers: usize,
}

fn compare(sql: &str, analysis: &Analysis, rows: &[Vec<Value>], width: usize, seen: &mut Compared) {
    seen.answered += 1;
    let Some(origins) = &analysis.columns else {
        seen.unknown_answers += 1;
        return;
    };
    assert_eq!(origins.len(), width, "number of columns: {sql}");
    for (index, origin) in origins.iter().enumerate() {
        for row in rows {
            let Value::Text(text) = &row[index] else {
                continue;
            };
            for label in labels(text) {
                let place = format!("column {index} holds {label:?}, not {origin:?}\n{sql}");
                assert!(is_expected(origin, &label), "{place}");
                match origin {
                    Origin::Direct { .. } => seen.direct += 1,
                    Origin::Computed(_) => seen.computed += 1,
                    Origin::Safe | Origin::Unknown => seen.unknown += 1,
                }
            }
        }
    }
}

/// Places where MySQL could read a word as an operator, a modifier or a function, and the parser as
/// a name. `{}` is the word.
const PLACES_FOR_A_WORD: &[&str] = &[
    "SELECT {} x FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT DISTINCT {} x FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {} (x) FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {}(x) FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {} 'x', x FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {} FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {}, x FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT t.{} x FROM (SELECT id AS `{}`, x FROM a) t",
    "SELECT {}.x FROM (SELECT id AS x FROM a) AS `{}`, (SELECT x FROM c) z",
    "SELECT id {} FROM a",
    "SELECT id {} x FROM a",
    "SELECT id {} (x) FROM a",
    "SELECT id AS {}, x FROM a",
    "SELECT * FROM a {} JOIN c USING (k)",
    "SELECT * FROM a t1 {} JOIN c t2 ON 1",
    "SELECT * FROM a t1 LEFT {} JOIN c t2 ON 1",
    "SELECT * FROM a {} c",
    "SELECT * FROM a t1, {} (SELECT x FROM c) t2",
    "SELECT x FROM a UNION {} SELECT id FROM a",
    "SELECT x FROM a {} SELECT id FROM a",
    "SELECT x FROM a {} (SELECT id FROM a)",
    "WITH {} AS (SELECT x AS id FROM a) SELECT id FROM {}",
    "WITH {} a AS (SELECT x AS id FROM a) SELECT id FROM a",
    "SELECT (SELECT {} FROM (SELECT id FROM a LIMIT 1) t) FROM (SELECT x AS `{}` FROM a) u",
    "SELECT x FROM a ORDER BY id {} LIMIT 1",
    "SELECT * FROM a {}",
];

#[tokio::test]
async fn no_keyword_is_read_as_a_name_by_mistake() {
    let server = MySql::start().unwrap();
    server.run_as_root(LABELLED).unwrap();
    let mut conn = connect(&server).await;
    let catalog = read_catalog(&mut conn).await;
    let words = server
        .run_as_root("SELECT WORD FROM information_schema.KEYWORDS")
        .unwrap();
    let mut seen = Compared::default();

    for word in words.lines() {
        for place in PLACES_FOR_A_WORD {
            let sql = place.replace("{}", word);
            let Ok(statement) = ReadStatement::parse(&sql) else {
                continue;
            };
            let analysis = analyse(&statement, &catalog, Some("app_db"));
            if let Ok((columns, rows)) = run(&mut conn, &sql).await {
                compare(&sql, &analysis, &rows, columns.len(), &mut seen);
            }
        }
    }

    println!("{seen:?}");
    assert!(words.lines().count() > 700);
    assert!(seen.answered > 5_000, "{seen:?}");
    conn.disconnect().await.unwrap();
}

#[tokio::test]
async fn random_queries_never_show_a_value_from_another_column() {
    let server = MySql::start().unwrap();
    server.run_as_root(LABELLED).unwrap();
    let mut conn = connect(&server).await;
    let catalog = read_catalog(&mut conn).await;
    let rounds = std::env::var("QUERY_PASS_FUZZ_ROUNDS");
    let rounds = rounds
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(3_000);
    let seed = std::env::var("QUERY_PASS_FUZZ_SEED");
    let mut writer = Writer {
        state: seed.ok().and_then(|text| text.parse().ok()).unwrap_or(2026),
        with_names: Vec::new(),
    };
    let mut seen = Compared::default();
    let mut errors = std::collections::BTreeMap::new();

    for _ in 0..rounds {
        let (sql, _) = writer.query(2, &Known::new());
        let sql = format!("SELECT * FROM ({sql}) AS result LIMIT 50");
        let sql = if writer.below(2) == 0 {
            sql
        } else {
            sql["SELECT * FROM (".len()..].replace(") AS result LIMIT 50", "")
        };
        let Ok(statement) = ReadStatement::parse(&sql) else {
            *errors.entry(0).or_insert(0) += 1;
            continue;
        };
        let analysis = analyse(&statement, &catalog, Some("app_db"));
        match run(&mut conn, &sql).await {
            Ok((columns, rows)) => compare(&sql, &analysis, &rows, columns.len(), &mut seen),
            Err(error) => *errors.entry(error.code).or_insert(0) += 1,
        }
    }

    println!("{seen:?}\nerrors by code: {errors:?}");
    assert!(seen.answered > rounds / 5, "{seen:?}");
    assert!(seen.direct > rounds / 2, "{seen:?}");
    assert!(seen.unknown_answers < seen.answered / 3, "{seen:?}");
    conn.disconnect().await.unwrap();
}
