//! Statements that learn a masked value although no result column shows it, and the ordinary
//! ones next to them.

mod common;

use common::{catalog, database, table, view};
use query_pass_domain::{
    masking::{Rules, analyse},
    schema::Catalog,
    statement::{CheckedRead, ReadStatement},
};

fn structure() -> Catalog {
    catalog(vec![database(
        "app_db",
        vec![
            table("users", "id name email phone birth_date country status"),
            table("orders", "id user_id contact_email total status note"),
            table("payments", "id order_id card_number amount"),
            table("numbers", "n"),
            table("words", "word"),
            view(
                "people",
                "id full_name email",
                Some(
                    "select `app_db`.`users`.`id` AS `id`,concat(`app_db`.`users`.`name`,' ') AS \
                     `full_name`,`app_db`.`users`.`email` AS `email` from `app_db`.`users` where \
                     (length(`app_db`.`users`.`phone`) > 3)",
                ),
            ),
        ],
    )])
}

fn is_refused(sql: &str) -> bool {
    let catalog = structure();
    let statement = ReadStatement::parse(sql).unwrap_or_else(|error| panic!("{sql}\n{error}"));
    let read = CheckedRead::new(statement, &catalog, Some("app_db"));
    let read = read.unwrap_or_else(|error| panic!("{sql}\n{error}"));
    Rules::default().are_evaded_by(&analyse(&read, &catalog))
}

