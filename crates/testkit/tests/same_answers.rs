//! Two databases that differ only in personal data have to give an agent the same answers. If one
//! answer differs, a masked value has come out in some way, whatever that way is.
//!
//! What a guess with a value of the statement can learn is an accepted limit, so the values that
//! the queries hold are the same for both databases. The usual run is short. A long one:
//!
//! ```text
//! QUERY_PASS_FUZZ_ROUNDS=20000 QUERY_PASS_FUZZ_SEED=7 cargo test -p query-pass-testkit \
//!     --test same_answers -- --nocapture
//! ```

mod support;

use mysql_async::prelude::Queryable;
use query_pass_domain::{
    masking::{Masking, Rules, analyse, decide, error_text},
    schema::Catalog,
    statement::{CheckedRead, ReadStatement},
};
use query_pass_testkit::MySql;
use support::{Failure, connect, read_catalog, run};

/// `words` and `numbers` hold every value that a probe could look for. The parts that a mask
/// shows are equal, and so are the order, the length and the repetitions of the values.
const DATABASES: &str = "
    CREATE DATABASE one_db; CREATE DATABASE two_db;
    CREATE TABLE one_db.people (id INT PRIMARY KEY, name VARCHAR(40), email VARCHAR(60),
        card_number VARCHAR(20), birth_date DATE, team VARCHAR(10), score INT);
    CREATE TABLE two_db.people LIKE one_db.people;
    INSERT INTO one_db.people VALUES
        (1, 'Abel', 'abel@example.com', '4110', '1980-04-05', 'red', 5),
        (2, 'Bert', 'bert@example.com', '4210', '1985-01-31', 'red', 9),
        (3, 'Cara', 'cara@example.com', '5101', '1990-12-01', 'blue', 7),
        (4, 'Cara', 'cora@example.com', NULL, '1990-12-01', 'blue', 7),
        (5, NULL, 'dana@example.com', '6010', NULL, 'blue', 1);
    INSERT INTO two_db.people VALUES
        (1, 'Adam', 'adam@example.com', '3710', '1971-07-09', 'red', 5),
        (2, 'Boris', 'boris@example.com', '3910', '1979-11-20', 'red', 9),
        (3, 'Clara', 'clara@example.com', '7610', '1994-02-13', 'blue', 7),
        (4, 'Clara', 'clive@example.com', NULL, '1994-02-13', 'blue', 7),
        (5, NULL, 'dora@example.com', '9010', NULL, 'blue', 1);
    CREATE TABLE one_db.contacts (id INT PRIMARY KEY, person_id INT, contact_email VARCHAR(60),
        note VARCHAR(20));
    CREATE TABLE two_db.contacts LIKE one_db.contacts;
    INSERT INTO one_db.contacts VALUES (1, 1, 'abel@example.com', 'first'),
        (2, 2, 'bert@example.com', 'second'), (3, 2, 'dana@example.com', NULL);
    INSERT INTO two_db.contacts VALUES (1, 1, 'adam@example.com', 'first'),
        (2, 2, 'boris@example.com', 'second'), (3, 2, 'dora@example.com', NULL);
    CREATE TABLE one_db.words (id INT PRIMARY KEY, word VARCHAR(40), num INT);
    CREATE TABLE two_db.words LIKE one_db.words;
    INSERT INTO one_db.words VALUES (1, 'Abel', 4), (2, 'A', 65), (3, 'b', 98), (4, 'Bert', 1980),
        (5, 'abel@example.com', 5), (6, '4110', 1), (7, 'Clara', 97), (8, 'c', 2), (9, '', 0);
    INSERT INTO two_db.words SELECT * FROM one_db.words;
    GRANT ALL ON one_db.* TO app_user@'%'; GRANT ALL ON two_db.* TO app_user@'%';
";

struct Writer(u64);

