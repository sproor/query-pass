use sqlparser::ast::{Function, Ident, ObjectName, ObjectNamePart};

/// Functions an agent may call. Everything else is refused by name.
///
/// Every name here must be built into MySQL 8: for an unknown name the server looks for a stored
/// function, which can do anything. `testkit` checks the list against a real server.
///
/// Left out on purpose: functions that wait, lock, read files or keep state (`SLEEP`, `BENCHMARK`,
/// `GET_LOCK`, `LOAD_FILE`, `LAST_INSERT_ID`, `SOURCE_POS_WAIT`), that put values into error texts
/// (`EXTRACTVALUE`, `UPDATEXML`), that show logins (`USER`, `CURRENT_USER`), and that make long
/// texts out of nothing (`REPEAT`, `SPACE`): searching in such a text takes minutes, and neither a
/// time limit nor `KILL` stops MySQL in the middle of a function. `JSON_VALUE` came with 8.0.21,
/// so an older server would look for a stored function; `->>` does the same.
#[rustfmt::skip]
pub const ALLOWED_FUNCTIONS: &[&str] = &[
    // Aggregates and window functions
    "ANY_VALUE", "AVG", "BIT_AND", "BIT_OR", "BIT_XOR", "COUNT", "CUME_DIST", "DENSE_RANK",
    "FIRST_VALUE", "GROUPING", "GROUP_CONCAT", "JSON_ARRAYAGG", "JSON_OBJECTAGG", "LAG",
    "LAST_VALUE", "LEAD", "MAX", "MIN", "NTH_VALUE", "NTILE", "PERCENT_RANK", "RANK",
    "ROW_NUMBER", "STD", "STDDEV", "STDDEV_POP", "STDDEV_SAMP", "SUM", "VARIANCE", "VAR_POP",
    "VAR_SAMP",
    // Choice and comparison
    "COALESCE", "GREATEST", "IF", "IFNULL", "ISNULL", "LEAST", "NULLIF",
    // Text
    "ASCII", "BIN", "BIT_LENGTH", "CHAR", "CHARACTER_LENGTH", "CHAR_LENGTH", "CONCAT",
    "CONCAT_WS", "ELT", "FIELD", "FIND_IN_SET", "FORMAT", "FROM_BASE64", "HEX", "INSERT",
    "INSTR", "LCASE", "LEFT", "LENGTH", "LOCATE", "LOWER", "LPAD", "LTRIM", "MID",
    "OCTET_LENGTH", "ORD", "QUOTE", "REGEXP_INSTR", "REGEXP_LIKE", "REGEXP_REPLACE",
    "REGEXP_SUBSTR", "REPLACE", "REVERSE", "RIGHT", "RPAD", "RTRIM", "SOUNDEX",
    "STRCMP", "SUBSTR", "SUBSTRING", "SUBSTRING_INDEX", "TO_BASE64", "UCASE", "UNHEX",
    "UPPER",
    // Numbers
    "ABS", "ACOS", "ASIN", "ATAN", "ATAN2", "CEIL", "CEILING", "CONV", "COS", "COT", "CRC32",
    "DEGREES", "EXP", "FLOOR", "LN", "LOG", "LOG10", "LOG2", "MOD", "OCT", "PI", "POW",
    "POWER", "RADIANS", "RAND", "ROUND", "SIGN", "SIN", "SQRT", "TAN", "TRUNCATE",
    // Dates
    "ADDDATE", "ADDTIME", "CONVERT_TZ", "CURDATE", "CURRENT_DATE", "CURRENT_TIME",
    "CURRENT_TIMESTAMP", "CURTIME", "DATE", "DATEDIFF", "DATE_ADD", "DATE_FORMAT", "DATE_SUB",
    "DAY", "DAYNAME", "DAYOFMONTH", "DAYOFWEEK", "DAYOFYEAR", "FROM_DAYS", "FROM_UNIXTIME",
    "GET_FORMAT", "HOUR", "LAST_DAY", "LOCALTIME", "LOCALTIMESTAMP", "MAKEDATE", "MAKETIME",
    "MICROSECOND", "MINUTE", "MONTH", "MONTHNAME", "NOW", "PERIOD_ADD", "PERIOD_DIFF",
    "QUARTER", "SECOND", "SEC_TO_TIME", "STR_TO_DATE", "SUBDATE", "SUBTIME", "TIME",
    "TIMEDIFF", "TIMESTAMP", "TIMESTAMPADD", "TIMESTAMPDIFF", "TIME_FORMAT", "TIME_TO_SEC",
    "TO_DAYS", "TO_SECONDS", "UNIX_TIMESTAMP", "UTC_DATE", "UTC_TIME", "UTC_TIMESTAMP", "WEEK",
    "WEEKDAY", "WEEKOFYEAR", "YEAR", "YEARWEEK",
    // JSON
    "JSON_ARRAY", "JSON_CONTAINS", "JSON_CONTAINS_PATH", "JSON_DEPTH", "JSON_EXTRACT",
    "JSON_KEYS", "JSON_LENGTH", "JSON_OBJECT", "JSON_OVERLAPS", "JSON_PRETTY", "JSON_QUOTE",
    "JSON_SEARCH", "JSON_TYPE", "JSON_UNQUOTE", "JSON_VALID",
    // Identifiers, checksums, addresses, server version
    "BIN_TO_UUID", "INET6_NTOA", "INET_ATON", "INET_NTOA", "IS_UUID", "MD5", "SHA1", "SHA2",
    "UUID_TO_BIN", "VERSION",
];

pub(crate) fn is_allowed(name: &str) -> bool {
    ALLOWED_FUNCTIONS
        .iter()
        .any(|allowed| name.eq_ignore_ascii_case(allowed))
}

/// The name, if it is written in the only way that means a built-in function: a single word
/// without quotes. `` `COUNT`(x) `` and `app_db.COUNT(x)` call a stored function.
pub(crate) fn plain_name(function: &Function) -> Option<&Ident> {
    let ObjectName(parts) = &function.name;
    match parts.as_slice() {
        [ObjectNamePart::Identifier(name)] if name.quote_style.is_none() => Some(name),
        _ => None,
    }
}

/// The function, if it pads a text to a length that must be limited.
pub(super) fn padding(name: &str) -> Option<&'static str> {
    ["LPAD", "RPAD"]
        .into_iter()
        .find(|known| name.eq_ignore_ascii_case(known))
}
