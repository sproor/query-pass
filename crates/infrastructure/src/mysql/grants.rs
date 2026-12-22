//! Reads the answer of `SHOW GRANTS`. It is needed only for rights that
//! `information_schema.COLUMNS` does not show: deleting rows and changing the structure.

use std::collections::BTreeSet;

use query_pass_domain::statement::Right;

/// Where a grant applies. Names of databases are patterns, as in `GRANT`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    Everywhere,
    Database(String),
    Table(String, String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Grant {
    place: Place,
    rights: BTreeSet<Right>,
    /// Some right covers whole tables and not only named columns.
    whole_tables: bool,
    /// A partial revoke: the rights are taken away from the wider grant.
    is_revoke: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Grants {
    grants: Vec<Grant>,
    /// Lines that were not understood. Their rights are missing, so automatic selection does not
    /// rely on them.
    pub(super) unknown: usize,
}

impl Grants {
    pub(super) fn parse<'a>(lines: impl IntoIterator<Item = &'a str>) -> Self {
        let mut grants = Self::default();
        for line in lines {
            match parse_line(line) {
                Some(found) => grants.grants.extend(found),
                None => grants.unknown += 1,
            }
        }
        grants
    }

    pub(super) fn in_database(&self, database: &str) -> BTreeSet<Right> {
        self.rights(|place| match place {
            Place::Everywhere => true,
            Place::Database(pattern) => matches(pattern, database),
            Place::Table(..) => false,
        })
    }

    pub(super) fn on_table(&self, database: &str, table: &str) -> BTreeSet<Right> {
        self.rights(|place| covers(place, database, table))
    }

    /// Whether the login sees every column of the table.
    pub(super) fn sees_whole_table(&self, database: &str, table: &str) -> bool {
        self.grants.iter().any(|grant| {
            !grant.is_revoke && grant.whole_tables && covers(&grant.place, database, table)
        })
    }

    fn rights(&self, applies: impl Fn(&Place) -> bool) -> BTreeSet<Right> {
        let of = |place: &Place, is_revoke: bool| {
            let same = |grant: &&Grant| grant.is_revoke == is_revoke && grant.place == *place;
            let grants = self.grants.iter().filter(same);
            grants
                .flat_map(|grant| grant.rights.clone())
                .collect::<BTreeSet<_>>()
        };
        let mut rights = BTreeSet::new();
        for grant in self.grants.iter().filter(|grant| applies(&grant.place)) {
            // Only rights that apply everywhere can be revoked for one database.
            if !grant.is_revoke && grant.place != Place::Everywhere {
                rights.extend(&grant.rights);
            }
        }
        let mut wide = of(&Place::Everywhere, false);
        for grant in self
            .grants
            .iter()
            .filter(|grant| grant.is_revoke && applies(&grant.place))
        {
            wide.retain(|right| !grant.rights.contains(right));
        }
        rights.extend(wide);
        rights
    }
}

fn covers(place: &Place, database: &str, table: &str) -> bool {
    match place {
        Place::Everywhere => true,
        Place::Database(pattern) => matches(pattern, database),
        Place::Table(known, name) => known == database && name == table,
    }
}

/// `None` if the line is not understood. A line that gives no rights on tables, such as a role,
/// gives no grant.
fn parse_line(line: &str) -> Option<Option<Grant>> {
    let mut words = Words(line);
    let is_revoke = match words.next()? {
        Word::Plain(word) if word == "GRANT" => false,
        Word::Plain(word) if word == "REVOKE" => true,
        _ => return None,
    };

    let mut rights = BTreeSet::new();
    let mut whole_tables = false;
    let mut name = String::new();
    let mut has_columns = false;
    loop {
        let word = words.next()?;
        let ends = matches!(&word, Word::Symbol(','))
            || matches!(&word, Word::Plain(word) if word == "ON");
        if ends {
            let found = rights_named(&name);
            whole_tables |= !has_columns && shows_columns(&name);
            // Rights to columns are read from the columns themselves.
            if !has_columns {
                rights.extend(found);
            }
            name.clear();
            has_columns = false;
            if word == Word::Symbol(',') {
                continue;
            }
            break;
        }
        match word {
            Word::Plain(word) => {
                if !name.is_empty() {
                    name.push(' ');
                }
                name += &word;
            }
            Word::Symbol('(') => {
                has_columns = true;
                while words.next()? != Word::Symbol(')') {}
            }
            // `GRANT `app_role`@`%` TO ...`
            Word::Quoted(_) if name.is_empty() && !is_revoke => return Some(None),
            _ => return None,
        }
    }

    let place = match (words.next()?, words.next()?, words.next()) {
        (Word::Symbol('*'), Word::Symbol('.'), Some(Word::Symbol('*'))) => Place::Everywhere,
        (Word::Quoted(database), Word::Symbol('.'), Some(Word::Symbol('*'))) => {
            Place::Database(database)
        }
        (Word::Quoted(database), Word::Symbol('.'), Some(Word::Quoted(table))) => {
            Place::Table(database, table)
        }
        // Rights on routines and other logins have nothing to do with tables.
        (Word::Plain(kind), ..) if ["PROCEDURE", "FUNCTION"].contains(&kind.as_str()) => {
            return Some(None);
        }
        (Word::Quoted(_), Word::Symbol('@'), _) => return Some(None),
        _ => return None,
    };
    Some(Some(Grant {
        place,
        rights,
        whole_tables,
        is_revoke,
    }))
}

fn rights_named(name: &str) -> Vec<Right> {
    match name {
        "SELECT" => vec![Right::Select],
        "INSERT" => vec![Right::Insert],
        "UPDATE" => vec![Right::Update],
        "DELETE" => vec![Right::Delete],
        "CREATE" => vec![Right::Create],
        "DROP" => vec![Right::Drop],
        "ALTER" => vec![Right::Alter],
        "INDEX" => vec![Right::Index],
        "CREATE VIEW" => vec![Right::CreateView],
        "REFERENCES" => vec![Right::References],
        "ALL PRIVILEGES" | "ALL" => vec![
            Right::Select,
            Right::Insert,
            Right::Update,
            Right::Delete,
            Right::Create,
            Right::Drop,
            Right::Alter,
            Right::Index,
            Right::CreateView,
            Right::References,
        ],
        _ => Vec::new(),
    }
}

/// Whether a right on a table makes all its columns visible.
fn shows_columns(name: &str) -> bool {
    matches!(
        name,
        "SELECT" | "INSERT" | "UPDATE" | "REFERENCES" | "ALL PRIVILEGES" | "ALL"
    )
}

/// Compares a name with a pattern, where `%` is any text, `_` any character and `\` takes away
/// that meaning.
fn matches(pattern: &str, name: &str) -> bool {
    let mut rest = pattern.chars();
    match rest.next() {
        None => name.is_empty(),
        Some('%') => {
            let ends = name.char_indices().map(|(index, _)| index);
            let mut ends = ends.chain(std::iter::once(name.len()));
            ends.any(|index| matches(rest.as_str(), &name[index..]))
        }
        Some(first) => {
            let mut name = name.chars();
            let same = match (first, name.next()) {
                (_, None) => false,
                ('_', Some(_)) => true,
                ('\\', Some(found)) => rest.next() == Some(found),
                (wanted, Some(found)) => wanted == found,
            };
            same && matches(rest.as_str(), name.as_str())
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Word {
    Plain(String),
    Quoted(String),
    Symbol(char),
}

struct Words<'a>(&'a str);

impl Iterator for Words<'_> {
    type Item = Word;

    fn next(&mut self) -> Option<Word> {
        self.0 = self.0.trim_start();
        let first = self.0.chars().next()?;
        if matches!(first, '`' | '"' | '\'') {
            return self.quoted(first).map(Word::Quoted);
        }
        let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if !is_part(first) {
            self.0 = &self.0[first.len_utf8()..];
            return Some(Word::Symbol(first));
        }
        let end = self.0.find(|c| !is_part(c)).unwrap_or(self.0.len());
        let (word, rest) = self.0.split_at(end);
        self.0 = rest;
        Some(Word::Plain(word.to_owned()))
    }
}

impl Words<'_> {
    /// A quote inside is written twice. `None` if the closing one is missing.
    fn quoted(&mut self, quote: char) -> Option<String> {
        let mut text = String::new();
        let mut rest = &self.0[1..];
        loop {
            let (part, after) = rest.split_once(quote)?;
            text += part;
            match after.strip_prefix(quote) {
                Some(after) => {
                    text.push(quote);
                    rest = after;
                }
                None => {
                    self.0 = after;
                    return Some(text);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use Right::{Alter, Create, Delete, Drop, Insert, Select};

    fn grants(lines: &[&str]) -> Grants {
        let grants = Grants::parse(lines.iter().copied());
        assert_eq!(grants.unknown, 0, "{lines:?}");
        grants
    }

    #[test]
    fn rights_come_from_every_level() {
        let grants = grants(&[
            "GRANT USAGE ON *.* TO `app_user`@`%`",
            "GRANT SELECT, DELETE, CREATE ON `app_db`.* TO `app_user`@`%` WITH GRANT OPTION",
            "GRANT ALTER, DROP ON `other_db`.`orders` TO `app_user`@`%`",
            "GRANT `app_role`@`%`,`app_role`@`localhost` TO `app_user`@`%`",
            "GRANT EXECUTE ON PROCEDURE `app_db`.`p` TO `app_user`@`%`",
            "GRANT PROXY ON ``@`` TO `app_user`@`localhost` WITH GRANT OPTION",
            "GRANT BACKUP_ADMIN,CLONE_ADMIN ON *.* TO `app_user`@`%`",
        ]);

        assert_eq!(
            grants.in_database("app_db"),
            [Select, Delete, Create].into()
        );
        assert_eq!(
            grants.on_table("app_db", "users"),
            [Select, Delete, Create].into()
        );
        assert_eq!(grants.on_table("other_db", "orders"), [Alter, Drop].into());
        assert!(grants.on_table("other_db", "users").is_empty());
        assert!(grants.in_database("other_db").is_empty());
    }

    #[test]
    fn all_privileges_hold_every_right() {
        let grants = grants(&["GRANT ALL PRIVILEGES ON `app_db`.* TO `app_user`@`%`"]);

        assert_eq!(grants.in_database("app_db").len(), 10);
    }

    #[test]
    fn rights_to_columns_do_not_show_the_whole_table() {
        let grants = grants(&[
            "GRANT SELECT (`id`, `na``me`), INSERT (`id`) ON `app_db`.`users` TO `app_user`@`%`",
            "GRANT SELECT (`id`), INSERT ON `app_db`.`orders` TO `app_user`@`%`",
        ]);

        assert!(!grants.sees_whole_table("app_db", "users"));
        assert!(grants.on_table("app_db", "users").is_empty());
        assert!(grants.sees_whole_table("app_db", "orders"));
        assert_eq!(grants.on_table("app_db", "orders"), [Insert].into());
    }

    #[test]
    fn a_partial_revoke_takes_a_wide_right_away() {
        let grants = grants(&[
            "GRANT SELECT, DELETE ON *.* TO `app_user`@`%`",
            "GRANT DELETE ON `other_db`.`logs` TO `app_user`@`%`",
            "REVOKE DELETE ON `other_db`.* FROM `app_user`@`%`",
        ]);

        assert_eq!(grants.on_table("app_db", "users"), [Select, Delete].into());
        assert_eq!(grants.on_table("other_db", "users"), [Select].into());
        assert_eq!(grants.on_table("other_db", "logs"), [Select, Delete].into());
    }

    #[test]
    fn database_names_are_patterns() {
        assert!(matches("app%", "app_db"));
        assert!(matches("%", "app_db"));
        assert!(matches("app\\_db", "app_db"));
        assert!(!matches("app\\_db", "app1db"));
        assert!(matches("app_db", "app1db"));
        assert!(!matches("app", "app_db"));
        assert!(!matches("app_db%x", "app_db"));
    }

    #[test]
    fn a_line_that_is_not_understood_gives_no_rights() {
        let grants = Grants::parse([
            "GRANT DELETE ON SOMETHING NEW `app_db` TO `app_user`@`%`",
            "GRANT DELETE ON `app_db",
            "DENY DELETE ON `app_db`.* TO `app_user`@`%`",
            "",
        ]);

        assert_eq!(grants.unknown, 4);
        assert!(grants.in_database("app_db").is_empty());
    }
}
