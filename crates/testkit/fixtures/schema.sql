CREATE DATABASE app_db;
CREATE DATABASE other_db;

CREATE TABLE app_db.users (
    id INT PRIMARY KEY AUTO_INCREMENT,
    name VARCHAR(100) NOT NULL,
    email VARCHAR(200) NOT NULL,
    phone VARCHAR(30) NULL,
    address VARCHAR(200) NULL,
    api_token VARCHAR(64) NULL
);

CREATE TABLE app_db.orders (
    id INT PRIMARY KEY AUTO_INCREMENT,
    user_id INT NOT NULL,
    email VARCHAR(200) NOT NULL,
    total DECIMAL(10, 2) NOT NULL
);

CREATE TABLE app_db.products (
    id INT PRIMARY KEY AUTO_INCREMENT,
    name VARCHAR(100) NOT NULL,
    price DECIMAL(10, 2) NOT NULL
);

-- The same table name in two databases.
CREATE TABLE app_db.settings (name VARCHAR(50) PRIMARY KEY, value VARCHAR(200) NOT NULL);
CREATE TABLE other_db.settings (name VARCHAR(50) PRIMARY KEY, value VARCHAR(200) NOT NULL);

-- Personal data under a name that does not look like it.
CREATE VIEW app_db.user_contacts AS SELECT id, email AS contact FROM app_db.users;

INSERT INTO app_db.users (name, email, phone, address, api_token) VALUES
    ('Ivy Example', 'ivy@example.com', '+1 202 555 0142', '1 Sample Street', 'sample-token-ivy'),
    ('Oscar Example', 'oscar@example.org', NULL, NULL, NULL);
INSERT INTO app_db.orders (user_id, email, total) VALUES
    (1, 'ivy@example.com', 10.50),
    (2, 'oscar@example.org', 99.99);
INSERT INTO app_db.products (name, price) VALUES ('Notebook', 3.20), ('Pencil', 0.75);
INSERT INTO app_db.settings VALUES ('currency', 'EUR');
INSERT INTO other_db.settings VALUES ('currency', 'USD');
