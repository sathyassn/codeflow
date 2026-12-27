//! Behavioral contract for the host-neutral Claude+Codex duo.
//!
//! Mirror tests prove byte parity. These assertions pin the semantics that
//! must survive wording refactors and scaffold updates.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use codeflow_core::model_catalog::{
    Adoption, Alternative, Catalog, Effort, EligibilityRequest, Lifecycle, ParticipantLabel,
    Resolution, ResolveRequest, Target,
};
use codeflow_core::validate::parse_frontmatter;
use codeflow_core::workgraph::record_text::has_section;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// TSK-129: the quality contract loads by section from an index, so a pin on
/// "the quality contract" reads the index and every section file together.
fn read_quality_contract() -> String {
    let resources = "assets/base/agents/skills/cf-model-orchestrator/resources";
    let mut sections: Vec<_> = std::fs::read_dir(repo_root().join(resources).join("quality"))
        .expect("quality sections")
        .map(|entry| entry.expect("section entry").path())
        .collect();
    sections.sort();
    let mut contract = read(&format!("{resources}/quality-contract.md"));
    for section in sections {
        contract.push('\n');
        contract.push_str(&std::fs::read_to_string(&section).expect("read section"));
    }
    contract
}

/// TSK-129: the orchestrator skill keeps what every task needs and moves
/// trigger-only text to `references/`; a pin on the skill reads both.
fn read_orchestrator_skill() -> String {
    let skill = "assets/base/agents/skills/cf-model-orchestrator";
    let mut references: Vec<_> = std::fs::read_dir(repo_root().join(skill).join("references"))
        .expect("orchestrator references")
        .map(|entry| entry.expect("reference entry").path())
        .collect();
    references.sort();
    let mut text = read(&format!("{skill}/SKILL.md"));
    for reference in references {
        text.push('\n');
        text.push_str(&std::fs::read_to_string(&reference).expect("read reference"));
    }
    text
}

/// TSK-129: capability-routing also loads by section from an index.
/// TSK-184: the six every-task routing files merged into the orchestrator's
/// seat section (the session-level routing read) and the plan's assignment
/// section, so the routing contract reads those homes too.
fn read_routing_contract() -> String {
    let resources = "assets/base/agents/skills/cf-model-orchestrator/resources";
    let mut sections: Vec<_> = std::fs::read_dir(repo_root().join(resources).join("routing"))
        .expect("routing sections")
        .map(|entry| entry.expect("section entry").path())
        .collect();
    sections.sort();
    let mut contract = read(&format!("{resources}/capability-routing.md"));
    for section in sections {
        contract.push('\n');
        contract.push_str(&std::fs::read_to_string(&section).expect("read section"));
    }
    for home in [
        "assets/base/agents/skills/cf-model-orchestrator/SKILL.md".to_string(),
        format!("{resources}/quality/plan.md"),
    ] {
        contract.push('\n');
        contract.push_str(&read(&home));
    }
    contract
}

fn normalize_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A count as the docs write it in prose, for 0 to 99.
fn number_word(n: usize) -> String {
    const ONES: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    assert!(n < 100, "number_word covers 0 to 99, not {n}");
    match (n / 10, n % 10) {
        (0 | 1, _) => ONES[n].to_string(),
        (tens, 0) => TENS[tens - 2].to_string(),
        (tens, ones) => format!("{}-{}", TENS[tens - 2], ONES[ones]),
    }
}

#[test]
fn number_word_writes_counts_as_the_docs_do() {
    assert_eq!(number_word(9), "nine");
    assert_eq!(number_word(19), "nineteen");
    assert_eq!(number_word(20), "twenty");
    assert_eq!(number_word(27), "twenty-seven");
    assert_eq!(number_word(99), "ninety-nine");
}

#[path = "../../codeflow-core/tests/support/catalog_fixture.rs"]
mod fixture_data;

const CATALOG: &str =
    "assets/base/agents/skills/cf-model-orchestrator/resources/current-ensemble.json";
/// The roster decision record. Its acceptance date and the date of each of
/// its dated Notes are the operator decisions a designation may carry.
const ROSTER_ADR: &str = "ADR-0069-";

/// `YYYY-MM-DD`, the only date shape the decision records use.
fn is_date(text: &str) -> bool {
    text.len() == 10
        && text.char_indices().all(|(i, c)| {
            if i == 4 || i == 7 {
                c == '-'
            } else {
                c.is_ascii_digit()
            }
        })
}

/// The accepted date in the roster ADR's front matter plus every
/// `## Note (YYYY-MM-DD)` heading in it, read from the record.
fn roster_decision_dates() -> BTreeSet<String> {
    let decisions = repo_root().join("docs/decisions");
    let matches: Vec<_> = std::fs::read_dir(&decisions)
        .expect("decision records")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "md")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(ROSTER_ADR))
        })
        .collect();
    let [path] = matches.as_slice() else {
        panic!("expected exactly one {ROSTER_ADR}*.md, found {matches:?}");
    };
    let text = std::fs::read_to_string(path).expect("read roster ADR");
    decision_dates(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The top-level `status` must be `accepted`; the decisions are the
/// top-level `date` and each visible level-two `## Note (YYYY-MM-DD)`
/// heading, read with the validator's own front matter parser and record
/// scanner, so text in a fence or an HTML comment counts for nothing.
fn decision_dates(text: &str) -> Result<BTreeSet<String>, String> {
    let (front, body) = parse_frontmatter(text.as_bytes()).map_err(|error| error.to_string())?;
    let field = |key: &str| {
        front
            .get(key)
            .and_then(|value| value.as_str())
            .map(str::trim)
    };
    if field("status") != Some("accepted") {
        return Err(format!("status {:?} is not accepted", front.get("status")));
    }
    let accepted = field("date")
        .filter(|date| is_date(date))
        .ok_or("no YYYY-MM-DD acceptance date")?;
    let body = String::from_utf8_lossy(&body);
    let mut dates = BTreeSet::from([accepted.to_string()]);
    dates.extend(
        body.lines()
            .filter_map(|line| {
                line.trim()
                    .strip_prefix("## Note (")?
                    .strip_suffix(')')
                    .filter(|date| is_date(date))
                    .map(str::to_string)
            })
            .filter(|date| has_section(&body, &format!("## Note ({date})"))),
    );
    Ok(dates)
}

/// The decision dates come from the ADR's top-level front matter and its
/// visible `## Note (date)` headings only.
#[test]
fn roster_decision_dates_read_top_level_status_and_visible_notes() {
    let adr = |front: &str, body: &str| format!("---\n{front}\n---\n\n# Roster\n\n{body}");
    let note = "## Note (2026-11-02)\n\nA later decision.\n";
    let both = BTreeSet::from(["2026-11-01".to_string(), "2026-11-02".to_string()]);
    let mut failures = Vec::new();
    // A proposed record whose nested field says accepted is not accepted.
    let nested = "id: ADR-0001\nstatus: proposed\nreview:\n  status: accepted\ndate: 2026-11-01";
    if decision_dates(&adr(nested, note)).is_ok() {
        failures.push("a nested status: accepted passed a proposed record".to_string());
    }
    // Quoted and commented forms of the top-level status are accepted.
    for status in ["status: \"accepted\"", "status: accepted # reviewed"] {
        match decision_dates(&adr(
            &format!("id: ADR-0001\n{status}\ndate: 2026-11-01"),
            note,
        )) {
            Ok(dates) if dates == both => {}
            other => failures.push(format!("{status}: {other:?}")),
        }
    }
    // An example heading in a fence or an HTML comment authorizes no date.
    for example in [
        "```markdown\n## Note (2026-11-03)\n```\n",
        "~~~\n## Note (2026-11-03)\n~~~\n",
        "<!--\n## Note (2026-11-03)\n-->\n",
    ] {
        let front = "id: ADR-0001\nstatus: accepted\ndate: 2026-11-01";
        match decision_dates(&adr(front, &format!("{note}\n{example}"))) {
            Ok(dates) if dates == both => {}
            other => failures.push(format!("example {example:?}: {other:?}")),
        }
    }
    assert!(
        failures.is_empty(),
        "decision dates misread:\n{}",
        failures.join("\n")
    );
}

const AUTHORS: [Option<&str>; 4] = [None, Some("claude"), Some("codex"), Some("grok")];

fn managed_catalog() -> Catalog {
    Catalog::parse(read(CATALOG).as_bytes()).expect("managed catalog validates")
}

fn fictional_catalog() -> Catalog {
    let mut catalog =
        Catalog::parse(fixture_data::fixture().to_string().as_bytes()).expect("fictional catalog");
    // TSK-079's fixture keeps a design-implementation duty that is open until
    // scoped evidence exists; the managed catalog defines no such duty.
    catalog.duties.remove("design-implementation");
    // Date its designations on a decision the roster ADR records, never on
    // the fixture's own literal, and cite that date in each record as the
    // managed catalog's records do.
    let decision = roster_decision_dates()
        .into_iter()
        .next()
        .expect("a roster decision date");
    for designation in catalog
        .lines
        .iter_mut()
        .flat_map(|line| &mut line.versions)
        .flat_map(|version| &mut version.designations)
    {
        designation.date.clone_from(&decision);
        designation.record = format!("{}, {}", designation.record, designation.date);
    }
    catalog
}

fn lineage_of_seat<'a>(catalog: &'a Catalog, seat: &str) -> &'a str {
    let family = &catalog
        .seats
        .iter()
        .find(|s| s.id == seat)
        .expect("seat")
        .family;
    &catalog
        .families
        .iter()
        .find(|f| &f.id == family)
        .expect("family")
        .lineage
}

fn hosts(catalog: &Catalog) -> Vec<&str> {
    catalog
        .families
        .iter()
        .flat_map(|family| family.harnesses.iter().map(String::as_str))
        .collect()
}

fn resolve(catalog: &Catalog, duty: &str, host: &str, author: Option<&str>) -> Resolution {
    let observed = BTreeMap::new();
    catalog
        .resolve(&ResolveRequest {
            duty,
            task: "",
            host_harness: host,
            author_lineage: author,
            exclusions: &[],
            observed_ids: &observed,
            trigger_facts: &[],
            area: None,
            requested_override: None,
            operator_override: None,
        })
        .unwrap_or_else(|error| panic!("{duty} on {host}: {error}"))
}

/// Every line a seat lists has a version that can hold that seat at high.
fn every_seat_line_can_be_eligible(catalog: &Catalog) -> Result<(), String> {
    let observed = BTreeMap::new();
    for seat in &catalog.seats {
        for id in &seat.lines {
            let line = catalog
                .lines
                .iter()
                .find(|l| &l.id == id)
                .ok_or(id.clone())?;
            let eligible = line.versions.iter().any(|version| {
                version.selectors.keys().any(|harness| {
                    catalog
                        .eligible(&EligibilityRequest {
                            duty: "orchestrate",
                            line: &line.id,
                            version: &version.id,
                            seat: Some(&seat.id),
                            harness,
                            effort: Effort::High,
                            exclusions: &[],
                            observed_ids: &observed,
                        })
                        .is_ok()
                })
            });
            if !eligible {
                return Err(format!(
                    "seat {} line {id} has no eligible version",
                    seat.id
                ));
            }
        }
    }
    Ok(())
}

/// Every duty is filled on at least one supported host for some author.
fn every_duty_resolves_on_some_host(catalog: &Catalog) -> Result<(), String> {
    for duty in catalog.duties.keys() {
        let filled = hosts(catalog).into_iter().any(|host| {
            AUTHORS
                .iter()
                .any(|author| !resolve(catalog, duty, host, *author).is_open())
        });
        if !filled {
            return Err(format!("duty {duty} resolves on no supported host"));
        }
    }
    Ok(())
}

/// Claude-authored units owe a Codex reviewer on every host.
fn unit_review_owes_codex_for_claude(catalog: &Catalog) -> Result<(), String> {
    for host in hosts(catalog) {
        let result = resolve(catalog, "unit-review", host, Some("claude"));
        let reviewers: Vec<_> = result
            .participants
            .iter()
            .filter(|p| p.label == ParticipantLabel::Required)
            .map(|p| p.lineage.as_str())
            .collect();
        if result.is_open() || !reviewers.contains(&"codex") || reviewers.contains(&"claude") {
            return Err(format!("unit-review on {host} owes {reviewers:?}"));
        }
    }
    Ok(())
}

/// A Claude-authored body is reviewed by both standing seats; the engineering
/// reviewer is relative to the author.
fn body_review_owes_both_standing_seats(catalog: &Catalog) -> Result<(), String> {
    for host in hosts(catalog) {
        let result = resolve(catalog, "body-review", host, Some("claude"));
        let seats: BTreeSet<_> = result
            .participants
            .iter()
            .filter_map(|p| p.seat.as_deref())
            .collect();
        let owed: BTreeSet<_> = catalog.standing_seats.iter().map(String::as_str).collect();
        if result.is_open() || !owed.is_subset(&seats) {
            return Err(format!("body-review on {host} owes {seats:?}"));
        }
    }
    Ok(())
}

/// The design owner is the standing Claude seat and design uses its first line.
fn design_owner_is_claude(catalog: &Catalog) -> Result<(), String> {
    let owner = &catalog.design_owner;
    if lineage_of_seat(catalog, owner) != "claude" || !catalog.standing_seats.contains(owner) {
        return Err(format!(
            "design owner {owner} is not the standing Claude seat"
        ));
    }
    let first = &catalog
        .seats
        .iter()
        .find(|s| &s.id == owner)
        .expect("owner")
        .lines[0];
    let design = resolve(catalog, "design", "claude-code", None);
    match design.participants.as_slice() {
        [p] if p.seat.as_deref() == Some(owner) && &p.line == first => Ok(()),
        other => Err(format!("design resolved to {other:?}")),
    }
}

/// Only non-retired versions in seat-listed lines carry the operator's
/// designation, dated on a decision the roster ADR records and citing that
/// date in its record; qualification starts empty everywhere. Which versions
/// a given decision covered is the ADR's table, checked in review.
fn designations_match_seat_lines(catalog: &Catalog) -> Result<(), String> {
    let decisions = roster_decision_dates();
    for line in &catalog.lines {
        let seats: Vec<_> = catalog
            .seats
            .iter()
            .filter(|seat| seat.lines.contains(&line.id))
            .map(|seat| seat.id.as_str())
            .collect();
        for version in &line.versions {
            let expected: Vec<_> = if version.lifecycle == Lifecycle::Retired {
                Vec::new()
            } else {
                seats.clone()
            };
            let actual: Vec<_> = version
                .designations
                .iter()
                .map(|d| d.seat.as_str())
                .collect();
            if actual != expected {
                return Err(format!(
                    "{} designated {actual:?}, expected {expected:?}",
                    version.id
                ));
            }
            for designation in &version.designations {
                if !decisions.contains(&designation.date) {
                    return Err(format!(
                        "{} designated on {}, not a roster decision date {decisions:?}",
                        version.id, designation.date
                    ));
                }
                if !designation.record.contains(&designation.date) {
                    return Err(format!(
                        "{} designation record {:?} does not cite its date {}",
                        version.id, designation.record, designation.date
                    ));
                }
            }
            if !version.qualification.is_empty() {
                return Err(format!("{} carries qualification evidence", version.id));
            }
        }
    }
    Ok(())
}

type StructuralCheck = fn(&Catalog) -> Result<(), String>;

const STRUCTURAL_CHECKS: [(&str, StructuralCheck); 6] = [
    ("seat lines", every_seat_line_can_be_eligible),
    ("duties", every_duty_resolves_on_some_host),
    ("unit review", unit_review_owes_codex_for_claude),
    ("body review", body_review_owes_both_standing_seats),
    ("design owner", design_owner_is_claude),
    ("designations", designations_match_seat_lines),
];

#[test]
fn managed_catalog_passes_every_structural_check() {
    let catalog = managed_catalog();
    for (name, check) in STRUCTURAL_CHECKS {
        check(&catalog).unwrap_or_else(|error| panic!("{name}: {error}"));
    }
    // The fictional fixture used below is itself a valid control.
    let fixture = fictional_catalog();
    for (name, check) in STRUCTURAL_CHECKS {
        check(&fixture).unwrap_or_else(|error| panic!("fixture {name}: {error}"));
    }
}

