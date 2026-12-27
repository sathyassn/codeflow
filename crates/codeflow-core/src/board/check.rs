//! `codeflow board check`: refuse a `board/v1` document that is not exactly
//! what the export writes.
//!
//! The order of the checks: strict JSON (a key written twice is refused),
//! the `board/v1` JSON Schema (`board::schema`), the typed read (every struct refuses an unknown field, and no field has
//! a default, so a missing stamp field is refused), the schema name, the
//! fact rule (a value or the reason it is missing, never both or neither),
//! the order of lists, the counts, the digest, and last the file bytes.

use serde::Serialize;

use super::doc::{self, Board, SCHEMA};
use super::model::State;

/// One refusal, with the JSON path it applies to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    pub path: String,
    pub detail: String,
}

/// Check the bytes of a `board/v1` file.
///
/// # Errors
/// Every refusal found. A document that does not parse returns only that.
#[allow(clippy::too_many_lines)]
pub fn check(bytes: &[u8]) -> Result<Board, Vec<Refusal>> {
    let refuse = |path: &str, detail: String| Refusal {
        path: path.to_string(),
        detail,
    };
    let value: serde_json::Value = crate::strict_json::parse_strict_json(bytes)
        .map_err(|error| vec![refuse("$", format!("not valid JSON for board/v1: {error}"))])?;
    let mut found = Vec::new();
    // What the schema refuses is refused here too, patterns included.
    for error in super::schema::validate(&value) {
        let (path, detail) = error.split_once(": ").unwrap_or(("$", error.as_str()));
        found.push(refuse(
            path,
            format!("the board/v1 schema refuses this: {detail}"),
        ));
    }
    facts(&value, "$", &mut found);
    let board: Board = serde_json::from_value(value)
        .map_err(|error| vec![refuse("$", format!("not the board/v1 form: {error}"))])?;
    if board.schema != SCHEMA {
        found.push(refuse(
            "$.schema",
            format!("this version reads {SCHEMA}, not {:?}", board.schema),
        ));
    }
    // The export sorts ids by `id_order`, which compares the number:
    // TSK-99 comes before TSK-100.
    let sorted_by_id = |ids: Vec<&str>| {
        ids.windows(2)
            .all(|pair| super::id_order(pair[0]) < super::id_order(pair[1]))
    };
    if !sorted_by_id(board.tasks.iter().map(|task| task.id.as_str()).collect()) {
        found.push(refuse(
            "$.tasks",
            "tasks are not sorted by id without repeats".to_string(),
        ));
    }
    if !sorted_by_id(board.epics.iter().map(|epic| epic.id.as_str()).collect()) {
        found.push(refuse(
            "$.epics",
            "epics are not sorted by id without repeats".to_string(),
        ));
    }
    if !board
        .damaged_records
        .windows(2)
        .all(|pair| pair[0].path <= pair[1].path)
    {
        found.push(refuse(
            "$.damaged_records",
            "damaged records are not sorted by path".to_string(),
        ));
    }
    if let Some(prs) = &board.pull_requests.value {
        if !prs.windows(2).all(|pair| pair[0].number < pair[1].number) {
            found.push(refuse(
                "$.pull_requests",
                "pull requests are not sorted by number without repeats".to_string(),
            ));
        }
    }
    let state_of = |task: &doc::TaskView| task.state.as_ref().map(|state| state.value);
    let counts = doc::Counts {
        tasks: board.tasks.len(),
        done: board
            .tasks
            .iter()
            .filter(|task| state_of(task) == Some(State::Done))
            .count(),
        not_proven: board.tasks.iter().filter(|task| task.not_proven).count(),
        unknown: board
            .tasks
            .iter()
            .filter(|task| state_of(task) == Some(State::Unknown))
            .count(),
    };
    if counts != board.counts {
        found.push(refuse(
            "$.counts",
            format!("the counts do not match the tasks: the tasks give {counts:?}"),
        ));
    }
    match doc::digest(&board) {
        Ok(digest) if digest == board.digest => {}
        Ok(digest) => found.push(refuse(
            "$.digest",
            format!("the digest does not match the document: it is {digest}"),
        )),
        Err(error) => found.push(refuse(
            "$.digest",
            format!("the digest cannot be computed: {error}"),
        )),
    }
    // Last: the bytes are the file form the export writes, pretty-printed
    // with sorted keys and one final newline.
    if found.is_empty() {
        match doc::to_file_bytes(&board) {
            Ok(expected) if expected == bytes => {}
            Ok(_) => found.push(refuse(
                "$",
                "the file is not in the form the export writes: sorted keys, pretty-printed, one final newline".to_string(),
            )),
            Err(error) => found.push(refuse("$", format!("the file form cannot be computed: {error}"))),
        }
    }
    if found.is_empty() {
        Ok(board)
    } else {
        Err(found)
    }
}

/// Every object shaped as a fact (`value`, `source`, `visibility`,
/// `missing`) has a value or a reason, never both and never neither.
fn facts(value: &serde_json::Value, path: &str, found: &mut Vec<Refusal>) {
    match value {
        serde_json::Value::Object(map) => {
            let is_fact = map.len() == 4
                && ["value", "source", "visibility", "missing"]
                    .iter()
                    .all(|key| map.contains_key(*key));
            if is_fact {
                let has_value = !map["value"].is_null();
                let has_reason = !map["missing"].is_null();
                if has_value == has_reason {
                    found.push(Refusal {
                        path: path.to_string(),
                        detail: if has_value {
                            "a fact has a value and a reason it is missing".to_string()
                        } else {
                            "a fact has neither a value nor the reason it is missing".to_string()
                        },
                    });
                }
            }
            for (key, inner) in map {
                facts(inner, &format!("{path}.{key}"), found);
            }
        }
        serde_json::Value::Array(items) => {
            for (index, inner) in items.iter().enumerate() {
                facts(inner, &format!("{path}[{index}]"), found);
            }
        }
        _ => {}
    }
}

/// The JSON Schema of `board/v1`, embedded so other tools can read it from
/// the binary. `board check` does not use it; the typed read is stricter.
pub const SCHEMA_JSON: &str = include_str!("../../schemas/board-v1.schema.json");
