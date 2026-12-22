//! A login with exactly the rights that the app names for a statement can run it.

use std::collections::BTreeMap;

use mysql_async::{Conn, Error, OptsBuilder, prelude::Queryable};
use query_pass_domain::statement::{Need, Right, StatementKind, classify};
use query_pass_testkit::MySql;

const TABLES: &str = "
    DROP DATABASE IF EXISTS work;
    CREATE DATABASE work;
    CREATE TABLE work.a (id INT PRIMARY KEY, x INT, s VARCHAR(20));
    CREATE TABLE work.b (id INT PRIMARY KEY, x INT, s VARCHAR(20));
    INSERT INTO work.a VALUES (1, 1, 'one'), (2, 2, 'two');
    INSERT INTO work.b VALUES (1, 1, 'one'), (2, 2, 'two');
    CREATE VIEW work.v AS SELECT 1 AS id;
";

const STATEMENTS: &[&str] = &[
    "SELECT id FROM a",
    "SELECT 1 FROM DUAL",
    "SELECT id FROM a FOR UPDATE",
    "SELECT id FROM a FOR SHARE",
    "INSERT INTO a (id) VALUES (9)",
    "INSERT INTO a (id, x) VALUES (1, 1) ON DUPLICATE KEY UPDATE x = VALUES(x)",
    "INSERT INTO a (id, x) SELECT 9, 1 FROM DUAL WHERE NOT EXISTS (SELECT 1 FROM b WHERE id = 9)",
    "REPLACE INTO a VALUES (1, 2, 'x')",
    "REPLACE INTO a TABLE b",
    "UPDATE a SET x = 1",
    "UPDATE a SET x = x + 1",
    "UPDATE a SET x = 1 ORDER BY id LIMIT 1",
    "UPDATE IGNORE a SET x = 1 WHERE id = 1",
    "UPDATE a JOIN (SELECT id FROM b WHERE x = 1) d ON d.id = a.id SET a.x = 0",
    "WITH n AS (SELECT 1 id) UPDATE IGNORE a SET s = 'x' WHERE id IN (SELECT id FROM n)",
    "DELETE FROM a",
    "DELETE FROM a ORDER BY id LIMIT 1",
    "DELETE a FROM a",
    "DELETE a FROM a JOIN b ON a.id = b.id",
    "TRUNCATE a",
    "DROP TABLE a",
    "ALTER TABLE a ADD y INT",
    "ALTER TABLE a RENAME TO z",
    "ALTER TABLE a ADD CONSTRAINT c FOREIGN KEY (id) REFERENCES b (id)",
    "CREATE INDEX i ON a (x)",
    "CREATE TABLE z (id INT)",
    "CREATE TABLE z (LIKE b)",
    "CREATE TABLE z LIKE b",
    "CREATE TABLE z AS SELECT * FROM b",
    "CREATE TABLE z (id INT, FOREIGN KEY (id) REFERENCES b (id))",
    "CREATE TABLE z (id INT REFERENCES b (id))",
    "CREATE VIEW w AS SELECT id FROM b",
    "CREATE OR REPLACE VIEW w AS SELECT id FROM b",
    "RENAME TABLE a TO z",
    "RENAME TABLE a TO tmp, b TO a, tmp TO b",
    "DESCRIBE a",
    "SHOW CREATE VIEW v",
    "SHOW COLUMNS FROM a",
    "EXPLAIN SELECT * FROM v",
    "EXPLAIN DELETE FROM a WHERE id = 1",
];

fn name(right: Right) -> &'static str {
    match right {
        Right::Select => "SELECT",
        Right::Insert => "INSERT",
        Right::Update => "UPDATE",
        Right::Delete => "DELETE",
        Right::Create => "CREATE",
        Right::Drop => "DROP",
        Right::Alter => "ALTER",
        Right::Index => "INDEX",
        Right::CreateView => "CREATE VIEW",
        Right::References => "REFERENCES",
        Right::ShowView => "SHOW VIEW",
    }
}

fn needs(sql: &str) -> Vec<Need> {
    match classify(sql) {
        StatementKind::Read { needs, .. }
        | StatementKind::UnprovenRead { needs, .. }
        | StatementKind::Inspection { needs, .. } => needs,
        StatementKind::Change(change) => change.needs.unwrap_or_else(|| panic!("unknown: {sql}")),
        other => panic!("{sql}\n{other:?}"),
    }
}

#[tokio::test]
async fn the_named_rights_are_enough() {
    let server = MySql::start().unwrap();
    let mut refused = Vec::new();

    for sql in STATEMENTS {
        server.run_as_root(TABLES).unwrap();
        let mut grants: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for need in needs(sql) {
            let rights = grants.entry(need.table.name).or_default();
            rights.push(name(need.right));
        }
        let mut setup = "DROP USER IF EXISTS app_exact; CREATE USER app_exact;
                         GRANT USAGE ON *.* TO app_exact; GRANT TRIGGER ON work.* TO app_exact;"
            .to_owned();
        for (table, rights) in grants {
            // Rights on something that does not exist belong to its database.
            let exists = ["a", "b", "v"].contains(&table.as_str());
            let place = if exists || rights.contains(&"CREATE") {
                format!("`{table}`")
            } else {
                "*".to_owned()
            };
            setup += &format!("GRANT {} ON work.{place} TO app_exact;", rights.join(", "));
        }
        server.run_as_root(&setup).unwrap();

        let options = OptsBuilder::default()
            .ip_or_hostname(server.host())
            .tcp_port(server.port())
            .user(Some("app_exact"))
            .prefer_socket(false);
        let mut conn = Conn::new(options).await.unwrap();
        conn.query_drop("USE work").await.unwrap();
        match conn.exec_drop(*sql, ()).await {
            Ok(()) => {}
            Err(Error::Server(error)) => refused.push(format!("{sql}\n  {error}")),
            Err(error) => panic!("{sql}\n{error}"),
        }
        conn.disconnect().await.unwrap();
    }

    assert!(refused.is_empty(), "{}", refused.join("\n"));
}