#[test]
fn each_structural_check_fails_on_a_catalog_that_breaks_it() {
    type Break = fn(&mut Catalog);
    let breaks: [(&str, Break); 10] = [
        ("seat lines", |c| {
            c.lines[1].versions[0].designations.clear();
        }),
        ("duties", |c| {
            // Parses, but no light-execution worker supports the medium entry effort.
            let line = c
                .lines
                .iter_mut()
                .find(|l| l.id == "quartz-worker")
                .unwrap();
            line.versions[0].efforts = vec![Effort::High];
        }),
        ("unit review", |c| {
            let review = c.duties.get_mut("unit-review").unwrap();
            review.required[0]
                .alternatives
                .retain(|a| a.target != Target::Seat("quartz-seat".into()));
            review.required[0].alternatives.insert(
                0,
                Alternative {
                    target: Target::Seat("cinder-seat".into()),
                    harness: None,
                    effort: Effort::High,
                },
            );
        }),
        ("body review", |c| {
            c.duties.get_mut("body-review").unwrap().required.pop();
        }),
        ("design owner", |c| c.design_owner = "quartz-seat".into()),
        ("designations", |c| {
            // A worker-only line designated for a seat that does not list it.
            let designations = c.lines[2].versions[0].designations.clone();
            let line = c
                .lines
                .iter_mut()
                .find(|l| l.id == "quartz-worker")
                .unwrap();
            line.versions[0].designations = designations;
        }),
        ("designations", |c| {
            // A date no roster decision records, cited by its own record.
            let designation = &mut c.lines[2].versions[0].designations[0];
            designation.date = "2026-09-30".into();
            designation.record = "fixture decision, 2026-09-30".into();
        }),
        ("designations", |c| {
            // A recorded decision date whose record cites another date.
            c.lines[2].versions[0].designations[0].record = "fixture decision, 2026-10-01".into();
        }),
        ("designations", |c| {
            let mut retired = c.lines[2].versions[0].clone();
            retired.id = "quartz-retired".into();
            retired.pinned_id = "quartz-retired-pin".into();
            retired.lifecycle = Lifecycle::Retired;
            c.lines[2].versions.insert(0, retired);
        }),
        ("designations", |c| {
            c.lines[0].versions[0].qualification = c.lines[0].versions[0]
                .designations
                .iter()
                .map(|_| {
                    serde_json::from_value(serde_json::json!({
                        "harness": "claude-code", "selector": "orchid-one-pin",
                        "effort": "high", "duty": "orchestrate",
                        "record": "record.md", "evidence": ["evidence.json"]
                    }))
                    .unwrap()
                })
                .collect();
        }),
    ];
    for (name, mutate) in breaks {
        let mut catalog = fictional_catalog();
        mutate(&mut catalog);
        let (_, check) = STRUCTURAL_CHECKS
            .iter()
            .find(|(check, _)| *check == name)
            .unwrap();
        assert!(check(&catalog).is_err(), "{name} accepted a broken catalog");
    }
}

#[test]
fn managed_catalog_uses_only_capability_supported_harnesses() {
    let catalog = managed_catalog();
    let harnesses: serde_json::Value = serde_json::from_str(&read(
        "assets/base/agents/skills/cf-evaluate-model/resources/harnesses.json",
    ))
    .expect("harness catalog JSON");
    let supported: BTreeMap<&str, (&str, &str)> = harnesses["harnesses"]
        .as_array()
        .expect("harnesses")
        .iter()
        .map(|harness| {
            assert_eq!(harness["status"], "capability-supported");
            (
                harness["id"].as_str().expect("harness id"),
                (
                    harness["provider"].as_str().expect("provider"),
                    harness["lineage"].as_str().expect("lineage"),
                ),
            )
        })
        .collect();
    for family in &catalog.families {
        for harness in &family.harnesses {
            assert_eq!(
                supported.get(harness.as_str()),
                Some(&(family.provider.as_str(), family.lineage.as_str())),
                "{} selects an unsupported or mismatched harness {harness}",
                family.id
            );
        }
    }
    let lineages: BTreeSet<&str> = catalog
        .standing_seats
        .iter()
        .map(|seat| lineage_of_seat(&catalog, seat))
        .collect();
    assert_eq!(lineages, BTreeSet::from(["claude", "codex"]));
    assert!(catalog.families.iter().any(|f| f.lineage == "grok"));
    let roles: BTreeSet<&str> = catalog.seats.iter().map(|s| s.role.as_str()).collect();
    for role in [
        "claude-judgment-primary",
        "codex-engineering-primary",
        "grok-engineering-primary",
    ] {
        assert!(roles.contains(role), "missing standing role {role}");
    }
    assert!(!catalog.xhigh_triggers.is_empty());
    assert!(catalog.rules.iter().any(|rule| {
        rule == "High triggers set a minimum reasoning level for a unit, not an instruction to escalate a primary already at high or spawn a redundant high worker."
    }), "high reasoning floor must not mandate redundant escalation");
    // The Grok trigger policy is today's routing policy until the operator answers Q4.
    let policy: serde_json::Value = serde_json::from_str(&read(
        "assets/base/agents/skills/cf-model-orchestrator/resources/routing-policy.json",
    ))
    .expect("routing policy");
    let triggers: Vec<String> =
        serde_json::from_value(policy["extra_family_review"]["triggers"].clone()).unwrap();
    assert_eq!(catalog.named_policies["extra-family-review"], triggers);
    assert!(catalog
        .lines
        .iter()
        .all(|line| line.adoption == Adoption::Manual));
}

#[test]
fn orchestrator_is_host_neutral_with_capability_routed_execution() {
    let skill = normalize_whitespace(&read_orchestrator_skill());
    let capability_routing = normalize_whitespace(&read_routing_contract());

    for required in [
        "Detect capabilities, not model identity.",
        "Claude Code",
        "Codex App or interactive Codex CLI",
        "Grok Build (interactive `grok` CLI)",
        "Other harness, including Hermes",
        "never a silent third vote",
        "Name extra families on trigger if available",
        "strongest capable permitted reasoning route",
        // TSK-150 (H24): the Grok host detail is a named read before launch.
        "Before a Grok preflight or launch, also read [the Grok host detail](resources/grok-host.md)",
        "**Both think independently.**",
        "**Claude leads design.**",
        "**Host routes execution.**",
        "**Review is author-relative.**",
        "**The Claude judgment primary owns integrated Claude judgment.**",
        "task fit",
        "verified native routing, and resources, on the plan's assignment line",
        "The cross-family seat supplies independent review",
        "owns the final quality verdict",
        "**Accountable route use.**",
        "Use the concrete selectors",
        "invoke each primary directly",
        "retain its planning, integration, and approval duties",
        "workers replace no primary",
        "**One orchestration owner.**",
        "never starts a nested duo",
        "**Evidence outranks agreement.**",
        "**Bounded parallelism.**",
        // TSK-184: one plan, approved once.
        "in one repair with one check of the repair",
        // EPC-018 settled dissent (ADR-0070) rides inside the one approval.
        "Plan settlement ends when the Claude primary and the cross-family seat approve one version, with any open reversible item settled under the plan contract's `SETTLED_DISSENT` rule, or the host stops for the operator.",
        "approval of an older version does not carry forward",
    ] {
        assert!(
            skill.contains(required),
            "orchestrator lost required behavior marker: {required}"
        );
    }
    assert!(
        capability_routing
            .contains("The Claude design owner produces direction and real design implementation"),
        "capability routing lost Claude's design execution ownership"
    );
}

#[test]
fn grok_hosted_duo_canary_record_exists_and_stays_unqualified() {
    let grok_host = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-model-orchestrator/resources/grok-host.md",
    ));
    assert!(
        grok_host.contains("not a qualified `grok-engineering-primary` binding"),
        "grok-host.md must keep the unqualified-binding limit"
    );
    assert!(
        grok_host.contains("Consuming scaffolds do not ship that file"),
        "grok-host.md must not require a CodeFlow-only verification path"
    );
    let canary = repo_root().join("docs/verification/grok-host-duo-canary-2026-09-07.md");
    assert!(
        canary.is_file(),
        "dated Grok-hosted duo canary record must exist"
    );
    let canary_text = normalize_whitespace(&read(
        "docs/verification/grok-host-duo-canary-2026-09-07.md",
    ));
    assert!(canary_text.contains("GROK_HOST_SCHEMAV2_OK"));
    assert!(canary_text.contains("GROK_HOST_CODEX_OK"));
    assert!(canary_text.contains("not a full native-interactive promotion suite"));
}

#[test]
fn cross_family_entry_preserves_receiving_primary_ownership() {
    let routing = normalize_whitespace(&read_routing_contract());
    for required in [
        "The first line of every cross-family task declares `ROLE: peer`",
        "qualified primary at its default effort",
        "is only for same-family work its primary dispatches as a native subagent of its own session",
        "A caller never selects a foreign worker or passes worker escalation effort",
        "Later primary-approval prose cannot repair an incorrect initial dispatch",
    ] {
        assert!(
            routing.contains(required),
            "primary-entry contract lost: {required}"
        );
    }
}

#[test]
fn catalog_rules_and_routing_policy_keep_extra_family_review() {
    let routing = normalize_whitespace(&read_routing_contract());
    let policy = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-model-orchestrator/resources/routing-policy.json",
    ));
    let rules = managed_catalog().rules.join(" ");
    for required in [
        "Primary seats retain independent planning and approval duties.",
        "The Claude primary and one cross-family seat, Codex preferred, are the usual quality floor; any other family can take the cross-family seat, and extra catalog families never vote silently.",
        "Internal workers never replace a primary or named cross-lineage reviewer.",
        "Claude-side internal routing belongs to the Claude primary.",
        "Grok-side internal routing is a CodeFlow instruction to the Grok primary, not a vendor-secret router.",
        "Claude produces design in its native interactive session regardless of host.",
        "A changed concrete binding requires native-interactive qualification before promotion.",
        "A high primary retains orchestration; use same-family workers when delegation adds value or an xhigh trigger requires stronger reasoning.",
        "Name the extra catalog family when a routing-policy trigger fires and it is available; its output is evidence, never a silent vote.",
    ] {
        assert!(
            rules.contains(required),
            "managed catalog lost rule: {required}"
        );
    }

    for required in [
        "\"never_silent_vote\": true",
        "\"requires_named_assignment\": true",
        "\"invoke_when_available\": true",
        "complex architecture",
        "security-sensitive change",
        "Claude and the cross-family seat cannot reach justified confidence",
    ] {
        assert!(
            policy.contains(required),
            "routing policy lost extra-family marker: {required}"
        );
    }

    for required in [
        "TASK_ID | RESPONSIBLE_PRIMARY seat@effort | EXEC_MODE | EXECUTION",
        "the observed model, effort and native provenance are recorded with the return",
        "Unknown usage is advisory",
        "Never combine apparently separate limits",
        "is a reassignment: it is recorded and reviewed by one other-lineage seat",
        "permitted worker change",
        "Default effort is high for primary seats, not a ceiling",
        "strongest capable permitted same-family reasoning route",
        "An xhigh trigger requires the owning primary to obtain xhigh reasoning",
        "Delegate substantial, well-specified routine implementation",
        "The primary critically integrates worker findings and retains approvals",
        "a lineage different from the actual author's reviews it independently",
        "`candidate` and `scoped-qualified` describe evidence status",
        "three fresh accepted trials",
        "Full primary-binding promotion",
        "economical-default",
        "a model cannot independently review its own authored unit",
        "delegating back to the host lineage",
        "generic same-lineage subagent never satisfies",
        "never a silent third vote",
        "available-and-named or unavailable-with-limitation",
        "A Grok Build host coordinates the Claude and Codex seats through Herdr",
        "implementer check",
        "Default UI assignment is Claude as responsible primary and executor",
        "Playwright remains the deterministic web driver",
        "Codex QAs through Computer Use in the Codex seat that",
        "spawns same-family workers at that",
    ] {
        assert!(
            routing.contains(required),
            "capability-routing contract lost marker: {required}"
        );
    }
}

#[test]
fn orchestrator_skill_avoids_superseded_roles_and_model_pins() {
    let skill = normalize_whitespace(&read_orchestrator_skill());
    for superseded in ["**Codex implements.**", "Fixed role binding"] {
        assert!(
            !skill.contains(superseded),
            "orchestrator retained superseded fixed-role marker: {superseded}"
        );
    }
    // Catalog-derived: no alias, pinned id or selector of any catalog version.
    let catalog = managed_catalog();
    for version in catalog.lines.iter().flat_map(|line| &line.versions) {
        for token in std::iter::once(&version.alias)
            .chain(std::iter::once(&version.pinned_id))
            .chain(version.selectors.values())
        {
            assert!(
                !skill
                    .split(|c: char| !(c.is_alphanumeric() || "-_.".contains(c)))
                    .any(|word| word.trim_end_matches('.') == token),
                "orchestrator must not hard-code model {token}"
            );
        }
    }
}

#[test]
fn accountable_execution_preserves_design_and_evidence_boundaries() {
    let routing = normalize_whitespace(&read_routing_contract());
    let quality = normalize_whitespace(&read_quality_contract());
    let design = normalize_whitespace(&read("assets/base/agents/skills/cf-design/SKILL.md"));
    let cases = read("assets/base/agents/skills/cf-evaluate-model/resources/cases.json");
    let packs = read("assets/base/agents/skills/cf-evaluate-model/resources/packs.json");

    for required in [
        "RESPONSIBLE_PRIMARY seat@effort | EXEC_MODE | EXECUTION",
        "`candidate` and `scoped-qualified` describe evidence status, not native reachability",
        "A configured candidate is usable for bounded non-design work",
        "no prior completed workload canary is required",
        "first bounded assignment may itself supply start, return",
        "Executable presence alone is not readiness",
        "three fresh accepted trials for every pre-registered case and qualifying arm",
        "Comparison outcomes inform claim scope but do not themselves gate qualification",
        "Full primary-binding promotion still requires the existing complete suite",
        "Savings or economical-default recommendations separately require measured all-attempt",
        "review lineage is opposite the session that authored the work",
        // TSK-129: the unknown-usage duty's one home is capability-routing.
        "Unknown usage is advisory while task fit, capability and quality still decide the route",
        "It blocks only when the brief declares an explicit hard limit",
    ] {
        assert!(
            routing.contains(required),
            "accountable routing contract lost marker: {required}"
        );
    }

    for required in [
        "Primary responsibility and actual execution are separate",
        "does not become its author",
    ] {
        assert!(
            quality.contains(required),
            "quality contract lost accountable-execution marker: {required}"
        );
    }

    // TSK-184: the design owner, fixture limit and override rule have one
    // home, the orchestrator's "Claude leads design" invariant; cf-design
    // points at it.
    for required in [
        "owns real design execution and fidelity",
        "Candidates run only disposable fixtures",
        "Claude absence is not one",
    ] {
        assert!(
            routing.contains(required),
            "design execution contract lost marker: {required}"
        );
    }
    for required in [
        "follow the orchestrator's \"Claude leads design\" invariant",
        "Turning settled product/UX/UI into components, layout, styles, or interactions is design implementation",
    ] {
        assert!(
            design.contains(required),
            "design execution contract lost marker: {required}"
        );
    }

    for case in [
        "unverified-worker-route-is-unavailable",
        "proven-candidate-route-is-bounded-executor",
        "candidate-design-route-cannot-implement-product",
        "explicit-design-family-override-is-valid",
        "unknown-usage-is-advisory-without-hard-limit",
        "observed-hard-usage-limit-allows-bounded-recovery",
        "catalog-owner-resolves-route-evidence",
        "observed-route-overrides-requested-label",
        "mixed-authorship-reassigns-independent-review",
        "mixed-lineage-contributions-use-per-unit-review",
    ] {
        assert!(
            cases.contains(case),
            "missing accountable routing case: {case}"
        );
        assert!(packs.contains(case), "focused pack omits case: {case}");
    }
}

/// TSK-184: independent discovery comes first; Claude then drafts the one
/// plan and Codex challenges it against its own findings. The anti-anchoring
/// guard is that both seats return findings before either sees the other's.
#[test]
fn independent_discovery_precedes_the_one_challenged_plan() {
    let skill = read_orchestrator_skill();
    let capabilities = read("docs/capabilities.md");
    let normalized = normalize_whitespace(&skill);

    for required in [
        "Claude and Codex research, analyze, and identify risks in parallel and return their findings before seeing the other's conclusions.",
        // Issue 121: the brief's scope is where each seat starts, never a fence.
        "Give both seats the same immutable brief; its scope is where each starts.",
        "each seat independently returns its findings",
        "Claude drafts the one plan **from its native session**",
        "Codex, or another family when Codex is unavailable, challenges that plan against its own findings: feasibility, failure modes, security, testing, maintainability",
        // TSK-255: the challenge asks for fit, a composed failure case and
        // whether a criterion can pass while the outcome is missed.
        "fit to the existing code (the mechanism extended, what is reused, each departure with its reason)",
        "one failure case composing two mechanisms the design names",
        "whether a criterion can pass while the outcome is missed",
        "There is no second plan and no reconciliation round.",
    ] {
        assert!(
            normalized.contains(required),
            "orchestrator lost the independent-discovery contract: {required}"
        );
    }

    for anchored_flow in [
        "Codex supplies the implementation challenge",
        "Codex critiques Claude's plan",
        "Codex reviews Claude's plan instead of drafting",
    ] {
        assert!(
            !normalized.contains(anchored_flow),
            "orchestrator reintroduced a critique-only Codex seat: {anchored_flow}"
        );
    }

    // TSK-127 moved the entry-point cell's doctrine into the owning skill.
    assert!(
        normalized.contains(
            "Both families independently research and analyze; Claude drafts the plan and owns design and integrated judgment, Codex or a different lineage challenges it; the host assigns"
        ),
        "the orchestrator skill must expose independent discovery in its description"
    );
    // TSK-1448: the count and the list follow doctor's own check list, so a
    // new check cannot leave these statements behind.
    let checks = codeflow_core::doctor::check_names();
    let count = checks.len();
    let names = checks.join(", ");
    let in_words = format!("{} health checks", number_word(count));
    assert!(
        normalize_whitespace(&capabilities).contains(&in_words),
        "CAP-008 must count every doctor check: \"{in_words}\""
    );
    let readme = normalize_whitespace(&read("README.md"));
    let architecture = normalize_whitespace(&read("docs/architecture.md"));
    let readme_list = format!("Health checks ({count}): {names} |");
    assert!(
        readme.contains(&readme_list),
        "README must list every doctor check in order: \"{readme_list}\""
    );
    let architecture_list = format!("({count} checks: {names})");
    assert!(
        architecture.contains(&architecture_list),
        "architecture must list every doctor check in order: \"{architecture_list}\""
    );
    let cap_010 = normalize_whitespace(&read(
        "docs/capabilities/CAP-010-duo-model-orchestration.md",
    ));
    assert!(
        cap_010.contains(
            "use proportionate worker effort when useful, and obtain same-family xhigh reasoning on trigger mid-session rather than restarting the host"
        ),
        "CAP-010 must preserve proportionate workers and mid-session escalation without host restart"
    );
    assert!(
        cap_010.contains("named when a routing-policy trigger fires"),
        "CAP-010 must pin extra-family invoke-when-available"
    );
    assert!(
        normalize_whitespace(&capabilities).contains(
            "Both seats independently discover from the same immutable brief before either sees the other's findings. Claude then drafts the one plan"
        ),
        "CAP-010 must preserve the anti-anchoring contract (one plan, TSK-184)"
    );
}

