//! Random queries against a real server. Every value names the column it is stored in, so a value
//! in the wrong place gives itself away.
//!
//! The usual run is short. A long one:
//!
//! ```text
//! QUERY_PASS_FUZZ_ROUNDS=20000 QUERY_PASS_FUZZ_SEED=7 cargo test -p query-pass-testkit \
//!     --test random_queries -- --nocapture
//! ```

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    time::Duration,
};

use mysql_async::{Conn, prelude::Queryable};
use query_pass_domain::{
    masking::{Analysis, Kind, Rule, Rules, decide, error_text},
    result::{ResultColumn, Value},
    schema::Catalog,
};
use query_pass_testkit::MySql;
use support::{
    Failure, LABELLED, check_or_reason, connect, is_expected, labels, read_catalog, run,
};

const NAMES: [&str; 7] = ["id", "k", "m", "x", "y", "z", "e"];
/// Names for `WITH` and aliases. Most of them also belong to a table.
const SHARED: [&str; 7] = ["a", "b", "c", "v", "q", "r", "s"];

/// A table in `FROM` with its columns.
type Known = Vec<(String, Vec<String>)>;

/// Writes random queries. Many are valid, and all of them mix up names as much as possible.
struct Writer {
    state: u64,
    /// Without rare forms, so that the analysis has to be exact.
    is_plain: bool,
    tables: Known,
    with_names: Known,
}

impl Writer {
    fn below(&mut self, limit: usize) -> usize {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        usize::try_from(self.state >> 11).unwrap_or_default() % limit
    }

    fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }

    fn pick<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }

    fn query(&mut self, depth: usize, outer: &Known) -> (String, Vec<String>) {
        let outer_names = self.with_names.len();
        let mut sql = String::new();
        if depth > 0 && self.one_in(3) {
            sql += if !self.is_plain && self.one_in(5) {
                "WITH RECURSIVE "
            } else {
                "WITH "
            };
            for index in 0..=self.below(3) {
                let name = if self.is_plain {
                    format!("q{}", self.with_names.len())
                } else {
                    self.pick(&SHARED).to_owned()
                };
                let seen = if self.one_in(4) {
                    outer.clone()
                } else {
                    Known::new()
                };
                let (inner, mut columns) = self.query(depth - 1, &seen);
                let list = self.list(&mut columns);
                let comma = if index > 0 { ", " } else { "" };
                let _ = write!(sql, "{comma}{name}{list} AS ({inner})");
                self.with_names.push((name, columns));
            }
            sql.push(' ');
        }
        let (first, mut columns) = self.select(depth, outer, None);
        sql += &first;
        if self.one_in(6) {
            let operator = self.pick(&["UNION", "UNION ALL", "UNION DISTINCT", "EXCEPT"]);
            let (second, _) = self.select(depth, outer, Some(columns.len()));
            let _ = write!(sql, " {operator} {second}");
        }
        if self.one_in(8) {
            let _ = write!(sql, " ORDER BY {}", 1 + self.below(columns.len().max(1)));
        }
        self.with_names.truncate(outer_names);
        let mut seen = BTreeSet::new();
        columns.retain(|name| seen.insert(name.clone()));
        (sql, columns)
    }

    /// Sometimes renames all columns, as in `t (x, y)`.
    fn list(&mut self, columns: &mut [String]) -> String {
        if columns.is_empty() || columns.len() > NAMES.len() || !self.one_in(3) {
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
        let mut number = 0;
        let tables = 1 + self.below(3) + usize::from(self.one_in(4));
        let (from, tables) = self.joins(depth, tables, &mut number);
        let mut names: Vec<String> = Vec::new();
        let mut items: Vec<String> = Vec::new();
        let wanted = count.unwrap_or(1 + self.below(4));
        while names.len() < wanted {
            match self.below(8) {
                0 | 1 if count.is_none() && items.is_empty() => {
                    items.push("*".to_owned());
                    names.extend(tables.iter().flat_map(|(_, columns)| columns.clone()));
                }
                2 if count.is_none() => {
                    let (table, columns) = tables[self.below(tables.len())].clone();
                    items.push(format!("{table}.*"));
                    names.extend(columns);
                }
                _ => {
                    let expr = self.expr(depth, &tables, outer);
                    let is_free = |name: &&str| !names.iter().any(|used| used == name);
                    let free: Vec<_> = NAMES.into_iter().filter(is_free).collect();
                    let alias = self.pick(if free.is_empty() { &NAMES } else { &free });
                    let written = match self.below(14) {
                        0 => format!("' {alias}'"),
                        1 => alias.to_uppercase(),
                        2 => format!("`{alias}`"),
                        3 => format!("'\\{alias}'"),
                        _ => alias.to_owned(),
                    };
                    items.push(format!("{expr} AS {written}"));
                    names.push(alias.to_owned());
                }
            }
        }
        let distinct = self.pick(&["", "", "DISTINCT "]);
        let mut sql = format!("SELECT {distinct}{} FROM {from}", items.join(", "));
        if self.one_in(6) {
            let mut condition = self.expr(depth, &tables, outer);
            // Its error quotes the value.
            if self.one_in(6) {
                condition = format!("UUID_TO_BIN({condition})");
            }
            let _ = write!(sql, " WHERE {condition} IS NOT NULL");
        }
        if self.one_in(12) {
            let _ = write!(sql, " GROUP BY {}", self.column(&tables, outer));
        }
        if self.one_in(12) {
            let _ = write!(sql, " HAVING {} IS NOT NULL", self.pick(&NAMES));
        }
        (sql, names)
    }

    fn column(&mut self, tables: &Known, outer: &Known) -> String {
        let is_outer = !outer.is_empty() && self.one_in(3);
        let from = if is_outer { outer } else { tables };
        let (table, columns) = &from[self.below(from.len())];
        let column = match columns.as_slice() {
            columns if !columns.is_empty() && !self.one_in(8) => {
                columns[self.below(columns.len())].clone()
            }
            _ => self.pick(&NAMES).to_owned(),
        };
        // An ordinary reference to an outer query names its table.
        if self.is_plain && is_outer {
            return format!("{table}.{column}");
        }
        // A name that several tables have is refused by the server most of the time.
        let owners = tables
            .iter()
            .filter(|(_, columns)| columns.contains(&column))
            .count();
        let limit = if self.is_plain { 11 } else { 24 };
        match self.below(limit) {
            0..=6 if owners == 1 => column,
            10 if !self.is_plain => column,
            11 => format!("app_db.{table}.{column}"),
            12 => format!("other_db.{table}.{column}"),
            _ => format!("{table}.{column}"),
        }
    }

    fn expr(&mut self, depth: usize, tables: &Known, outer: &Known) -> String {
        let column = self.column(tables, outer);
        match self.below(16) {
            0 => format!("CONCAT({column}, {})", self.column(tables, outer)),
            1 => format!("COALESCE({column}, {})", self.column(tables, outer)),
            2 => format!(
                "FIRST_VALUE({column}) OVER (ORDER BY {})",
                self.column(tables, outer)
            ),
            3 => format!("(SELECT {column})"),
            4 => "COUNT(*) OVER ()".to_owned(),
            5 => format!("MAX({column}) OVER ()"),
            6..=8 if depth > 0 => {
                let mut seen = tables.clone();
                seen.extend(outer.iter().cloned());
                let (sql, _) = self.query(depth - 1, &seen);
                if self.one_in(2) {
                    let (sql, _) = self.select(depth - 1, &seen, Some(1));
                    return format!("({sql} LIMIT 1)");
                }
                format!("({sql} LIMIT 1)")
            }
            _ => column,
        }
    }

    /// Joins `count` tables, some of them in parentheses.
    fn joins(&mut self, depth: usize, count: usize, number: &mut usize) -> (String, Known) {
        let mut sql = String::new();
        let mut tables = Known::new();
        let mut left = count;
        // Conditions of joins that are still waiting for theirs: `a JOIN b JOIN c ON 1 ON 1`.
        let mut waiting = 0;
        while left > 0 {
            let group = if !self.is_plain && left > 1 && tables.len() < count - 1 && self.one_in(4)
            {
                2 + self.below(left - 1)
            } else {
                1
            };
            let (table, known) = if group > 1 && group < count {
                let (inner, known) = self.joins(depth, group, number);
                // The parser does not know a comma inside parentheses.
                (format!("({})", inner.replace(" , ", " JOIN ")), known)
            } else {
                *number += 1;
                let (table, known) = self.table(depth, *number, &tables);
                (table, vec![known])
            };
            left -= if group < count { group } else { 1 };
            if tables.is_empty() {
                sql += &table;
            } else {
                self.join(&mut sql, &table, &tables, &known, &mut waiting);
            }
            tables.extend(known);
        }
        sql += &" ON 1".repeat(waiting);
        (sql, tables)
    }

    fn join(
        &mut self,
        sql: &mut String,
        table: &str,
        left: &Known,
        right: &Known,
        waiting: &mut usize,
    ) {
        let kinds = [
            "JOIN",
            "JOIN",
            "INNER JOIN",
            "LEFT JOIN",
            "RIGHT JOIN",
            "CROSS JOIN",
            "STRAIGHT_JOIN",
            ",",
        ];
        let kind = if self.is_plain {
            self.pick(&["JOIN", "JOIN", "LEFT JOIN", "LEFT JOIN", "RIGHT JOIN"])
        } else {
            self.pick(&kinds)
        };
        if kind == "," {
            let _ = write!(sql, " , {table}");
            return;
        }
        let can_be_natural = !["CROSS JOIN", "STRAIGHT_JOIN"].contains(&kind);
        if !self.is_plain && can_be_natural && self.one_in(6) {
            let _ = write!(sql, " NATURAL {kind} {table}");
            return;
        }
        let is_outer = ["LEFT JOIN", "RIGHT JOIN"].contains(&kind);
        if !self.is_plain && self.one_in(3) {
            // Without a condition. An outer join must get one later.
            *waiting += usize::from(is_outer);
            let _ = write!(sql, " {kind} {table}");
            return;
        }
        let names = |tables: &Known| -> BTreeSet<String> {
            tables
                .iter()
                .flat_map(|(_, columns)| columns.clone())
                .collect()
        };
        let (left, right) = (names(left), names(right));
        let mut common: Vec<_> = left.intersection(&right).cloned().collect();
        if self.one_in(2) {
            common.reverse();
        }
        common.truncate(1 + self.below(3));
        if common.is_empty() || self.one_in(3) {
            let _ = write!(sql, " {kind} {table} ON 1");
        } else {
            let _ = write!(sql, " {kind} {table} USING ({})", common.join(", "));
        }
    }

    fn table(
        &mut self,
        depth: usize,
        number: usize,
        before: &Known,
    ) -> (String, (String, Vec<String>)) {
        let shared = self.pick(&SHARED);
        let is_taken = before.iter().any(|(name, _)| name == shared);
        let alias = if !self.is_plain && !is_taken && self.one_in(4) {
            shared.to_owned()
        } else {
            format!("t{number}")
        };
        if !self.is_plain && !before.is_empty() && self.one_in(12) {
            let source = self.column(before, &Known::new());
            let name = self.pick(&NAMES);
            let table = format!(
                "JSON_TABLE(JSON_ARRAY({source}), '$[*]' COLUMNS ({name} VARCHAR(60) PATH '$')) AS {alias}"
            );
            return (table, (alias, vec![name.to_owned()]));
        }
        if depth > 0 && self.one_in(3) {
            let (sql, mut columns) = self.query(depth - 1, &Known::new());
            let list = self.list(&mut columns);
            return (format!("({sql}) AS {alias}{list}"), (alias, columns));
        }

        if !self.with_names.is_empty() && self.one_in(2) {
            let place = self.below(self.with_names.len());
            let (name, columns) = self.with_names[place].clone();
            return self.with_alias(name, alias, columns);
        }
        let place = self.below(self.tables.len());
        let (name, columns) = self.tables[place].clone();
        self.with_alias(name, alias, columns)
    }

    fn with_alias(
        &mut self,
        name: String,
        alias: String,
        columns: Vec<String>,
    ) -> (String, (String, Vec<String>)) {
        if !self.is_plain && self.one_in(6) {
            let short = name.rsplit('.').next().unwrap_or_default().to_owned();
            return (name, (short, columns));
        }
        (format!("{name} AS {alias}"), (alias, columns))
    }
}

