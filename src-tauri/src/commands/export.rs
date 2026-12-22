use std::{
    borrow::Cow,
    fs::File,
    io::{self, BufWriter, Write},
    ops::RangeInclusive,
};

use query_pass_application::manual_query::Loaded;
use query_pass_domain::{
    ports::{ExecuteError, RunId},
    result::Value,
};
use tauri::{AppHandle, State, async_runtime::spawn_blocking};
use tauri_plugin_dialog::DialogExt;

use super::CommandError;
use crate::composition::Services;

/// Copies a rectangle of cells with their whole texts, which the window does not have.
#[tauri::command]
pub async fn copy_cells(
    app: AppHandle,
    services: State<'_, Services>,
    run: String,
    rows: (usize, usize),
    columns: (usize, usize),
) -> Result<(), CommandError> {
    let loaded = loaded(&services, run)?;
    let text = as_text(&loaded, rows.0..=rows.1, columns.0..=columns.1);
    // GTK works on its own thread only. It also gives the text to other programs when they ask.
    let copied = app.run_on_main_thread(move || {
        gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_text(&text);
    });
    copied.map_err(CommandError::other)
}

/// Asks where to save the loaded rows. `None` if the user has changed their mind.
#[tauri::command]
pub async fn save_csv(
    app: AppHandle,
    services: State<'_, Services>,
    run: String,
) -> Result<Option<String>, CommandError> {
    let loaded = loaded(&services, run)?;
    let saving = spawn_blocking(move || {
        let dialog = app.dialog().file().set_title("Save the rows as CSV");
        let dialog = dialog
            .set_file_name("result.csv")
            .add_filter("CSV", &["csv"]);
        let Some(chosen) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let path = chosen.into_path().map_err(io::Error::other)?;
        let mut file = BufWriter::new(File::create(&path)?);
        write_csv(&loaded, &mut file)?;
        file.flush()?;
        tracing::info!(rows = loaded.rows().count(), "rows saved as CSV");
        Ok::<_, io::Error>(Some(path.display().to_string()))
    });
    let saved = saving.await.map_err(CommandError::other)?;
    saved.map_err(CommandError::other)
}

fn loaded(services: &Services, run: String) -> Result<Loaded, CommandError> {
    let loaded = services.queries.loaded(&RunId(run));
    loaded.ok_or_else(|| CommandError::other(ExecuteError::Closed))
}

/// One cell as it is, several with tabs between them, as spreadsheets expect.
fn as_text(loaded: &Loaded, rows: RangeInclusive<usize>, columns: RangeInclusive<usize>) -> String {
    let is_one = rows.start() == rows.end() && columns.start() == columns.end();
    let row_count = rows.clone().count();
    let column_count = columns.clone().count();
    let cell = |value: &Value| match value {
        Value::Null => "NULL".to_owned(),
        Value::Text(text) if !is_one && text.contains(['\t', '\n', '\r', '"']) => quoted(text),
        Value::Text(text) => text.clone(),
    };
    let rows = loaded.rows().skip(*rows.start()).take(row_count);
    let lines = rows.map(|row| {
        let cells = row.iter().skip(*columns.start()).take(column_count);
        cells.map(cell).collect::<Vec<_>>().join("\t")
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// `NULL` is an empty field, an empty text is `""`.
fn write_csv(loaded: &Loaded, to: &mut impl Write) -> io::Result<()> {
    let names = loaded.columns.iter().map(|column| field(&column.name));
    write_line(names, to)?;
    for row in loaded.rows() {
        let fields = row.iter().map(|value| match value {
            Value::Null => String::new(),
            Value::Text(text) => field(text),
        });
        write_line(fields, to)?;
    }
    Ok(())
}

fn write_line(fields: impl Iterator<Item = String>, to: &mut impl Write) -> io::Result<()> {
    let line = fields.collect::<Vec<_>>().join(",");
    write!(to, "{line}\r\n")
}

fn field(text: &str) -> String {
    // A spreadsheet would run such a text as a formula. The quote makes it a text again.
    let text = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) && !is_number(text) {
        Cow::Owned(format!("'{text}"))
    } else {
        Cow::Borrowed(text)
    };
    if text.is_empty() || text.contains([',', '"', '\n', '\r']) {
        quoted(&text)
    } else {
        text.into_owned()
    }
}

/// A phone number with `+` is not one: a spreadsheet would drop the sign.
fn is_number(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    digits.starts_with(|first: char| first.is_ascii_digit()) && text.parse::<f64>().is_ok()
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use query_pass_domain::result::ResultColumn;

    use super::*;

    fn loaded(names: &[&str], rows: Vec<Vec<Option<&str>>>) -> Loaded {
        let columns = names.iter().map(|name| ResultColumn {
            name: (*name).to_owned(),
            database: String::new(),
            table: String::new(),
            column: String::new(),
            ..ResultColumn::default()
        });
        let value =
            |text: Option<&str>| text.map_or(Value::Null, |text| Value::Text(text.to_owned()));
        let rows = rows
            .into_iter()
            .map(|row| row.into_iter().map(value).collect());
        Loaded::new(columns.collect(), rows.collect())
    }

    fn csv(loaded: &Loaded) -> String {
        let mut bytes = Vec::new();
        write_csv(loaded, &mut bytes).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn csv_keeps_quotes_line_breaks_and_missing_values() {
        let rows = vec![
            vec![Some("1"), Some("a \"quoted\", text")],
            vec![Some("two\nlines"), None],
            vec![Some(""), Some("naïve ☂")],
        ];

        assert_eq!(
            csv(&loaded(&["id", "a,b"], rows)),
            "id,\"a,b\"\r\n1,\"a \"\"quoted\"\", text\"\r\n\"two\nlines\",\r\n\"\",naïve ☂\r\n"
        );
    }

    #[test]
    fn csv_makes_formulas_harmless_and_leaves_numbers() {
        for (value, expected) in [
            ("=1+1", "'=1+1"),
            (
                "=HYPERLINK(\"x\",\"y\")",
                "\"'=HYPERLINK(\"\"x\"\",\"\"y\"\")\"",
            ),
            ("+1 202 555 0142", "'+1 202 555 0142"),
            ("+12025550142", "'+12025550142"),
            ("-1+cmd", "'-1+cmd"),
            ("-inf", "'-inf"),
            ("@SUM(A1)", "'@SUM(A1)"),
            ("\t=1+1", "'\t=1+1"),
            ("-5", "-5"),
            ("-0.25", "-0.25"),
            ("-1e300", "-1e300"),
            ("2026-12-22", "2026-12-22"),
        ] {
            let text = csv(&loaded(&[value], vec![vec![Some(value)]]));
            assert_eq!(text, format!("{expected}\r\n{expected}\r\n"), "{value}");
        }
    }

    #[test]
    fn one_cell_is_copied_as_it_is_and_several_as_a_table() {
        let rows = vec![
            vec![Some("1"), Some("two\nlines"), Some("x")],
            vec![Some("2"), None, Some("y")],
            vec![Some("3"), Some("\"q\""), Some("z")],
        ];
        let loaded = loaded(&["a", "b", "c"], rows);

        assert_eq!(as_text(&loaded, 0..=0, 1..=1), "two\nlines");
        assert_eq!(as_text(&loaded, 0..=1, 1..=2), "\"two\nlines\"\tx\nNULL\ty");
        assert_eq!(as_text(&loaded, 2..=9, 0..=9), "3\t\"\"\"q\"\"\"\tz");
    }
}