#[test]
fn readme_distinguishes_installed_and_effective_discipline() {
    let readme = normalize_whitespace(&read("README.md"));

    // TSK-224 replaced the README's trait list with a plain opening and a
    // tier table, so the heading phrase is gone; the qualifiers stay.
    for required in [
        "Full tier adds durable epics, tasks, and specs plus referential checks",
        "Trivial or conversational work needs no new artifact",
        "Session summaries are captured automatically only when a supported harness's SessionEnd hook is installed and actually executes",
        "Installed files alone do not make those planes effective",
        "Minimal init scaffolds local hooks, in-session settings, and CI while preserving an existing hook manager; it does not configure remote branch protection",
        "Verify hook execution, harness trust and event support, required CI results, and actual remote rules, permissions, and bypasses",
        "Codex-driven work receives the git-hook plane where those hooks are installed and executed",
        "CI becomes a merge gate when the remote requires its result",
    ] {
        assert!(
            readme.contains(required),
            "README lost an installed-versus-effective or proportionality qualifier: {required}"
        );
    }

    for unsupported in [
        "none of it survives the session",
        "those prescribe a per-change authoring ceremony",
        "re-runs the gates as the authoritative perimeter",
        "Codex-driven work is bound unconditionally by the git-hook plane",
    ] {
        assert!(
            !readme.contains(unsupported),
            "README reintroduced an unsupported categorical claim: {unsupported}"
        );
    }
}

#[test]
fn design_review_and_security_roles_cannot_silently_drift() {
    let skill = read_orchestrator_skill();
    let reviewer_agent = read("assets/base/claude/agents/cf-reviewer.md");
    let reviewer = read("assets/base/agents/skills/cf-review/SKILL.md");
    let security = read("assets/base/agents/skills/cf-review/references/security.md");
    let quality = read_quality_contract();
    let normalized = normalize_whitespace(&skill);

    for required in [
        "unless the brief already fixes a clear direction, compares 2 to 3 viable options",
        "the design options and recommendation, or the recorded constraint when the brief already dictates one clear direction",
        "a lineage different from the actual author's reviews it independently. Self-review is never independent.",
        "The Claude judgment primary owns integrated Claude judgment.",
        "Same-family passes do not replace the required other-lineage review or primary judgment.",
        "separate interactive Claude session in auto mode under the same fail-closed sandbox (not plan or bypass mode)",
    ] {
        assert!(
            normalized.contains(required),
            "orchestrator lost a fixed design/review role: {required}"
        );
    }
    assert!(
        !normalized.contains("brief or local convention")
            && !normalized.contains("brief or established convention"),
        "local convention must not waive independent design options"
    );

    assert!(
        normalize_whitespace(&reviewer_agent)
            .contains("Open `.agents/skills/cf-review/SKILL.md` or the installed `.claude/skills/cf-review/SKILL.md` mirror."),
        "cf-reviewer wrapper must point to the single cf-review spec"
    );
    for required in [
        // TSK-184 / TSK-1717: the unified review spec applies the project's
        // configured floor; the quality contract keeps the 80% floor and 90%
        // target (below).
        "Check the configured coverage floor",
        "Check the approved design",
        "Otherwise return `changes_requested`.",
        "Material avoidable complexity or brittleness is major.",
    ] {
        assert!(
            normalize_whitespace(&reviewer).contains(required),
            "reviewer lost a completion gate: {required}"
        );
    }

    for required in [
        "Defender lens: Claude",
        "Attacker lens: a second vendor",
        "custom or internal token shapes the regexes miss",
        "IaC / CI YAML",
        "CWE-79/89/78/94/77/22/1336",
        "Cross-vendor divergence escalates to the human at merge",
    ] {
        assert!(
            normalize_whitespace(&security).contains(required),
            "security reviewer lost a mandatory adversarial axis: {required}"
        );
    }

    for required in [
        "a later change needs fresh approval only when it changes the outcome, a cross-task interface, the dependency graph or a safety boundary",
        "hard floor of **80%**",
        "normal target is **90% or higher**",
        "failing or missing gate cannot be overridden by model consensus",
        "A **gate** is the verification check",
        "missing *job* evidence, not a failed check",
        "from a sibling job or a local run is the gate's evidence",
    ] {
        assert!(
            normalize_whitespace(&quality).contains(required),
            "quality contract lost a hard gate: {required}"
        );
    }
}

#[test]
fn responsible_autonomy_has_detailed_quality_and_security_owners() {
    let quality = normalize_whitespace(&read_quality_contract());
    let security = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-review/references/security.md",
    ));

    for required in [
        "Apply authority to effects, not tool verbs",
        // TSK-184: the authority binding is stated once in the workflow
        // discipline rules (pinned below); the section points there.
        "are stated once in the workflow discipline rules (acting within legitimate intent and bounded authority)",
        "Use personal or confidential data only when necessary and authorized",
        "A qualified provider or route is not blanket authority",
        "Missing a required hard control withholds that risky lane",
        "same idempotency key where supported",
        "A compensating action reduces harm but is not guaranteed reversal",
        "preserve the minimum protected evidence",
    ] {
        assert!(
            quality.contains(required),
            "quality contract lost responsible-autonomy duty: {required}"
        );
    }

    let discipline = normalize_whitespace(&read("assets/base/rules/workflow-discipline.md"));
    for required in [
        "Continue unchanged safe steps only for their authorized instance/count, without re-asking",
        "an identical tuple grants no standing authority",
    ] {
        assert!(
            discipline.contains(required),
            "workflow discipline lost responsible-autonomy duty: {required}"
        );
    }

    for required in [
        "necessary and authorized before it reaches a provider/tool",
        "prompt, URL, log, screenshot, trace, feedback, Git record, or peer",
        "Route qualification is not data authority",
        "purpose, action, resource, data, destination/recipient, and side effects",
        "GET/read may disclose or mutate",
        "Inspect uncertain non-idempotent outcomes before retry",
        "preserve bounded incident evidence",
    ] {
        assert!(
            security.contains(required),
            "security reviewer lost responsible-autonomy duty: {required}"
        );
    }
}

#[test]
fn always_loaded_reasoning_and_output_contract_survives_refactors() {
    // TSK-127: the map keeps the one-line kernel; the full text is one hop
    // away in the shared references every tier installs.
    let map = normalize_whitespace(&read("assets/base/AGENTS.md.tmpl"));
    for required in [
        "Evidence and honest analysis outrank agreement",
        "Find broadly; act by materiality.",
        "Prove it where it runs.",
        ".codeflow/rules/workflow-discipline.md",
        ".codeflow/rules/writing.md",
    ] {
        assert!(
            map.contains(required),
            "rule map lost its kernel line: {required}"
        );
    }
    let agents = normalize_whitespace(&format!(
        "{}\n{}",
        read("assets/base/rules/workflow-discipline.md"),
        read("assets/base/rules/writing.md")
    ));

    for required in [
        "then the best current external sources",
        "steelman the strongest alternative",
        "Challenge decisions independently.",
        "Evidence and honest analysis outrank agreement",
        "trace causes and consequences across affected domains",
        "compare short- and long-term routes",
        "An unfinished CI job is missing evidence",
        "Understand it first, then decide.",
        "Write only what earns its keep.",
        "every material complexity maps to a current requirement",
        "DRY with judgment",
        "brittle under-design, not simplicity",
        "Shape the deliverable.",
        "check what it affects upstream and downstream",
        "accepted ADRs and the ledger are append-only",
    ] {
        assert!(
            agents.contains(required),
            "workflow and writing references lost a load-bearing duty: {required}"
        );
    }
}

#[test]
fn every_non_trivial_task_is_stage_aware_and_uses_effective_autonomy() {
    let skill = normalize_whitespace(&read_orchestrator_skill());
    let agents = read("assets/base/AGENTS.md.tmpl");
    // Git may materialize text assets with CRLF on Windows. This contract
    // pins the authored line break, not the checkout's newline convention.
    let claude = read("assets/base/CLAUDE.md.tmpl").replace("\r\n", "\n");
    let capability_routing = normalize_whitespace(&read_routing_contract());
    let herdr = normalize_whitespace(&read("assets/base/agents/skills/cf-herdr/SKILL.md"));
    let claude_completion = normalize_whitespace(&read(
        "assets/base/claude/skills/cf-delegate/resources/claude-turn-completion.md",
    ));

    for required in [
        "Use the duo for routed work, decided by touched paths as AGENTS.md states; when unsure, route.",
        "## Outcome modes",
        "**Research/analysis:**",
        "**Plan/design:**",
        "**Implementation:**",
        "**Review/verification:**",
        "**Substantive docs:**",
        "at the primary's selector and default effort",
        "an unobserved user default is not selection evidence",
        "session in auto mode under the same fail-closed sandbox",
        "not plan or bypass",
        "public network and live search are enabled",
        "Authenticated tools use their broker/OAuth/keychain/credential-mask path",
    ] {
        assert!(
            skill.contains(required),
            "stage/autonomy contract lost marker: {required}"
        );
    }
    assert!(
        capability_routing.contains("spawns same-family workers at that effort"),
        "capability routing lost worker-effort ownership"
    );
    // TSK-213: cf-herdr launches with the selector and effort, then the
    // posture flags of the transport rule, which holds the Claude row.
    assert!(
        herdr.contains("--model <selector> --effort <effort> <posture flags>"),
        "Herdr lost its Claude launch contract"
    );
    let transport = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-model-orchestrator/resources/routing/transport.md",
    ));
    assert!(
        transport.contains(
            "| Claude | `--permission-mode bypassPermissions` | `--permission-mode auto` |"
        ),
        "the transport rule lost the Claude production launch contract"
    );
    for required in [
        "of the cross-family transport posture table, written out in the launch below",
        "Make `autoMode.classifyAllShell` effective at user scope",
        "repeated `--settings` flags are not a supported composition mechanism",
    ] {
        assert!(
            claude_completion.contains(required),
            "Claude turn-completion contract lost autonomy marker: {required}"
        );
    }
    // TSK-127: entry is decided by touched paths (operator decision of
    // 2026-09-26); the map states it, CLAUDE.md carries the stage detail.
    let agents = normalize_whitespace(&agents);
    for required in [
        "Before any research or edit, decide entry by touched paths",
        "`/cf-model-orchestrator`",
        "when unsure, route",
    ] {
        assert!(
            agents.contains(required),
            "AGENTS map lost duo entry-point marker: {required}"
        );
    }
    // TSK-184: research or analysis that will drive a change starts with the
    // orchestrator (the map's routing rule); the CLAUDE notes carry the
    // Claude mechanism for that row, and the research-only exit lives in
    // the orchestrator's outcome modes.
    assert!(
        agents.contains(
            "research or analysis that will drive one, and plan, design, security or irreversible work start with `/cf-model-orchestrator`, once per brief"
        ),
        "AGENTS map lost the early routing rule"
    );
    assert!(
        skill.contains(
            "independent discovery, evidence comparison, settled findings, then stop without edits"
        ),
        "orchestrator lost the research-only exit"
    );
    // The routing gate is the first section after the import: the Claude
    // trigger (invoke before you inspect) for the map's route rule.
    let claude_normalized = normalize_whitespace(&claude);
    for required in [
        "@AGENTS.md ## Routing gate Invoke `/cf-model-orchestrator` (the Skill tool) before you inspect.",
        "\"Route by touched paths\" rule decides which briefs need preflight and independent discovery",
        "Use `/cf-plan` and `/cf-develop` within the routed or solo flow.",
        "when unsure, route",
    ] {
        assert!(
            claude_normalized.contains(required),
            "CLAUDE template lost duo entry-point marker: {required}"
        );
    }
}

#[test]
fn solo_fallback_requires_fresh_context_independent_review() {
    let skill = normalize_whitespace(&read_orchestrator_skill());
    let agents = normalize_whitespace(&read("assets/base/AGENTS.md.tmpl"));

    for (owner, contract, alternate) in [
        ("orchestrator", &skill, "else a separate read-only pass"),
        (
            "AGENTS",
            &agents,
            "else `cf-reviewer` with reduced assurance recorded",
        ),
    ] {
        assert!(
            contract.contains("fresh-context independent review")
                && contract.contains(alternate)
                && contract.contains("self-review is not review"),
            "{owner} solo fallback lost its unconditional independent-review floor"
        );
        assert!(
            !contract.contains("review where possible"),
            "{owner} solo fallback made independent review optional"
        );
    }
}

#[test]
fn quality_contract_pins_evidence_coverage_and_ui() {
    let contract = normalize_whitespace(&format!(
        "{}\n{}",
        read_quality_contract(),
        read_routing_contract()
    ));

    for required in [
        // TSK-184: the plan form keeps assignments and named-version approvals.
        "ASSIGNMENTS:",
        "CROSS_LINEAGE_REVIEWER seat@effort",
        "APPROVALS: <each seat and the plan version it approved>",
        "A model claim, consensus, or approval never substitutes for a source",
        "hard floor of **80%**",
        "normal target is **90% or higher**",
        "Tests must be capable of failing for a material regression",
        "Coverage measures exercised lines; it never proves test integrity",
        "For performance-, scale-, or concurrency-sensitive paths",
        "N+1 access",
        "race/concurrency test",
        "Playwright",
        "Computer Use",
        "Playwright remains the deterministic web driver",
        "implementer check",
        "every interactive control",
        "UI: N/A",
        "failing or missing gate cannot be overridden by model consensus",
        "A **gate** is the verification check",
        "missing *job* evidence, not a failed check",
        // TSK-184: one parallel field list; the batch candidate is gated once.
        "PARALLEL_TASKS:",
        "OWNER_BRANCH_WORKTREE:",
        "HOTSPOT_OWNER:",
        "CONCURRENCY_CAP:",
        "one writer, branch and worktree per task",
        // TSK-452: batch landing is stated once, in cf-method.
        "Reviewed task heads land as the `cf-method` skill's \"Managing a body of work\" states",
        "Both seats grade design proportionality before approval",
        "smallest coherent solution",
        "Material avoidable complexity is `changes_requested`",
        "brittle under-design",
        "existing design system",
        "accessible primitives",
        "stated once in the workflow discipline rules, \"Write only what earns its keep\"",
        "a model cannot independently review its own authored unit",
    ] {
        assert!(
            contract.contains(required),
            "quality contract lost required marker: {required}"
        );
    }
}

#[test]
fn task_graph_and_verification_strength_are_proportionate_contracts() {
    let skill = normalize_whitespace(&read_orchestrator_skill());
    let plan = normalize_whitespace(&read("assets/base/agents/skills/cf-plan/SKILL.md"));
    let develop = normalize_whitespace(&read("assets/base/agents/skills/cf-develop/SKILL.md"));
    let graph = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-model-orchestrator/resources/task-graph.md",
    ));
    let verification = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-model-orchestrator/resources/verification-selection.md",
    ));

    for required in [
        "the approval covers the canonical task graph",
        "Only a change of outcome, cross-task interface, dependency graph or safety boundary creates a new plan version under the task-graph contract",
        "Ordinary steps and bounded implementation choices inside an approved node stay in the ledger",
        "names a technique only when one is selected",
    ] {
        assert!(
            skill.contains(required),
            "orchestrator lost graph/verification marker: {required}"
        );
    }

    for required in [
        "TASK_ID | OUTCOME | RESPONSIBLE_PRIMARY seat@effort | EXEC_MODE | EXECUTION | AUTHORSHIP",
        "Every active bare edge means B cannot be accepted or land until A has landed",
        "A guard that merely restates a standard quality",
        "Every unselected alternative records `not_selected`",
        "non-executable structural topology",
        "It never interprets guards, readiness, completion, or scheduling",
        "Every task assignment appears exactly once as a node",
        "The execution graph is acyclic",
        "eligible for parallel work, not automatically parallel",
        "TASK_GRAPH: N/A (single task)",
        "`START` is plan-only and is never written to task metadata",
        "A root task reached from `START` records `depends_on: []`",
        "An observed outcome that matches no approved guard is a graph mutation",
        "Create a new plan version, approved by both primary seats before dependent work continues",
        "These ride in one batched epic amendment on a `plan/` branch, reviewed by one other-lineage seat",
        "different valid topological order",
        "Log material dependency or decision changes and meaningful checkpoints in the execution ledger",
        "without turning CodeFlow into a scheduler",
    ] {
        assert!(
            graph.contains(required),
            "task graph lost marker: {required}"
        );
    }

    assert!(
        plan.contains("run `codeflow validate --docs`"),
        "planning must run the task-graph validator before approval"
    );
    assert!(
        develop.contains("`codeflow validate --docs`, each cited with revision and command"),
        "delivery must run the task-graph validator before completion"
    );

    for required in [
        "when none is selected, write nothing",
        "Select them when all of these hold",
        "Keep explicit examples for known singular boundaries",
        "Use a targeted, time-bounded mutation run",
        "First require a deterministic base suite",
        "Add a project-owned deterministic fitness check",
        "Do not duplicate a compiler",
        "Concrete tools, thresholds, commands, and CI cadence belong to the consuming project",
    ] {
        assert!(
            verification.contains(required),
            "verification selection lost marker: {required}"
        );
    }
}

