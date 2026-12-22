-- Rights granted directly.
CREATE USER app_user@'%' IDENTIFIED BY 'app_user_password';
GRANT SELECT, INSERT, UPDATE, DELETE, SHOW VIEW ON app_db.* TO app_user@'%';

-- Rights only through a role that is not active by default.
CREATE ROLE app_role;
GRANT SELECT, SHOW VIEW ON app_db.* TO app_role;
GRANT SELECT, INSERT ON other_db.* TO app_role;
CREATE USER app_user_role@'%' IDENTIFIED BY 'app_user_role_password';
GRANT app_role TO app_user_role@'%';

-- Rights to part of the columns, and to a view without its definition.
CREATE USER app_user_columns@'%' IDENTIFIED BY 'app_user_columns_password';
GRANT SELECT (id, name), UPDATE (name) ON app_db.users TO app_user_columns@'%';
GRANT SELECT ON app_db.user_contacts TO app_user_columns@'%';
