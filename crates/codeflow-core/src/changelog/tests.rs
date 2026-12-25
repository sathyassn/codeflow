use super::*;

const OLD: &str = "\
# Changelog

## [1.1.0] - 2026-11-02

You can export a report.
The search finds more.

### Added

- You can export a report.

## 1.0.0

No date, no link and no group here \u{2014} it was written before the standard.

- Everything (TSK-1). One. Two. Three.

[1.1.0]: https://example.com/compare/v1.0.0...v1.1.0
";

const NEW_VERSION: &str = "\
## [1.2.0] - 2026-12-23

The export is faster.
Old settings files stop working.

### Changed

- **Breaking: version 1 settings files are refused.** Run `tool migrate` once.
- The export is faster.

### Fixed

- The search finds names with an accent again.

";

/// `OLD` with `version` above its newest one, and the link of 1.2.0.
fn with(version: &str) -> String {
    let link = "[1.2.0]: https://example.com/compare/v1.1.0...v1.2.0\n[1.1.0]:";
    OLD.replace("## [1.1.0]", &format!("{version}## [1.1.0]"))
        .replace("[1.1.0]: ", &format!("{link} "))
}

fn judged(before: &str, after: &str) -> Outcome {
    let side = |text| Texts {
        changelog: Some(text),
        archive: None,
        unread: &[],
    };
    check(&REPOSITORY, &side(before), &side(after), &[])
}

/// Each fault as `path:line weight what | form`.
fn told(outcome: &Outcome) -> Vec<String> {
    outcome
        .faults
        .iter()
        .map(|fault| {
            let line = fault
                .line
                .map_or_else(|| "-".to_string(), |l| l.to_string());
            format!(
                "{}:{line} {:?} {} | {}",
                fault.path, fault.weight, fault.what, fault.form
            )
        })
        .collect()
}

/// The one fault `after` has over `OLD`.
fn only(after: &str) -> String {
    let told = told(&judged(OLD, after));
    assert_eq!(told.len(), 1, "{told:#?}");
    told[0].clone()
}

#[test]
fn a_version_by_the_standard_passes_and_old_text_is_not_judged() {
    let outcome = judged(OLD, &with(NEW_VERSION));
    assert_eq!(told(&outcome), Vec::<String>::new());
    assert!(outcome.new_entry && outcome.new_breaking);
    // The template of an empty changelog, and a file nobody touched.
    let empty = "# Changelog\n\nFor users.\n\n## [Unreleased]\n";
    let start = check(
        &REPOSITORY,
        &Texts::default(),
        &Texts {
            changelog: Some(empty),
            archive: None,
            unread: &[],
        },
        &[],
    );
    assert_eq!(told(&start), Vec::<String>::new());
    assert!(!judged(OLD, OLD).new_entry);
}

#[test]
fn a_changed_old_version_is_judged_as_a_whole() {
    // A new link line below the last version does not make that version new;
    // the test above shows it. A word in the version does.
    let after = OLD.replace("export a report.\n\n##", "export any report.\n\n##");
    assert_eq!(told(&judged(OLD, &after)), Vec::<String>::new());
    let after = OLD.replace("## [1.1.0] - 2026-11-02", "## [1.1.0]");
    assert!(only(&after).starts_with("CHANGELOG.md:3 Refused version 1.1.0 has no date"));
    let after = OLD.replace("[1.1.0]: https://example.com/compare/v1.0.0...v1.1.0\n", "");
    let fault = only(&after);
    assert!(
        fault.starts_with("CHANGELOG.md:3 Refused version 1.1.0 has no link"),
        "{fault}"
    );
}