#[test]
fn project_organization_has_one_authority_and_honest_closeout() {
    let reference = normalize_whitespace(&read(
        "assets/base/claude/skills/cf-method/references/project-organization.md",
    ));
    let task = normalize_whitespace(&read("assets/base/pm/task.md.tmpl"));
    let epic = normalize_whitespace(&read("assets/base/pm/epic.md.tmpl"));

    for required in [
        "epics/EPC-NNN.md",
        "tasks/TSK-NNN.md",
        "specs/SPC-NNN.md",
        "independent, repo-wide sequences",
        "The authority owns status, acceptance, and lifecycle",
        "never mirrored status",
        "must remain rebuildable from Git Markdown",
        "Do not import or paraphrase an equivalent authoritative tree",
        "stop; a new plan version or the batched epic amendment",
        "Completion never retroactively legitimizes a material deviation",
        "Shared engineering, security, testing, design, and review doctrine stays in `AGENTS.md`",
        "codeflow work start TSK-NNN",
        "planning PR",
    ] {
        assert!(
            reference.contains(required),
            "project organization lost required marker: {required}"
        );
    }

    for required in [
        // TSK-184: the closeout narrative is gone; review-relevant scope and
        // recovery notes live in the description, completion in the block.
        "external_refs: []",
        "Review-relevant scope, interfaces and recovery notes go here",
        "for complete the fenced `yaml` acceptance block",
    ] {
        assert!(
            task.contains(required),
            "task template lost required marker: {required}"
        );
    }
    assert!(epic.contains("external_refs: []"));
    assert!(epic.contains("Affected surfaces and interfaces"));
}

/// sathyassn/codeflow#40: the task template asks for each deliverable and
/// its home right after the Description, the epic template for the homes
/// its tasks write, and planning checks them against the project's
/// structure authority before records are materialized.
#[test]
fn records_and_planning_name_deliverables_and_homes() {
    let raw_task = read("assets/base/pm/task.md.tmpl");
    let at = |heading: &str| {
        raw_task
            .find(heading)
            .unwrap_or_else(|| panic!("task template lost {heading}"))
    };
    assert!(
        at("\n## Description\n") < at("\n## Deliverables\n")
            && at("\n## Deliverables\n") < at("\n## Acceptance Criteria\n"),
        "the Deliverables section follows Description and precedes the criteria"
    );
    let task = normalize_whitespace(&raw_task);
    for required in [
        "Each output this task produces and its home",
        "`- <output>: <path>`",
        "files or a folder, a decision record, a research note, evidence, a record update or a human board",
        "project's structure authority",
        "mark it provisional and name what decides it",
    ] {
        assert!(
            task.contains(required),
            "task template lost deliverables marker: {required}"
        );
    }
    let epic = normalize_whitespace(&read("assets/base/pm/epic.md.tmpl"));
    for required in [
        "Name the repository homes its tasks write",
        "point to the project's structure authority",
    ] {
        assert!(
            epic.contains(required),
            "epic template lost homes marker: {required}"
        );
    }
    let method = normalize_whitespace(&read("assets/base/claude/skills/cf-method/SKILL.md"));
    for required in [
        "Do not draft until you can state all six",
        "6. **Deliverables and homes.**",
        "Before materializing records, check every home against the project's structure authority",
        "marked provisional with what decides it",
    ] {
        assert!(
            method.contains(required),
            "cf-method checklist lost deliverables marker: {required}"
        );
    }
    let plan = normalize_whitespace(&read("assets/base/agents/skills/cf-plan/SKILL.md"));
    assert!(
        plan.contains(
            "each task's deliverables and homes (checklist items 2 and 6, against the structure authority where one exists), and the epic's own `## Deliverables` and its tasks' homes"
        ),
        "cf-plan lost the deliverables check"
    );
    // TSK-435: the value line lives under `## Outcome` in both templates,
    // and both skills name it there; an epic carries its own Deliverables.
    assert!(
        plan.contains(
            "Before materializing, check each epic's and task's value line under `## Outcome`"
        ),
        "cf-plan lost the Outcome check"
    );
    assert!(
        method.contains("Its home is the record's `## Outcome` section"),
        "cf-method lost the Outcome home"
    );
    for (name, template) in [("task", &task), ("epic", &epic)] {
        assert!(
            template.contains("\"after this merges, <who> can <do what>\""),
            "{name} template lost the Outcome comment"
        );
    }
    let raw_epic = read("assets/base/pm/epic.md.tmpl");
    let at = |heading: &str| raw_epic.find(heading).unwrap_or(usize::MAX);
    assert!(
        at("\n## Summary\n") < at("\n## Outcome\n")
            && at("\n## Outcome\n") < at("\n## Deliverables\n")
            && at("\n## Deliverables\n") < at("\n## Acceptance Criteria\n"),
        "the epic template carries Summary, Outcome, Deliverables, criteria in order"
    );
}

#[test]
fn editorial_quality_is_contextual_on_demand_and_cross_harness() {
    // TSK-127: one writing reference serves every tier.
    let full_agents = normalize_whitespace(&read("assets/base/rules/writing.md"));
    let minimal_agents = full_agents.clone();
    let lifecycle = normalize_whitespace(&read(
        "assets/base/claude/skills/cf-method/references/workflow-lifecycle.md",
    ));
    let skill = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-editorial-review/SKILL.md",
    ));
    let smells = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-editorial-review/references/editorial-smells.md",
    ));

    assert!(
        full_agents.contains(
            "verified truth, policy, technical meaning, project voice, and accessibility"
        ) && full_agents.contains("`cf-editorial-review`"),
        "full entry contract lost its compact editorial route"
    );
    // TSK-184: the reply and writing policy moved from the lifecycle to the
    // writing reference (pinned below); the lifecycle points there.
    assert!(
        lifecycle
            .contains("`.codeflow/rules/writing.md`). That file is the one home of the reply and"),
        "workflow lifecycle lost its pointer to the writing reference"
    );
    // The chat rule of the figure grammar (ADR-0068), now in the writing
    // reference: same nine families, the medium changes the marks, a figure
    // only when a relationship carries the point, in the form its surface takes.
    for required in [
        "the same nine the presentation skills use (flow, structure, layering, sequence, state, coverage, extent, derivation, graph)",
        "the medium changes the marks, not the choice",
        "Draw a figure only when a relationship carries the point",
        "Match the form to the surface",
    ] {
        assert!(
            full_agents.contains(required),
            "writing reference lost the figure grammar chat rule: {required}"
        );
    }
    for required in [
        "verified truth and policy outrank documented project voice",
        "preserve technical meaning",
        "never invent personality",
    ] {
        assert!(
            minimal_agents.contains(required),
            "minimal contract lost proportionate editorial principle: {required}"
        );
    }

    for required in [
        "verified truth, evidence, exact technical meaning, and governing policy",
        "the consuming project's documented voice and human-approved examples",
        "Never trade precision for fluency",
        "cluster items by shared purpose and audience",
        "There is no universal word, punctuation, formatting, or emoji blacklist",
        "Do not use an AI detector",
        "claude-judgment-primary` reviews",
    ] {
        assert!(skill.contains(required), "editorial skill lost {required}");
    }
    for required in [
        "Use these as diagnostic prompts, not a checklist or blacklist",
        "Do not rewrite merely because text uses an em dash",
        "Do not replace an established project voice",
    ] {
        assert!(
            smells.contains(required),
            "editorial reference lost {required}"
        );
    }
    assert!(
        !skill.contains("Vale"),
        "editorial skill must not require Vale"
    );
}

#[test]
fn reverse_lane_uses_hook_completion_not_pane_stability() {
    // TSK-129: the reverse lane lives in the lifecycle lane file; the core is
    // read too so the legacy-protocol negatives still cover the whole skill.
    let delegate = normalize_whitespace(&format!(
        "{}\n{}",
        read("assets/base/claude/skills/cf-delegate/SKILL.md"),
        read("assets/base/claude/skills/cf-delegate/resources/lane-lifecycle.md")
    ));
    let adapter = read("assets/base/claude/skills/cf-delegate/resources/claude-turn-completion.md");

    // TSK-163: the launch sequence and turn detection are stated once, in the
    // adapter; the lane points there before launch.
    assert!(delegate.contains("before launching Claude, read and follow the shipped"));
    let launch = normalize_whitespace(&adapter);
    assert!(launch.contains("codeflow delegate init"));
    assert!(launch.contains("StopFailure"));
    assert!(launch.contains("--until terminal"));
    assert!(launch.contains("--model $CLAUDE_MODEL --effort $CLAUDE_EFFORT"));
    assert!(launch.contains("For consult/no-edit, use the same launch with --permission-mode auto"));
    assert!(delegate.contains("Launch with default effort"));
    assert!(delegate.contains("workers take escalation"));
    assert!(delegate.contains("current-ensemble.json"));
    assert!(delegate.contains("autoMode.classifyAllShell"));
    assert!(delegate.contains("sandbox.failIfUnavailable"));
    assert!(delegate.contains("capture unrelated tmux sessions"));
    assert!(!delegate.contains("two identical captures"));
    assert!(!delegate.contains("tmux wait-for"));

    for required in [
        "codeflow hook delegate-turn",
        "owner-only",
        "--until terminal",
        "last_assistant_message",
        "autoMode.classifyAllShell",
        "--permission-mode auto",
        "schema_version",
        "only for bounded diagnosis",
    ] {
        assert!(
            adapter.contains(required),
            "completion adapter lost required marker: {required}"
        );
    }
    assert!(!adapter.contains("tmux wait-for"));
}

#[test]
fn batch_workflow_is_honestly_single_vendor_and_validates_edges() {
    let source = read("assets/base/claude/workflows/pipeline.workflow.js");
    let mirror = read(".claude/workflows/pipeline.workflow.js");
    assert_eq!(source, mirror, "dogfood workflow must match shipped source");

    for required in [
        "'single-vendor-assurance'",
        "batch duo is unsupported",
        "A.maxRework must be a positive integer",
        "Object.prototype.hasOwnProperty.call(STAGES, name)",
        "an approved plan-audit must return a non-empty contract",
        "required: [...VERDICT.required, 'attack_log']",
        "attack_log: out?.attack_log ?? null",
    ] {
        assert!(
            source.contains(required),
            "pipeline lost required behavior marker: {required}"
        );
    }
    assert!(!source.contains("duo: ['plan-align'"));
}

// TSK-131: the holistic-fix doctrine salvaged from the EPC-015 line (D19 to
// D23) and the working method of 2026-09-25, each sentence in its one home on
// this line. The classification of every EPC-015 pin (present, carried or
// dropped with a reason) is in `docs/verification/tsk-131-duty-map.md`.
const TSK131_FINDINGS: &str =
    "assets/base/agents/skills/cf-model-orchestrator/resources/quality/findings.md";
const TSK131_BLOCKERS: &str =
    "assets/base/agents/skills/cf-model-orchestrator/resources/quality/blockers-and-gates.md";
const TSK131_DESIGN: &str =
    "assets/base/agents/skills/cf-model-orchestrator/resources/quality/design-implementation.md";
const TSK131_QUALITY_INDEX: &str =
    "assets/base/agents/skills/cf-model-orchestrator/resources/quality-contract.md";
const TSK131_ORCHESTRATOR: &str = "assets/base/agents/skills/cf-model-orchestrator/SKILL.md";
const TSK131_DEVELOP: &str = "assets/base/agents/skills/cf-develop/SKILL.md";
const TSK131_REVIEWER: &str = "assets/base/claude/agents/cf-reviewer.md";
const TSK131_REVIEW_SPEC: &str = "assets/base/agents/skills/cf-review/SKILL.md";
const TSK131_CONSULT: &str = "assets/base/agents/skills/cf-consult/SKILL.md";
const TSK131_DISCIPLINE: &str = "assets/base/rules/workflow-discipline.md";
const TSK131_MAP: &str = "assets/base/AGENTS.md.tmpl";
const TSK131_EVAL_REQUIREMENTS: &str =
    "assets/base/agents/skills/cf-evaluate-model/resources/requirements.json";

