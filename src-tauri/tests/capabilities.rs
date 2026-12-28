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
    // The test above shows that the approval window cannot do this.
    assert!(permissions.contains(&"allow-turn-masking-off".to_owned()));
    assert!(permissions.contains(&"allow-ask-again".to_owned()));
}

#[test]
fn there_are_no_other_windows() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
    let files = fs::read_dir(folder).unwrap().flatten();
    let mut names: Vec<_> = files.map(|file| file.file_name()).collect();
    names.sort();

    assert_eq!(names, ["approval.json", "main.json"]);
}