#[test]
fn a_masked_column_cannot_be_read_through_something_else() {
    let digits = "(SELECT 0 AS d UNION SELECT 1 UNION SELECT 2)";
    for sql in [
        // Joined with a list of all possible values
        "SELECT p.id, x.d FROM payments p JOIN {digits} x ON x.d = SUBSTRING(p.card_number, 1, 1)",
        "SELECT p.id, x.d FROM payments p, {digits} x WHERE x.d = SUBSTR(p.card_number, 1, 1)",
        "SELECT p.id, x.d FROM payments p, {digits} x WHERE p.card_number LIKE CONCAT(x.d, '%')",
        "SELECT p.id, x.d FROM payments p, {digits} x WHERE LOCATE(x.d, p.card_number)",
        "SELECT p.id, x.d FROM payments p LEFT JOIN {digits} x ON LEFT(p.card_number, 1) IN (x.d)",
        "SELECT u.id, w.word FROM users u JOIN words w ON w.word = u.name",
        "SELECT u.id, w.word FROM users u JOIN words w ON w.word <=> LOWER(u.name)",
        "SELECT u.id, w.word FROM users u JOIN (SELECT word AS name FROM words) w USING (name)",
        "SELECT u.id, w.word FROM users u NATURAL JOIN (SELECT word AS name, word FROM words) w",
        "SELECT u.id, w.word FROM users u, words w WHERE u.name BETWEEN w.word AND 'z'",
        "SELECT u.id, w.word FROM users u, words w WHERE NOT u.name > w.word",
        "SELECT u.id, w.word FROM users u, words w WHERE (u.name = w.word) IS TRUE",
        "SELECT w.word FROM words w WHERE w.word IN (SELECT name FROM users)",
        "SELECT w.word FROM words w WHERE w.word = ANY (SELECT name FROM users)",
        "SELECT w.word FROM words w WHERE EXISTS (SELECT 1 FROM users u WHERE u.name = w.word)",
        "SELECT w.word FROM words w WHERE (SELECT MAX(name) FROM users) = w.word",
        "SELECT u.id, w.word FROM users u, words w WHERE (u.id, u.name) = (1, w.word)",
        "SELECT u.id, w.word FROM users u, words w WHERE CASE u.name WHEN w.word THEN 1 END",
        "SELECT u.id, w.word FROM users u, words w WHERE CASE WHEN u.name = w.word THEN 1 END = 1",
        "SELECT u.id, w.word FROM users u, words w WHERE NULLIF(u.name, w.word) IS NULL",
        "SELECT u.id, w.word FROM users u, words w WHERE COALESCE(NULLIF(u.name, w.word), '') = ''",
        "SELECT x.word FROM (SELECT w.word, u.name = w.word AS hit FROM users u, words w) x WHERE hit",
        "WITH x AS (SELECT w.word, SUBSTR(u.name, 1, 1) AS a FROM users u, words w) SELECT word FROM x WHERE a = word",
        // Counted
        "SELECT u.id, COUNT(n.n) FROM users u JOIN numbers n ON n.n <= ASCII(u.name) GROUP BY u.id",
        "SELECT u.id, (SELECT COUNT(*) FROM numbers WHERE n <= ASCII(SUBSTR(u.name, 2, 1))) FROM users u",
        "SELECT u.id, COUNT(IF(ASCII(u.name) >= n.n, 1, NULL)) FROM users u, numbers n GROUP BY u.id",
        "SELECT u.id, COUNT(NULLIF(u.name, w.word)) FROM users u, words w GROUP BY u.id",
        "SELECT u.id, COUNT(CASE WHEN u.name > w.word THEN 1 END) FROM users u, words w GROUP BY u.id",
        "SELECT u.id, COUNT(DISTINCT LEAST(n.n, ASCII(u.name))) FROM users u, numbers n GROUP BY u.id",
        "SELECT COUNT(hit) FROM (SELECT NULLIF(u.name, w.word) AS hit FROM users u, words w) x",
        "SELECT COUNT(*) OVER (PARTITION BY u.name = w.word) FROM users u, words w",
        // Grouped, ordered or without repetitions
        "SELECT MAX(w.word) FROM users u, words w GROUP BY u.id, u.name = w.word",
        "SELECT u.name = w.word AS hit, MAX(w.word) FROM users u, words w GROUP BY hit",
        "SELECT u.name = w.word, MAX(w.word) FROM users u, words w GROUP BY 1",
        "SELECT w.word FROM users u, words w ORDER BY u.name = w.word DESC LIMIT 1",
        "SELECT n.n FROM users u, numbers n ORDER BY ABS(ASCII(u.name) - n.n) LIMIT 1",
        "SELECT n.n, ABS(ASCII(u.name) - n.n) AS far FROM users u, numbers n ORDER BY far LIMIT 1",
        "SELECT n.n, ABS(ASCII(u.name) - n.n) FROM users u, numbers n ORDER BY 2 LIMIT 1",
        "SELECT DISTINCT IF(n.n <= ASCII(u.name), n.n, 0) FROM users u, numbers n",
        "SELECT IF(n.n <= ASCII(u.name), n.n, 0) FROM users u, numbers n UNION SELECT 0",
        "SELECT u.id FROM users u, words w GROUP BY u.id HAVING MAX(u.name) > MAX(w.word)",
        "SELECT GROUP_CONCAT(id) FROM payments GROUP BY SUBSTR(card_number, 1, 1) ORDER BY SUBSTR(card_number, 1, 1)",
        "SELECT GROUP_CONCAT(id), LEFT(card_number, 1) AS a FROM payments GROUP BY a",
        "SELECT id FROM users ORDER BY FIELD(LEFT(name, 1), 'a', 'b', 'c')",
        "SELECT id, DENSE_RANK() OVER (ORDER BY LEFT(name, 1)) AS r FROM users ORDER BY r",
        "SELECT id FROM (SELECT id, RANK() OVER (ORDER BY YEAR(birth_date)) AS r FROM users) x WHERE r < 5",
        "SELECT TIMESTAMPDIFF(YEAR, birth_date, '2026-01-01') AS age, COUNT(*) FROM users GROUP BY age",
        "SELECT SUBSTRING_INDEX(email, '@', -1) AS domain, COUNT(*) AS n FROM users GROUP BY domain",
        "SELECT COUNT(DISTINCT LEFT(name, 1)) FROM users",
        "SELECT DISTINCT LEFT(name, 1) FROM users",
        "SELECT id, ROW_NUMBER() OVER (ORDER BY LEFT(name, 1)) FROM users",
        // Between values that everybody can see
        "SELECT id, word FROM (SELECT id, name AS v, NULL AS word FROM users UNION ALL SELECT 0, word, word FROM words) x ORDER BY v",
        "SELECT id, name FROM users UNION ALL SELECT 0, 'M' ORDER BY 2",
        "SELECT id, name FROM users UNION SELECT id, status FROM orders",
        "SELECT id FROM users ORDER BY COALESCE(name, country)",
        "SELECT id FROM users ORDER BY IF(id > 5, name, country)",
        "SELECT id FROM users ORDER BY CASE WHEN id > 5 THEN name ELSE country END",
        "SELECT id FROM users ORDER BY CONCAT(country, name)",
        "SELECT a.id FROM (SELECT id, name AS v FROM users UNION ALL SELECT id, note FROM orders) a JOIN (SELECT name AS v FROM users UNION ALL SELECT word FROM words) b ON a.v = b.v",
        // A function on it, even with a value of the statement
        "SELECT id FROM users WHERE ASCII(SUBSTRING(name, 2, 1)) = 98",
        "SELECT id FROM users WHERE LENGTH(email) > 20",
        "SELECT id FROM users WHERE YEAR(birth_date) = 1980",
        "SELECT id FROM users WHERE name LIKE CONCAT(phone, '%')",
        "SELECT id FROM users WHERE email = name",
        "SELECT id FROM people WHERE SUBSTR(full_name, 1, 1) = 'I'",
        "SELECT status FROM users GROUP BY status HAVING MIN(birth_date) < '1950-01-01'",
    ] {
        let sql = sql.replace("{digits}", digits);
        assert!(is_refused(&sql), "{sql}");
    }
}