/// (EPC-015 pin, owner sentence on this line, owner file): one row per D19
/// to D23 obligation that is present or carried.
const HOLISTIC_FIX_PINS: &[(&str, &str, &str)] = &[
    ("D19 mechanism", "states the evidenced mechanism, the relevant conditions and the remaining uncertainty in one sentence", TSK131_FINDINGS),
    ("D19 regression", "adds a regression test that fails before the fix and passes after (Required verification, regression tests for each fixed defect)", TSK131_FINDINGS),
    ("D19 probe", "that probe is one command already run that fails on the **exact reported symptom** before hypothesising", TSK131_BLOCKERS),
    ("D19 sufficiency", "cause counts as found only when the evidenced conditions are sufficient to produce the failure", TSK131_FINDINGS),
    ("D19 reproduction", "reproduce safely where feasible, otherwise record the strongest evidence and the reproduction limit", TSK131_FINDINGS),
    ("D19 no masking", "Never mask a violated contract to make a check pass: a catch, fallback, weakened or skipped test, or retry is a fix only when it implements the contract's required failure behavior.", TSK131_FINDINGS),
    ("D19 probe citation", "For a defect that resists a first glance, run the probe in [blocker navigation](blockers-and-gates.md) before hypothesising.", TSK131_FINDINGS),
    ("D19 develop", "When the change fixes a defect, apply Repair in `cf-model-orchestrator/resources/quality/findings.md`: state the evidenced mechanism and add a regression test that fails before the fix and passes after", TSK131_DEVELOP),
    ("D19 develop probe", "for a defect that resists a first glance, first run one command that fails on the exact reported symptom", TSK131_DEVELOP),
    ("D19 reviewer pointer", "Open `.agents/skills/cf-review/SKILL.md` or the installed `.claude/skills/cf-review/SKILL.md` mirror.", TSK131_REVIEWER),
    ("D19 reviewer", "the mechanism of each fix, and a regression test with fail-before/pass-after evidence or a stated reproduction limit", TSK131_REVIEW_SPEC),
    ("D20 every task", "Before selecting a fix or a design, name the bounded impact set (callers, consumers, inputs, effects, same-mechanism siblings, data, configuration, tests, docs)", TSK131_DESIGN),
    ("D20 adjacent", "verify the adjacent behavior the change could disturb as well as the changed path.", TSK131_DESIGN),
    ("D20 candidate set", "candidate impact set (callers, consumers, upstream inputs, downstream effects, sibling code with the same mechanism, data and schema, configuration, tests, docs)", TSK131_FINDINGS),
    ("D20 actual set", "refine it during verification into the actual impact set", TSK131_FINDINGS),
    ("D20 classification", "classify analogous occurrences by mechanism and materiality", TSK131_FINDINGS),
    ("D20 siblings", "Same-cause occurrences to fix now are repaired together", TSK131_FINDINGS),
    ("D20 discovery", "other discoveries route through `fix now`, `track once` or `drop` under [materiality](materiality.md)", TSK131_FINDINGS),
    ("D20 separate work", "separately authorized work gets its own branch, started where `.codeflow/rules/worktrees.md` \"Where a branch starts\" says", TSK131_FINDINGS),
    ("D20 selection body", "Run the tests of the change's dependents and consumers and of the journey the change sits in", TSK131_FINDINGS),
    ("D20 selection scope", "verify each same-mechanism sibling repaired with it", TSK131_FINDINGS),
    ("D20 agents pointer", "Verify effects upstream, downstream and where users see them.", TSK131_MAP),
    ("D20 develop", "name the bounded impact set (quality contract)", TSK131_DEVELOP),
    ("D20 reviewer", "Check the named impact set,", TSK131_REVIEW_SPEC),
    ("D21 pre-apply", "the departure form, for a change that newly departs from the approved contract, scope, authority or risk boundary (a public contract break, a moved security boundary, growth of the change's scope, an irreversible action)", TSK131_BLOCKERS),
    ("D21 form", "situation with evidence, the boundary crossed, options with cost and reversibility, and one recommendation", TSK131_BLOCKERS),
    ("D21 withheld", "the dependent action waits while authorized independent work continues", TSK131_DISCIPLINE),
    ("D21 reuse", "An already approved departure is reused and not asked again.", TSK131_BLOCKERS),
    ("D21 compatibility", "Compatibility is judged by the git rules' breaking-change rule and the cf-ship release-policy reference (affected consumers, migration or deprecation, mixed-version operation, recovery).", TSK131_BLOCKERS),
    ("D21 trigger", "| when a step is blocked or would depart from what was approved, or a check or CI job is red or did not finish |", TSK131_QUALITY_INDEX),
    ("D21 minimal", "Before applying a change that newly departs from the approved contract, scope, authority, or risk boundary, stop and surface it in that form first", TSK131_DISCIPLINE),
    ("D22 remedy", "Every blocker or major finding carries the smallest evidenced remedy and its verification criterion", TSK131_FINDINGS),
    ("D22 uncertain", "when the remedy is uncertain, the required outcome and a bounded diagnostic next step", TSK131_FINDINGS),
    ("D22 options", "a finding that is an operator decision or a design question carries the options instead", TSK131_FINDINGS),
    ("D22 read-only", "The reviewer stays read-only, never writes a redesign or a new `DESIGN_INTENT` to fill the field, and never reopens settled design without a demonstrated defect", TSK131_FINDINGS),
    ("D22 minor", "A missing remedy on a minor is not incompleteness.", TSK131_FINDINGS),
    ("D22 no second flag", "There is no second flag for blocking.", TSK131_FINDINGS),
    ("D22 security", "The security reviewer's `remediation` field is the same duty under its existing name.", TSK131_FINDINGS),
    ("D22 reviewer field", "smallest evidenced remedy, and verification criterion.", TSK131_REVIEW_SPEC),
    ("D22 routing brief", "the remedy expected on every blocker and major finding, and the provenance the reply must carry", TSK131_FINDINGS),
    ("D22 routing return", "returns the verdict, the findings with their remedy, what was verified and what was not verified", TSK131_FINDINGS),
    // TSK-213: the brief contract now covers every review and consult brief
    // and asks for one holistic pass over the whole unit and its blast radius.
    ("D22 routing scope", "Every review and consult brief, same-family or cross-family, follows this contract", TSK131_FINDINGS),
    ("D22 holistic brief", "Findings from earlier rounds enter the brief as checks within that pass, never as its whole scope.", TSK131_FINDINGS),
    // TSK-255: a review reads the change's fit to the repository; issue 121
    // moved the sentence to the one home of what a review reads.
    ("D22 fit brief", "and the fit (the neighbour it should match, what it reuses, each departure with its reason", TSK131_DISCIPLINE),
    // Issue 121: the brief names the full range and the file that defines
    // the pass, and the verdict names its head.
    ("D22 brief range", "A review brief names the unit, its full range as `<base>...<head>`", TSK131_FINDINGS),
    ("D22 brief home", "It asks for the one holistic pass `.codeflow/rules/workflow-discipline.md` defines under \"Review verdicts\" and \"Ground it in evidence\"", TSK131_FINDINGS),
    ("D22 brief head", "the verdict names the head it covers and what the pass widened", TSK131_FINDINGS),
    ("D22 scope floor", "that scope is a floor it widens as that rule says", TSK131_DISCIPLINE),
    ("D22 no carry", "an approval never carries forward to a head it did not cover", TSK131_DISCIPLINE),
    ("D22 manner maintainer", "as this repository's maintainer would: would a maintainer do it this way, and each departure named with its reason;", TSK131_DISCIPLINE),
    ("D22 manner break", "to break the answer or the change, not to confirm it;", TSK131_DISCIPLINE),
    ("D22 manner first principles", "from first principles: does a simpler shape meet the same need;", TSK131_DISCIPLINE),
    ("D22 manner dimensions", "across development, QA, security and performance;", TSK131_DISCIPLINE),
    ("D22 manner consequence", "findings ordered by consequence, each with its evidence.", TSK131_DISCIPLINE),
    ("D22 named scope", "A brief's named scope is where review or research starts, never a fence", TSK131_DISCIPLINE),
    ("D22 widen recorded", "widen in breadth and depth as far as the result needs, and record what was widened and why", TSK131_DISCIPLINE),
    ("D22 inquiry and authority", "Widening what is read never needs approval; widening what is changed goes through the departure form", TSK131_DISCIPLINE),
    ("D22 consult", "the smallest evidenced remedy and its verification criterion, or the options when the fix is an operator decision", TSK131_CONSULT),
    ("D23 batch", "collects the findings into one dependency-ordered batch with provenance preserved, deduplicates them by mechanism", TSK131_FINDINGS),
    ("D23 evaluation", "evaluates each proposed remedy against the diagnosed mechanism and the impact set", TSK131_FINDINGS),
    ("D23 disposition", "records accept, modify or reject with the reason", TSK131_FINDINGS),
    ("D23 rejection", "Rejecting a remedy never closes the finding or waives a gate; a disputed finding returns with evidence to the reviewer who raised it.", TSK131_FINDINGS),
    ("D23 conflict", "Conflicting remedies are investigated against the mechanism, the impact evidence and the accepted contract.", TSK131_FINDINGS),
    ("D23 escalation", "One consolidated decision goes to the operator in the departure form under [blocker navigation](blockers-and-gates.md) only when resolution needs operator-owned intent, authority or risk acceptance.", TSK131_FINDINGS),
    ("D23 one cycle", "Apply the accepted batch as one apply-and-verify cycle (separately authorized work from Change impact stays separate) and re-verify the impact set.", TSK131_FINDINGS),
    // Issue 121, revised by TSK-452: the finder confirms a fix on the delta
    // between review stages; the probe rerun needs no model turn, and its
    // home is the discipline file every tier installs.
    ("D23 re-review", "The finder confirms each material fix on the delta, as \"Review verdicts\" in `.codeflow/rules/workflow-discipline.md` says.", TSK131_FINDINGS),
    ("D23 re-review home", "Between stages the finder confirms each material fix on the delta plus the affected tests;", TSK131_DISCIPLINE),
    ("D23 probe rerun", "a small fix whose finding came with a failing probe is confirmed by rerunning that probe and those tests", TSK131_DISCIPLINE),
    ("D23 not a round", "confirmed by rerunning that probe and those tests, with no model turn", TSK131_DISCIPLINE),
    ("D23 failed cycle", "A cycle that introduces an attributable regression is a failed cycle.", TSK131_FINDINGS),
    ("D23 gates unchanged", "The required gates and the [completion](completion.md) section are unchanged.", TSK131_FINDINGS),
    // ADR-0076, note of 2026-12-23: one review, one repair, one check of the
    // repair; what is left is cut out or goes out with an owner and a follow-up task.
    ("D23 one repair", "A unit gets one review, one repair and one check of the repair.", TSK131_FINDINGS),
    ("D23 fault left", "If the check still finds a material fault, the work is cut smaller, or it goes out with an owner and a follow-up task for the repair.", TSK131_FINDINGS),
    ("D23 still holds", "A fault in privacy or security, or one that loses data, still holds the merge.", TSK131_FINDINGS),
    ("D23 never silent", "Never accept a fault silently: the choice and its reason go in the findings record.", TSK131_FINDINGS),
    ("D23 develop", "That is one review, one repair and one check of the repair.", TSK131_DEVELOP),
    ("D23 develop holds", "privacy, security and loss of data still hold the merge", TSK131_DEVELOP),
    ("D23 develop owner", "act on the findings as `cf-model-orchestrator/resources/quality/findings.md` sets out", TSK131_DEVELOP),
    ("D23 eval kit", "\"one review, one repair and one check of the repair\"", TSK131_EVAL_REQUIREMENTS),
];

/// TSK-131 AC-1: every present or carried D19 to D23 obligation keeps its
/// owner sentence.
#[test]
fn holistic_fix_doctrine_keeps_one_owner_sentence_each() {
    let mut owners: BTreeMap<&str, String> = BTreeMap::new();
    for (pin, needle, file) in HOLISTIC_FIX_PINS {
        let text = owners
            .entry(file)
            .or_insert_with(|| normalize_whitespace(&read(file)));
        assert!(
            text.contains(&normalize_whitespace(needle)),
            "{pin}: owner sentence missing in {file}: {needle}"
        );
    }
}

/// Deleting any pinned duty from its owner text fails the pin: each needle
/// is removed in memory and the owner text is checked again.
#[test]
fn holistic_fix_pins_fail_when_a_duty_is_deleted() {
    for (pin, needle, file) in HOLISTIC_FIX_PINS {
        let wanted = normalize_whitespace(needle);
        let mutated = normalize_whitespace(&read(file)).replacen(&wanted, "", 1);
        assert!(
            !mutated.contains(&wanted),
            "{pin}: deleting the duty from {file} left the pin satisfied"
        );
    }
}

/// TSK-131 AC-2: the shipped skills state the working method, and every
/// round bound agrees with the change-class bound in the findings section.
#[test]
fn working_method_rounds_agree_across_the_shipped_skills() {
    let findings = normalize_whitespace(&read(TSK131_FINDINGS));
    // TSK-452: the cadence and the finder's check are stated once in "Review
    // verdicts"; findings points there. ADR-0076, note of 2026-12-23: one
    // repair and one check of it.
    for required in [
        "The review stages, the one check of the repair by the finder, what happens to a fault that check still finds, and the pre-review sibling sweep are stated once in `.codeflow/rules/workflow-discipline.md` \"Review verdicts\"; which findings hold the merge, in its \"When a check fails or an issue turns up\".",
        "A unit gets one review, one repair and one check of the repair.",
    ] {
        assert!(
            findings.contains(required),
            "findings section lost the working method: {required}"
        );
    }
    let orchestrator = normalize_whitespace(&read(TSK131_ORCHESTRATOR));
    for required in [
        "Use the duo for routed work, decided by touched paths as AGENTS.md states; when unsure, route.",
        // EPC-018 settled dissent (ADR-0070) rides inside the one approval.
        "Plan settlement ends when the Claude primary and the cross-family seat approve one version, with any open reversible item settled under the plan contract's `SETTLED_DISSENT` rule, or the host stops for the operator.",
        "When review findings are acted on, they are batched per [findings](resources/quality/findings.md)",
        "as [findings](resources/quality/findings.md) sets out, fixed in the same open PR.",
    ] {
        assert!(
            orchestrator.contains(required),
            "orchestrator lost the working method: {required}"
        );
    }
    assert!(
        normalize_whitespace(&read(TSK131_DEVELOP))
            .contains("That is one review, one repair and one check of the repair."),
        "cf-develop lost the one-repair rule"
    );
    // Fable review of d60ce13f0: the defect-fix duty is stated where every
    // build happens, not only after a review bounces the change.
    let develop = normalize_whitespace(&read(TSK131_DEVELOP));
    let build = develop
        .split_once("a. **Build**")
        .and_then(|(_, rest)| rest.split_once("b. **Review**"))
        .map(|(build, _)| build)
        .expect("cf-develop step 5a");
    for required in [
        "When the change fixes a defect",
        "a regression test that fails before the fix and passes after",
        "exact reported symptom",
    ] {
        assert!(
            build.contains(required),
            "cf-develop Build lost the defect-fix duty: {required}"
        );
    }
    assert!(
        normalize_whitespace(&read(TSK131_DISCIPLINE))
            .contains("Between stages the finder confirms each material fix on the delta plus the affected tests")
            && normalize_whitespace(&read(TSK131_DISCIPLINE)).contains("the material ones confirmed as the stages above say")
            && normalize_whitespace(&read(TSK131_DISCIPLINE)).contains(
                "A unit gets one review, one repair and one check of the repair. If that check still finds a material fault, there is no second repair of the same unit."
            )
            && normalize_whitespace(&read(TSK131_DISCIPLINE)).contains(
                "A fault in privacy or security, or one that loses data, still holds the merge until it is fixed and checked or its part is cut out."
            ),
        "the discipline reference lost the review rule"
    );
    assert!(
        normalize_whitespace(&read(TSK131_QUALITY_INDEX)).contains(
            "| [Review findings and repair](quality/findings.md) | when a defect is fixed, or review findings are briefed, written or acted on |"
        ),
        "the quality index lost the findings row"
    );

    // Agreement: no shipped instruction keeps a superseded round bound.
    let mut files = Vec::new();
    collect_markdown(&repo_root().join("assets/base"), &mut files);
    for superseded in [
        "Maximum 3 evidence-moving cycles",
        "rework are each bounded to at most two rounds",
        "Rework is bounded to two rounds",
        "post-review repair is bounded to two evidence-moving cycles in every route",
        // TSK-184 removed every round and cycle cap.
        "Maximum 2 evidence-moving cycles",
        "bounded to at most two rounds",
        "two review rounds per submitted version",
    ] {
        let holders: Vec<String> = files
            .iter()
            .filter(|path| {
                normalize_whitespace(&std::fs::read_to_string(path).unwrap()).contains(superseded)
            })
            .map(|path| path.display().to_string())
            .collect();
        assert!(
            holders.is_empty(),
            "superseded round bound `{superseded}` still shipped in {holders:?}"
        );
    }
}

/// Wordings that say a review may go on for any number of rounds. ADR-0076's
/// note of 2026-12-23 allows one review, one repair and one check of it.
const UNLIMITED_REVIEW: &[&str] = &[
    "no round cap",
    "no round or count cap",
    "no round count",
    "no cycle count decides",
    "never on a round count",
    "never made by a round counter",
    "continue while repairs produce",
    "<repairs producing relevant evidence?>",
    "one final holistic pass",
    "a.maxrework ?? 3",
];

fn unlimited_review_wording(text: &str) -> Vec<&'static str> {
    let text = normalize_whitespace(text).to_lowercase();
    UNLIMITED_REVIEW
        .iter()
        .copied()
        .filter(|wording| text.contains(wording))
        .collect()
}

/// The deciding check of the one-repair rule: no shipped page, and no page
/// this repository installs from them, says the opposite.
#[test]
fn no_shipped_page_allows_unlimited_review_rounds() {
    let root = repo_root();
    let mut files = vec![
        root.join("AGENTS.md"),
        root.join("docs/delivery.md"),
        root.join("assets/base/rule-map.toml"),
        root.join("assets/base/claude/workflows/pipeline.workflow.js"),
        root.join(".claude/workflows/pipeline.workflow.js"),
    ];
    for dir in [
        "assets/base",
        ".agents/skills",
        ".claude/skills",
        ".claude/agents",
        ".codeflow/rules",
    ] {
        collect_markdown(&root.join(dir), &mut files);
    }
    let holders: Vec<String> = files
        .iter()
        .flat_map(|path| {
            unlimited_review_wording(&std::fs::read_to_string(path).unwrap())
                .into_iter()
                .map(move |wording| format!("{}: {wording}", path.display()))
        })
        .collect();
    assert!(
        holders.is_empty(),
        "pages that still allow unlimited review rounds: {holders:#?}"
    );
    // The check can fail: each of the retired sentences is caught.
    for retired in [
        "There is no round cap:\ncontinue while repairs produce relevant evidence",
        "self-review is not review; no round or count caps.",
        "Review ends on evidence, never on a round count.",
        "const MAX_REWORK = A.maxRework ?? 3;",
    ] {
        assert!(!unlimited_review_wording(retired).is_empty(), "{retired}");
    }
}

fn collect_markdown(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_markdown(&path, out);
        } else if path
            .extension()
            .is_some_and(|ext| ext == "md" || ext == "tmpl" || ext == "json")
        {
            out.push(path);
        }
    }
}

/// TSK-131 AC-3: the copy guide sections of TSK-073, in order, in the one
/// writing reference.
const COPY_GUIDE_SECTIONS: &[&str] = &[
    "Voice",
    "Sentences",
    "Words",
    "Titles and headings",
    "Leads",
    "Captions",
    "Summaries",
    "Bullets and tables",
    "Microcopy",
    "Replies",
];

/// Each copy guide section's example: the named source and the quoted text,
/// or every section that has none, several, or a quote its source lacks.
fn copy_guide_examples(writing: &str) -> Result<Vec<(String, String, String)>, Vec<String>> {
    const EXAMPLE: &str = "Example, from CodeFlow's `";
    let guide = writing
        .split_once("\n## Copy guide\n")
        .map(|(_, guide)| guide)
        .ok_or_else(|| vec!["no `## Copy guide` section".to_string()])?;
    let guide = guide.split("\n## ").next().unwrap_or_default();
    let mut errors = Vec::new();
    let mut examples = Vec::new();
    let sections: Vec<&str> = guide.split("\n### ").skip(1).collect();
    let titles: Vec<&str> = sections
        .iter()
        .map(|section| section.lines().next().unwrap_or_default())
        .collect();
    if titles != COPY_GUIDE_SECTIONS {
        errors.push(format!("copy guide sections {titles:?}"));
    }
    for (title, section) in titles.iter().zip(&sections) {
        let found: Vec<&str> = section
            .match_indices(EXAMPLE)
            .map(|(i, _)| &section[i..])
            .collect();
        if found.len() != 1 {
            errors.push(format!("{title}: {} examples, want one", found.len()));
            continue;
        }
        let rest = &found[0][EXAMPLE.len()..];
        let (source, after) = rest.split_once("`:").expect("example source");
        let quote: Vec<&str> = after
            .lines()
            .skip_while(|line| line.trim().is_empty())
            .take_while(|line| line.starts_with('>'))
            .map(|line| line.trim_start_matches('>').trim())
            .collect();
        let quote = quote.join(" ");
        if quote.is_empty() {
            errors.push(format!("{title}: the example quotes nothing"));
            continue;
        }
        let text = std::fs::read_to_string(repo_root().join(source))
            .map(|text| normalize_whitespace(&text))
            .unwrap_or_default();
        if !text.contains(&normalize_whitespace(&quote)) {
            errors.push(format!("{title}: `{quote}` is not in {source}"));
        }
        examples.push(((*title).to_string(), source.to_string(), quote));
    }
    if errors.is_empty() {
        Ok(examples)
    } else {
        Err(errors)
    }
}