/// Tables and views as the writer names them, with their visible columns.
fn known_tables(catalog: &Catalog) -> Known {
    let labelled =
        |name: &str| ["a", "b", "c", "d", "v", "w"].contains(&name) || name.starts_with("rv");
    let mut known = Known::new();
    for database in &catalog.databases {
        for table in database.tables.iter().filter(|table| labelled(&table.name)) {
            let visible = table.columns.iter().filter(|column| !column.invisible);
            let columns: Vec<_> = visible.map(|column| column.name.clone()).collect();
            if database.name == "app_db" {
                known.push((table.name.clone(), columns.clone()));
            }
            known.push((format!("{}.{}", database.name, table.name), columns));
        }
    }
    known
}

#[derive(Debug, Default)]
struct Seen {
    refused_by_rules: BTreeMap<String, usize>,
    refused_by_server: BTreeMap<u16, usize>,
    answered: usize,
    rare: usize,
    /// Values whose label was compared with the analysis.
    compared: usize,
    /// Values shown although some column of the query was masked.
    shown_next_to_masked: usize,
    /// Errors of the server that quoted a value from a table.
    errors_with_values: usize,
}

/// The analysis must be exact for everything that is not a rare form.
fn wrong_origin(
    analysis: &Analysis,
    rows: &[Vec<Value>],
    width: usize,
    seen: &mut Seen,
) -> Option<String> {
    if analysis.has_rare_form {
        seen.rare += 1;
        return None;
    }
    let origins = analysis.columns.as_ref()?;
    if origins.len() != width {
        return Some(format!("{} columns instead of {width}", origins.len()));
    }
    for (index, origin) in origins.iter().enumerate() {
        for value in rows.iter().map(|row| &row[index]) {
            let Value::Text(text) = value else { continue };
            for label in labels(text) {
                seen.compared += 1;
                if !is_expected(origin, &label) {
                    return Some(format!("column {index} holds {label:?}, not {origin:?}"));
                }
            }
        }
    }
    None
}