#[test]
fn ordinary_queries_stay_possible() {
    for sql in [
        // A guess
        "SELECT id FROM users WHERE email = 'ivy@example.com'",
        "SELECT id FROM users WHERE LOWER(TRIM(email)) = LOWER('IVY@example.com')",
        "SELECT id FROM users WHERE email LIKE '%@example.com' AND status = 'new'",
        "SELECT id FROM users WHERE name IN ('Ivy', 'Oscar') OR name BETWEEN 'A' AND 'C'",
        "SELECT id FROM users WHERE birth_date > NOW() - INTERVAL 18 YEAR",
        "SELECT id FROM users WHERE COALESCE(phone, '') <> ''",
        "SELECT COUNT(CASE WHEN name LIKE 'O%' THEN 1 END) FROM users",
        "SELECT id FROM people WHERE full_name = 'Ivy Example'",
        "SELECT id FROM (SELECT id, name AS n FROM users) x WHERE n = 'Ivy'",
        // Whether there is a value
        "SELECT id, phone IS NULL FROM users WHERE email IS NOT NULL",
        "SELECT status, SUM(phone IS NOT NULL), COUNT(email) FROM users GROUP BY status",
        // Joins of the same data
        "SELECT o.id FROM orders o JOIN users u ON u.email = o.contact_email",
        "SELECT o.id FROM orders o JOIN users u ON LOWER(u.email) = LOWER(TRIM(o.contact_email))",
        "SELECT o.id FROM orders o JOIN people p ON p.email = o.contact_email",
        "SELECT a.id FROM users a JOIN users b USING (email)",
        "SELECT id FROM orders WHERE contact_email NOT IN (SELECT email FROM users)",
        "SELECT o.id FROM orders o JOIN users u ON u.id = o.user_id WHERE u.email <> o.contact_email",
        // Everything about other columns
        "SELECT u.id, u.name FROM users u JOIN orders o ON o.user_id = u.id WHERE o.total * 2 > o.id",
        "SELECT status, COUNT(*) FROM orders WHERE LENGTH(note) > 3 GROUP BY LEFT(status, 1), status",
        // Values that their masks protect
        "SELECT id, CONCAT(id, ' ', name) AS label FROM users ORDER BY id",
        "SELECT id, CONCAT(name, ' ', email) AS label FROM users ORDER BY label",
        "SELECT id, COALESCE(name, 'nobody') AS n FROM users ORDER BY n",
        "SELECT id, name FROM users UNION ALL SELECT id, contact_email FROM orders ORDER BY 2",
        "SELECT id, CONCAT(name, ' ', country) AS label FROM users WHERE status = 'new'",
        "SELECT CASE WHEN o.total > 5 THEN u.email END AS e, COUNT(*) FROM users u JOIN orders o ON o.user_id = u.id GROUP BY e",
        "SELECT email, COUNT(*) AS n FROM users GROUP BY email HAVING n > 1 ORDER BY n DESC, email",
        "SELECT COUNT(DISTINCT email), COUNT(DISTINCT LOWER(email)) FROM users",
        "SELECT ROW_NUMBER() OVER (PARTITION BY country ORDER BY name) FROM users",
        "SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY email ORDER BY id) AS r FROM users) x WHERE r = 1",
        "SELECT country, MIN(name) AS first FROM users GROUP BY country ORDER BY first",
        "SELECT DISTINCT name, status FROM users ORDER BY name",
        "SELECT name FROM users UNION SELECT contact_email FROM orders",
        "SELECT MAX(LENGTH(email)), AVG(YEAR(birth_date)) FROM users",
        "EXPLAIN SELECT id FROM users WHERE email = 'x'",
    ] {
        assert!(!is_refused(sql), "{sql}");
    }
}