#[test]
fn writing_reference_carries_the_copy_guide_with_sourced_examples() {
    let writing = read("assets/base/rules/writing.md");
    let examples = copy_guide_examples(&writing).unwrap_or_else(|errors| panic!("{errors:#?}"));
    assert_eq!(examples.len(), COPY_GUIDE_SECTIONS.len());
    let guide = writing.split_once("\n## Copy guide\n").unwrap().1;
    assert!(
        !guide.contains(['\u{2013}', '\u{2014}']),
        "the copy guide carries a policy dash"
    );
    let normalized = normalize_whitespace(guide);
    for required in [
        "none asks a short answer for a lead, a heading or a sentence about its own format",
        "A short answer is its own summary and takes no lead.",
        "A simple answer stays simple: no figure, no headings, no recap, and a one-line answer stays one line.",
    ] {
        assert!(
            normalized.contains(required),
            "copy guide lost the short-answer rule: {required}"
        );
    }

    // Negative controls: a quote its source lacks, a missing example and a
    // reordered section each fail.
    let (_, _, quote) = &examples[0];
    let altered = writing.replacen(&format!("> {quote}"), &format!("> {quote} Always."), 1);
    let errors = copy_guide_examples(&altered).expect_err("an altered quote must fail");
    assert!(errors.iter().any(|e| e.starts_with("Voice:")), "{errors:?}");
    let missing = writing.replacen("Example, from CodeFlow's `docs/adoption.md`:", "", 1);
    let errors = copy_guide_examples(&missing).expect_err("a missing example must fail");
    assert!(
        errors.iter().any(|e| e.starts_with("Titles and headings:")),
        "{errors:?}"
    );
    let reordered = writing.replacen("### Leads", "### Lead paragraphs", 1);
    assert!(copy_guide_examples(&reordered).is_err());
}

/// Every shipped Markdown or template text under `assets/base`, whitespace
/// normalised, keyed by its path.
fn shipped_texts() -> BTreeMap<String, String> {
    fn walk(dir: &std::path::Path, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path
                .extension()
                .is_some_and(|ext| ext == "md" || ext == "tmpl")
            {
                let rel = path
                    .strip_prefix(repo_root())
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(
                    rel,
                    normalize_whitespace(&std::fs::read_to_string(&path).unwrap()),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(&repo_root().join("assets/base"), &mut out);
    out
}

/// The guide for a failed check or an issue is written once, in the rule file
/// every tier installs. Each other place links to it, and the sentences that
/// blocked on every failure stay gone.
#[test]
fn one_guide_decides_each_failure_and_the_other_places_link_to_it() {
    const HOME: &str = "assets/base/rules/workflow-discipline.md";
    const TITLE: &str = "When a check fails or an issue turns up";
    let texts = shipped_texts();
    let guide = &texts[HOME];
    for sentence in [
        "Understand it first, then decide.",
        "Never weaken a test to make it pass.",
        "A security fault, data loss or harm to customer data always blocks.",
        "fix now, ship and fix in a named follow-up task, or change the requirement.",
        "it gets a task with an owner and a follow-up task, and one plain line in the pull request",
        "A check that ran nowhere on this version is still owed, with an owner and a follow-up task.",
        "until then point 6 applies.",
        "the merge of the part it touches waits from the start",
        "Never run the same thing again unchanged.",
        "put off again; if they do not agree, the owner does.",
        "must pass, always: repair or correct it, never bypass it.",
        "an unmarked one counts as \"must\"",
    ] {
        assert!(guide.contains(sentence), "the guide lost: {sentence}");
        let copies: Vec<_> = texts
            .iter()
            .filter(|(path, text)| *path != HOME && text.contains(sentence))
            .map(|(path, _)| path)
            .collect();
        assert!(copies.is_empty(), "{sentence:?} is repeated in {copies:?}");
    }
    assert!(read("assets/base/claude/workflows/pipeline.workflow.js").contains(TITLE));
    let homes: Vec<_> = texts
        .iter()
        .filter(|(_, text)| text.contains(&format!("## {TITLE}")))
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(homes, [HOME]);

    let skills = "assets/base/agents/skills";
    let method = "assets/base/claude/skills/cf-method";
    for path in [
        "assets/base/AGENTS.md.tmpl".to_string(),
        "assets/base/AGENTS.full.md.tmpl".to_string(),
        "assets/base/AGENTS.minimal.md.tmpl".to_string(),
        "assets/base/rules/worktrees.md".to_string(),
        format!("{skills}/cf-model-orchestrator/SKILL.md"),
        format!("{skills}/cf-model-orchestrator/resources/quality/blockers-and-gates.md"),
        format!("{skills}/cf-model-orchestrator/resources/quality/completion.md"),
        format!("{skills}/cf-model-orchestrator/resources/quality/findings.md"),
        format!("{skills}/cf-model-orchestrator/resources/quality/materiality.md"),
        format!("{skills}/cf-review/SKILL.md"),
        format!("{skills}/cf-ship/references/pr-checks.md"),
        format!("{method}/SKILL.md"),
        format!("{method}/references/autonomy.md"),
        format!("{method}/references/delivery-process.md"),
        format!("{method}/references/issue-handling.md"),
        format!("{method}/references/workflow-lifecycle.md"),
    ] {
        assert!(
            texts[&path].contains(TITLE),
            "{path} does not link to the guide"
        );
    }
    for (path, text) in &texts {
        for retired in [
            "fix, or do not ship",
            "A red hosted check blocks approval",
            "Only material findings block",
            "only material findings block",
            "Honor a red check",
            "Every site goes in the same unit",
        ] {
            assert!(!text.contains(retired), "{path} still says {retired:?}");
        }
    }
}

/// The `## The work lifecycle` section of cf-method's project-organization
/// reference, up to the next level-two heading.
fn lifecycle_section(text: &str) -> String {
    let start = text
        .find("\n## The work lifecycle\n")
        .expect("cf-method has one work lifecycle section");
    let rest = &text[start + 1..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |at| at + 3);
    rest[..end].to_string()
}

/// R-63, R-65, R-66: each rule is stated in one place across every
/// shipped text, and that place is the lifecycle reference. Each rule is
/// matched by the phrasings a restatement would use, case-insensitively,
/// so a paraphrase elsewhere counts as a second statement (Codex review of
/// TSK-108: cf-method once restated the standalone test in its own words).
fn each_rule_is_stated_once(texts: &BTreeMap<String, String>) {
    for (rule, phrasings) in [
        (
            "research folder",
            &["one file per question", "a file per question"][..],
        ),
        ("spec and epic", &["many to many", "many-to-many"][..]),
        (
            "standalone test",
            &[
                "reviewable pull request",
                "reviewable pr",
                "one pull request",
                "single pull request",
            ][..],
        ),
    ] {
        let holders: Vec<&String> = texts
            .iter()
            .filter(|(_, text)| {
                let text = text.to_lowercase();
                phrasings.iter().any(|phrase| text.contains(phrase))
            })
            .map(|(path, _)| path)
            .collect();
        assert_eq!(
            holders,
            vec!["assets/base/claude/skills/cf-method/references/project-organization.md"],
            "the {rule} rule must be stated once, in the lifecycle reference"
        );
    }
}

#[test]
fn lifecycle_guidance_is_one_section_the_skills_follow() {
    // TSK-108 AC-1 to AC-3 (SPC-013 R-34, R-43, R-63, R-65, R-66, R-112).
    let organization =
        read("assets/base/claude/skills/cf-method/references/project-organization.md");
    assert_eq!(
        organization.matches("\n## The work lifecycle\n").count(),
        1,
        "cf-method holds exactly one work lifecycle section"
    );
    let section = normalize_whitespace(&lifecycle_section(&organization));
    for required in [
        // The verbs of R-34 as shipped.
        "codeflow epic new",
        "--integration",
        "codeflow spec new --for",
        "codeflow task new --epic",
        "--standalone-reason",
        "--follow-up-of",
        "codeflow adr new",
        "codeflow work next",
        "codeflow work claim",
        "codeflow work start",
        "codeflow task status",
        "--acceptance",
        "--owner",
        "--revisit",
        "--scope",
        "codeflow spec status",
        "codeflow epic status",
        // Planning and dependency rules.
        "planning PR",
        "kind: research",
        "pin:",
        "awaiting_selection",
        "execution base",
        // Status rules.
        "in_progress",
        "`implemented` is derived",
    ] {
        assert!(
            section.contains(required),
            "the work lifecycle section lost: {required}"
        );
    }

    let texts = shipped_texts();
    each_rule_is_stated_once(&texts);
    for stale in [
        "`status: implemented` when",
        "frozen (`status: implemented`)",
        "It lists every direct candidate predecessor, including mutually exclusive guarded candidates",
    ] {
        let holders: Vec<&String> = texts
            .iter()
            .filter(|(_, text)| text.contains(stale))
            .map(|(path, _)| path)
            .collect();
        assert!(holders.is_empty(), "stale lifecycle text `{stale}` in {holders:?}");
    }

    // AC-2: the stage skills follow the section instead of restating it.
    for skill in [
        "assets/base/claude/skills/cf-method/SKILL.md",
        "assets/base/agents/skills/cf-plan/SKILL.md",
        "assets/base/agents/skills/cf-develop/SKILL.md",
        "assets/base/agents/skills/cf-ship/SKILL.md",
        "assets/base/agents/skills/cf-customize/SKILL.md",
    ] {
        let text = normalize_whitespace(&read(skill));
        assert!(
            text.contains("project-organization.md#the-work-lifecycle"),
            "{skill} must point to the work lifecycle section"
        );
    }
    let customize = normalize_whitespace(&read("assets/base/agents/skills/cf-customize/SKILL.md"));
    assert!(
        customize.contains("A change to `.codeflow/policy.json` needs a human"),
        "cf-customize states that policy edits need a human"
    );
    let graph = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-model-orchestrator/resources/task-graph.md",
    ));
    for required in [
        "Only the selected branch of a decision is written into `depends_on`",
        "awaiting_selection",
        "kind: research | decision",
        "lands only by the batched epic amendment",
    ] {
        assert!(graph.contains(required), "task-graph.md lost: {required}");
    }
}

/// TSK-169: the two texts that state how an approved spec changes, each
/// with every duty of the rule: Plan vN+1 amended in place, a dated note
/// naming its resolution with the editorial exception, the superseded
/// decision kept, each bound consumer's disposition, and the `implemented`
/// boundary with both later routes.
const SPEC_RULE_OWNERS: &[(&str, &[&str])] = &[
    (
        "assets/base/claude/skills/cf-method/references/project-organization.md",
        &[
            "a change to it is Plan vN+1, amended in place through a reviewed planning change",
            "each change of meaning gets a dated note naming its resolution",
            "(an editorial change needs none)",
            "the superseded decision stays visible as history",
            "names each consumer bound to a changed requirement and its disposition: unaffected, criteria amended in the same change, or reopened",
            "An `implemented` spec is frozen, so a later change gets a new spec or an explicit superseding record",
        ],
    ),
    (
        "assets/base/pm/spec.md.tmpl",
        &[
            "a change to an approved spec is Plan vN+1, amended in place through a reviewed planning change",
            "each change of meaning gets a dated note naming its resolution",
            "(an editorial change needs none)",
            "the superseded decision stays visible as history",
            "names each consumer bound to a changed requirement and its disposition: unaffected, criteria amended in the same change, or reopened",
            "Once implemented the spec is frozen, so a later change gets a new spec that lists `supersedes: [SPC-old]`",
            "`codeflow spec status SPC-old superseded --by SPC-new`, or an explicit superseding record",
        ],
    ),
];

/// Text an owner must not carry: approval freezing the criteria, or a new
/// spec for any later change without the `implemented` boundary.
const SPEC_RULE_FORBIDDEN: &[&str] = &[
    "freezes the criteria",
    "Later semantic change gets a new spec",
];

fn spec_rule_gaps(text: &str, needles: &[&str]) -> Vec<String> {
    let text = normalize_whitespace(text);
    let mut gaps: Vec<String> = needles
        .iter()
        .filter(|needle| !text.contains(&normalize_whitespace(needle)))
        .map(|needle| format!("missing: {needle}"))
        .collect();
    gaps.extend(
        SPEC_RULE_FORBIDDEN
            .iter()
            .filter(|phrase| text.contains(*phrase))
            .map(|phrase| format!("forbidden: {phrase}")),
    );
    gaps
}

/// TSK-169 AC-4: an approved spec is amended in place until it is
/// `implemented` and frozen after, in the lifecycle guidance and the spec
/// template, and neither says approval freezes the criteria.
#[test]
fn an_approved_spec_is_amended_until_implemented_and_frozen_after() {
    for (file, needles) in SPEC_RULE_OWNERS {
        let gaps = spec_rule_gaps(&read(file), needles);
        assert!(gaps.is_empty(), "{file}: {gaps:?}");
    }
}

/// The negative control: removing the rule or its boundary from each file,
/// or restoring the approval freeze, fails the pin.
#[test]
fn the_spec_amendment_pin_fails_when_the_rule_is_lost() {
    for (file, needles) in SPEC_RULE_OWNERS {
        let text = normalize_whitespace(&read(file));
        for needle in *needles {
            let removed = text.replacen(&normalize_whitespace(needle), "", 1);
            assert!(
                !spec_rule_gaps(&removed, needles).is_empty(),
                "{file}: removing {needle:?} left the pin satisfied"
            );
        }
        let frozen = format!("{text} Approval freezes the criteria.");
        assert!(
            !spec_rule_gaps(&frozen, needles).is_empty(),
            "{file}: an approval freeze left the pin satisfied"
        );
    }
}

/// TSK-151: the per-stage model example names the placeholder the catalog
/// resolves, never a model. `sonnet` is now a catalog alias, so the catalog
/// scan bars it too; this pin keeps the example model-free whatever the roster.
#[test]
fn pipeline_example_names_the_resolved_selector_not_a_model() {
    for path in [
        "assets/base/claude/workflows/pipeline.workflow.js",
        ".claude/workflows/pipeline.workflow.js",
        ".codeflow/.baseline/.claude/workflows/pipeline.workflow.js",
    ] {
        let text = normalize_whitespace(&read(path));
        assert!(
            text.contains("per-stage model, e.g. { build: '<selector>' }, where the // selector comes from `codeflow models resolve`"),
            "{path}: the per-stage model example must name the resolved selector"
        );
        assert!(
            !text.contains("sonnet"),
            "{path}: the stale 'sonnet' example is back"
        );
    }
}

/// Every backticked `codeflow <verb>` token in a kernel, reduced to its
/// verb. The delivery line (TSK-184) replaced the kernel's Mechanics list
/// with verbs named in the rows where they are used, so the whole kernel is
/// scanned.
fn kernel_subcommands(agents: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut rest = agents;
    while let Some(open) = rest.find('`') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('`') else { break };
        let mut words = after[..close].split_whitespace();
        if words.next() == Some("codeflow") {
            if let Some(word) = words.next().filter(|word| !word.starts_with('-')) {
                found.insert(word.to_string());
            }
        }
        rest = &after[close + 1..];
    }
    found
}

/// DEFECT 7: every `codeflow` verb a kernel names is checked against the
/// binary's registered subcommands. Negative: nothing named is unregistered.
/// Positive: each tier names verbs (the scan is not vacuous).
#[test]
fn mechanics_row_matches_the_registered_subcommands() {
    let help = std::process::Command::new(env!("CARGO_BIN_EXE_codeflow"))
        .arg("--help")
        .output()
        .expect("codeflow --help runs");
    assert!(help.status.success(), "codeflow --help failed");
    let help = String::from_utf8(help.stdout).expect("utf-8 help");
    let commands = help
        .split("Commands:")
        .nth(1)
        .expect("help lists commands")
        .split("Options:")
        .next()
        .expect("commands section ends");
    let registered: BTreeSet<String> = commands
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            (line.starts_with("  ") && !trimmed.is_empty())
                .then(|| trimmed.split_whitespace().next())
                .flatten()
                .map(str::to_string)
        })
        .collect();
    assert!(
        registered.contains("estimate") && registered.contains("policy"),
        "help parse produced no subcommands: {registered:?}"
    );

    for template in [
        "assets/base/AGENTS.md.tmpl",
        "assets/base/AGENTS.full.md.tmpl",
        "assets/base/AGENTS.minimal.md.tmpl",
        "AGENTS.md",
    ] {
        let named = kernel_subcommands(&read(template));
        let needs_ci = template != "assets/base/AGENTS.minimal.md.tmpl";
        assert!(
            named.contains("update")
                && named.contains("orient")
                && (!needs_ci || named.contains("ci")),
            "{template}: the kernel names too few codeflow verbs: {named:?}"
        );
        let unregistered: Vec<&String> = named.difference(&registered).collect();
        assert!(
            unregistered.is_empty(),
            "{template}: names unregistered subcommands {unregistered:?}"
        );
    }
}

