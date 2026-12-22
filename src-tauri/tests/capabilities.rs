//! Which window may do what.

#![expect(clippy::unwrap_used, reason = "helpers of tests")]

use std::{fs, path::Path};

use serde_json::Value;

fn capability(name: &str) -> (Vec<String>, Vec<String>) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
    let text = fs::read_to_string(file.join(name)).unwrap();
    let json: Value = serde_json::from_str(&text).unwrap();
    let list = |key: &str| {
        let values = json[key].as_array().unwrap().iter();
        values.map(|v| v.as_str().unwrap().to_owned()).collect()
    };
    (list("windows"), list("permissions"))
}

#[test]
fn the_approval_window_can_only_see_the_questions_and_answer_them() {
    let (windows, permissions) = capability("approval.json");

    assert_eq!(windows, ["approval"]);
    assert_eq!(
        permissions,
        ["allow-waiting-approvals", "allow-answer-approval"]
    );
}

#[test]
fn the_main_window_cannot_approve() {
    let (windows, permissions) = capability("main.json");

    assert_eq!(windows, ["main"]);
    assert!(!permissions.iter().any(|name| name.contains("approval")));
}

/// Agents reach the app through a socket, and the window that they can open can do neither.
#[test]
fn only_the_main_window_can_change_masking() {
    let (_, main) = capability("main.json");
    let (_, approval) = capability("approval.json");

    assert!(main.contains(&"allow-turn-masking-off".to_owned()));
    assert!(!approval.iter().any(|name| name.contains("masking")));
}

#[test]
fn there_are_no_other_windows() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
    let files = fs::read_dir(folder).unwrap().flatten();
    let mut names: Vec<_> = files.map(|file| file.file_name()).collect();
    names.sort();

    assert_eq!(names, ["approval.json", "main.json"]);
}
