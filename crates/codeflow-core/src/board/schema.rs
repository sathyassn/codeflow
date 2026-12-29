//! The `board/v1` JSON Schema, applied to a document.
//!
//! `codeflow board check` refuses what the schema refuses, so the check and
//! the schema cannot drift apart. The walker reads only the keywords the
//! schema uses; a keyword it does not read is itself an error, so no rule is
//! passed over in silence. It needs no JSON Schema crate: `regex` and
//! `serde_json` are already dependencies.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

/// The schema file, as shipped.
pub const SCHEMA_TEXT: &str = include_str!("../../schemas/board-v1.schema.json");

static SCHEMA: LazyLock<Result<Value, String>> = LazyLock::new(|| {
    serde_json::from_str(SCHEMA_TEXT)
        .map_err(|error| format!("the board/v1 schema is not JSON: {error}"))
});

/// Keywords that only name or describe; they hold no rule.
pub const NOTES: &[&str] = &["$schema", "$id", "$defs", "title", "description"];

/// Keywords that hold a rule, each read by `rule_errors`.
pub const RULES: &[&str] = &[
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
    "uniqueItems",
    "anyOf",
    "oneOf",
    "not",
];

thread_local! {
    static PATTERNS: RefCell<HashMap<String, Result<Regex, String>>> = RefCell::new(HashMap::new());
}

/// Every way `value` breaks the `board/v1` schema, each as `<path>: <why>`.
#[must_use]
pub fn validate(value: &Value) -> Vec<String> {
    match &*SCHEMA {
        Ok(schema) => errors(schema, schema, value, "$"),
        Err(why) => vec![format!("$: {why}")],
    }
}

/// Every way `value` breaks `schema`, whose `$defs` references resolve
/// in `schema` itself.
#[must_use]
pub fn errors_against(schema: &Value, value: &Value) -> Vec<String> {
    errors(schema, schema, value, "$")
}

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
                "{at}: the schema uses the keyword {keyword:?}, which this check does not read"
            ));
            continue;
        }
        found.extend(rule_errors(root, map, keyword, rule, value, at));
    }
    found
}

/// The errors of the value against each of `schemas`, one list per schema;
/// an empty list is a schema the value passes.
fn branches(root: &Value, schemas: &Value, value: &Value, at: &str) -> Option<Vec<Vec<String>>> {
    Some(
        schemas
            .as_array()?
            .iter()
            .map(|schema| errors(root, schema, value, at))
            .collect(),
    )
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
        "type" => match type_matches(rule, value) {
            Ok(true) => Vec::new(),
            Ok(false) => fail(format!("{value} is not of type {rule}")),
            Err(why) => fail(why),
        },
        "properties" => match (value, rule.as_object()) {
            (Value::Object(object), Some(rules)) => {
                let mut found = Vec::new();
                for (name, schema) in rules {
                    if let Some(inner) = object.get(name) {
                        found.extend(errors(root, schema, inner, &format!("{at}.{name}")));
                    }
                }
                found
            }
            (_, None) => fail("properties is not an object".to_string()),
            _ => Vec::new(),
        },
        "required" => match (value, rule.as_array()) {
            (Value::Object(object), Some(names)) => names
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| !object.contains_key(*name))
                .map(|name| format!("{at}: the field {name:?} is missing"))
                .collect(),
            (_, None) => fail("required is not a list".to_string()),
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
        "enum" => match rule.as_array() {
            Some(allowed) if allowed.contains(value) => Vec::new(),
            Some(_) => fail(format!("{value} is not one of {rule}")),
            None => fail("enum is not a list".to_string()),
        },
        "const" => {
            if rule == value {
                Vec::new()
            } else {
                fail(format!("{value} is not {rule}"))
            }
        }
        "uniqueItems" => match (rule.as_bool(), value) {
            (None, _) => fail("uniqueItems is not true or false".to_string()),
            (Some(true), Value::Array(items)) => items
                .iter()
                .enumerate()
                .find(|(index, item)| items[..*index].contains(item))
                .map_or_else(Vec::new, |(index, item)| {
                    fail(format!("{item} at [{index}] appears earlier in the list"))
                }),
            _ => Vec::new(),
        },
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
    match (keyword, value) {
        ("pattern", Value::String(text)) => match pattern(rule) {
            Ok(pattern) if pattern.is_match(text) => Vec::new(),
            Ok(pattern) => fail(format!("{text:?} does not match {pattern}")),
            Err(why) => fail(why),
        },
        ("minimum" | "maximum", Value::Number(number)) => {
            let (Some(number), Some(bound)) = (number.as_f64(), rule.as_f64()) else {
                return fail(format!("{keyword} {rule} is not a number"));
            };
            if keyword == "minimum" && number < bound {
                fail(format!("{number} is below {rule}"))
            } else if keyword == "maximum" && number > bound {
                fail(format!("{number} is above {rule}"))
            } else {
                Vec::new()
            }
        }
        ("minLength", Value::String(text)) => {
            let Some(least) = rule.as_u64().and_then(|least| usize::try_from(least).ok()) else {
                return fail("minLength is not a whole number".to_string());
            };
            if text.chars().count() < least {
                fail(format!("{text:?} is shorter than {least}"))
            } else {
                Vec::new()
            }
        }
        ("anyOf" | "oneOf", _) => {
            let Some(results) = branches(root, rule, value, at) else {
                return fail(format!("{keyword} is not a list"));
            };
            let passed = results.iter().filter(|found| found.is_empty()).count();
            let holds = if keyword == "anyOf" {
                passed > 0
            } else {
                passed == 1
            };
            if holds {
                Vec::new()
            } else {
                branch_failure(at, keyword, &results)
            }
        }
        ("not", _) if errors(root, rule, value, at).is_empty() => {
            fail("the value passes the schema under not".to_string())
        }
        _ => Vec::new(),
    }
}