/// The four defense-in-depth planes, named in the AGENTS contract. Grok's
/// hooks are wiring for the existing in-session plane, not a fifth plane.
const GUARD_PLANES: [&str; 4] = [
    "git hooks",
    "in-session guards",
    "scaffolded CI",
    "configured remote branch protection",
];

/// The contract surfaces that inventory the guard planes: the git rules
/// reference every tier installs (the minimal CLAUDE contract points there)
/// and the manifest.
const PLANE_INVENTORY_FILES: [&str; 2] = [
    "assets/base/rules/git-rules.md",
    "assets/base/scaffold-manifest.toml",
];

/// DEFECT 3 (positive): `.grok/hooks/` is inventoried inside the in-session
/// guard plane, alongside `.claude/settings.json` and the `.codex/` starter.
#[test]
fn grok_hooks_join_the_in_session_plane_rather_than_adding_one() {
    for path in PLANE_INVENTORY_FILES {
        let text = normalize_whitespace(&read(path));
        assert!(
            text.contains(".grok/hooks/"),
            "{path}: in-session guard inventory omits .grok/hooks/"
        );
        // The in-session plane's three wirings are named together, so a reader
        // cannot mistake Grok for a plane of its own.
        for sibling in [".claude/settings.json", ".codex/"] {
            assert!(
                text.contains(sibling),
                "{path}: in-session guard inventory omits {sibling}"
            );
        }
    }
    let minimal = normalize_whitespace(&read("assets/base/CLAUDE.minimal.md.tmpl"));
    assert!(
        minimal.contains(".codeflow/rules/git-rules.md"),
        "CLAUDE.minimal.md.tmpl must point to .codeflow/rules/git-rules.md for the plane inventory"
    );
}

/// DEFECT 3 (negative): the plane count stays four. A fifth plane, or a
/// renamed plane, fails here.
#[test]
fn guard_plane_count_stays_four() {
    let agents = normalize_whitespace(&read("assets/base/rules/git-rules.md"));
    assert!(
        agents.contains("Four planes provide defense in depth"),
        "the git rules reference no longer states four planes"
    );
    assert!(
        !agents.contains("Five planes") && !agents.contains("five planes"),
        "a fifth guard plane appeared in the git rules reference"
    );
    for plane in GUARD_PLANES {
        assert!(
            agents.contains(plane),
            "the git rules reference lost guard plane: {plane}"
        );
    }
    let minimal = normalize_whitespace(&read("assets/base/CLAUDE.minimal.md.tmpl")).to_lowercase();
    assert!(
        minimal.contains("four-plane") || minimal.contains("four planes"),
        "assets/base/CLAUDE.minimal.md.tmpl: minimal-tier contract no longer names four planes"
    );
    assert!(
        !minimal.contains("five planes") && !minimal.contains("five-plane"),
        "assets/base/CLAUDE.minimal.md.tmpl: a fifth guard plane appeared"
    );
}

/// Issue 43 (TSK-236): the one rule that keeps a same-family design approval
/// apart from the cross-family review lives in the trigger-loaded design
/// routing section and in cf-design's revision reference, and the catalog
/// no longer calls the design owner's later line a design fallback outright.
#[test]
fn design_approval_and_cross_family_review_stay_separate_duties() {
    const RULE: &str = "A same-family design approval and a cross-family review are separate \
                        duties; when both are configured, both are required.";
    for path in [
        "assets/base/agents/skills/cf-model-orchestrator/resources/routing/design.md",
        "assets/base/agents/skills/cf-design/references/design-sourcing-and-revision.md",
    ] {
        let text = normalize_whitespace(&read(path));
        assert!(text.contains(RULE), "{path} lost the separate-duties rule");
        assert!(
            text.contains("never count") || text.contains("never counts"),
            "{path} no longer says the approval is never the independent review"
        );
    }
    let routing = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-model-orchestrator/resources/routing/design.md",
    ));
    for marker in [
        "Only the file committed on the task's integration target counts",
        "Another family still needs the task-specific override above",
        "--duty design-approval",
    ] {
        assert!(routing.contains(marker), "design routing lost: {marker}");
    }
    // The catalog is on the per-task reading chain, so the rule lives in the
    // trigger-loaded homes above and the catalog only stops calling the later
    // line a design fallback outright.
    let catalog = managed_catalog();
    let texts: Vec<&str> = catalog
        .rules
        .iter()
        .map(String::as_str)
        .chain(
            catalog
                .lines
                .iter()
                .flat_map(|line| &line.versions)
                .flat_map(|version| &version.designations)
                .map(|designation| designation.record.as_str()),
        )
        .collect();
    for text in texts {
        assert!(
            !text.contains("design only by OPERATOR_OVERRIDE")
                && !text.contains("serves design only through"),
            "catalog still limits the later line to the override: {text}"
        );
        if text.contains("fallback") && text.contains("design") {
            assert!(
                text.contains("otherwise"),
                "catalog calls a later line a fallback without `otherwise`: {text}"
            );
        }
    }
}

/// Issue 121: review and research briefs are holistic. Each rule has one
/// home, the other files point at it, and the words that licensed a delta
/// round, a merge-only review or a fenced research scope are gone from the
/// instructions that carried them (records and history keep them).
#[test]
fn review_and_research_briefs_name_the_whole_unit_and_no_fence() {
    const AMENDED: &[&str] = &[
        "assets/base/rules/workflow-discipline.md",
        "assets/base/rules/worktrees.md",
        "assets/base/rule-map.toml",
        "assets/base/AGENTS.md.tmpl",
        "assets/base/AGENTS.full.md.tmpl",
        "assets/base/AGENTS.minimal.md.tmpl",
        "assets/base/ci/pull_request_template.md",
        "assets/base/agents/skills/cf-model-orchestrator/SKILL.md",
        "assets/base/agents/skills/cf-model-orchestrator/resources/quality/findings.md",
        "assets/base/agents/skills/cf-model-orchestrator/resources/quality/completion.md",
        "assets/base/agents/skills/cf-model-orchestrator/resources/quality/research-planning.md",
        "assets/base/agents/skills/cf-model-orchestrator/resources/quality/blockers-and-gates.md",
        "assets/base/agents/skills/cf-consult/SKILL.md",
        "assets/base/agents/skills/cf-herdr/references/review-and-harvest.md",
        "assets/base/agents/skills/cf-ship/references/pr-evidence.md",
        "assets/base/agents/skills/cf-develop/SKILL.md",
        "assets/base/claude/agents/cf-reviewer.md",
        "assets/base/agents/skills/cf-review/SKILL.md",
        "assets/base/agents/skills/cf-review/references/security.md",
        "assets/base/claude/skills/cf-delegate/SKILL.md",
        "assets/base/claude/skills/cf-method/SKILL.md",
        "assets/base/claude/skills/cf-method/references/delivery-process.md",
        "assets/base/claude/skills/cf-method/references/issue-handling.md",
        "docs/delivery.md",
        "docs/capabilities/CAP-010-duo-model-orchestration.md",
        "docs-portal/figures/delivery/architecture.json",
    ];
    for path in AMENDED {
        let text = normalize_whitespace(&read(path)).to_lowercase();
        for retired in [
            "integration effects only",
            "unit reviews are not repeated",
            "review the resolved hunks",
            "immutable brief and repository scope",
            "exactly what to review",
            "permitted actions/files",
            "on the affected scope",
            "widened when the impact or the prior evidence is uncertain",
            "reasoned unchanged-scope link",
            "scope (commit range)",
        ] {
            assert!(!text.contains(retired), "{path} still says {retired:?}");
        }
    }
    for (path, required) in [
        ("assets/base/claude/agents/cf-reviewer.md", "Follow that skill as the same-family fallback, including its triggered reads and verdict format."),
        ("assets/base/agents/skills/cf-review/SKILL.md", "Return one verdict for the full commit SHA. Include `head`, `widened`, `checklists_loaded`, `test_quality`, `not_verified`"),
        ("assets/base/agents/skills/cf-review/SKILL.md", "Use `approved` only when each non-deferred criterion passes on the reviewed head or has a recorded decision to ship"),
        ("assets/base/agents/skills/cf-review/SKILL.md", "Otherwise return `changes_requested`."),
        ("assets/base/agents/skills/cf-review/SKILL.md", "Follow `.codeflow/rules/workflow-discipline.md` (\"Review verdicts\" and \"Ground it in evidence\")"),
        ("assets/base/agents/skills/cf-consult/SKILL.md", "`VERDICT: approved|changes_requested at <head>`"),
        ("assets/base/agents/skills/cf-herdr/references/review-and-harvest.md", "a verdict that names another head, a narrower range, or carries an earlier approval forward is not the unit's verdict"),
        ("assets/base/agents/skills/cf-model-orchestrator/resources/quality/research-planning.md", "the scope as briefed and as widened with why"),
        ("assets/base/agents/skills/cf-model-orchestrator/resources/quality/research-planning.md", "the evidence sought that would have broken the finding"),
        ("assets/base/agents/skills/cf-ship/references/pr-evidence.md", "a prior review carries only across a clean re-merge of the target, as `codeflow ci` binds it"),
        ("assets/base/agents/skills/cf-ship/references/pr-evidence.md", "one row per current review: reviewer, `whole unit at <reviewed>`, verdict"),
        ("assets/base/agents/skills/cf-model-orchestrator/resources/quality/completion.md", "every unit has approved cross-lineage review of the whole unit at its `reviewed` commit"),
        ("assets/base/claude/skills/cf-method/SKILL.md", "a hand-resolved product hunk is that task's own work and returns it to a whole-unit review at its new head"),
        ("assets/base/claude/skills/cf-delegate/SKILL.md", "**Every delegate prompt narrows authority and data, not reading.**"),
        ("assets/base/claude/skills/cf-method/references/issue-handling.md", "Search for the class wherever the rule reaches"),
        ("assets/base/claude/workflows/pipeline.workflow.js", "Review the whole unit: \\`git diff ${A.base ?? 'origin/main'}...HEAD\\`"),
        ("assets/base/claude/workflows/pipeline.workflow.js", "//   base       string?    the commit the unit's diff is taken from"),
    ] {
        assert!(
            normalize_whitespace(&read(path)).contains(&normalize_whitespace(required)),
            "{path} lost {required:?}"
        );
    }
}

/// TSK-452 AC-9 and AC-10, as TSK-1013 AC-12 replaced the pace rule: the
/// pace of planned work has one canonical home, the cf-method workflow
/// lifecycle reference, where each task keeps to its frozen band; each other
/// home points there instead of restating it, and the retired per-hour
/// throughput rule is gone from every home.
#[test]
fn planned_work_band_rule_has_one_home_and_pointers() {
    const HOME: &str = "assets/base/claude/skills/cf-method/references/workflow-lifecycle.md";
    const CANONICAL: [&str; 9] = [
        "## Planned work keeps to its band",
        "Once work is planned into an epic and tasks with criteria, builders execute it without re-planning, re-litigating settled decisions or confirmation work for its own sake.",
        "Where the project adopted the `cf-estimate` time-box profile, each task's budget is its band, frozen at breakdown:",
        "Quality is not traded for speed: the criteria, the tests that prove them and real security stay.",
        "A claim means work begins now.",
        "An abandoned claim is handed over on its branch, never deleted.",
        "push once, at ready, and never rerun a check on an unchanged tree;",
        "Where the profile is adopted, it reads each lane's time on its task against its band at every sweep and acts on any task past its band top.",
        "Estimates come from the `cf-estimate` scenarios and, where adopted, the task's band, never extrapolated from a slow pace.",
    ];
    let home = normalize_whitespace(&read(HOME));
    for sentence in CANONICAL {
        assert_eq!(
            home.matches(sentence).count(),
            1,
            "{HOME} must state once: {sentence}"
        );
    }
    let pointers: [(&str, &[&str]); 6] = [
        (
            "assets/base/agents/skills/cf-develop/SKILL.md",
            &["\"Planned work keeps to its band\"", "push once, at ready"],
        ),
        (
            "assets/base/agents/skills/cf-model-orchestrator/SKILL.md",
            &[
                "\"Planned work keeps to its band\": the coordinator starts every task whose edges allow, up to host capacity, and, where the time-box profile is adopted, reads each lane's time on its task against its band at every sweep and acts on any task past its band top.",
            ],
        ),
        (
            "assets/base/agents/skills/cf-estimate/SKILL.md",
            &[
                "each planned task's budget is its frozen band (the `cf-method` workflow lifecycle reference, \"Planned work keeps to its band\")",
                "never extrapolate from a slow pace.",
            ],
        ),
        (
            "assets/base/rule-map.toml",
            &["Honor the task band.", "section = \"Planned work keeps to its band\""],
        ),
        ("assets/base/AGENTS.md.tmpl", &["Honor the task band."]),
        ("assets/base/AGENTS.full.md.tmpl", &["Honor the task band."]),
    ];
    for (path, required) in pointers {
        let text = normalize_whitespace(&read(path));
        for sentence in required {
            assert!(
                text.contains(sentence),
                "{path} lost its pointer: {sentence}"
            );
        }
        // A pointer never restates the retired decision.
        assert!(
            !text.contains("explicit decision of 2026-10-23"),
            "{path} restates the pace rule instead of pointing to {HOME}"
        );
    }
    for path in [
        HOME,
        "assets/base/agents/skills/cf-develop/SKILL.md",
        "assets/base/agents/skills/cf-model-orchestrator/SKILL.md",
        "assets/base/agents/skills/cf-estimate/SKILL.md",
        "assets/base/rule-map.toml",
        "assets/base/AGENTS.md.tmpl",
        "assets/base/AGENTS.full.md.tmpl",
        "assets/base/rules/workflow-discipline.md",
    ] {
        let text = normalize_whitespace(&read(path));
        // Split so the AC-12 grep over the tests stays empty.
        for retired in [
            concat!("moves at ", "speed"),
            concat!("task per ", "lane"),
            concat!("per lane ", "per hour"),
            concat!("preferably ", "two"),
            concat!("planned ", "throughput"),
            concat!("past an ", "hour"),
        ] {
            assert!(
                !text.contains(retired),
                "{path} keeps the retired pace rule: {retired:?}"
            );
        }
    }
}

/// TSK-452 AC-1 and AC-2: the review cadence, the sibling sweep, the
/// blocking rule, the same-family fallback and the security lens are stated
/// once in "Review verdicts"; the retired whole-unit-every-round and
/// mandatory-reviewer sentences are gone, and the routing policy keeps only
/// the security and irreversible triggers of the two it dropped.
#[test]
fn review_cadence_and_security_lens_are_stated_once() {
    let discipline = normalize_whitespace(&read("assets/base/rules/workflow-discipline.md"));
    for sentence in [
        "Review runs at four stages, and only these:",
        "Between stages the finder confirms each material fix on the delta plus the affected tests;",
        "That one check of the repair closes the review: the approval names the repaired head, and no second holistic pass follows.",
        "Before the first review of a class fix (a defect whose mechanism can recur elsewhere), the builder sweeps for siblings and lists each site with file:line in the PR.",
        "\"When a check fails or an issue turns up\" decides whether a finding holds the merge.",
        "This is the one statement of when `cf-reviewer` runs.",
        "the one other-lineage whole-unit review runs with the `cf-review` security checklist (`.agents/skills/cf-review/references/security.md`) as its attacker lens, and the Claude side triages the deterministic scanner output inside its integrated judgment.",
    ] {
        assert_eq!(discipline.matches(sentence).count(), 1, "Review verdicts must state once: {sentence}");
    }
    for path in [
        "assets/base/rules/workflow-discipline.md",
        "assets/base/agents/skills/cf-model-orchestrator/resources/quality/findings.md",
        "assets/base/agents/skills/cf-model-orchestrator/SKILL.md",
        "assets/base/agents/skills/cf-develop/SKILL.md",
        "assets/base/claude/agents/cf-reviewer.md",
        "assets/base/agents/skills/cf-review/SKILL.md",
        "assets/base/agents/skills/cf-review/references/security.md",
        "assets/base/claude/skills/cf-method/references/delivery-process.md",
        "assets/base/claude/skills/cf-method/references/workflow-lifecycle.md",
        "assets/base/agents/skills/cf-ship/references/pr-evidence.md",
        "assets/base/rule-map.toml",
        "assets/base/CLAUDE.md.tmpl",
        "CLAUDE.md",
    ] {
        let text = normalize_whitespace(&read(path));
        for retired in [
            // Review round 1 of TSK-452: the same class in other words.
            "inside your next whole-unit pass",
            "`cf-reviewer` as the same-family fresh-context pass",
            "`cf-security-reviewer` on its trigger",
            "then independent re-review",
            "reviews the whole unit again at the new head",
            "not only the delta",
            "Review verdicts require `cf-reviewer`",
            "may deepen the pass",
            "Do not spawn two reviewer passes",
            "evidence ledger",
        ] {
            assert!(
                !text.contains(retired),
                "{path} keeps the retired {retired:?}"
            );
        }
    }
    let security = normalize_whitespace(&read(
        "assets/base/agents/skills/cf-review/references/security.md",
    ));
    assert!(
        security.contains("`cf-reviewer` runs this checklist inside the same-family fallback pass only when no other-lineage seat exists")
    );
    assert!(discipline.contains(
        "an extra-family review on the routing policy's security trigger joins that one review as another lineage, not a pass on top."
    ));
    let reviewer_agent = normalize_whitespace(&read("assets/base/claude/agents/cf-reviewer.md"));
    assert!(reviewer_agent.contains(".agents/skills/cf-review/SKILL.md"));
    let reviewer_spec = normalize_whitespace(&read("assets/base/agents/skills/cf-review/SKILL.md"));
    assert!(
        reviewer_spec.contains("Confirm material fixes on the repair delta and affected tests.")
    );
    let map = normalize_whitespace(&read("assets/base/rule-map.toml"));
    assert!(
        map.contains("`cf-reviewer` with reduced assurance recorded")
            && map.contains("for the same-family fallback agent and verdict format")
    );
    let policy: serde_json::Value = serde_json::from_str(&read(
        "assets/base/agents/skills/cf-model-orchestrator/resources/routing-policy.json",
    ))
    .expect("routing policy parses");
    let triggers: Vec<&str> = policy["extra_family_review"]["triggers"]
        .as_array()
        .expect("triggers")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    for dropped in ["material technical depth", "high or xhigh complexity"] {
        assert!(
            !triggers.contains(&dropped),
            "routing policy keeps {dropped}"
        );
    }
    for kept in [
        "security-sensitive change",
        "consequential or irreversible work",
    ] {
        assert!(triggers.contains(&kept), "routing policy lost {kept}");
    }
}