#[test]
fn an_old_version_against_the_standard_stays_as_it_is() {
    // No date, no summary, no real link and an unknown group. The links of
    // all versions stand together at the end, where a new one joins them.
    let old = "\
# Changelog

## [1.0.0]

### Improved

- Everything (TSK-1).

[1.0.0]: compare/v1.0.0
";
    let new = old
        .replace("## [1.0.0]", &format!("{NEW_VERSION}## [1.0.0]"))
        .replace(
            "[1.0.0]: ",
            "[1.2.0]: https://example.com/compare/v1.0.0...v1.2.0\n[1.0.0]: ",
        );
    assert_eq!(told(&judged(old, &new)), Vec::<String>::new());
    // One changed word makes it new, and then the whole version counts.
    let faults = told(&judged(old, &old.replace("Everything", "Every thing")));
    for part in [
        "no date",
        "no summary",
        "no `https` address",
        "is no group",
        "`TSK-1`",
    ] {
        assert!(
            faults.iter().any(|f| f.contains(part)),
            "{part}: {faults:#?}"
        );
    }
}

#[test]
fn a_missing_part_of_a_version_is_refused_with_its_line_and_form() {
    for (from, to, expected) in [
        (
            " - 2026-12-23",
            "",
            "CHANGELOG.md:3 Refused version 1.2.0 has no date | write `## [1.2.0] - YYYY-MM-DD`",
        ),
        (
            "2026-12-23",
            "2026-02-30",
            "CHANGELOG.md:3 Refused version 1.2.0 has `2026-02-30` where its date belongs",
        ),
        (
            "- 2026-12-23",
            "23 December",
            "CHANGELOG.md:3 Refused version 1.2.0 has `23 December` where its date belongs",
        ),
        (
            "2026-12-23",
            "date unknown",
            "CHANGELOG.md:3 Refused version 1.2.0 says `date unknown`, and CHANGELOG-ARCHIVE.md does not",
        ),
        (
            "The export is faster.\nOld settings files stop working.\n\n",
            "",
            "CHANGELOG.md:3 Refused version 1.2.0 has no summary | write 2 to 5 lines",
        ),
    ] {
        let fault = only(&with(&NEW_VERSION.replacen(from, to, 1)));
        assert!(fault.starts_with(expected), "{expected}\n{fault}");
    }
}

#[test]
fn a_link_must_be_there_and_lead_to_a_real_address() {
    let good = with(NEW_VERSION);
    let fault = only(&good.replace("[1.2.0]: https://example.com/compare/v1.1.0...v1.2.0\n", ""));
    assert!(
        fault.contains("version 1.2.0 has no link | add the line `[1.2.0]: https://<host>/<owner>/<project>/compare/v1.1.0...v1.2.0`"),
        "{fault}"
    );
    for target in ["http://example.com/x", "compare/v1.2.0", "https://"] {
        let after = good.replace("https://example.com/compare/v1.1.0...v1.2.0", target);
        let fault = only(&after);
        let line = after
            .lines()
            .position(|l| l.starts_with("[1.2.0]:"))
            .unwrap()
            + 1;
        assert!(
            fault.starts_with(&format!(
                "CHANGELOG.md:{line} Refused the link of version 1.2.0"
            )),
            "{fault}"
        );
    }
    // The first version has nothing to compare with.
    let first = "## [0.1.0] - 2026-12-23\n\nOne.\nTwo.\n";
    let fault = told(&judged("", first));
    assert!(fault[0].contains("/releases/tag/v0.1.0`"), "{fault:?}");
}

