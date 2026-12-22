//! Values of MySQL as the user reads them.

use mysql_async::{
    Column, Row, Value,
    consts::ColumnType::{self, *},
};
use query_pass_domain::{
    result::{self, ResultColumn},
    schema::Holds,
};

/// The character set of data that is not text.
const BINARY: u16 = 63;

pub(super) fn column(column: &Column) -> ResultColumn {
    ResultColumn {
        name: column.name_str().into_owned(),
        database: column.schema_str().into_owned(),
        table: column.org_table_str().into_owned(),
        column: column.org_name_str().into_owned(),
        holds: holds(column),
    }
}

fn holds(column: &Column) -> Holds {
    match column.column_type() {
        // The server sends one digit for `BOOL` and `TINYINT(1)` only.
        MYSQL_TYPE_TINY | MYSQL_TYPE_BIT if column.column_length() == 1 => Holds::Flag,
        MYSQL_TYPE_TINY | MYSQL_TYPE_SHORT | MYSQL_TYPE_INT24 | MYSQL_TYPE_LONG
        | MYSQL_TYPE_LONGLONG => Holds::WholeNumber,
        MYSQL_TYPE_FLOAT | MYSQL_TYPE_DOUBLE => Holds::Fraction,
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL if column.decimals() > 0 => Holds::Fraction,
        MYSQL_TYPE_DATE
        | MYSQL_TYPE_NEWDATE
        | MYSQL_TYPE_DATETIME
        | MYSQL_TYPE_DATETIME2
        | MYSQL_TYPE_TIMESTAMP
        | MYSQL_TYPE_TIMESTAMP2 => Holds::Moment,
        _ => Holds::Anything,
    }
}

pub(super) fn row(row: Row) -> result::Row {
    let columns = row.columns();
    let values = row.unwrap_raw().into_iter();
    values
        .zip(columns.iter())
        .map(|(value, column)| display(value.unwrap_or(Value::NULL), column))
        .collect()
}

fn display(value: Value, column: &Column) -> result::Value {
    result::Value::Text(match value {
        Value::NULL => return result::Value::Null,
        Value::Int(number) => number.to_string(),
        Value::UInt(number) => number.to_string(),
        Value::Float(number) => float(f64::from(number), number.to_string()),
        Value::Double(number) => float(number, number.to_string()),
        Value::Date(year, month, day, hour, minute, second, micros) => {
            let date = format!("{year:04}-{month:02}-{day:02}");
            if matches!(column.column_type(), MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE) {
                date
            } else {
                let fraction = fraction(micros, column.decimals());
                format!("{date} {hour:02}:{minute:02}:{second:02}{fraction}")
            }
        }
        Value::Time(is_negative, days, hours, minutes, seconds, micros) => {
            let sign = if is_negative { "-" } else { "" };
            let hours = days * 24 + u32::from(hours);
            let fraction = fraction(micros, column.decimals());
            format!("{sign}{hours:02}:{minutes:02}:{seconds:02}{fraction}")
        }
        Value::Bytes(bytes) if column.column_type() == MYSQL_TYPE_BIT => bit(&bytes),
        Value::Bytes(bytes) if is_binary(column) => format!("<binary, {} bytes>", bytes.len()),
        Value::Bytes(bytes) => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(broken) => String::from_utf8_lossy(broken.as_bytes()).into_owned(),
        },
    })
}

/// Numbers, dates and JSON have the same character set as binary data, but arrive as text.
fn is_binary(column: &Column) -> bool {
    let kind: ColumnType = column.column_type();
    column.character_set() == BINARY
        && matches!(
            kind,
            MYSQL_TYPE_STRING
                | MYSQL_TYPE_VAR_STRING
                | MYSQL_TYPE_VARCHAR
                | MYSQL_TYPE_TINY_BLOB
                | MYSQL_TYPE_MEDIUM_BLOB
                | MYSQL_TYPE_LONG_BLOB
                | MYSQL_TYPE_BLOB
                | MYSQL_TYPE_GEOMETRY
        )
}

fn bit(bytes: &[u8]) -> String {
    let number = bytes
        .iter()
        .fold(0_u64, |number, byte| number << 8 | u64::from(*byte));
    number.to_string()
}

/// Very large and very small numbers would be long rows of zeros.
fn float(value: f64, plain: String) -> String {
    let size = value.abs();
    if value == 0.0 || (1e-5..1e15).contains(&size) {
        plain
    } else {
        format!("{value:e}")
    }
}

fn fraction(micros: u32, decimals: u8) -> String {
    // 31 stands for a number of digits that is not fixed.
    let digits = usize::from(decimals).min(6);
    if digits == 0 {
        return String::new();
    }
    let text = format!("{micros:06}");
    format!(".{}", &text[..digits])
}
