//! Parity and safety contract for the embedded cf-ui terminal and state
//! tables (TSK-1844 AC-1, AC-3, AC-4).
//!
//! Compares the embedded tables in `codeflow-core` against `ui/look/terminal.json`
//! and `ui/look/states.json` on disk. Any one-byte edit in either `ui/look/`
//! file fails closed, naming the file and differing field.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use codeflow_core::terminal::{
    capability_token, capability_token_for_count, contract_state_token, record_token,
    record_token_for_count, state_token, state_token_for_count, states_contract, states_json,
    style_for, terminal_contract, terminal_json, Basis, Line, Sign, StatesContract, Style,
    StyledBlock, TerminalContract,
};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root resolves")
}

#[test]
fn embedded_terminal_json_matches_ui_look_every_field_and_byte() {
    let path = repo_root().join("ui/look/terminal.json");
    let disk_raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let disk: TerminalContract = serde_json::from_str(&disk_raw)
        .unwrap_or_else(|e| panic!("ui/look/terminal.json failed to parse: {e}"));
    let embedded = terminal_contract();

    assert_eq!(
        embedded.schema, disk.schema,
        "ui/look/terminal.json field `schema` drifted"
    );
    assert_eq!(
        embedded.ansi16, disk.ansi16,
        "ui/look/terminal.json field `ansi16` drifted"
    );
    assert_eq!(
        embedded.colours, disk.colours,
        "ui/look/terminal.json field `colours` drifted"
    );
    for (key, disk_spec) in &disk.signs {
        let emb_spec = embedded
            .signs
            .get(key)
            .unwrap_or_else(|| panic!("ui/look/terminal.json field `signs.{key}` missing"));
        assert_eq!(
            emb_spec.sign, disk_spec.sign,
            "ui/look/terminal.json field `signs.{key}.sign` drifted"
        );
        assert_eq!(
            emb_spec.plain, disk_spec.plain,
            "ui/look/terminal.json field `signs.{key}.plain` drifted"
        );
        assert_eq!(
            emb_spec.word, disk_spec.word,
            "ui/look/terminal.json field `signs.{key}.word` drifted"
        );
        assert_eq!(
            emb_spec.colour, disk_spec.colour,
            "ui/look/terminal.json field `signs.{key}.colour` drifted"
        );
    }
    assert_eq!(
        embedded.signs.len(),
        disk.signs.len(),
        "ui/look/terminal.json field `signs` key count drifted"
    );
    assert_eq!(
        embedded.signs.len(),
        Sign::ALL.len(),
        "Sign::ALL must cover every sign in ui/look/terminal.json"
    );
    for (key, disk_spec) in &disk.basis {
        let emb_spec = embedded
            .basis
            .get(key)
            .unwrap_or_else(|| panic!("ui/look/terminal.json field `basis.{key}` missing"));
        assert_eq!(
            emb_spec, disk_spec,
            "ui/look/terminal.json field `basis.{key}` drifted"
        );
    }
    assert_eq!(
        embedded.basis.len(),
        Basis::ALL.len(),
        "Basis::ALL must cover every basis in ui/look/terminal.json"
    );
    assert_eq!(
        embedded.order, disk.order,
        "ui/look/terminal.json field `order` drifted"
    );
    assert_eq!(
        embedded.width, disk.width,
        "ui/look/terminal.json field `width` drifted"
    );
    // Catch any one-byte drift anywhere in the file, including notes/formatting.
    assert_eq!(
        terminal_json(),
        disk_raw,
        "ui/look/terminal.json bytes drifted from crates/codeflow-core/src/look/terminal.json"
    );
}

#[test]
fn embedded_states_json_matches_ui_look_every_field_and_byte() {
    let path = repo_root().join("ui/look/states.json");
    let disk_raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let disk: StatesContract = serde_json::from_str(&disk_raw)
        .unwrap_or_else(|e| panic!("ui/look/states.json failed to parse: {e}"));
    let embedded = states_contract();

    assert_eq!(
        embedded.schema, disk.schema,
        "ui/look/states.json field `schema` drifted"
    );
    assert_eq!(
        embedded.order, disk.order,
        "ui/look/states.json field `order` drifted"
    );
    for (key, disk_spec) in &disk.states {
        let emb_spec = embedded
            .states
            .get(key)
            .unwrap_or_else(|| panic!("ui/look/states.json field `states.{key}` missing"));
        assert_eq!(
            emb_spec.label, disk_spec.label,
            "ui/look/states.json field `states.{key}.label` drifted"
        );
        assert_eq!(
            emb_spec.help, disk_spec.help,
            "ui/look/states.json field `states.{key}.help` drifted"
        );
        assert_eq!(
            emb_spec.mark, disk_spec.mark,
            "ui/look/states.json field `states.{key}.mark` drifted"
        );
        assert_eq!(
            emb_spec.counted, disk_spec.counted,
            "ui/look/states.json field `states.{key}.counted` drifted"
        );
        // Every state's mark must exist in terminal.json.
        assert!(
            terminal_contract().signs.contains_key(&disk_spec.mark),
            "ui/look/states.json field `states.{key}.mark` ({}) is absent from terminal.json",
            disk_spec.mark
        );
    }
    assert_eq!(
        embedded.states.len(),
        disk.states.len(),
        "ui/look/states.json field `states` key count drifted"
    );
    assert_eq!(
        embedded.fleet, disk.fleet,
        "ui/look/states.json field `fleet` drifted"
    );
    assert_eq!(
        embedded.board, disk.board,
        "ui/look/states.json field `board` drifted"
    );
    assert_eq!(
        embedded.priority, disk.priority,
        "ui/look/states.json field `priority` drifted"
    );
    assert_eq!(
        embedded.source, disk.source,
        "ui/look/states.json field `source` drifted"
    );
    assert_eq!(
        states_json(),
        disk_raw,
        "ui/look/states.json bytes drifted from crates/codeflow-core/src/look/states.json"
    );
}

