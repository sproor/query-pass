use super::format::hide_emails;

/// The text of a server error for an agent. Many messages of the server hold values from the
/// table, so its own text is used only for errors that `testkit` has shown to name nothing but
/// parts of the statement: tables, columns, aliases, functions and numbers of rows and columns.
pub fn error_text(code: u16, message: &str) -> String {
    let reason = match code {
        1051 | 1052 | 1054 | 1055 | 1060 | 1064 | 1066 | 1111 | 1115 | 1140 | 1146 | 1176
        | 1191 | 1222 | 1235 | 1241 | 1242 | 1248 | 1253 | 1305 | 1582 | 3579 | 3593 => {
            return hide_emails(&format!("MySQL error {code}: {message}"));
        }
        // These name the login and the computer it comes from.
        1044 | 1142 | 1143 | 1356 => "the login has no right to read this",
        1267 | 1271 => "texts with different collations cannot be compared",
        1292 | 1411 => "a value has the wrong form for this function",
        1317 | 3024 => "the query was stopped because it took too long",
        1690 => "a number is out of range",
        3140 | 3141 | 3143 => "a value is not the JSON or JSON path that a function needs",
        3636 => "a recursive query went on for too long",
        _ => "the query failed",
    };
    format!(
        "MySQL error {code}: {reason}. The full message is hidden, because it can hold a value \
         from the table"
    )
}