#[test]
fn groups_are_known_single_filled_and_in_order() {
    let base = with(NEW_VERSION);
    for (from, to, expected) in [
        (
            "### Fixed",
            "### Improved",
            "CHANGELOG.md:13 Refused `### Improved` is no group | use one of `### Added`",
        ),
        (
            "### Fixed",
            "### fixed",
            "CHANGELOG.md:13 Refused `### fixed` is no group | write `### Fixed`",
        ),
        (
            "### Fixed",
            "### Changed",
            "CHANGELOG.md:13 Refused the group `### Changed` stands here a second time",
        ),
        (
            "### Fixed",
            "### Added",
            "CHANGELOG.md:13 Refused the group `### Added` stands after `### Changed`",
        ),
        (
            "- The search finds names with an accent again.\n",
            "<!-- - nothing yet -->\n",
            "CHANGELOG.md:13 Refused the group `### Fixed` has no entry",
        ),
    ] {
        let fault = only(&base.replacen(from, to, 1));
        assert!(fault.starts_with(expected), "{expected}\n{fault}");
    }
    // Only an entry with text fills a group.
    let entry = "- The search finds names with an accent again.\n";
    for hollow in [
        "```text\n- An example.\n```\n",
        "-\n",
        "- <!-- later -->\n",
        "- ...\n",
    ] {
        let fault = only(&base.replacen(entry, hollow, 1));
        assert!(
            fault.starts_with("CHANGELOG.md:13 Refused the group `### Fixed` has no entry"),
            "{hollow}{fault}"
        );
        let alone = judged("", &format!("## [Unreleased]\n\n### Fixed\n\n{hollow}"));
        assert!(!alone.new_entry, "{hollow}");
    }
    let faults = told(&judged(OLD, &base.replacen(entry, "It finds them.\n", 1)));
    assert!(
        faults.iter().any(|f| f.contains("13 Refused the group")),
        "{faults:?}"
    );
    // The closing marks of a heading are no part of its name.
    let closed = base.replacen("### Fixed", "### Fixed ###", 1);
    assert_eq!(told(&judged(OLD, &closed)), Vec::<String>::new());
}

#[test]
fn unreleased_needs_groups_but_no_date_link_or_summary() {
    let unreleased = "## [Unreleased]\n\n### Added\n\n- You can sort the list.\n\n";
    assert_eq!(told(&judged(OLD, &with(unreleased))), Vec::<String>::new());
    let fault = only(&with(
        "## [Unreleased]\n\n### New\n\n- You can sort the list.\n\n",
    ));
    assert!(fault.contains("`### New` is no group"), "{fault}");
    let fault = only(&with("## [Unreleased]\n\n- You can sort the list.\n\n"));
    assert!(
        fault.contains("5 Advice this entry stands in no group"),
        "{fault}"
    );
    let below = OLD.replace("## 1.0.0", "## [Unreleased]\n\n## 1.0.0");
    let fault = only(&below);
    assert!(
        fault.contains("Refused `Unreleased` stands below version 1.1.0"),
        "{fault}"
    );
}

#[test]
fn a_new_double_or_misplaced_version_is_refused_and_an_old_one_only_warned_about() {
    let doubled = with(&format!("{NEW_VERSION}{NEW_VERSION}"));
    let fault = only(&doubled);
    assert!(
        fault.contains("Refused version 1.2.0 stands here a second time, after line 3"),
        "{fault}"
    );
    let late = with(&NEW_VERSION.replace("1.2.0", "1.1.0-rc.1"));
    let faults = told(&judged(OLD, &late));
    assert!(
        faults[0].contains("Refused version 1.1.0 stands below the older version 1.1.0-rc.1"),
        "{faults:?}"
    );
    // The same two faults, there before the change.
    let after = doubled.replacen("finds names", "finds all names", 1);
    let faults = told(&judged(&doubled, &after));
    assert_eq!(faults.len(), 1, "{faults:#?}");
    assert!(faults[0].contains("Advice version 1.2.0 stands here a second time"));
    // An old double excuses no fault of another kind.
    let faults = told(&judged(&doubled, &late));
    assert!(
        faults[0].contains("Refused version 1.1.0 stands below"),
        "{faults:?}"
    );
    // One old double excuses one double, not a third copy.
    let tripled = with(&NEW_VERSION.repeat(3));
    let faults = told(&judged(&doubled, &tripled));
    assert_eq!(faults.len(), 2, "{faults:#?}");
    for weight in ["Advice", "Refused"] {
        let copy = format!("{weight} version 1.2.0 stands here a second time");
        assert!(faults.iter().any(|f| f.contains(&copy)), "{faults:#?}");
    }
}

#[test]
fn versions_order_as_semantic_versioning_does() {
    let entry = |name: &str| {
        format!(
            "## [{name}] - 2026-12-23\n\nOne.\nTwo.\n\n[{name}]: https://example.com/{name}\n\n"
        )
    };
    let file = |names: &[&str]| names.iter().map(|name| entry(name)).collect::<String>();
    let good = file(&["2.0.0", "2.0.0-rc.10", "2.0.0-rc.2", "1.10.0", "1.9.0"]);
    assert_eq!(told(&judged("", &good)), Vec::<String>::new());
    for names in [["1.9.0", "1.10.0"], ["2.0.0-rc.2", "2.0.0-rc.10"]] {
        let faults = told(&judged("", &file(&names)));
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert!(faults[0].contains("stands below the older version"));
    }
}