fn pattern(rule: &Value) -> Result<Regex, String> {
    let Some(text) = rule.as_str() else {
        return Err(format!("the pattern {rule} is not a string"));
    };
    PATTERNS.with(|cache| {
        cache
            .borrow_mut()
            .entry(text.to_string())
            .or_insert_with(|| {
                Regex::new(text)
                    .map_err(|error| format!("the pattern {text} does not compile: {error}"))
            })
            .clone()
    })
}

/// A reference of the form `#/$defs/<name>`, the only form the schema uses.
fn resolve<'a>(root: &'a Value, rule: &Value) -> Option<&'a Value> {
    let name = rule.as_str()?.strip_prefix("#/$defs/")?;
    root.get("$defs")?.get(name)
}

fn type_matches(rule: &Value, value: &Value) -> Result<bool, String> {
    let one = |name: &str| match name {
        "null" => Ok(value.is_null()),
        "boolean" => Ok(value.is_boolean()),
        "string" => Ok(value.is_string()),
        "array" => Ok(value.is_array()),
        "object" => Ok(value.is_object()),
        "number" => Ok(value.is_number()),
        "integer" => Ok(value.is_i64() || value.is_u64()),
        other => Err(format!(
            "the schema names the type {other:?}, which this check does not read"
        )),
    };
    match rule {
        Value::String(name) => one(name),
        Value::Array(names) => {
            for name in names.iter().filter_map(Value::as_str) {
                if one(name)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        other => Err(format!("a type is a name or a list of names, not {other}")),
    }
}

/// Every keyword in every schema position that this check does not read,
/// so an unknown keyword is found even where a document has no value.
#[must_use]
pub fn unknown_keywords(schema: &Value) -> Vec<String> {
    let mut found = Vec::new();
    walk_keywords(schema, "#", &mut found);
    found
}

fn walk_keywords(schema: &Value, at: &str, found: &mut Vec<String>) {
    let Value::Object(map) = schema else { return };
    for (keyword, rule) in map {
        let here = format!("{at}/{keyword}");
        match keyword.as_str() {
            "$defs" | "properties" => {
                for (name, inner) in rule.as_object().into_iter().flatten() {
                    walk_keywords(inner, &format!("{here}/{name}"), found);
                }
            }
            "items" | "additionalProperties" | "not" => walk_keywords(rule, &here, found),
            "anyOf" | "oneOf" => {
                for (index, inner) in rule.as_array().into_iter().flatten().enumerate() {
                    walk_keywords(inner, &format!("{here}/{index}"), found);
                }
            }
            name if NOTES.contains(&name) || RULES.contains(&name) => {}
            name => found.push(format!(
                "{at}: the keyword {name:?} is not read by this check"
            )),
        }
    }
}
