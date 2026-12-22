use sqlparser::{derive_dialect, dialect::MySqlDialect};

// The stock dialect turns `/*!50000 ... */` into ordinary tokens and leaves no trace of it. Here
// such a comment stays a comment, so it can be seen and refused.
derive_dialect!(
    MySql,
    MySqlDialect,
    preserve_type_id = true,
    overrides = { supports_multiline_comment_hints = false }
);