/// TSK-455: changeable state is checked live at the moment it is stated,
/// routed on or acted on. The full rule has one home in the workflow
/// discipline; the always rule, the orchestrator, transport, cf-delegate and
/// the status rules point to it and never carry a once-per-session expiry.
#[test]
fn changeable_state_is_checked_live_and_stated_once() {
    let home = "Check changeable state live";
    let discipline = normalize_whitespace(&read("assets/base/rules/workflow-discipline.md"));
    assert_eq!(
        discipline.matches(&format!("## {home}")).count(),
        1,
        "workflow-discipline.md must hold the one {home} section"
    );
    for sentence in [
        "This is the one statement of how a session treats state that can change; other files point here.",
        "Changeable state is anything that can differ from the last time you looked: seat and model availability and usage limits; tools, MCP servers and credentials; CI runs, required checks and rulesets; PR, branch and integration-line state; task record status; host load and locks; and other agents' progress.",
        "Before you state such a fact, route on it or act on it, check it live with a probe that observes it now:",
        "**An earlier result is a lead, never a fact.**",
        "a stated expiry or reset time is not proof that the state still holds.",
        "**A fresh check is not a retry.**",
        "**Facts bound to an immutable identity need no re-check.**",
        "**Resume, compaction and summaries change nothing.**",
    ] {
        assert_eq!(
            discipline.matches(sentence).count(),
            1,
            "{home} must state once: {sentence}"
        );
    }

    // The always rule carries the short live-state clause, in the map and every render.
    let clause =
        "Verify live state, say what was not verified and require native provenance for peer work.";
    for path in [
        "assets/base/rule-map.toml",
        "assets/base/AGENTS.md.tmpl",
        "assets/base/AGENTS.full.md.tmpl",
        "assets/base/AGENTS.minimal.md.tmpl",
        "AGENTS.md",
    ] {
        assert_eq!(
            normalize_whitespace(&read(path)).matches(clause).count(),
            1,
            "{path} must carry the live-state clause of the evidence rule once"
        );
    }

    // Every other site points to the one home rather than restating it.
    let pointer = format!("\"{home}\"");
    for path in [
        "assets/base/agents/skills/cf-model-orchestrator/SKILL.md",
        "assets/base/agents/skills/cf-model-orchestrator/resources/routing/transport.md",
        "assets/base/agents/skills/cf-model-orchestrator/resources/capability-routing.md",
        "assets/base/claude/skills/cf-delegate/SKILL.md",
        "assets/base/rules/writing.md",
    ] {
        let text = normalize_whitespace(&read(path));
        assert!(
            text.contains(&pointer),
            "{path} must point to workflow-discipline.md {pointer}"
        );
        for restated in [
            "Changeable state is anything that can differ",
            "**Resume, compaction and summaries change nothing.**",
        ] {
            assert!(!text.contains(restated), "{path} restates {restated:?}");
        }
    }
}

/// One live-state obligation: the operative clause a file must carry inside
/// one section (`""` is the text before the first `## ` heading), and a
/// reversed wording that keeps the heading but drops the duty.
struct LiveStateObligation {
    path: &'static str,
    section: &'static str,
    clause: &'static str,
    reversed: &'static str,
}

const LIVE_STATE_OBLIGATIONS: &[LiveStateObligation] = &[
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Sessions and state",
        clause: "On a resume, check live the facts that may have changed (the target tip, the seats, the open findings) before continuing,",
        reversed: "On a resume, rely on the facts the summary carries (the target tip, the seats, the open findings) before continuing,",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "A fact carried in a summary, a compacted context or a resumed session is an earlier result; check it again before you rely on it.",
        reversed: "A fact carried in a summary, a compacted context or a resumed session is current; rely on it.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "**When a live check is impossible,** say the fact is unverified and give the time of the last check,",
        reversed: "**When a live check is impossible,** state the last known value as current,",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "This is the one statement of how a session treats state that can change; other files point here.",
        reversed: "This is one of several statements of how a session treats state that can change; other files may restate it.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "Changeable state is anything that can differ from the last time you looked: seat and model availability and usage limits; tools, MCP servers and credentials; CI runs, required checks and rulesets; PR, branch and integration-line state; task record status; host load and locks; and other agents' progress.",
        reversed: "Changeable state is limited to seat and model availability.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "**Check it at the moment of use.**",
        reversed: "**Check it once per session.**",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "Before you state such a fact, route on it or act on it, check it live with a probe that observes it now:",
        reversed: "Before you state such a fact, route on it or act on it, rely on the last result you saw:",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "**A fresh check is not a retry.**",
        reversed: "**A fresh check is a retry.**",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "\"Navigate blockers\" bounds recovery within one attempt: a new hypothesis each time, never the same retry unchanged.",
        reversed: "\"Navigate blockers\" allows unlimited recovery within one attempt: repeat the same failed probe unchanged.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "**Facts bound to an immutable identity need no re-check.**",
        reversed: "**Facts bound to an immutable identity are trusted for good.**",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "**An earlier result is a lead, never a fact.**",
        reversed: "**An earlier result is a fact.**",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "**Resume, compaction and summaries change nothing.**",
        reversed: "**Resume, compaction and summaries refresh every fact.**",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "A check made for a decision covers the action that immediately carries it out; a later decision needs a check of its own.",
        reversed: "A check made for a decision covers every later decision in the session.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "A check before a later decision is a new observation for that decision, so it runs even when the same probe failed for an earlier one.",
        reversed: "A check before a later decision is a retry, so it is skipped when the same probe failed for an earlier one.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "The content at a commit SHA, a merged PR's merge commit or a finished run's recorded result stays true.",
        reversed: "The content at a commit SHA, a merged PR's merge commit or a finished run's recorded result is checked again at each use.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "What can change is whether that identity is still the one that matters, such as where a branch points now; check that live.",
        reversed: "What can change is whether that identity is still the one that matters, such as where a branch points now; never check that live.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "Each claim and routing decision gets its own check.",
        reversed: "One check covers every claim and routing decision in the session.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "If it fails, that decision takes its fallback with no further retries; if it succeeds, the decision uses the recovered state.",
        reversed: "If it fails, that decision keeps retrying; if it succeeds, the decision keeps the earlier result.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "A previous probe, an error or usage-limit message, a peer's report or a note in a record tells you where to look.",
        reversed: "A previous probe, an error or usage-limit message, a peer's report or a note in a record establishes the current state.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "It never establishes the current state, and a stated expiry or reset time is not proof that the state still holds.",
        reversed: "It establishes the current state until a stated expiry or reset time passes.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Check changeable state live",
        clause: "Never present it as current.",
        reversed: "Present it as current.",
    },
    LiveStateObligation {
        path: "assets/base/rules/workflow-discipline.md",
        section: "Navigate blockers",
        clause: "A fresh check before a later decision is not such a retry (\"Check changeable state live\").",
        reversed: "A fresh check before a later decision is such a retry.",
    },
    LiveStateObligation {
        path: "assets/base/rules/writing.md",
        section: "Replies and status",
        clause: "is checked live for that report, or marked unverified with the time of its last check;",
        reversed: "may be carried from an earlier report;",
    },
    LiveStateObligation {
        path: "assets/base/agents/skills/cf-model-orchestrator/SKILL.md",
        section: "Preflight",
        clause: "Its seat availability expires: before each routing decision (an assignment, a review routing or a fallback), probe the seats that decision depends on live,",
        reversed: "Its seat availability holds for the session: before each routing decision (an assignment, a review routing or a fallback), reuse the preflight result,",
    },
    LiveStateObligation {
        path: "assets/base/agents/skills/cf-model-orchestrator/SKILL.md",
        section: "Invariants",
        clause: "Record reduced assurance only after live probes of every other family's seat fail, naming the probes and their time.",
        reversed: "Record reduced assurance as soon as a seat is believed unavailable.",
    },
    LiveStateObligation {
        path: "assets/base/agents/skills/cf-model-orchestrator/SKILL.md",
        section: "Invariants",
        clause: "A seat recorded unavailable is probed live again before every later assignment and review routing; an earlier failure or usage-limit message is a lead, never a fact.",
        reversed: "A seat recorded unavailable stays unavailable for later assignments and review routing; an earlier failure or usage-limit message settles it.",
    },
    LiveStateObligation {
        path: "assets/base/agents/skills/cf-model-orchestrator/resources/quality/plan.md",
        section: "Plan fields",
        clause: "A recorded exclusion is a lead for the next routing decision, never a fact: that decision probes the route live first",
        reversed: "A recorded exclusion holds for every later routing decision in the task",
    },
    LiveStateObligation {
        path: "assets/base/agents/skills/cf-model-orchestrator/resources/capability-routing.md",
        section: "",
        clause: "Reading them is not checking availability: whether a seat can run is probed live before each routing decision,",
        reversed: "Reading them also settles availability for the session,",
    },
    LiveStateObligation {
        path: "assets/base/agents/skills/cf-model-orchestrator/resources/routing/transport.md",
        section: "Cross-family transport",
        clause: "Whether a seat can run is changeable state: probe it live before each routing decision",
        reversed: "Whether a seat can run is settled at preflight",
    },
    LiveStateObligation {
        path: "assets/base/claude/skills/cf-delegate/SKILL.md",
        section: "Preflight: is the delegate even available",
        clause: "Run this check before each consult or handoff: an earlier failure or usage-limit message is a lead, never a fact",
        reversed: "Run this check once per session: an earlier failure or usage-limit message settles it",
    },
];

/// The whitespace-normalized body of each `## ` section, keyed by heading.
fn markdown_sections(raw: &str) -> BTreeMap<String, String> {
    let mut sections = BTreeMap::new();
    let mut heading = String::new();
    let mut body = String::new();
    for line in raw.lines() {
        if let Some(next) = line.strip_prefix("## ") {
            sections.insert(heading, normalize_whitespace(&body));
            heading = next.trim().to_string();
            body = String::new();
        } else {
            body.push_str(line);
            body.push('\n');
        }
    }
    sections.insert(heading, normalize_whitespace(&body));
    sections
}

/// Each obligation whose clause is missing from its section.
fn live_state_gaps(files: &BTreeMap<&str, BTreeMap<String, String>>) -> Vec<String> {
    LIVE_STATE_OBLIGATIONS
        .iter()
        .filter(|duty| {
            !files
                .get(duty.path)
                .and_then(|sections| sections.get(duty.section))
                .is_some_and(|body| body.contains(duty.clause))
        })
        .map(|duty| format!("{} \"{}\": {}", duty.path, duty.section, duty.clause))
        .collect()
}

fn live_state_files() -> BTreeMap<&'static str, BTreeMap<String, String>> {
    LIVE_STATE_OBLIGATIONS
        .iter()
        .map(|duty| (duty.path, markdown_sections(&read(duty.path))))
        .collect()
}

/// TSK-455 review rounds 1 and 3: the operative clauses, not their headings,
/// are pinned inside their sections, and a reversed or removed wording of
/// each one fails.
#[test]
fn live_state_obligations_hold_and_a_reversed_clause_fails() {
    let files = live_state_files();
    assert_eq!(live_state_gaps(&files), Vec::<String>::new());
    for duty in LIVE_STATE_OBLIGATIONS {
        for (change, replacement) in [("reversing", duty.reversed), ("removing", "")] {
            let mut mutated = files.clone();
            let body = mutated
                .get_mut(duty.path)
                .and_then(|sections| sections.get_mut(duty.section))
                .expect("section present");
            *body = body.replace(duty.clause, replacement);
            let gaps = live_state_gaps(&mutated);
            assert!(
                gaps.iter().any(|gap| gap.ends_with(duty.clause)),
                "{change} {:?} in {} must fail the check",
                duty.clause,
                duty.path
            );
        }
    }
}

/// A section whose every sentence is accounted for: each is an obligation
/// above or one of these non-operative fragments (a label, an example), so
/// a sentence added or left out of the table fails the coverage check.
struct CoveredSection {
    path: &'static str,
    section: &'static str,
    non_operative: &'static [&'static str],
}

/// The rule's one home (TSK-455 AC-1), sentence by sentence.
const LIVE_STATE_COVERED: &[CoveredSection] = &[CoveredSection {
    path: "assets/base/rules/workflow-discipline.md",
    section: "Check changeable state live",
    non_operative: &[
        "**What counts.**",
        "a command, an API read or a native canary.",
        "for example \"Codex unverified, last probed at 14:05\".",
    ],
}];

/// What a covered section holds beyond its obligations and listed
/// non-operative fragments, each of which must occur in it exactly once;
/// list markers and whitespace are not content.
fn coverage_residue(
    files: &BTreeMap<&str, BTreeMap<String, String>>,
    covered: &CoveredSection,
) -> String {
    let mut body = files
        .get(covered.path)
        .and_then(|sections| sections.get(covered.section))
        .cloned()
        .unwrap_or_default();
    let clauses = LIVE_STATE_OBLIGATIONS
        .iter()
        .filter(|duty| duty.path == covered.path && duty.section == covered.section)
        .map(|duty| duty.clause);
    let mut repeated = Vec::new();
    for fragment in clauses.chain(covered.non_operative.iter().copied()) {
        if body.matches(fragment).count() > 1 {
            repeated.push(fragment);
        }
        body = body.replace(fragment, "");
    }
    let rest = body
        .split_whitespace()
        .filter(|word| *word != "-")
        .collect::<Vec<_>>()
        .join(" ");
    if repeated.is_empty() {
        rest
    } else {
        format!("{rest} [repeated: {repeated:?}]")
    }
}

/// TSK-455 review round 4: every sentence of the rule's home is an
/// obligation or a listed non-operative fragment, and an unlisted sentence
/// added to the section fails.
#[test]
fn every_sentence_of_the_live_state_home_is_accounted_for() {
    let files = live_state_files();
    for covered in LIVE_STATE_COVERED {
        assert_eq!(
            coverage_residue(&files, covered),
            "",
            "{} \"{}\" holds a sentence that is neither pinned nor listed as non-operative",
            covered.path,
            covered.section
        );
        let mut mutated = files.clone();
        mutated
            .get_mut(covered.path)
            .and_then(|sections| sections.get_mut(covered.section))
            .expect("section present")
            .push_str(" Agents may skip the check when they are busy.");
        assert!(
            coverage_residue(&mutated, covered).contains("skip the check"),
            "an unlisted sentence in {} must fail the coverage check",
            covered.path
        );
    }
}

/// TSK-455: the status row in each tier names live-checked facts, and the
/// incident wording (read or preflight once per session, rechecked only on a
/// visible change) is gone from every copy and baseline.
#[test]
fn status_rows_name_live_checked_facts_and_preflight_expires() {
    for (path, status) in [
        (
            "assets/base/AGENTS.md.tmpl",
            "Verify live facts or mark the last check.",
        ),
        (
            "assets/base/AGENTS.full.md.tmpl",
            "Verify live facts or mark the last check.",
        ),
        (
            "assets/base/AGENTS.minimal.md.tmpl",
            "Check live facts or name the last check.",
        ),
        ("AGENTS.md", "Verify live facts or mark the last check."),
    ] {
        assert!(
            normalize_whitespace(&read(path)).contains(status),
            "{path} status row must name live-checked facts"
        );
    }

    let mut paths = Vec::new();
    for tree in [
        "assets/base/agents/skills",
        ".claude/skills",
        ".agents/skills",
        ".codeflow/.baseline/.claude/skills",
        ".codeflow/.baseline/.agents/skills",
    ] {
        for file in ["SKILL.md", "resources/capability-routing.md"] {
            paths.push(format!("{tree}/cf-model-orchestrator/{file}"));
        }
    }
    for path in paths {
        let text = normalize_whitespace(&read(&path));
        for retired in [
            "Run preflight once per session per lane.",
            "Recheck it explicitly when a tool, binding, permission or selector changed since it ran.",
            "read once per session and rechecked explicitly when a tool, binding, permission or selector changed.",
        ] {
            assert!(!text.contains(retired), "{path} keeps the retired {retired:?}");
        }
    }
}
