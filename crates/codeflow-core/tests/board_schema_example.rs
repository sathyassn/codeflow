//! The board example passes the `board/v1` JSON Schema.
//!
//! The walker below reads only the keywords the schema uses. A keyword it
//! does not read fails the test, so no rule of the schema is passed over
//! in silence. It needs no JSON Schema crate: `regex` and `serde_json` are
//! already dependencies of `codeflow-core`.

use regex::Regex;
use serde_json::{json, Value};

const SCHEMA: &str = include_str!("../schemas/board-v1.schema.json");
const EXAMPLE: &str = include_str!("fixtures/board/board-v1-example.json");

/// Keywords that only name or describe; they hold no rule.
const NOTES: &[&str] = &["$schema", "$id", "$defs", "title", "description"];

/// Keywords that hold a rule, each read by [`rule_errors`].
const RULES: &[&str] = &[
    "$ref",
    "type",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "enum",
    "const",
    "pattern",
    "minimum",
    "maximum",
    "minLength",
    "anyOf",
    "oneOf",
    "not",
];

fn parse(text: &str) -> Value {
    serde_json::from_str(text).expect("the file is JSON")
}

/// Every way `value` breaks `schema`, each with its place in the document.
fn errors(root: &Value, schema: &Value, value: &Value, at: &str) -> Vec<String> {
    let map = match schema {
        Value::Bool(true) => return Vec::new(),
        Value::Bool(false) => return vec![format!("{at}: the schema allows no value here")],
        Value::Object(map) => map,
        other => {
            return vec![format!(
                "{at}: a schema is an object or a boolean, not {other}"
            )]
        }
    };
    let mut found = Vec::new();
    for (keyword, rule) in map {
        if NOTES.contains(&keyword.as_str()) {
            continue;
        }
        if !RULES.contains(&keyword.as_str()) {
            found.push(format!(
                "{at}: the schema uses the keyword {keyword:?}, which this test does not read"
            ));
            continue;
        }
        found.extend(rule_errors(root, map, keyword, rule, value, at));
    }
    found
}

/// The errors of the value against each of `schemas`, one list per schema;
/// an empty list is a schema the value passes.
fn branches(root: &Value, schemas: &Value, value: &Value, at: &str) -> Vec<Vec<String>> {
    schemas
        .as_array()
        .expect("anyOf and oneOf hold a list")
        .iter()
        .map(|schema| errors(root, schema, value, at))
        .collect()
}

/// The refusal of `anyOf` or `oneOf`, with what each branch found, so the
/// reason inside a branch stays readable.
fn branch_failure(at: &str, keyword: &str, results: &[Vec<String>]) -> Vec<String> {
    use std::fmt::Write as _;
    let count = results.iter().filter(|found| found.is_empty()).count();
    let mut text = format!("{at}: the value passes {count} of {keyword}");
    for (index, found) in results.iter().enumerate() {
        let _ = write!(text, "; branch {index}: {}", found.join(" | "));
    }
    vec![text]
}

fn rule_errors(
    root: &Value,
    map: &serde_json::Map<String, Value>,
    keyword: &str,
    rule: &Value,
    value: &Value,
    at: &str,
) -> Vec<String> {
    let fail = |text: String| vec![format!("{at}: {text}")];
    match keyword {
        "$ref" => match resolve(root, rule) {
            Some(target) => errors(root, target, value, at),
            None => fail(format!("the reference {rule} does not resolve")),
        },
        "type" => {
            if type_matches(rule, value) {
                Vec::new()
            } else {
                fail(format!("{value} is not of type {rule}"))
            }
        }
        "properties" => match value {
            Value::Object(object) => {
                let mut found = Vec::new();
                for (name, schema) in rule.as_object().expect("properties is an object") {
                    if let Some(inner) = object.get(name) {
                        found.extend(errors(root, schema, inner, &format!("{at}.{name}")));
                    }
                }
                found
            }
            _ => Vec::new(),
        },
        "required" => match value {
            Value::Object(object) => rule
                .as_array()
                .expect("required is a list")
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| !object.contains_key(*name))
                .map(|name| format!("{at}: the field {name:?} is missing"))
                .collect(),
            _ => Vec::new(),
        },
        "additionalProperties" => match value {
            Value::Object(object) => {
                let named = map.get("properties").and_then(Value::as_object);
                let mut found = Vec::new();
                for (name, inner) in object {
                    if !named.is_some_and(|named| named.contains_key(name)) {
                        found.extend(errors(root, rule, inner, &format!("{at}.{name}")));
                    }
                }
                found
            }
            _ => Vec::new(),
        },
        "items" => match value {
            Value::Array(items) => {
                let mut found = Vec::new();
                for (index, item) in items.iter().enumerate() {
                    found.extend(errors(root, rule, item, &format!("{at}[{index}]")));
                }
                found
            }
            _ => Vec::new(),
        },
        "enum" => {
            if rule.as_array().expect("enum is a list").contains(value) {
                Vec::new()
            } else {
                fail(format!("{value} is not one of {rule}"))
            }
        }
        "const" => {
            if rule == value {
                Vec::new()
            } else {
                fail(format!("{value} is not {rule}"))
            }
        }
        _ => scalar_errors(root, keyword, rule, value, at),
    }
}