#[test]
fn every_state_sign_always_has_its_word_and_unknown_falls_back() {
    for style in [Style::Colour, Style::Plain] {
        for key in states_contract().states.keys() {
            let tok = contract_state_token(key, style);
            let label = &states_contract().states[key].label;
            assert!(
                tok.as_str().ends_with(label),
                "state {key} ({style:?}) missing word {label:?}: {:?}",
                tok.as_str()
            );
            if style == Style::Plain {
                assert!(!tok.as_str().contains('\x1b'));
            }
        }
        assert_eq!(
            state_token("no-such-state", Style::Plain).as_str(),
            "? Unknown"
        );
        assert_eq!(
            record_token("no-such-record-status", Style::Plain).as_str(),
            "? Unknown"
        );
        assert_eq!(
            capability_token("no-such-cap", Style::Plain).as_str(),
            "? Unknown"
        );
    }
}

#[test]
fn plain_deduplicates_matching_sign_word_and_zero_count_has_no_colour() {
    // Agreed reading of AC-3: when the plain sign equals the word ignoring
    // case (such as `done` / `Done`), print the word once; distinct plain
    // signs (`ok Passed`, `x Failed`) stay beside their words.
    assert_eq!(Sign::Done.token(Style::Plain).as_str(), "Done");
    assert_eq!(record_token("complete", Style::Plain).as_str(), "Done");
    assert_eq!(
        Sign::Approved.with_word("Passed", Style::Plain).as_str(),
        "ok Passed"
    );
    assert_eq!(Sign::Failed.token(Style::Plain).as_str(), "x Failed");

    // Capability words stay honest beside their signs.
    assert_eq!(
        capability_token("shipped", Style::Plain).as_str(),
        "done shipped"
    );
    assert_eq!(
        capability_token("shipped", Style::Colour).as_str(),
        "\x1b[32m■\x1b[0m shipped"
    );
    assert_eq!(
        capability_token("building", Style::Plain).as_str(),
        "~ building"
    );
    assert_eq!(
        capability_token("planned", Style::Plain).as_str(),
        "o planned"
    );
    assert_eq!(
        capability_token("deprecated", Style::Plain).as_str(),
        ". deprecated"
    );

    // Count of 0 gets no colour in Colour mode.
    assert_eq!(
        state_token_for_count("invalid", 0, Style::Colour).as_str(),
        "✕ Record error"
    );
    assert_eq!(
        state_token_for_count("invalid", 1, Style::Colour).as_str(),
        "\x1b[31m✕\x1b[0m Record error"
    );
    assert_eq!(
        record_token_for_count("complete", 0, Style::Colour).as_str(),
        "■ Done"
    );
    assert_eq!(
        capability_token_for_count("shipped", 0, Style::Colour).as_str(),
        "■ shipped"
    );
}

#[test]
fn styled_writer_escapes_untrusted_escapes_and_forged_lines() {
    let mut block = StyledBlock::new();
    block.line(|l| {
        l.token(&state_token("active", Style::Colour));
        l.text(": TSK-001 \x1b[31mRED\x1b[0m\u{202e}\nforged: column zero");
    });
    let out = block.as_str();
    assert!(out.contains("\\x1b[31mRED\\x1b[0m\\u{202e}"), "{out:?}");
    assert!(out.contains("\n  forged: column zero\n"), "{out:?}");
    assert!(
        out.lines().all(|line| !line.starts_with("forged:")),
        "{out:?}"
    );

    let mut plain = Line::new();
    plain.token(&state_token("landed", style_for(false, None)));
    plain.text(": TSK-002 \x1b[31mRED");
    assert!(!plain.as_str().contains('\x1b'));
    assert_eq!(plain.as_str(), "+ Merged: TSK-002 \\x1b[31mRED");

    assert_eq!(style_for(true, Some(OsStr::new("1"))), Style::Plain);
    assert_eq!(style_for(true, Some(OsStr::new(""))), Style::Colour);
    assert_eq!(style_for(true, None), Style::Colour);
    assert_eq!(style_for(false, None), Style::Plain);
}