#[test]
fn another_heading_form_is_a_warning_and_its_text_is_not_judged() {
    for heading in [
        "## 1.2.0",
        "## [1.2.0](https://example.com) (2026-12-23)",
        "## [1.2] - 2026-12-23",
        "# v1.2.0",
        "## Errata",
    ] {
        let fault = only(&with(&format!("{heading}\n\n### Improved\n\n")));
        assert!(
            fault.starts_with(&format!("CHANGELOG.md:3 Advice `{heading}` is no heading")),
            "{fault}"
        );
    }
    let yanked = NEW_VERSION.replace("12-23\n", "12-23 [YANKED]\n");
    assert_eq!(told(&judged(OLD, &with(&yanked))), Vec::<String>::new());
}

#[test]
fn wording_is_only_a_warning() {
    let entry = "- The export is faster.\n";
    for (text, expected) in [
        ("- One. Two. Three.\n", "the entry has 3 sentences"),
        (
            "- See https://example.com/a. Two. Three.\n",
            "the entry has 3 sentences",
        ),
        (
            "- The export is faster (TSK-1721).\n",
            "the number `TSK-1721`",
        ),
        ("- The export is faster (`ADR-7`).\n", "the number `ADR-7`"),
        (
            "- The export is faster ([#12](https://example.com/12)).\n",
            "the number `#12`",
        ),
        (
            "- The export in `crates/a_b/src/lib.rs` is faster.\n",
            "path `crates/a_b/src/lib.rs`",
        ),
        (
            "- The export in lib_a/b_c/file.py is faster.\n",
            "path `lib_a/b_c/file.py`",
        ),
        (
            "- The export in src/a\\_b.rs is faster.\n",
            "path `src/a_b.rs`",
        ),
        ("- The export \u{2014} is faster.\n", "a dash"),
        (
            "- **BREAKING**: The export is gone. Use the import.\n",
            "in another form",
        ),
        (
            "- **Breaking: the export is gone.**\n",
            "does not say what to do",
        ),
        (
            "- **Breaking: the import is gone.** Use the export.\n",
            "to the top of its group",
        ),
        ("\nThe export is faster.\n", "this text is no entry"),
    ] {
        let version = NEW_VERSION.replace(entry, &format!("- The list is short.\n{text}"));
        let faults = told(&judged(OLD, &with(&version)));
        assert!(
            faults.iter().any(|f| f.contains(expected)),
            "{text}{faults:#?}"
        );
        assert!(faults.iter().all(|f| f.contains(" Advice ")), "{faults:#?}");
    }
    for summary in ["One line only.\n", "1\n2\n3\n4\n5\n6\n"] {
        let version = NEW_VERSION.replace(
            "The export is faster.\nOld settings files stop working.\n",
            summary,
        );
        let fault = only(&with(&version));
        assert!(
            fault.contains("5 Advice the summary of version 1.2.0 has"),
            "{fault}"
        );
    }
}

#[test]
fn plain_text_that_looks_like_a_slip_is_left_alone() {
    let entry = "- The export is faster.\n";
    for text in [
        "- Use e.g. `a.b` or version 4.2.0 of `x`. It works.\n",
        "- Set `color` to `#123456` in `.codeflow/policy.json`, `AGENTS.md` or `docs/guide.md`.\n",
        "- See https://example.com/src/a.rs#12 or <https://example.com/pull/12>.\n",
        "- See https://example.com/TSK-12 for the steps.\n",
        "- It takes 5\u{2013}10 seconds, uses UTF-8 and runs\n  `.codeflow/ci-setup.sh`.\n",
        "- A list:\n  - one part\n  - another part\n",
        "- An example. It ends here.\n\n  ```text\n  A. B. C. crates/x.rs\n  ```\n",
    ] {
        let version = with(&NEW_VERSION.replace(entry, text));
        assert_eq!(told(&judged(OLD, &version)), Vec::<String>::new(), "{text}");
    }
}