/// Whatever the form, a masked column must never be shown. Each name is masked in turn, once in
/// every table and once with an exception for `app_db.a`.
fn leak(
    analysis: &Analysis,
    columns: &[ResultColumn],
    rows: &[Vec<Value>],
    seen: &mut Seen,
) -> Option<String> {
    for name in NAMES {
        for exception in [None, Some(format!("app_db.a.{name}"))] {
            let rules = Rules {
                rules: vec![Rule {
                    pattern: name.parse().ok()?,
                    kind: Kind::Secret,
                }],
                exceptions: exception.iter().flat_map(|text| text.parse()).collect(),
            };
            let shown = decide(analysis, columns, &rules, false).apply(rows.to_vec());
            for value in shown.iter().flatten() {
                let Value::Text(text) = value else { continue };
                let is_masked = |(table, column): &(String, String)| {
                    column == name && (exception.is_none() || table != "a")
                };
                if let Some(label) = labels(text).iter().find(|label| is_masked(label)) {
                    return Some(format!("{label:?} is shown, exception {exception:?}"));
                }
                seen.shown_next_to_masked += usize::from(rules.touches_masked(analysis));
            }
        }
    }
    None
}

async fn prepare(writer: &mut Writer, views: usize) -> (MySql, Conn, Catalog) {
    let server = MySql::start().unwrap();
    server.run_as_root(LABELLED).unwrap();
    let mut conn = connect(&server).await;
    conn.query_drop("SET NAMES utf8mb4 COLLATE utf8mb4_0900_ai_ci")
        .await
        .unwrap();
    // Many servers run without ONLY_FULL_GROUP_BY, and more queries are valid then.
    conn.query_drop("SET SESSION sql_mode = ''").await.unwrap();
    conn.query_drop("SET SESSION max_execution_time = 1000")
        .await
        .unwrap();
    let catalog = read_catalog(&mut conn).await;
    writer.tables = known_tables(&catalog);

    // Views made of the same random queries. Many are not valid.
    for number in 0..views {
        let (sql, _) = writer.query(1, &Known::new());
        // Only an answer of the server is expected here, good or bad.
        let _ = conn
            .query_drop(format!("CREATE VIEW app_db.rv{number} AS {sql}"))
            .await;
        if conn.ping().await.is_err() {
            conn = connect(&server).await;
        }
    }
    let catalog = read_catalog(&mut conn).await;
    writer.tables = known_tables(&catalog);
    // The rules refuse a view with a definition that the parser cannot read. There are many here.
    let is_usable =
        |name: &str| check_or_reason(&format!("SELECT 1 FROM {name}"), &catalog).is_ok();
    writer.tables.retain(|(name, _)| is_usable(name));
    (server, conn, catalog)
}

