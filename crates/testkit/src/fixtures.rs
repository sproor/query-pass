//! Sample databases and the logins that can reach them.

pub(crate) const SCHEMA_SQL: &str = include_str!("../fixtures/schema.sql");
pub(crate) const USERS_SQL: &str = include_str!("../fixtures/users.sql");

/// An invented login that exists on every server started by [`MySql`](crate::MySql).
#[derive(Debug, Clone, Copy)]
pub struct Login {
    pub user: &'static str,
    pub password: &'static str,
}

/// Reads and changes `app_db` through rights of its own.
pub const DIRECT: Login = Login {
    user: "app_user",
    password: "app_user_password",
};

/// Has rights only through `app_role`, which is not active by default: it reads `app_db`, reads
/// `other_db` and adds rows to it.
pub const THROUGH_ROLE: Login = Login {
    user: "app_user_role",
    password: "app_user_role_password",
};

/// Reads the columns `id` and `name` of `app_db.users`, and the view `app_db.user_contacts`
/// without its definition.
pub const SOME_COLUMNS: Login = Login {
    user: "app_user_columns",
    password: "app_user_columns_password",
};
