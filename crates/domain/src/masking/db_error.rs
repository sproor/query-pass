use super::{format::hide_emails, origin::Analysis, rules::Rules};

/// The text of a server error for an agent. The server puts values from the table into some of its
/// messages, so its own text is used only when the statement touches nothing masked.
pub fn error_text(code: u16, message: &str, analysis: &Analysis, rules: &Rules) -> String {
    if !rules.touches_masked(analysis) {
        return hide_emails(&format!("MySQL error {code}: {message}"));
    }
    let reason = match code {
        1052 => "a column name is ambiguous",
        1054 => "a column does not exist",
        1055 => "a selected column is neither grouped nor aggregated",
        1064 => "the syntax is wrong",
        1142 | 1143 | 1356 => "the login has no right to read this",
        1146 => "a table does not exist",
        1317 | 3024 => "the query was stopped because it took too long",
        _ => "the query failed",
    };
    format!(
        "MySQL error {code}: {reason}. The full message is hidden, because the query uses masked \
         or unknown columns"
    )
}