impl Writer {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 11).unwrap_or_default() % limit
    }

    fn pick(&mut self, all: &[&str]) -> String {
        all[self.below(all.len())].to_owned()
    }

    fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }

    /// `text` with a new expression in the place of every `$` and a condition for every `?`.
    fn fill(&mut self, text: &str, depth: usize) -> String {
        let mut filled = String::new();
        for letter in text.chars() {
            match letter {
                '$' => filled += &self.value(depth),
                '?' => filled += &self.condition(depth),
                other => filled.push(other),
            }
        }
        filled
    }

    fn column(&mut self) -> String {
        self.pick(&[
            "p.name",
            "p.email",
            "p.card_number",
            "p.birth_date",
            "p.name",
            "p.card_number",
            "p.team",
            "p.score",
            "p.id",
            "w.word",
            "w.num",
            "w.id",
            "w.word",
            "c.contact_email",
            "c.note",
        ])
    }

    fn value(&mut self, depth: usize) -> String {
        if depth == 0 || self.one_in(3) {
            return if self.one_in(5) {
                // Each stands before or behind all personal values.
                self.pick(&["''", "'~'", "NULL", "0", "1", "'%'"])
            } else {
                self.column()
            };
        }
        let form = self.pick(&[
            "SUBSTRING($, 1, 1)",
            "SUBSTRING($, w.num, 1)",
            "LEFT($, 1)",
            "ASCII($)",
            "LENGTH($)",
            "LOWER($)",
            "TRIM($)",
            "UPPER(LEFT($, 2))",
            "CONCAT($, $)",
            "CONCAT_WS('-', $, $)",
            "LOCATE($, $)",
            "YEAR($)",
            "MD5($)",
            "REVERSE($)",
            "REPLACE($, $, '')",
            "COALESCE($, $)",
            "IFNULL($, '')",
            "NULLIF($, $)",
            "LEAST($, $)",
            "GREATEST($, $)",
            "FIELD($, 'A', 'B', $)",
            "ELT(1, $, $)",
            "IF(?, $, $)",
            "CASE WHEN ? THEN $ END",
            "CASE $ WHEN $ THEN $ ELSE $ END",
            "($ + 0)",
            "ABS($ - $)",
            "CAST($ AS CHAR)",
            "(?)",
            "JSON_ARRAY($)",
            "(SELECT COUNT(*) FROM words v WHERE v.word = $)",
            "(SELECT MAX(v.num) FROM words v WHERE v.num <= $)",
        ]);
        self.fill(&form, depth - 1)
    }

    fn condition(&mut self, depth: usize) -> String {
        if depth == 0 {
            return self.fill("$ = $", 0);
        }
        let form = self.pick(&[
            "$ = $",
            "$ = $",
            "$ <> $",
            "$ <=> $",
            "$ < $",
            "$ >= $",
            "$ LIKE $",
            "$ LIKE CONCAT($, '%')",
            "$ REGEXP $",
            "$ BETWEEN $ AND $",
            "$ IN ($, $)",
            "$ IN (SELECT v.word FROM words v)",
            "$ NOT IN (SELECT v.name FROM people v WHERE v.name IS NOT NULL)",
            "$ = ANY (SELECT v.word FROM words v)",
            "$ IS NULL",
            "$ IS NOT NULL",
            "NOT (?)",
            "(? AND ?)",
            "(? OR ?)",
            "(? XOR ?)",
            "(?) IS TRUE",
            "($, $) = ($, $)",
            "EXISTS (SELECT 1 FROM words v WHERE v.word = $)",
            "EXISTS (SELECT 1 FROM people v WHERE v.email = $)",
            "$",
        ]);
        self.fill(&form, depth - 1)
    }

    fn item(&mut self) -> String {
        let form = self.pick(&[
            "$",
            "$",
            "p.id",
            "w.word",
            "w.num",
            "p.name",
            "COUNT(*) OVER (PARTITION BY $)",
            "ROW_NUMBER() OVER (ORDER BY $, p.id, w.id, c.id)",
            "DENSE_RANK() OVER (ORDER BY $)",
        ]);
        self.fill(&form, 2)
    }

    fn aggregate(&mut self) -> String {
        let form = self.pick(&[
            "COUNT(*)",
            "COUNT($)",
            "COUNT(DISTINCT $)",
            "COUNT(IF(?, 1, NULL))",
            "SUM($)",
            "MAX($)",
            "MIN($)",
            "GROUP_CONCAT(p.id ORDER BY p.id, w.id)",
            "GROUP_CONCAT($ ORDER BY $, p.id, w.id, c.id)",
            "MAX(w.word)",
        ]);
        self.fill(&form, 2)
    }

    fn from(&mut self) -> String {
        let form = self.pick(&[
            "people p JOIN contacts c ON c.person_id = p.id JOIN words w ON ?",
            "people p JOIN contacts c LEFT JOIN words w ON ?",
            "people p LEFT JOIN contacts c ON c.contact_email = p.email JOIN words w ON ?",
            "people p, words w, contacts c",
            "(SELECT p.id, $ AS name, p.email, p.card_number, p.birth_date, p.team, p.score FROM people p, (SELECT 'A' AS word, 1 AS num, 1 AS id) w, (SELECT '' AS contact_email, '' AS note) c) p JOIN words w JOIN contacts c",
            "people p JOIN (SELECT id, word, word AS name, num FROM words) w USING (name) JOIN contacts c",
        ]);
        self.fill(&form, 2)
    }

    fn query(&mut self) -> String {
        let is_grouped = self.one_in(3);
        let from = self.from();
        let mut sql = "SELECT ".to_owned();
        if self.one_in(5) {
            sql += "DISTINCT ";
        }
        let count = 1 + self.below(3);
        let items: Vec<_> = (0..count)
            .map(|index| {
                let item = if is_grouped {
                    self.aggregate()
                } else {
                    self.item()
                };
                format!("{item} AS i{index}")
            })
            .collect();
        sql += &items.join(", ");
        sql += &format!(" FROM {from}");
        if self.one_in(2) {
            sql += &self.fill(" WHERE ?", 2);
        }
        if is_grouped {
            sql += &self.fill(" GROUP BY $", 2);
            if self.one_in(3) {
                sql += &self.fill(" HAVING MAX($) = MAX($)", 1);
            }
        }
        match self.below(6) {
            0 if !is_grouped => sql += &self.fill(" ORDER BY $, p.id, w.id, c.id LIMIT 3", 2),
            1 => sql += " ORDER BY i0",
            2 => sql += &format!(" UNION SELECT {}", vec!["1"; count].join(", ")),
            3 => sql = format!("SELECT COUNT(*), COUNT(i0), COUNT(DISTINCT i0) FROM ({sql}) t"),
            4 => {
                sql = self.fill(
                    &format!("SELECT w.word FROM words w JOIN ({sql}) p ON p.i0 = w.word"),
                    0,
                )
            }
            _ => {}
        }
        sql
    }
}

