//! `board check` and the board/v1 JSON Schema, against the example the
//! export writes (`tests/fixtures/board/board-v1-example.json`). Each
//! negative case changes one thing in the example and names the refusal.

use codeflow_core::board::{check, doc};

const EXAMPLE: &str = include_str!("fixtures/board/board-v1-example.json");

fn example() -> serde_json::Value {
    serde_json::from_str(EXAMPLE).unwrap()
}

/// Write a changed example back with a digest that matches it, so only the
/// change itself can be refused.
fn with_digest(mut value: serde_json::Value) -> Vec<u8> {
    let board: doc::Board = serde_json::from_value(value.clone()).expect("still the board/v1 form");
    value["digest"] = serde_json::Value::String(doc::digest(&board).unwrap());
    serde_json::to_vec_pretty(&value).unwrap()
}

fn refused(bytes: &[u8], path: &str, words: &str) {
    let refusals = check::check(bytes).expect_err("board check refuses");
    assert!(
        refusals
            .iter()
            .any(|refusal| refusal.path == path && refusal.detail.contains(words)),
        "expected {path}: {words}; got {refusals:?}"
    );
}

#[test]
fn the_example_passes() {
    check::check(EXAMPLE.as_bytes()).expect("the example passes board check");
}

#[test]
fn a_duplicate_key_is_refused() {
    let doubled = EXAMPLE.replacen(
        "\"schema\": \"board/v1\",",
        "\"schema\": \"board/v1\",\n  \"schema\": \"board/v1\",",
        1,
    );
    assert_ne!(doubled, EXAMPLE, "the example has the schema line");
    refused(doubled.as_bytes(), "$", "duplicate JSON key");
}

#[test]
fn an_unknown_field_is_refused() {
    let mut value = example();
    value["tasks"][0]["status_typed"] = serde_json::json!("done");
    refused(&serde_json::to_vec(&value).unwrap(), "$", "unknown field");
}

#[test]
fn a_missing_stamp_field_is_refused() {
    let mut value = example();
    value["repository"]
        .as_object_mut()
        .unwrap()
        .remove("commit_time");
    refused(&serde_json::to_vec(&value).unwrap(), "$", "commit_time");
}

#[test]
fn a_digest_that_does_not_match_is_refused() {
    let mut value = example();
    value["tasks"][0]["title"] = serde_json::json!("A changed title");
    refused(
        &serde_json::to_vec(&value).unwrap(),
        "$.digest",
        "does not match",
    );
}

#[test]
fn counts_that_do_not_match_the_tasks_are_refused() {
    let mut value = example();
    let done = value["counts"]["done"].as_u64().unwrap();
    value["counts"]["done"] = serde_json::json!(done + 1);
    refused(&with_digest(value), "$.counts", "do not match");
}

#[test]
fn a_fact_with_a_value_and_a_reason_is_refused() {
    let mut value = example();
    value["tasks"][0]["record_status"]["missing"] =
        serde_json::json!({"key": "source_old", "detail": "read 30 hours before as_of"});
    refused(
        &with_digest(value),
        "$.tasks[0].record_status",
        "a value and a reason",
    );
}

#[test]
fn a_fact_with_neither_value_nor_reason_is_refused() {
    let mut value = example();
    value["tasks"][0]["record_status"]["value"] = serde_json::Value::Null;
    refused(&with_digest(value), "$.tasks[0].record_status", "neither");
}

#[test]
fn tasks_out_of_order_are_refused() {
    let mut value = example();
    let tasks = value["tasks"].as_array_mut().unwrap();
    assert!(tasks.len() >= 2, "the example has at least two tasks");
    tasks.swap(0, 1);
    refused(&with_digest(value), "$.tasks", "not sorted");
}

/// The changed example in the exact file form the export writes.
fn file_form(value: serde_json::Value) -> Vec<u8> {
    let mut board: doc::Board = serde_json::from_value(value).expect("still the board/v1 form");
    board.digest = doc::digest(&board).unwrap();
    doc::to_file_bytes(&board).unwrap()
}

#[test]
fn ids_are_ordered_by_their_number_as_the_export_orders_them() {
    let mut value = example();
    value["tasks"][0]["id"] = serde_json::json!("TSK-999");
    value["tasks"][1]["id"] = serde_json::json!("TSK-1000");
    check::check(&file_form(value.clone())).expect("TSK-999 before TSK-1000 passes");
    let tasks = value["tasks"].as_array_mut().unwrap();
    tasks.swap(0, 1);
    refused(&file_form(value), "$.tasks", "not sorted");
}

#[test]
fn board_check_refuses_what_the_schema_refuses() {
    // The schema allows TSK- with three or more digits; TSK-99 is refused.
    let mut value = example();
    value["tasks"][0]["id"] = serde_json::json!("TSK-99");
    refused(&file_form(value), "$.tasks[0].id", "does not match");
}

#[test]
fn a_file_not_in_the_export_form_is_refused() {
    let compact = serde_json::to_vec(&example()).unwrap();
    refused(&compact, "$", "not in the form the export writes");
    let no_newline = EXAMPLE.trim_end().as_bytes().to_vec();
    refused(&no_newline, "$", "not in the form the export writes");
}

#[test]
fn another_schema_name_is_refused() {
    let mut value = example();
    value["schema"] = serde_json::json!("board/v2");
    refused(&with_digest(value), "$.schema", "board/v1");
}

/// No JSON Schema crate is added (ADR point 10), so the schema file is
/// checked by structure: it parses, names draft 2020-12, every `$ref`
/// resolves, and its required keys are the fields of the example.
#[test]
fn the_schema_is_consistent_with_itself_and_the_example() {
    let schema: serde_json::Value = serde_json::from_str(check::SCHEMA_JSON).unwrap();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    let mut refs = Vec::new();
    collect_refs(&schema, &mut refs);
    assert!(!refs.is_empty());
    for reference in refs {
        let name = reference
            .strip_prefix("#/$defs/")
            .unwrap_or_else(|| panic!("local ref only: {reference}"));
        assert!(schema["$defs"].get(name).is_some(), "{reference} resolves");
    }
    let example = example();
    let mut required: Vec<&str> = schema["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key.as_str().unwrap())
        .collect();
    let mut present: Vec<&str> = example
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    required.sort_unstable();
    present.sort_unstable();
    assert_eq!(required, present, "top-level fields");
    let task_required: Vec<&str> = schema["$defs"]["task"]["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key.as_str().unwrap())
        .collect();
    let mut task_present: Vec<&str> = example["tasks"][0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut task_required = task_required;
    task_required.sort_unstable();
    task_present.sort_unstable();
    assert_eq!(task_required, task_present, "task fields");
}

fn collect_refs<'a>(value: &'a serde_json::Value, refs: &mut Vec<&'a str>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, inner) in map {
                if key == "$ref" {
                    refs.extend(inner.as_str());
                }
                collect_refs(inner, refs);
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|inner| collect_refs(inner, refs)),
        _ => {}
    }
}
