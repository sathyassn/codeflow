//! The board example passes the `board/v1` JSON Schema.
//!
//! The walker is `codeflow_core::board::schema`, the one `board check`
//! uses. It reads only the keywords the schema uses; a keyword it does not
//! read is an error, so no rule of the schema is passed over in silence.

use codeflow_core::board::schema::{errors_against, unknown_keywords, validate, SCHEMA_TEXT};
use serde_json::{json, Value};

const EXAMPLE: &str = include_str!("fixtures/board/board-v1-example.json");

fn parse(text: &str) -> Value {
    serde_json::from_str(text).expect("the file is JSON")
}

#[test]
fn every_keyword_in_the_schema_is_one_this_test_reads() {
    let found = unknown_keywords(&parse(SCHEMA_TEXT));
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_example_passes_the_schema() {
    let found = validate(&parse(EXAMPLE));
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_missing_time_and_an_unknown_field_are_refused() {
    let mut example = parse(EXAMPLE);
    let task = example["tasks"]
        .as_array_mut()
        .expect("tasks is a list")
        .iter_mut()
        .find(|task| task["facts"]["approved_commit"]["value"].is_object())
        .expect("the example has a task with an approval");
    task["facts"]["approved_commit"]["value"]
        .as_object_mut()
        .expect("the approval is an object")
        .remove("time");
    example
        .as_object_mut()
        .expect("the board is an object")
        .insert("extra".to_string(), json!(1));
    let found = validate(&example);
    assert!(
        found
            .iter()
            .any(|error| error.contains("\"time\" is missing")),
        "{found:#?}"
    );
    assert!(
        found.iter().any(|error| error.starts_with("$.extra:")),
        "{found:#?}"
    );
}

#[test]
fn a_keyword_the_test_does_not_read_fails() {
    let schema = json!({ "type": "object", "minProperties": 1 });
    let found = errors_against(&schema, &json!({}));
    assert_eq!(
        found,
        vec![
            "$: the schema uses the keyword \"minProperties\", which this check does not read"
                .to_string()
        ]
    );
    assert_eq!(unknown_keywords(&schema).len(), 1);
}

#[test]
fn a_repeated_item_breaks_unique_items() {
    let schema = json!({ "type": "array", "uniqueItems": true });
    assert!(errors_against(&schema, &json!(["subject", "closeout"])).is_empty());
    assert_eq!(
        errors_against(&schema, &json!(["subject", "subject"])),
        vec!["$: \"subject\" at [1] appears earlier in the list".to_string()]
    );
}

#[test]
fn a_value_that_breaks_a_fact_rule_is_refused() {
    // A fact has a value or a reason, never both: the schema's oneOf.
    let mut example = parse(EXAMPLE);
    example["main_test"]["value"] = json!({ "commit": "0".repeat(40), "result": "passed", "url": "https://example.invalid/run" });
    let found = validate(&example);
    assert!(
        found
            .iter()
            .any(|error| error.starts_with("$.main_test:") && error.contains("oneOf")),
        "{found:#?}"
    );
}
