SELECT _x 'a' FROM (SELECT email AS _x FROM users) t
SELECT _x "a" FROM (SELECT email AS _x FROM users) t
SELECT timetz 'a' FROM (SELECT email AS timetz FROM users) t
SELECT timestamptz 'a' FROM (SELECT email AS timestamptz FROM users) t
SELECT (SELECT app_db.products.id FROM (SELECT email AS id FROM users LIMIT 1) products) FROM products
SELECT (SELECT app_db.products.id FROM (SELECT DISTINCT email AS id FROM users LIMIT 1) products) FROM products
WITH q AS (SELECT email AS id FROM users) SELECT (SELECT app_db.products.id FROM q products LIMIT 1) FROM products
SELECT (WITH q AS (SELECT p.name AS id) SELECT (SELECT id FROM q) FROM (SELECT email AS name FROM users LIMIT 1) p) FROM products p
SELECT (WITH q AS (SELECT x AS id) SELECT (SELECT id FROM q) FROM (SELECT email AS x FROM users LIMIT 1) t) FROM (SELECT id AS x FROM products) p
WITH r AS (SELECT id FROM products), q AS (SELECT id FROM r) SELECT (WITH r AS (SELECT email AS id FROM users) SELECT id FROM q LIMIT 1), (WITH r AS (SELECT email AS id FROM users) SELECT id FROM q LIMIT 1)
SELECT (SELECT t.id FROM (SELECT id AS w FROM products LIMIT 1) z, LATERAL (SELECT q AS id) t) , 1 FROM (SELECT id AS q FROM products) p
SELECT (SELECT CONCAT(t.id, z.q) AS f FROM (SELECT email AS q FROM users LIMIT 1) z, LATERAL (SELECT q AS id) t) FROM (SELECT id AS q FROM products) p
SELECT t.id, email AS q FROM users, LATERAL (SELECT q AS id) t
SELECT (SELECT id FROM (SELECT t.id, email AS q FROM users, LATERAL (SELECT q AS id) t) z LIMIT 1) FROM (SELECT id AS q FROM products) p
SELECT * FROM users JOIN orders NATURAL JOIN products
SELECT * FROM orders JOIN users LEFT JOIN products USING (id)
SELECT _x 'a' FROM (SELECT DISTINCT email AS _x FROM users) t
WITH q AS (SELECT id FROM products), products AS (SELECT email AS id FROM users) SELECT id FROM q
WITH q AS (SELECT id FROM products) SELECT * FROM (WITH products AS (SELECT email AS id FROM users) SELECT id FROM q) t
WITH q AS (SELECT id FROM products), products AS (SELECT email AS id FROM users) SELECT a.id, b.id FROM q a, q b
WITH q AS (SELECT * FROM (SELECT id FROM products) z), products AS (SELECT email AS id FROM users) SELECT a.id FROM q a
SELECT (WITH q AS (SELECT x AS id) SELECT CONCAT((SELECT id FROM q),'/',(SELECT id FROM q)) FROM (SELECT email AS x FROM users LIMIT 1) t) FROM (SELECT id AS x FROM products) p
SELECT (WITH q AS (SELECT x AS id) SELECT (SELECT CONCAT(a.id,b.id) FROM q a, q b) FROM (SELECT email AS x FROM users LIMIT 1) t) FROM (SELECT id AS x FROM products) p
SELECT (WITH q AS (SELECT x AS id) SELECT (SELECT (SELECT id FROM q) FROM (SELECT email AS x FROM users LIMIT 1) t)) FROM (SELECT id AS x FROM products) p
SELECT (WITH q AS (SELECT x AS id) SELECT f FROM (SELECT email AS x FROM users LIMIT 1) t, LATERAL (SELECT id AS f FROM q) l) FROM (SELECT id AS x FROM products) p
SELECT (WITH q AS (SELECT x AS id) SELECT f FROM (SELECT email AS x FROM users LIMIT 1) t, LATERAL (SELECT CONCAT(a.id,b.id) AS f FROM q a, q b) l) FROM (SELECT id AS x FROM products) p
WITH q AS (SELECT id FROM products), r AS (WITH products AS (SELECT email AS id FROM users) SELECT id FROM q) SELECT id FROM r
SELECT (SELECT v FROM products p RIGHT JOIN JSON_TABLE(JSON_ARRAY(id), '$[*]' COLUMNS (v VARCHAR(200) PATH '$')) j ON 1 LIMIT 1) AS r FROM (SELECT email AS id FROM users) u
SELECT (SELECT v FROM products p RIGHT JOIN LATERAL (SELECT id AS v) j ON 1 LIMIT 1) AS r FROM (SELECT email AS id FROM users) u
SELECT (SELECT v FROM products p RIGHT JOIN LATERAL (SELECT p.id AS v) j ON 1 LIMIT 1) AS r FROM (SELECT email AS id FROM users) p
SELECT (SELECT v FROM products p RIGHT JOIN (settings s JOIN LATERAL (SELECT id AS v) j) ON 1 LIMIT 1) AS r FROM (SELECT email AS id FROM users) u
SELECT (SELECT v FROM settings s, products p RIGHT JOIN LATERAL (SELECT id AS v) j ON 1 LIMIT 1) AS r FROM (SELECT email AS id FROM users) u
SELECT (SELECT v FROM products p, settings s RIGHT JOIN LATERAL (SELECT id AS v) j ON 1 LIMIT 1) AS r FROM (SELECT email AS id FROM users) u
SELECT (SELECT v FROM products p, settings s JOIN LATERAL (SELECT id AS v) j ON 1 LIMIT 1) AS r FROM (SELECT email AS id FROM users) u
SELECT (SELECT v FROM products p JOIN (settings s JOIN LATERAL (SELECT id AS v) j) LIMIT 1) AS r FROM (SELECT email AS id FROM users) u
SELECT (SELECT v FROM products p NATURAL RIGHT JOIN LATERAL (SELECT id AS v) j LIMIT 1) AS r FROM (SELECT email AS id FROM users) u
SELECT id AS q, v FROM products p RIGHT JOIN LATERAL (SELECT p.id AS v) j ON 1
SELECT (SELECT p.id FROM (SELECT app_db.p.email AS id FROM users p LIMIT 1) p) FROM products
SELECT app_db.t.id FROM (SELECT email AS id FROM users) t
SELECT nosuch.t.id FROM (SELECT email AS id FROM users) t
SELECT (SELECT app_db.t.id FROM JSON_TABLE(JSON_ARRAY('a'), '$[*]' COLUMNS (id VARCHAR(20) PATH '$')) t) FROM products t
SELECT (SELECT app_db.t.* FROM (SELECT email AS id FROM users LIMIT 1) t) FROM products t
SELECT other_db.settings.value FROM settings
WITH settings AS (SELECT email AS value FROM users) SELECT (SELECT app_db.settings.value FROM settings LIMIT 1) FROM app_db.settings
SELECT * FROM (SELECT email AS contact FROM users) u JOIN products p LEFT JOIN settings s USING (name)
SELECT * FROM (SELECT DISTINCT email AS contact FROM users) u JOIN products p LEFT JOIN (SELECT id, total FROM orders) o USING (id)
SELECT * FROM (SELECT email AS contact FROM users) u CROSS JOIN (SELECT id, price FROM products) p LEFT JOIN (SELECT id, total FROM orders) o USING (id)
SELECT * FROM (SELECT email AS contact FROM users) u JOIN (SELECT id, price FROM products) p LEFT JOIN (SELECT id, total FROM orders) o USING (id)
SELECT * FROM (SELECT email AS contact FROM users) u JOIN (SELECT id, price FROM products) p JOIN (SELECT id, total FROM orders) o USING (id)
SELECT * FROM (SELECT email AS contact FROM users) u JOIN (SELECT id, price FROM products) p NATURAL JOIN (SELECT id, total FROM orders) o
SELECT * FROM (SELECT email AS contact FROM users) u JOIN (SELECT id, price FROM products) p NATURAL LEFT JOIN (SELECT id, total FROM orders) o
SELECT * FROM (SELECT email AS contact FROM users) u JOIN (SELECT id, price FROM products) p RIGHT JOIN (SELECT id, total FROM orders) o USING (id)
SELECT * FROM (SELECT email AS contact FROM users) u INNER JOIN (SELECT id, price FROM products) p LEFT JOIN (SELECT id, total FROM orders) o USING (id)
SELECT * FROM (SELECT email AS contact FROM users) u STRAIGHT_JOIN (SELECT id, price FROM products) p LEFT JOIN (SELECT id, total FROM orders) o USING (id)
SELECT * FROM (SELECT email AS contact FROM users) u, (SELECT id, price FROM products) p LEFT JOIN (SELECT id, total FROM orders) o USING (id)
SELECT * FROM (SELECT email AS contact FROM users) u JOIN (SELECT id, price FROM products) p ON 1 LEFT JOIN (SELECT id, total FROM orders) o USING (id)
SELECT TIMESTAMPTZ 'x' FROM (SELECT DISTINCT email AS TIMESTAMPTZ FROM users) t
SELECT TIMETZ "x" FROM (SELECT DISTINCT email AS TIMETZ FROM users) t
SELECT _d 'x' FROM (SELECT DISTINCT email AS _d FROM users) t
SELECT `_d` 'x' FROM (SELECT DISTINCT email AS _d FROM users) t
SELECT _d'x' FROM (SELECT DISTINCT email AS _d FROM users) t
SELECT 0x FROM (SELECT DISTINCT email AS `0x` FROM users) t
SELECT CONCAT(0x, 'z') FROM (SELECT DISTINCT email AS `0x` FROM users) t
SELECT * FROM (SELECT id AS n, email AS e FROM users) p JOIN (SELECT id FROM products) a JOIN (SELECT id FROM orders) b USING (id)
SELECT z FROM (SELECT * FROM (SELECT id AS n, email AS e FROM users) p JOIN (SELECT id FROM products) a JOIN (SELECT id FROM orders) b USING (id)) t (x, y, z)
SELECT * FROM order_contacts
SELECT contact FROM order_contacts
SELECT _email 'e' FROM people
SELECT _email'e' FROM people
SELECT _email "e" FROM people
SELECT `_email` 'e' FROM people
SELECT p._email 'e' FROM people p
SELECT CONCAT(_email 'e') FROM people
SELECT IF(1, _email 'e', 0) FROM people
SELECT id FROM products UNION SELECT _email 'x' FROM people
SELECT search_key FROM people
SELECT * FROM people
SELECT code FROM people
SELECT k FROM (SELECT search_key AS k FROM people) t
SELECT 1 FROM people_count
SELECT total FROM people_count
WITH ` products` AS (SELECT email AS id FROM users) SELECT id FROM products
SELECT ` t`.id FROM (SELECT email AS id FROM users) ` t`, products t
SELECT (SELECT t.id FROM (SELECT email AS id FROM users LIMIT 1) ` t`) FROM products t
SELECT email AS q, (SELECT q) FROM users GROUP BY email
SELECT (SELECT w FROM (SELECT id AS w) d) AS r, email AS id FROM users
SELECT u.email AS price, (SELECT (SELECT price) FROM users x LIMIT 1) FROM users u, products
SELECT (SELECT email AS w FROM users GROUP BY w ORDER BY w LIMIT 1) AS r, (SELECT w) FROM (SELECT id AS w FROM products) p
SELECT (SELECT COUNT(*) FROM (SELECT id AS api_token FROM products) p, products a JOIN products b ON UUID_TO_BIN(api_token)) FROM users
SELECT (SELECT COUNT(*) FROM (SELECT id AS api_token FROM products) p JOIN (products y JOIN products z ON UUID_TO_BIN(api_token)) ON 1) FROM users
SELECT id FROM users WHERE EXISTS (SELECT COUNT(*) AS r FROM (SELECT id AS api_token, id FROM products) p HAVING UUID_TO_BIN(api_token) IS NULL)
SELECT (SELECT id FROM (SELECT id AS api_token, id FROM products) p GROUP BY id HAVING UUID_TO_BIN(api_token) LIMIT 1) FROM users
SELECT (WITH q AS (SELECT COUNT(*) AS n FROM (SELECT id AS api_token FROM products) p HAVING UUID_TO_BIN(api_token) IS NULL) SELECT n FROM q) FROM users
(SELECT id AS api_token FROM users) ORDER BY UUID_TO_BIN(api_token)
((SELECT id AS api_token FROM users LIMIT 1)) ORDER BY UUID_TO_BIN(api_token)
SELECT u.id, (SELECT COUNT(*) FROM orders o WHERE o.user_id = u.id AND UUID_TO_BIN(u.api_token)) AS n FROM users u
SELECT u.id, (SELECT o.email FROM orders o WHERE o.user_id = u.id LIMIT 1) AS n FROM users u
SELECT o.id, (SELECT CONCAT(u.email) FROM users u WHERE u.id = o.user_id) AS total FROM orders o
SELECT o.id, u.email AS total FROM orders o RIGHT JOIN users u ON u.id = o.user_id