/// The rules on one string or number, and the rules that combine schemas.
fn scalar_errors(
    root: &Value,
    keyword: &str,
    rule: &Value,
    value: &Value,
    at: &str,
) -> Vec<String> {
    let fail = |text: String| vec![format!("{at}: {text}")];
    let bound = || rule.as_f64().expect("a bound is a number");
    match (keyword, value) {
        ("pattern", Value::String(text)) => {
            let pattern = Regex::new(rule.as_str().expect("a pattern is a string"))
                .expect("the pattern compiles");
            if pattern.is_match(text) {
                Vec::new()
            } else {
                fail(format!("{text:?} does not match {pattern}"))
            }
        }
        ("minimum", Value::Number(number))
            if number.as_f64().is_some_and(|number| number < bound()) =>
        {
            fail(format!("{number} is below {rule}"))
        }
        ("maximum", Value::Number(number))
            if number.as_f64().is_some_and(|number| number > bound()) =>
        {
            fail(format!("{number} is above {rule}"))
        }
        ("minLength", Value::String(text)) => {
            let least = usize::try_from(rule.as_u64().expect("minLength is a whole number"))
                .expect("minLength fits");
            if text.chars().count() < least {
                fail(format!("{text:?} is shorter than {least}"))
            } else {
                Vec::new()
            }
        }
        ("anyOf", _) => {
            let results = branches(root, rule, value, at);
            if results.iter().any(Vec::is_empty) {
                Vec::new()
            } else {
                branch_failure(at, "anyOf", &results)
            }
        }
        ("oneOf", _) => {
            let results = branches(root, rule, value, at);
            if results.iter().filter(|found| found.is_empty()).count() == 1 {
                Vec::new()
            } else {
                branch_failure(at, "oneOf", &results)
            }
        }
        ("not", _) if errors(root, rule, value, at).is_empty() => {
            fail("the value passes the schema under not".to_string())
        }
        _ => Vec::new(),
    }
}

/// A reference of the form `#/$defs/<name>`, the only form the schema uses.
fn resolve<'a>(root: &'a Value, rule: &Value) -> Option<&'a Value> {
    let name = rule.as_str()?.strip_prefix("#/$defs/")?;
    root.get("$defs")?.get(name)
}

fn type_matches(rule: &Value, value: &Value) -> bool {
    let one = |name: &str| match name {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        other => panic!("the schema names the type {other:?}, which this test does not read"),
    };
    match rule {
        Value::String(name) => one(name),
        Value::Array(names) => names.iter().filter_map(Value::as_str).any(one),
        other => panic!("a type is a name or a list of names, not {other}"),
    }
}

/// Every keyword in every schema position, so an unknown keyword is found
/// even where the example has no value.
fn unknown_keywords(schema: &Value, at: &str, found: &mut Vec<String>) {
    let Value::Object(map) = schema else { return };
    for (keyword, rule) in map {
        let here = format!("{at}/{keyword}");
        match keyword.as_str() {
            "$defs" | "properties" => {
                for (name, inner) in rule.as_object().expect("a map of schemas") {
                    unknown_keywords(inner, &format!("{here}/{name}"), found);
                }
            }
            "items" | "additionalProperties" | "not" => unknown_keywords(rule, &here, found),
            "anyOf" | "oneOf" => {
                for (index, inner) in rule
                    .as_array()
                    .expect("a list of schemas")
                    .iter()
                    .enumerate()
                {
                    unknown_keywords(inner, &format!("{here}/{index}"), found);
                }
            }
            name if NOTES.contains(&name) || RULES.contains(&name) => {}
            name => found.push(format!(
                "{at}: the keyword {name:?} is not read by this test"
            )),
        }
    }
}

#[test]
fn every_keyword_in_the_schema_is_one_this_test_reads() {
    let mut found = Vec::new();
    unknown_keywords(&parse(SCHEMA), "#", &mut found);
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_example_passes_the_schema() {
    let schema = parse(SCHEMA);
    let found = errors(&schema, &schema, &parse(EXAMPLE), "$");
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_missing_time_and_an_unknown_field_are_refused() {
    let schema = parse(SCHEMA);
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
    let found = errors(&schema, &schema, &example, "$");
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
    let found = errors(&schema, &schema, &json!({}), "$");
    assert_eq!(
        found,
        vec![
            "$: the schema uses the keyword \"minProperties\", which this test does not read"
                .to_string()
        ]
    );
    let mut walked = Vec::new();
    unknown_keywords(&schema, "#", &mut walked);
    assert_eq!(walked.len(), 1, "{walked:#?}");
}

#[test]
fn a_value_that_breaks_a_fact_rule_is_refused() {
    // A fact has a value or a reason, never both: the schema's oneOf.
    let schema = parse(SCHEMA);
    let mut example = parse(EXAMPLE);
    example["main_test"]["value"] = json!({ "commit": "0".repeat(40), "result": "passed", "url": "https://example.invalid/run" });
    let found = errors(&schema, &schema, &example, "$");
    assert!(
        found
            .iter()
            .any(|error| error.starts_with("$.main_test:") && error.contains("oneOf")),
        "{found:#?}"
    );
}