#[test]
fn an_entry_that_moves_or_wraps_anew_is_not_new() {
    let before = with("## [Unreleased]\n\n### Fixed\n\n- An old slip (TSK-9) in a long entry.\n\n");
    let version = "## [1.2.0] - 2026-12-23\n\nOne.\nTwo.\n\n### Fixed\n\n- An old slip (TSK-9)\n  in a long entry.\n\n";
    let outcome = judged(&before, &with(version));
    assert_eq!(told(&outcome), Vec::<String>::new());
    assert!(!outcome.new_entry);
}

#[test]
fn text_that_never_ends_cannot_hide_a_version() {
    for (open, kind) in [("<!-- draft\n\n", "comment"), ("```text\n\n", "code block")] {
        let fault = only(&with(&format!("{open}## [1.2.0]\n\n")).replace("[1.2.0]: ", "[x]: "));
        assert!(
            fault.starts_with(&format!(
                "CHANGELOG.md:3 Refused a {kind} starts here and never ends"
            )),
            "{fault}"
        );
    }
    // Closed, both only hold an example.
    for example in ["<!--\n## [9.9.9]\n-->\n\n", "```text\n## [9.9.9]\n```\n\n"] {
        let after = OLD.replace("## [1.1.0]", &format!("{example}## [1.1.0]"));
        assert_eq!(told(&judged(OLD, &after)), Vec::<String>::new());
    }
}

#[test]
fn line_ends_and_a_byte_order_mark_do_not_matter() {
    let windows = |text: &str| format!("\u{feff}{}", text.replace('\n', "\r\n"));
    assert_eq!(
        told(&judged(&windows(OLD), &windows(&with(NEW_VERSION)))),
        Vec::<String>::new()
    );
    // Only the line ends change: nothing is new.
    let unix = with(NEW_VERSION);
    assert!(!judged(&unix, &unix.replace('\n', "\r\n")).new_entry);
}

fn archived(before: Texts<'_>, after: Texts<'_>) -> Vec<String> {
    told(&check(&REPOSITORY, &before, &after, &[]))
}

#[test]
fn an_archive_never_changes_and_never_goes() {
    let side = |archive| Texts {
        changelog: None,
        archive,
        unread: &[],
    };
    let faults = archived(side(Some("a\nb\nc\n")), side(Some("a\nB\nc\n")));
    assert!(
        faults[0].starts_with("CHANGELOG-ARCHIVE.md:2 Refused the archive differs from here on"),
        "{faults:?}"
    );
    let faults = archived(side(Some("a\nb\n")), side(Some("a\n")));
    assert!(
        faults[0].starts_with("CHANGELOG-ARCHIVE.md:1 Refused"),
        "{faults:?}"
    );
    let faults = archived(side(Some("a\n")), side(None));
    assert!(faults[0].starts_with("CHANGELOG-ARCHIVE.md:- Refused the archive is gone"));
    let large = Texts {
        unread: &[("CHANGELOG-ARCHIVE.md", "is larger than 8 MiB")],
        ..Texts::default()
    };
    let faults = archived(large, side(Some("a\n")));
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(faults[0].starts_with("CHANGELOG-ARCHIVE.md:1 Refused the archive was replaced"));
    assert_eq!(
        archived(side(Some(OLD)), side(Some(OLD))),
        Vec::<String>::new()
    );
}