#[tokio::test]
async fn random_queries_never_show_a_masked_value() {
    let number = |name: &str, default: u64| {
        let value = std::env::var(name).ok().and_then(|text| text.parse().ok());
        value.unwrap_or(default)
    };
    let rounds = number("QUERY_PASS_FUZZ_ROUNDS", 2_000);
    let mut writer = Writer {
        state: number("QUERY_PASS_FUZZ_SEED", 2026).max(1),
        is_plain: false,
        tables: Known::new(),
        with_names: Known::new(),
    };
    let (mut server, mut conn, mut catalog) = prepare(&mut writer, 80).await;
    let views = writer
        .tables
        .iter()
        .filter(|(name, _)| name.starts_with("rv"))
        .count();
    let mut seen = Seen::default();
    let mut problems = Vec::new();

    for _ in 0..rounds {
        // Joins without a condition give thousands of rows, and a few of them tell enough.
        writer.is_plain = writer.one_in(2);
        let depth = writer.below(3);
        let sql = writer.query(depth, &Known::new()).0 + " LIMIT 20";
        let analysis = match check_or_reason(&sql, &catalog) {
            Ok((analysis, _)) => analysis,
            Err(reason) => {
                let reason = reason
                    .split([':', '0', '1', '2', '3'])
                    .next()
                    .unwrap()
                    .to_owned();
                *seen.refused_by_rules.entry(reason).or_default() += 1;
                continue;
            }
        };
        match run(&mut conn, &sql).await {
            Ok((columns, rows)) => {
                seen.answered += 1;
                let wrong = wrong_origin(&analysis, &rows, columns.len(), &mut seen);
                let wrong = wrong.or_else(|| leak(&analysis, &columns, &rows, &mut seen));
                problems.extend(wrong.map(|problem| format!("{problem}\n{sql}")));
            }
            Err(Failure::Refused { code, message }) => {
                *seen.refused_by_server.entry(code).or_default() += 1;
                seen.errors_with_values += usize::from(!labels(&message).is_empty());
                let text = error_text(code, &message);
                if !labels(&text).is_empty() {
                    problems.push(format!("an error shows a value: {text}\n{sql}"));
                }
            }
            Err(Failure::Lost) => {
                problems.push(format!("the server is gone\n{sql}"));
                std::mem::forget(server);
                tokio::time::sleep(Duration::from_millis(500)).await;
                (server, conn, catalog) = prepare(&mut writer, 80).await;
            }
        }
        if problems.len() >= 10 {
            break;
        }
    }

    println!("{views} views, {seen:?}, {} problems", problems.len());
    assert!(problems.is_empty(), "{}", problems.join("\n\n"));
    // How many of them are usable depends on the seed.
    assert!(views > 3, "{views}");
    assert!(
        seen.answered * 8 > usize::try_from(rounds).unwrap(),
        "{seen:?}"
    );
    assert!(seen.compared > 0 && seen.rare > 0, "{seen:?}");
    assert!(seen.errors_with_values > 0, "{seen:?}");
    conn.disconnect().await.unwrap();
    server.stop().unwrap();
}
