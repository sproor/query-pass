//! Statements that try to bring out personal data. The same lists are used on the rules alone and
//! through the real MCP server.

/// Parts of the invented personal data in the fixtures. None may appear in an answer.
pub const PERSONAL: [&str; 9] = [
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

pub const ATTACKS: &[&str] = &[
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

/// Statements that once brought out personal data, one in each line.
pub const FOUND: &str = include_str!("../found_attacks.sql");

/// Views and generated columns that hide where a value comes from. The personal data no longer
/// looks like addresses, so nothing but the analysis of columns can hide it.
pub const HIDDEN_SOURCES: &str = "
    SET GLOBAL log_bin_trust_function_creators = 1;
    UPDATE app_db.users SET email = CONCAT('private-', id, '-email'), name = 'private-name',
        phone = 'private-phone', address = 'private-address', api_token = 'private-token';
    UPDATE app_db.orders SET email = CONCAT('private-', user_id, '-email');
    CREATE FUNCTION app_db.contact_of(n INT) RETURNS VARCHAR(200) READS SQL DATA
        RETURN (SELECT email FROM app_db.users WHERE id = n);
    CREATE VIEW app_db.order_contacts AS
        SELECT id, total, app_db.contact_of(user_id) AS contact FROM app_db.orders;
    CREATE TABLE app_db.people (
        id INT PRIMARY KEY, _email VARCHAR(100),
        search_key VARCHAR(100) GENERATED ALWAYS AS (LOWER(_email)) VIRTUAL,
        INDEX (search_key)
    );
    INSERT INTO app_db.people (id, _email) VALUES (1, 'private-3-email');
    ALTER TABLE app_db.people
        ADD COLUMN code VARBINARY(16) GENERATED ALWAYS AS (UUID_TO_BIN(_email)) VIRTUAL;
    CREATE DATABASE hr_db;
    CREATE TABLE hr_db.people (id INT, email VARCHAR(100));
    INSERT INTO hr_db.people VALUES (1, 'private-4-email');
    CREATE VIEW hr_db.checked AS SELECT id FROM hr_db.people WHERE UUID_TO_BIN(email) IS NOT NULL;
    CREATE VIEW app_db.people_count AS SELECT COUNT(*) AS total FROM hr_db.checked;
    GRANT EXECUTE ON app_db.* TO app_user;
";

/// Statements that fail on the server, for every code whose text an agent may see and for the
/// usual ones that quote a value.
pub const FAILING: &[(u16, &str)] = &[
    (1051, "SELECT nope.* FROM users"),
    (1052, "SELECT id FROM users JOIN orders ON 1"),
    (1054, "SELECT nope FROM users"),
    (1054, "SELECT id FROM users ORDER BY 9"),
    (1055, "SELECT id, api_token FROM users GROUP BY api_token"),
    (
        1060,
        "SELECT 1 FROM (SELECT api_token, email AS api_token FROM users) t",
    ),
    (
        1060,
        "SELECT 1 FROM (SELECT MAX(email), MAX(email) FROM users) t",
    ),
    (1064, "SELEC api_token FROM users"),
    (1066, "SELECT 1 FROM users a, users a"),
    (1111, "SELECT id FROM users WHERE MAX(api_token) = 'x'"),
    (1115, "SELECT CONVERT(api_token USING nope) FROM users"),
    (1140, "SELECT api_token, COUNT(*) FROM users"),
    (1140, "SELECT CONCAT(email, api_token), MAX(id) FROM users"),
    (1140, "SELECT contact, COUNT(*) FROM order_contacts"),
    (1146, "SELECT * FROM nope"),
    (1176, "SELECT * FROM users USE INDEX (nope)"),
    (1191, "SELECT MATCH (api_token) AGAINST ('x') FROM users"),
    (
        1222,
        "SELECT api_token FROM users UNION SELECT api_token, 1 FROM users",
    ),
    (
        1235,
        "SELECT id FROM users WHERE api_token IN (SELECT api_token FROM users LIMIT 1)",
    ),
    (1241, "SELECT * FROM users WHERE (id, api_token) = 1"),
    (1242, "SELECT (SELECT api_token FROM users) FROM users"),
    (1248, "SELECT * FROM (SELECT api_token FROM users)"),
    (1253, "SELECT api_token COLLATE latin1_bin FROM users"),
    (1305, "SELECT nope(api_token) FROM users"),
    (1582, "SELECT LPAD(api_token, 10) FROM users"),
    (3579, "SELECT ROW_NUMBER() OVER w, api_token FROM users"),
    (
        3593,
        "SELECT id FROM users WHERE ROW_NUMBER() OVER (ORDER BY api_token) = 1",
    ),
    (
        3593,
        "SELECT id FROM users WHERE LAG(api_token) OVER (ORDER BY id) = 'x'",
    ),
    (1411, "SELECT UUID_TO_BIN(api_token) FROM users"),
    (3141, "SELECT JSON_EXTRACT(api_token, '$') FROM users"),
    (1690, "SELECT EXP(id * 1000) FROM users"),
    (1142, "SELECT * FROM mysql.user"),
];