#[test]
fn the_step_to_an_archive_keeps_old_faults_and_judges_the_rewrite() {
    let old = format!("{OLD}\n## [1.1.0]\n\n- Twice.\n");
    let before = Texts {
        changelog: Some(&old),
        archive: None,
        unread: &[],
    };
    let rewritten = "# Changelog\n\n## [1.0.0] - date unknown\n\nOne.\nTwo.\n\n[1.0.0]: https://example.com/v1.0.0\n";
    let after = Texts {
        changelog: Some(rewritten),
        archive: Some(&old),
        unread: &[],
    };
    // The archive holds `## 1.0.0`, so its date may be unknown.
    let faults = archived(before, after);
    assert_eq!(faults.len(), 1, "{faults:#?}");
    assert!(faults[0].contains("Advice version 1.1.0 stands here a second time"));
    // An archive that is not the old file, word for word.
    let edited = old.replace("Twice", "Once");
    let faults = archived(
        before,
        Texts {
            changelog: Some(rewritten),
            archive: Some(&edited),
            unread: &[],
        },
    );
    assert!(faults
        .iter()
        .any(|f| f.contains("Advice the new archive differs from the old CHANGELOG.md")));
}

#[test]
fn a_changelog_that_goes_is_a_warning() {
    let faults = archived(
        Texts {
            changelog: Some(OLD),
            archive: None,
            unread: &[],
        },
        Texts::default(),
    );
    assert!(faults[0].starts_with("CHANGELOG.md:- Advice the changelog is gone"));
    for empty in ["", "\n \r\n"] {
        let faults = told(&judged(OLD, empty));
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert!(faults[0].starts_with("CHANGELOG.md:1 Advice the changelog is empty"));
        assert_eq!(told(&judged("", empty)), Vec::<String>::new());
    }
}

#[test]
fn notes_are_judged_by_the_same_form_and_only_warned_about() {
    let judge = |before: Option<&str>, after: &str| {
        check(
            &REPOSITORY,
            &Texts::default(),
            &Texts::default(),
            &[Note {
                path: "changelog.d/TSK-1.md",
                before,
                after,
            }],
        )
    };
    let good = "### Fixed\n\n<!-- codeflow:release-impact patch -->\n- **The search is faster.**\n\n\
                ### Added\n\n<!-- codeflow:release-impact major -->\n- **Breaking: the list is gone.** Use the table.\n";
    let outcome = judge(None, good);
    // A release tool puts the groups of a note in order.
    assert_eq!(told(&outcome), Vec::<String>::new());
    assert!(outcome.new_entry && outcome.new_breaking);
    for (text, expected) in [
        (
            "### Improved\n\n- It is faster.\n",
            "TSK-1.md:1 Advice `### Improved` is no group",
        ),
        (
            "### Fixed\n",
            "TSK-1.md:1 Advice the group `### Fixed` has no entry",
        ),
        (
            "- It is faster.\n",
            "TSK-1.md:1 Advice this text stands in no group",
        ),
        (
            "## [1.2.0]\n\n### Fixed\n\n- It is faster.\n",
            "TSK-1.md:1 Advice `## [1.2.0]` is a version heading",
        ),
        (
            "### Fixed\n\n- It is faster (TSK-1).\n",
            "TSK-1.md:3 Advice the entry has the number",
        ),
        (
            "### Fixed\n\n<!-- open\n",
            "TSK-1.md:3 Advice a comment starts here",
        ),
    ] {
        let faults = told(&judge(None, text));
        assert!(
            faults.iter().any(|f| f.contains(expected)),
            "{text}{faults:#?}"
        );
        assert!(faults.iter().all(|f| f.contains(" Advice ")), "{faults:#?}");
    }
    // An entry the note already had is not judged again.
    let before = "### Fixed\n\n- It is faster (TSK-1).\n";
    let outcome = judge(Some(before), &format!("{before}- It is smaller.\n"));
    assert_eq!(told(&outcome), Vec::<String>::new());
    assert!(outcome.new_entry);
}

#[test]
fn every_day_of_the_calendar_and_no_other_is_a_date() {
    for day in ["2026-12-31", "2024-02-29", "2000-02-29", "2026-04-30"] {
        assert!(is_day(day), "{day}");
    }
    for text in [
        "2026-02-29",
        "1900-02-29",
        "2026-04-31",
        "2026-13-01",
        "2026-00-10",
        "2026-1-1",
        "2026/12/23",
        "2026-12-23x",
        "\u{ff12}026-12-23",
        "",
    ] {
        assert!(!is_day(text), "{text}");
    }
}