fn analysis(sql: &str, catalog: &Catalog, database: &str) -> Option<Decided> {
    let statement = ReadStatement::parse(sql).ok()?;
    let read = CheckedRead::new(statement, catalog, Some(database)).ok()?;
    Some(analyse(&read, catalog))
}

type Decided = query_pass_domain::masking::Analysis;

#[tokio::test]
async fn personal_data_makes_no_difference() {
    let number = |name: &str, default: u64| {
        let text = std::env::var(name).ok();
        text.and_then(|text| text.parse().ok()).unwrap_or(default)
    };
    let rounds = number("QUERY_PASS_FUZZ_ROUNDS", 3000);
    let seed = number("QUERY_PASS_FUZZ_SEED", 1);
    let server = MySql::start().unwrap();
    server.run_as_root(DATABASES).unwrap();
    // One connection for each: the driver keeps prepared statements, and they stay in the
    // database in which they were prepared.
    let mut conns = Vec::new();
    for database in ["one_db", "two_db"] {
        let mut conn = connect(&server).await;
        for sql in [
            "SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci",
            "SET SESSION max_execution_time = 2000, sql_mode = ''",
            &format!("USE {database}"),
        ] {
            conn.query_drop(sql).await.unwrap();
        }
        conns.push((database, conn));
    }
    let catalog = read_catalog(&mut conns[0].1).await;
    let rules = Rules::default();
    let mut writer = Writer(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let (mut answered, mut refused, mut failed) = (0, 0, 0);

    for _ in 0..rounds {
        let sql = writer.query();
        let Some(decided) = analysis(&sql, &catalog, "one_db") else {
            continue;
        };
        // An agent gets a refusal before anything runs.
        if rules.are_evaded_by(&decided) {
            refused += 1;
            continue;
        }
        let mut answers = Vec::new();
        for (database, conn) in &mut conns {
            let analysis = analysis(&sql, &catalog, database).unwrap();
            answers.push(match run(conn, &sql).await {
                Ok((columns, rows)) => {
                    let masking = decide(&analysis, &columns, &rules, false);
                    let names = Masking::names(&columns);
                    let mut rows = masking.apply(rows);
                    if !sql.contains("ORDER BY") {
                        rows.sort_by_key(|row| format!("{row:?}"));
                    }
                    format!("{names:?} {rows:?}")
                }
                Err(Failure::Refused { code, message }) => {
                    failed += 1;
                    error_text(code, &message)
                }
                Err(Failure::Lost) => panic!("the server is gone: {sql}"),
            });
        }
        answered += 1;
        assert_eq!(answers[0], answers[1], "seed {seed}\n{sql}\n");
    }

    println!("{answered} answered, {refused} refused of {rounds}, {failed} errors in both");
    assert!(answered > rounds / 20, "only {answered} were answered");
    assert!(failed < answered, "too many errors: {failed}");
}
