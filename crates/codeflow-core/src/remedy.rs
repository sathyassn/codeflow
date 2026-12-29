//! The step that clears a warning or a note (SPC-013 R-80, TSK-147).
//!
//! Every warning and note `CodeFlow` prints names an existing command, or an
//! edit to a named file, that clears it. A message carries a [`Remedy`],
//! and a [`Remedy`] is only made from an entry of the [`CATALOG`], whose
//! step the inventory test checks: a `codeflow` command must exist in
//! `codeflow --help`, a `git` command in `git help -a`, and an edit must
//! name a file path.

use std::fmt;
use std::ops::Deref;

/// What a remedy asks the reader to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Run a `codeflow` command, written from `codeflow` to its last
    /// subcommand, such as `codeflow task status`.
    Codeflow(&'static str),
    /// Run a `git` command, written `git <subcommand>`.
    Git(&'static str),
    /// Edit a named file, as a path from the project root. `{path}` stands
    /// for the file the message itself names.
    Edit(&'static str),
    /// An action that is no command and names no fixed file. In a doctor
    /// note about a state doctor cannot read it is the confirmation by
    /// hand, and its text says doctor cannot verify it (TSK-147 AC-1). The
    /// other entries name a tool of the harness ([`SOURCE_FILE_EDIT`], where
    /// the refused program alone knew the file, and [`TEXT_FILE_WRITE`],
    /// where the refused line names it) or the refused line's own commands
    /// ([`COPY_THEN_RUN`]).
    Manual(&'static str),
}

impl Step {
    /// The words the remedy text must contain to name this step.
    #[must_use]
    pub fn named(&self) -> &'static str {
        match self {
            Self::Codeflow(command) | Self::Git(command) => command,
            Self::Edit(path) => path,
            Self::Manual(step) => step,
        }
    }
}

/// One catalogued way to clear a finding.
#[derive(Debug)]
pub struct Clearing {
    /// The catalogue name, for the inventory.
    pub name: &'static str,
    /// The step the text names.
    pub step: Step,
    /// The remedy text; `{key}` placeholders are filled by [`Clearing::with`].
    pub text: &'static str,
}

impl Clearing {
    /// The remedy, for a text without placeholders.
    #[must_use]
    pub fn remedy(&'static self) -> Remedy {
        debug_assert!(
            !self.text.contains('{'),
            "{} needs its placeholders",
            self.name
        );
        Remedy(self.text.to_string())
    }

    /// The remedy with each `{key}` replaced by its value, in one pass over
    /// the catalogued text. Only that text is read as template syntax: a
    /// value is copied as it is, so a brace in a path neither fills nor
    /// trips a placeholder check, and no check message quotes a value
    /// (TSK-1029).
    #[must_use]
    pub fn with(&'static self, fills: &[(&str, &str)]) -> Remedy {
        let mut text = String::with_capacity(self.text.len());
        for piece in self.pieces() {
            match piece {
                Piece::Fixed(fixed) => text.push_str(fixed),
                Piece::Key(key) => {
                    let fill = fills.iter().find(|(name, _)| *name == key);
                    debug_assert!(fill.is_some(), "{} has no fill for {{{key}}}", self.name);
                    if let Some((_, value)) = fill {
                        text.push_str(value);
                    } else {
                        text.push('{');
                        text.push_str(key);
                        text.push('}');
                    }
                }
            }
        }
        Remedy(text)
    }

    /// The remedy with each `{path}` filled by `path`, as [`Shown`] text,
    /// for a warning inside the display boundary of `codeflow update`
    /// (TSK-1029). Only the catalogued text is read as template syntax.
    ///
    /// [`Shown`]: crate::scaffold::Shown
    #[must_use]
    pub fn shown_for(&'static self, path: &std::path::Path) -> crate::scaffold::Shown {
        use crate::scaffold::Shown;
        let mut text = Shown::default();
        for piece in self.pieces() {
            match piece {
                Piece::Fixed(fixed) => text.push(&Shown::fixed(fixed)),
                Piece::Key(key) => {
                    debug_assert!(key == "path", "{} has a {{{key}}} to fill", self.name);
                    text.push(&Shown::path(path));
                }
            }
        }
        text
    }

    /// The catalogued text split into fixed runs and `{key}` placeholders.
    /// Every `{` in a catalogue entry opens a placeholder
    /// (`every_catalogue_brace_opens_a_named_placeholder` checks).
    fn pieces(&'static self) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut rest = self.text;
        while let Some(open) = rest.find('{') {
            let Some(close) = rest[open..].find('}') else {
                break;
            };
            pieces.push(Piece::Fixed(&rest[..open]));
            pieces.push(Piece::Key(&rest[open + 1..open + close]));
            rest = &rest[open + close + 1..];
        }
        pieces.push(Piece::Fixed(rest));
        pieces
    }
}

/// A run of a catalogued remedy text: fixed text, or a placeholder's key.
enum Piece {
    Fixed(&'static str),
    Key(&'static str),
}

/// A warning or note in the form [`Finding::line`] writes, built from
/// [`Shown`] text: what was found, then the catalogued step that clears it
/// (TSK-1029).
///
/// [`Shown`]: crate::scaffold::Shown
#[must_use]
pub fn shown_line(
    plane: &'static str,
    kind: &'static str,
    text: &crate::scaffold::Shown,
    remedy: &crate::scaffold::Shown,
) -> crate::scaffold::Shown {
    use crate::scaffold::Shown;
    crate::shown!(
        "{}: {}: {}\n  clear it: {}",
        Shown::fixed(plane),
        Shown::fixed(kind),
        text,
        remedy
    )
}

/// A rendered remedy, made only from a [`Clearing`], or from the sanctioned
/// path of an always-blocking rule, which never prints as a warning.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Remedy(String);

impl Remedy {
    /// The sanctioned path of an always-blocking rule (R-80).
    pub(crate) fn sanctioned(text: &str) -> Self {
        Self(text.to_string())
    }

    /// This remedy and then `other`, for one finding whose parts clear in
    /// different ways; each part keeps its own catalogued step.
    #[must_use]
    pub fn and(self, other: &Remedy) -> Self {
        Self(format!("{}. Also, {}", self.0, other.0))
    }
}

impl serde::Serialize for Remedy {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl Deref for Remedy {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Remedy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A warning or note outside a policy violation, with the step that
/// clears it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// What was found.
    pub text: String,
    /// The step that clears it.
    pub remedy: Remedy,
}

impl Finding {
    /// Order findings by what they say, reading an id in the text by its
    /// number (`TSK-999` before `TSK-1000`), then by remedy.
    #[must_use]
    pub fn by_text(&self, other: &Self) -> std::cmp::Ordering {
        crate::ids::compare_ids(&self.text, &other.text)
            .then_with(|| self.remedy.cmp(&other.remedy))
    }

    /// A finding and its remedy.
    #[must_use]
    pub fn new(text: impl Into<String>, remedy: Remedy) -> Self {
        Self {
            text: text.into(),
            remedy,
        }
    }

    /// The same finding, its text prefixed with `prefix: `.
    #[must_use]
    pub fn prefixed(self, prefix: &str) -> Self {
        Self {
            text: format!("{prefix}: {}", self.text),
            remedy: self.remedy,
        }
    }

    /// The finding as printed by `plane` at `kind` (`warning`, `note` or
    /// `notice`), with the step that clears it on the next line.
    #[must_use]
    pub fn line(&self, plane: &str, kind: &str) -> String {
        // A finding's own text can span lines (a tool's error); they stay
        // indented under it, so the remedy line stays with its finding. It
        // can quote a name or content a remote supplied (TSK-388).
        format!(
            "{plane}: {kind}: {}\n  clear it: {}",
            crate::git::display_message(self.text.trim_end()),
            crate::git::display_message(&self.remedy)
        )
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The text can quote a name or content a remote supplied (TSK-388).
        write!(
            f,
            "{} (clear it: {})",
            crate::git::display_message(&self.text),
            crate::git::display_message(&self.remedy)
        )
    }
}

macro_rules! catalog {
    ($($(#[$doc:meta])* $name:ident = $step:expr, $text:expr;)*) => {
        $($(#[$doc])* pub static $name: Clearing = Clearing {
            name: stringify!($name),
            step: $step,
            text: $text,
        };)*
        /// Every catalogued clearing, for the inventory test.
        pub static CATALOG: &[&Clearing] = &[$(&$name),*];
    };
}

catalog! {
    /// Local changes or commits whose recovery has not been proved.
    DISCARD_LOCAL_WORK = Step::Git("git stash push"),
        "inspect `git status` and save tracked changes with `git stash push` or a commit; preview untracked removal with `git clean -nd`, keep or export unique files, and retain a branch or worktree until another live ref preserves its commits; restore a named file only when that is intended";

    /// A missing registered worktree requested by a relative spelling.
    ABSENT_WORKTREE = Step::Git("git worktree prune"),
        "run `git worktree prune` or `git worktree remove --force <absolute-path>` with the exact absolute registered path";

    // Records.

    /// A task whose written status disagrees with its branches.
    TASK_STATUS = Step::Codeflow("codeflow task status"),
        "run `codeflow task status {id} todo` (or the status it has reached), or push a branch `<prefix>/{id}-<slug>` that carries it";

    /// A planning epic with complete tasks.
    EPIC_STATUS = Step::Edit("{path}"),
        "set `status: in_progress` in {path}, or run `codeflow epic status {id} complete` once every task is done";
    /// A complete task whose acceptance cites a superseded spec.
    SUPERSEDED_CITATION = Step::Codeflow("codeflow task status"),
        "reopen it with `codeflow task status {id} todo --reason \"{spec} superseded\"`, recheck its acceptance against the successor, and complete it again";
    /// An approved spec that no task delivers.
    SPEC_NO_CONSUMER = Step::Codeflow("codeflow task new"),
        "plan a task that delivers it (`codeflow task new`, with {id} under `specs:`), or replace it with a new revision that lists `supersedes: [{id}]` and run `codeflow spec status {id} superseded --by <SPC-NNN>`";
    /// A spec whose written `implemented` disagrees with its consumers.
    SPEC_WRITTEN_IMPLEMENTED = Step::Edit("{path}"),
        "set `status: approved` in {path}; `implemented` is derived from the consumers and never written (R-32)";
    /// A clone without the work-records migration baseline.
    BASELINE_HISTORY = Step::Git("git fetch"),
        "fetch full history (`git fetch --unshallow`, or a CI checkout with fetch-depth 0) to enforce the rules in full";
    /// A record that still carries a second, historical id.
    DUAL_IDENTITY = Step::Edit("{path}"),
        "in {path}, set `id:` to the `format_id` value and delete the `format_id` line once nothing cites the old id; new records use one stable id";
    /// A standalone task delivered by several pull requests.
    STANDALONE_SPLIT = Step::Edit("{path}"),
        "give {path} an `epic_id`: work that takes several pull requests belongs to an epic (SPC-013 R-66)";
    /// An open task that names no deliverables (sathyassn/codeflow#40).
    TASK_DELIVERABLES = Step::Edit("{path}"),
        "in {path}, list each output and its home under `## Deliverables` as `- <output>: <path>`, or name the path the task changes in its Description; a home not known yet is marked provisional with what decides it";
    /// A new open record whose `## Estimate` plans by a day of its own (TSK-1837).
    RECORD_OWN_DATE = Step::Edit("{path}"),
        "in {path}, give the `## Estimate` as `- Remaining: <agent hours by scenario>` and `- Order: <task ids on the longest path>`, and move a day the user or an outside party set to `- Outside dates: <date>, set by <the user or the outside party>`";
    /// An open record with no filled Outcome section (TSK-435).
    RECORD_OUTCOME = Step::Edit("{path}"),
        "in {path}, add one line under `## Outcome`, between the Description (or Summary) and the Deliverables: after this merges, <who> can <do what>";
    /// A document's presentation needs attention.
    DOCS_PRESENTATION = Step::Edit("{path}"),
        "edit {path} to address the warning";
    /// An epic created after adoption that names no deliverables (TSK-435).
    EPIC_DELIVERABLES = Step::Edit("{path}"),
        "in {path}, list each output and its home under `## Deliverables` as `- <output>: <path>`; a home not known yet is marked provisional with what decides it";
    /// A documentation layer the project does not have.
    DOCS_LAYER_ABSENT = Step::Codeflow("codeflow update"),
        "run `codeflow update`, which restores {path} at this project's tier";
    /// References into an absent epics layer.
    DOCS_EPICS_UNCHECKED = Step::Codeflow("codeflow epic new"),
        "create each epic named with `codeflow epic new`, or remove the references to it";
    /// References into an absent specs layer.
    DOCS_SPECS_UNCHECKED = Step::Codeflow("codeflow spec new"),
        "create each spec named with `codeflow spec new --for <id>`, or remove the references to it";
    /// References into an absent decisions layer.
    DOCS_ADRS_UNCHECKED = Step::Codeflow("codeflow adr new"),
        "create each decision named with `codeflow adr new`, or remove the references to it";
    /// A written feedback index that no longer matches the items.
    FEEDBACK_INDEX_STALE = Step::Codeflow("codeflow feedback list"),
        "regenerate it with `codeflow feedback list --write`, or delete it: the index is optional";
    /// References into an absent capability registry.
    DOCS_CAPABILITIES_UNCHECKED = Step::Edit("docs/capabilities.md"),
        "add each capability named to docs/capabilities.md, or remove the references to it";
    /// A task branch whose planning is not anchored on the target.
    WORK_START_RECONCILE = Step::Codeflow("codeflow work start"),
        "reconcile the target branch, then run `codeflow work start {id}`";
    /// A review head missing its current target tip.
    WORK_TARGET_TIP = Step::Git("git merge"),
        "fetch the target remote, then run `git merge -- \"{tip}\"` on the task branch and rerun `codeflow ci` before review";
    /// A target tip `codeflow ci` cannot read, so containment is unverified.
    WORK_TARGET_UNVERIFIED = Step::Codeflow("codeflow ci"),
        "repair the target read, such as fetching its remote, and rerun `codeflow ci` until its tip is verified";
    /// A task blocked on the target (TSK-1036): its own pull request
    /// unblocks it once the Blocker is resolved.
    WORK_START_UNBLOCK = Step::Codeflow("codeflow task status"),
        "when the Blocker is resolved, unblock the task in this pull request: run `codeflow task status {id} todo`, which removes the Blocker, commit the record on this branch, then run `codeflow work start {id}`; while the Blocker holds, the task waits for its revisit event";
    /// A range that unblocks a task (TSK-1036): evidence, not a refusal.
    RECORD_UNBLOCKED = Step::Codeflow("codeflow ci"),
        "nothing to change: `codeflow ci` shows the Blocker the range removes, and a human reviewer confirms it is resolved";
    /// A task whose dependency is not met in its base. The record is
    /// already on the target, so committing it again changes nothing; the
    /// edge is met, stacked on, or removed or narrowed by a change to the
    /// record alone, which lands before the work.
    WORK_START_DEPENDENCY = Step::Codeflow("codeflow work start"),
        "once the dependency is complete on '{target}', merge '{target}' into this branch, or stack on its reviewed head with `--on TSK-NNN@SHA`; to remove or narrow the edge instead, land a pull request that changes only {id}'s record (a standalone task) or the epic's planning amendment, then merge '{target}'; then run `codeflow work start {id}`";
    /// A task that builds on a spec nobody has approved yet.
    WORK_START_DRAFT_SPEC = Step::Codeflow("codeflow spec status"),
        "when {spec} is settled, approve it with `codeflow spec status {spec} approved`; when this work does not build on it, or is what writes it, take {spec} out of `specs` in {lister} instead; bring either change to '{target}' in a planning pull request, merge '{target}' into this branch, then run `codeflow work start {id}`";
    /// A task that builds on a spec which is neither a draft nor in force.
    WORK_START_RETIRED_SPEC = Step::Codeflow("codeflow work start"),
        "in {lister}, list under `specs` the spec that replaces {spec}, or take {spec} out; bring that to '{target}' in a planning pull request, merge '{target}' into this branch, then run `codeflow work start {id}`";
    /// A task of an epic that is closed.
    WORK_START_CLOSED_EPIC = Step::Codeflow("codeflow work start"),
        "a closed epic takes no more work: in a planning pull request, give {id} the `epic_id` of an open epic; once that is on '{target}', merge '{target}' into this branch and run `codeflow work start {id}`";
    /// A task whose planning record has not reached the target.
    WORK_START_MERGE_PLANNING = Step::Codeflow("codeflow work start"),
        "merge the epic's planning change into '{target}', or for a standalone task commit its record on this branch, then run `codeflow work start {id}`";
    /// A task branch without a visible task record.
    TASK_RECORD_MISSING = Step::Codeflow("codeflow task new"),
        "create the record with `codeflow task new`: land an epic task in its batched planning amendment, or use `--standalone-reason` on the task branch";
    /// A workgraph that does not validate.
    WORKGRAPH_INVALID = Step::Codeflow("codeflow validate"),
        "repair the workgraph until `codeflow validate --docs` passes";
    /// A record added by hand, outside the id registry.
    ID_REGISTRY = Step::Codeflow("codeflow ids admit"),
        "issue ids with `codeflow task|epic|spec new`; a maintainer admits a hand-written record with `codeflow ids admit`";
    /// Records added in a checkout that has not fetched the id registry.
    ID_REGISTRY_UNFETCHED = Step::Git("git fetch"),
        "fetch the registry with its history (`git fetch origin codeflow/registry:refs/remotes/origin/codeflow/registry`), then rerun `codeflow ci`; a maintainer seeds a missing one once with `codeflow ids seed`";
    /// A record whose id the registry gives another record.
    ID_REGISTRY_RETARGET = Step::Codeflow("codeflow ids retarget"),
        "renumber this branch's record with `codeflow ids retarget <id>`, which moves it to a free number, then rerun `codeflow ci`";
    /// A record whose written uid the range changes.
    ID_REGISTRY_UID = Step::Git("git restore"),
        "restore the record's `uid` line as the target has it (`git restore --source <target> -- <path>` restores the whole record), since a uid is written once";
    /// An acceptance block bound to a commit other than the reviewed head.
    ACCEPTANCE_BINDING = Step::Codeflow("codeflow task status"),
        "review the pull request head, then record it: reopen the task (`codeflow task status <id> todo --reason \"review the head\"`) and complete it with the new review (`codeflow task status <id> complete --acceptance <file>`); a waiver names the planning amendment commit on the target; see cf-method/references/project-organization.md#acceptance-waivers-and-redactions for its field and format, or the record-only redaction route ({note})";
    /// A completion landed on its marked epic's line with no pull request
    /// whose block does not record a builder lineage and a reviewer of
    /// another lineage, or the reduced-assurance statement (ADR-0102,
    /// TSK-1433).
    LANDED_REVIEW = Step::Codeflow("codeflow task status"),
        "have a reviewer of another lineage than the one that built the task review its head, then record that review: reopen the task (`codeflow task status <id> todo --reason \"review by another lineage\"`) and complete it again (`codeflow task status <id> complete --acceptance <file>`) with `built_by: <lineage>` naming the one lineage that built it and the reviewer named before the first comma or semicolon of `review`, for example `review: Codex GPT-6.1 Sol at medium, whole unit at <sha>`; a reviewer of the same lineage needs `reduced_assurance` with one item for each other lineage, separated by `;`, each exactly `<lineage id> probed unavailable` and nothing more, for example `reduced_assurance: codex probed unavailable; grok probed unavailable`, written only after each other lineage was probed and found unavailable; the form is checked, its truth is not; then land the task on its line again";
    /// An epic line whose epic's `main_landing` marker the run cannot read
    /// at the default branch's commit, or reads with an unknown value
    /// (TSK-1433).
    LANDING_MARKER = Step::Codeflow("codeflow ci"),
        "set the epic record's `main_landing` on the default branch to `whole-epic` or `checkpoint-prs`, or remove it, through a pull request into the default branch that a human reviews and merges; make the default branch's tip readable here (fetch it); then rerun `codeflow ci`";
    /// A PR body whose Reviews row names another commit or verdict than the
    /// task's acceptance block, from which the row is derived (issue 121,
    /// TSK-451).
    REVIEW_ROW_BINDING = Step::Codeflow("codeflow ci"),
        "name the reviewed commit in a Reviews row as `whole unit at {sha}` with the full 40-character commit, for example `| reviewer | whole unit at {sha} | approved |`; the verdict cell is only `approved` or `approve`, so a shorter sha or any further words in that cell do not count; review that commit first when no review covered it; or leave the section out or point it at the task's acceptance block, from which `codeflow ci` derives the row (cf-ship pr-evidence.md, Reviews rows); then rerun `codeflow ci`";
    /// An epic's own acceptance block that does not bind to its review or
    /// whose waiver is no planning amendment the review saw (R-33, R-60).
    EPIC_ACCEPTANCE_BINDING = Step::Edit("{path}"),
        "correct the epic's own acceptance block and have the review cover it: the block names the reviewed commit, after which only the epic's status and Closeout change, and each waiver names a planning-only commit that amends that criterion and that the reviewed commit contains; for an epic still open, write the corrected block to a file and run `codeflow epic status <id> complete --acceptance <file>`; for an epic this change already completes, replace the fenced `yaml` acceptance block in the Closeout of {path} with the corrected one in this pull request and rerun `codeflow ci`, since a complete epic is never reopened ({note})";
    /// A completion bound to its reviewed commit: evidence, not a refusal.
    ACCEPTANCE_BOUND = Step::Codeflow("codeflow ci"),
        "nothing to change: the completion is bound to its reviewed commit, which `codeflow ci` proves for binding only; a human reviewer confirms that the review the block names covers that commit";
    /// Evidence an outside reviewer must consider before accepting a closeout.
    ACCEPTANCE_EVIDENCE_GAP = Step::Codeflow("codeflow ci"),
        "a human reviewer checks the reason in Closeout and confirms that the omitted evidence is acceptable; `codeflow ci` still refuses a waiver of a criterion marked `(must)`, and a journey criterion marked `(must)` needs `journey: verified`";
    /// What a planning amendment changes, per epic (ADR-0078): evidence,
    /// not a refusal.
    PLANNING_AMENDMENT = Step::Codeflow("codeflow ci"),
        "nothing to change: `codeflow ci` lists what the planning amendment changes; a human reviewer of the amendment confirms each change before it lands, and a line takes it by merging the target";
    /// An epic's `line_adoptions` entry naming a commit outside the line's
    /// range (SPC-013 R-52, TSK-248): evidence, not a refusal.
    LINE_ADOPTION_OUTSIDE_RANGE = Step::Codeflow("codeflow ci"),
        "nothing to change: the entry adopts nothing in this range, and `codeflow ci` still refuses any direct commit in it that no entry adopts; a human reviewer confirms the entry names a commit that landed earlier, and a planning pull request that removes it from `line_adoptions` in {epic} ends this note";
    /// An `integration/` head judged without a pull request body that fails
    /// the epic-line proof, so its completions bind at the range head with
    /// frozen criteria (TSK-433 AC-7).
    UNVERIFIED_LINE_FROZEN = Step::Codeflow("codeflow ci"),
        "land work on the line only by classified pull requests, and adopt each direct commit with a `line_adoptions` entry in its epic that a human reviewer approves in a planning pull request that lands on the line, so the line passes the epic-line proof; then rerun `codeflow ci`";
    /// A task's own criteria change in its PR: evidence, not a refusal.
    CRITERIA_DELTA = Step::Codeflow("codeflow task status"),
        "nothing to change: the task changes its own criteria in this range; a human reviewer confirms the change and that the task's review covers the new criteria before `codeflow task status` completes it";
    /// The criteria version a changed task record is judged against
    /// (TSK-306): evidence, not a refusal.
    CRITERIA_AUTHORITY = Step::Codeflow("codeflow ci"),
        "nothing to change: `codeflow ci` names the judged point and version whose criteria the record is compared with, and any point whose older version it set aside; a human reviewer confirms that version is the one the task keeps";
    /// A text correction of a completed standalone task's criteria
    /// (ADR-0080): evidence, not a refusal.
    CRITERIA_CORRECTION = Step::Codeflow("codeflow ci"),
        "nothing to change: `codeflow ci` proves only that the correction keeps every criterion and tag of the completed task; a human reviewer confirms that the substance of each changed criterion is unchanged, so the acceptance block still holds for it";
    /// A release-line legacy criteria change, landed before the release
    /// rule and covered by its line's cutoff (SPC-013 R-120).
    RELEASE_LEGACY_CHANGE = Step::Edit(".codeflow/project.toml"),
        "an operator confirms the change against the review recorded for its landing, which the release report names; the cutoff in `release_rule_baseline` in .codeflow/project.toml is the 2.x to 3.0 transition record and is never edited, so the notice ends when the release lands";
    /// A brought complete task without an acceptance block whose record
    /// last changed on its line at or before the line's records cutoff
    /// (SPC-013 R-120, TSK-140 AC-13).
    RELEASE_LEGACY_RECORD = Step::Edit(".codeflow/project.toml"),
        "an operator confirms the record against its landing, which the release report names; the cutoff in `release_records_baseline` in .codeflow/project.toml is the 2.x to 3.0 transition record and is never edited, and no acceptance block is written for a legacy record, so the notice ends when the release lands";
    /// A task without a journey criterion for an adopter-facing range.
    JOURNEY_CRITERION = Step::Edit("{path}"),
        "add a `(journey)` criterion to {path} in the task's PR, or the epic amendment, or serve the epic's journey criterion there with `(serves EPC-NNN AC-n)`";
    /// An older record that breaks a rule its baseline exempts.
    RECORD_BASELINE_EXEMPT = Step::Edit("{path}"),
        "an older record keeps its baseline exemption, so this only warns; fix it in {path}, since its next status change applies the rules in full";
    /// A work record with a presentation issue.
    RECORD_SHAPE = Step::Edit("{path}"),
        "edit {path} to include the details named in the warning";

    /// A range that introduces or edits the work-records baseline list.
    BASELINE_REVIEW = Step::Edit(".codeflow/project.toml"),
        "the reviewer approves each record listed; the notice ends once this change lands on its target, and removing an entry from `work_records_baseline` in .codeflow/project.toml applies the rules to that record now";
    /// A deprecated policy key.
    POLICY_DEPRECATED = Step::Codeflow("codeflow update"),
        "`codeflow update` removes it, or delete {key} from .codeflow/policy.json";

    /// A policy key with no enforcement reader.
    POLICY_UNSUPPORTED = Step::Edit(".codeflow/policy.json"),
        "the operator removes {key} from .codeflow/policy.json; `codeflow update` removes only an unchanged retired default and preserves edited values";

    // Protected branches and the sanctioned landing path.

    /// A pull request without a valid work class or planning path set.
    WORK_CLASSIFICATION = Step::Edit(".codeflow/policy.json"),
        "add exactly one Task: TSK-NNN, or Task: EPC-NNN for the epic's planning change, its integration line or a sync of the default branch into that line (clean two-parent merges of the default branch's commit only, see docs/delivery.md); where durable tracking is inactive, name the tracked unit; for an excluded planning path, carry it in a task pull request, or first declare a document index in git.document_indexes in .codeflow/policy.json on the target through a task pull request; product and watched paths stay excluded";

    /// Work that would land on a protected branch outside a pull request.
    PROTECTED_BRANCH = Step::Codeflow("codeflow integrate"),
        "land work via PR (gh pr create → merge on evidenced-green checks) or `codeflow integrate <branch> --into <target>`";
    /// Deleting a protected branch.
    PROTECTED_DELETE = Step::Edit(".codeflow/policy.json"),
        "protected branches are never deleted; if it is truly intended, first remove the entry from git.protected_branches in `.codeflow/policy.json`; session policy relaxations take effect only after the operator lands them on the default branch and fetches it, or commits them to HEAD where the repository has no remote or its remote advertises no refs";
    /// Rewriting protected history.
    PROTECTED_REWRITE = Step::Git("git revert"),
        "undo it with `git revert` instead, and rebase feature branches in their own worktree; protected history is append-only";
    /// A remote-tracking ref set by hand.
    REMOTE_TRACKING_REF = Step::Git("git fetch"),
        "let a real `git fetch` or `git pull` update refs/remotes; never set it by hand";
    /// A force push to an unprotected branch the project restricts.
    FORCE_PUSH = Step::Git("git pull"),
        "push without force after `git pull --rebase`; the project restricts force-pushes with git.force_push_unprotected in `.codeflow/policy.json`";
    /// A `gh pr merge` into a protected base.
    PR_MERGE_PROTECTED = Step::Edit(".codeflow/policy.json"),
        "PR merges into protected branches are performed by a human (GitHub UI / their own terminal) or explicitly sanctioned by git.pr_merge_to_protected in `.codeflow/policy.json`; session policy relaxations take effect only after the operator lands them on the default branch and fetches it, or commits them to HEAD where the repository has no remote or its remote advertises no refs";
    /// A branch name outside the prefixes.
    BRANCH_NAME = Step::Git("git branch"),
        "rename it with `git branch -m <prefix>/<kebab-name>`, with a sanctioned prefix: {prefixes}";
    /// A commit at the root checkout off its root branch (ADR-0074).
    ROOT_CHECKOUT_COMMIT = Step::Git("git switch"),
        "task work belongs in a linked worktree: put the root checkout back on its root branch with `git switch {root}`, then work and commit in a worktree (`git worktree add .worktrees/<slug> -b <branch>`, or `git worktree add .worktrees/<slug> <branch>` to continue an existing branch)";
    /// The hooks or their policy edited from a session.
    HOOK_INTEGRITY = Step::Codeflow("codeflow update"),
        "the enforcement hooks and their policy are not agent-editable: fix the cause a gate flags rather than disabling it; hooks and policy change through a human or `codeflow update` (ADR-0009)";
    /// An interpreter given an argument that names, or may name, an
    /// enforcement path (TSK-302).
    INTERPRETER_ARGUMENT = Step::Codeflow("codeflow update"),
        "an interpreter can write any file its arguments name, so the guard refuses one given an enforcement path, or a value it cannot read on a line that names one: to change an ordinary source file, use your file-edit tool; read an enforcement file with `cat`, `jq` or `grep`, or redirect it into the interpreter's stdin (`python3 tool.py < file`); give ordinary files as literal paths; hooks, policy and other enforcement files never change through the edit tool, only through a human or `codeflow update` (ADR-0009)";
    /// A program the guard cannot read, refused under
    /// `security.secret_reads`, or one that could reach Git's authority
    /// metadata: the way to make an ordinary edit without one. Printed
    /// before the finding's own way out (TSK-1621).
    SOURCE_FILE_EDIT = Step::Manual("use your file-edit tool"),
        "to change an ordinary source file, use your file-edit tool; hooks, policy and other enforcement files never change through the edit tool, only through a human or `codeflow update` (ADR-0009)";
    /// A call whose whole command only writes text to an ordinary file,
    /// refused for what the text says: the way to write that file. Printed
    /// before the finding's own way out, and only where the guard has shown
    /// that the command runs nothing and appends to nothing (TSK-1621).
    TEXT_FILE_WRITE = Step::Manual("use your Write or Edit tool"),
        "this command only writes text to a file, and the guard refused it for what the text says: use your Write or Edit tool for that file, one literal file per call, with the whole text readable in the call; you may do so after this refusal, and this permission covers no other refusal; the guard does not check the text or its later use, so check yourself that the text holds no secret and that nobody runs the file to reach what the guard refuses as a command; hooks, policy and other enforcement files never change this way, only through a human or `codeflow update` (ADR-0009)";
    /// A line that copies files and then runs something from the copy,
    /// refused by several rules that cannot read the copy yet: one way for
    /// all of them ([`crate::hooks::copied_run`], TSK-1621).
    COPY_THEN_RUN = Step::Manual("run the commands separately"),
        "this line copies files and then runs something from the copy, which the guard cannot read before the copy exists: run the commands separately; run the copy first, as its own call; only if it ended without an error and the file or folder the rest names is there, run the rest in a second call with literal paths; otherwise repair that first; you may do so after this refusal, and this permission covers no other refusal; the guard judges each call on its own, so where it refuses one of them, stop and report it; hooks, policy and other enforcement files never change this way, only through a human or `codeflow update` (ADR-0009)";
    /// An option value the guard does not read as a command: an editor's
    /// commands, a program Cargo runs, an option spelling the reader does
    /// not parse, a startup setting nested in another, or a carried command
    /// run in a directory the guard cannot establish (TSK-1490).
    OPTION_LANGUAGE = Step::Edit(".cargo/config.toml"),
        "the guard cannot judge that value as a command, so it refuses it: edit files with the harness's file tool instead of an editor's command options, set a program Cargo runs in the project's committed `.cargo/config.toml` instead of on the command line, write a program's option by its full documented name, give each startup setting in its own option instead of inside another, and give the directory a carried command runs in as a literal path";
    /// A recursive delete of a registered worktree or a directory holding one.
    WORKTREE_DELETE = Step::Git("git worktree remove"),
        "commit or save the worktree's work, then remove it with `git worktree remove <path>`, which refuses while it holds uncommitted changes; remove a directory that holds worktrees only after each of them is removed";
    /// A native file edit in another checkout of the same repository.
    OTHER_CHECKOUT_WRITE = Step::Git("git worktree list"),
        "a checkout is changed by the session that works in it: make a change in `{other}` from an interactive session started in that folder, and keep this session's edits under `{own}`; `git worktree list` names every checkout";
    /// A native file edit whose checkout cannot be read.
    OTHER_CHECKOUT_UNREAD = Step::Git("git worktree list"),
        "`git worktree list` names every checkout; repair the one that cannot be read with `git worktree repair <path>`, or drop the record of a folder that is gone with `git worktree prune`";
    /// A hook binary built from other hook or policy sources than the tree's.
    JUDGE_SOURCE_DRIFT = Step::Codeflow("codeflow doctor"),
        "rebuild the hook binary from the current hook and policy sources (`cargo build -p codeflow-cli`) and rerun; `codeflow doctor` reports the binary the hooks run; until then a human decides whether this judgment stands";

    // Commit messages, reworded with `git commit --amend`.

    /// A subject that is not `type(scope): description`.
    COMMIT_TYPE = Step::Git("git commit"),
        "reword it with `git commit --amend` as `type(scope): description`, with type one of: {types}";
    /// A subject over its length limits.
    COMMIT_LENGTH = Step::Git("git commit"),
        "reword it with `git commit --amend`: keep the description ≤ {description} chars and the whole subject line ≤ {subject} chars";
    /// No blank line after the subject.
    COMMIT_BLANK_LINE = Step::Git("git commit"),
        "reword it with `git commit --amend`: put one blank line between the subject and the body";
    /// A misspelt breaking-change marker.
    COMMIT_BREAKING_FOOTER = Step::Git("git commit"),
        "reword it with `git commit --amend`: signal a breaking change with `type!: description` or the exact footer `BREAKING CHANGE:` (uppercase)";
    /// A body outside the bullet form.
    COMMIT_BODY = Step::Git("git commit"),
        "reword it with `git commit --amend`: the body is `- ` bullets (max {bullets}, each ≤ {length} chars) and an optional `BREAKING CHANGE:` footer; blank lines are fine, prose paragraphs are not. Other trailers are allowed only when opted in via git.commit_footer_tokens";
    /// A required footer missing.
    COMMIT_REQUIRED_FOOTERS = Step::Git("git commit"),
        "reword it with `git commit --amend`: every commit must carry these footer trailers: {footers}";
    /// No ticket reference.
    COMMIT_TICKET = Step::Git("git commit"),
        "reword it with `git commit --amend` and add a ticket-reference footer trailer (key one of: {keys})";
    /// AI attribution in a commit message.
    COMMIT_AI_ATTRIBUTION = Step::Git("git commit"),
        "reword it with `git commit --amend` without it; project policy forbids AI attribution in commits and PR bodies (charter §6.4)";
    /// Emoji in a commit subject.
    COMMIT_EMOJI = Step::Git("git commit"),
        "reword it with `git commit --amend` without emoji in the subject (charter §6.4)";
    /// A policy character in a commit message.
    COMMIT_POLICY_CHARACTER = Step::Git("git commit"),
        "reword it with `git commit --amend`: use a comma, colon, semicolon, parentheses, or a full stop and a new sentence; a hyphen (-) inside a compound word; \"to\" in a range (ADR-0067)";
    /// A policy character on an added line of a file.
    FILE_POLICY_CHARACTER = Step::Edit("{path}"),
        "edit {path}: use a comma, colon, semicolon, parentheses, or a full stop and a new sentence; a hyphen (-) inside a compound word; \"to\" in a range (ADR-0067); existing lines are grandfathered, only this added line changes";

    /// An unresolved conflict marker on an added line of a file.
    CONFLICT_MARKER = Step::Edit("{path}"),
        "edit {path}: resolve the conflict and restage, or set conflict-marker-size for the path in .gitattributes to a length its markers do not have";

    /// A new changelog note outside the changelog standard (TSK-1773).
    CHANGELOG_NOTE = Step::Edit("{path}"),
        "edit {path}: {form}";

    /// A git without `check-attr --source`, which the conflict-marker row
    /// of `codeflow ci` needs.
    GIT_ATTR_SOURCE_UNSUPPORTED = Step::Codeflow("codeflow ci"),
        "install a Git release build of 2.40 or later, whose `git check-attr --source` the conflict-marker check needs, then rerun `codeflow ci`; fetching more history does not help";

    /// A commit on a declared contract surface.
    BREAKING_WATCH_PATH = Step::Codeflow("codeflow ci"),
        "if it is not breaking, state `Breaking: no` with a `Rationale` under Release impact in the pull request body, and `codeflow ci --pr-body-file <body.md>` reports nothing; if it is, mark the commit `type!:` with a `BREAKING CHANGE:` footer and the migration path";

    // Pull request bodies, checked by `codeflow ci`.

    /// A policy character in a PR body.
    PR_POLICY_CHARACTER = Step::Codeflow("codeflow ci"),
        "edit the pull request body: use a comma, colon, semicolon, parentheses, or a full stop and a new sentence; a hyphen (-) inside a compound word; \"to\" in a range (ADR-0067); `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// AI attribution in a PR body.
    PR_AI_ATTRIBUTION = Step::Codeflow("codeflow ci"),
        "remove the attribution from the pull request body (project policy forbids AI attribution in commits and PR bodies, charter §6.4); `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// Emoji in a PR body.
    PR_EMOJI = Step::Codeflow("codeflow ci"),
        "remove emoji from the pull request body (charter §6.4); `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// A pull request citing identifiers that only resolve in a local ledger.
    COORD_LEDGER_CITATION = Step::Codeflow("codeflow ci"),
        "name the task, pull request or commit; `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// A missing or empty PR body.
    PR_BODY_MISSING = Step::Codeflow("codeflow ci"),
        "write the pull request body from the PR template, then check it with `codeflow ci --pr-body-file <body.md>`";
    /// A required section heading twice.
    PR_SECTION_DUPLICATE = Step::Codeflow("codeflow ci"),
        "keep one authoritative section for each required heading in the pull request body; `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// A required section without content.
    PR_SECTION_EMPTY = Step::Codeflow("codeflow ci"),
        "fill the section in (HTML comments and bare '-' bullets do not count as content); `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// A required section missing.
    PR_SECTION_MISSING = Step::Codeflow("codeflow ci"),
        "add the section with real content (the shipped PR template carries the required structure); `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// A PR template placeholder left in the body.
    PR_TEMPLATE_REMNANT = Step::Codeflow("codeflow ci"),
        "replace the placeholder with real content, or delete the line; `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// A PR body over the presentation guidelines.
    PR_PRESENTATION = Step::Codeflow("codeflow ci"),
        "keep the body concise and link detailed evidence; retain necessary verification; `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// A PR body over the word limit.
    PR_BODY_LENGTH = Step::Codeflow("codeflow ci"),
        "rewrite the body to its final state (replace it, never append review rounds), link records instead of copying them, keep one results block at the head and one review row per reviewer; `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// A Summary that is not one prose lead, then a list or table.
    PR_SUMMARY_SHAPE = Step::Codeflow("codeflow ci"),
        "open the Summary with one short prose paragraph that anchors the reader, put the details after it as `-` bullets or a table, and end with at most one closing paragraph (`.codeflow/rules/writing.md` \"Summaries\"); `codeflow ci --pr-body-file <body.md>` checks the new text";
    /// A Release impact section that does not declare the release.
    PR_RELEASE_IMPACT = Step::Codeflow("codeflow ci"),
        "declare Impact, Breaking, Rationale and Migration under Release impact using the project's breaking level; `codeflow ci --pr-body-file <body.md>` checks the new text";

    // `codeflow ci` itself.

    /// A range whose base ref does not resolve.
    CI_BASE_UNRESOLVED = Step::Codeflow("codeflow ci"),
        "fetch the base branch (`git fetch`), or name the range: `codeflow ci --base <ref> --head <ref>`";
    /// A base git itself refuses to resolve, naming git's own cause.
    CI_BASE_REFUSED = Step::Codeflow("codeflow ci"),
        "fix the cause git names, such as a corrupt base object; then rerun `codeflow ci --base <ref> --head <ref>`";
    /// A named range base differs from the branch's declared acceptance target.
    CI_BASE_TARGET_DIFFER = Step::Codeflow("codeflow ci"),
        "name both choices explicitly: `codeflow ci --base <ref> --into <target>` uses the base for the range and the target for acceptance binding";
    /// A range git could not diff or list.
    CI_RANGE_UNREADABLE = Step::Git("git fetch"),
        "fetch the whole range (`git fetch --unshallow`, or a CI checkout with fetch-depth 0), then rerun `codeflow ci`";
    /// A run with no branch name to check.
    CI_BRANCH_UNRESOLVED = Step::Codeflow("codeflow ci"),
        "name the branch: `codeflow ci --branch <name>` (a detached checkout has none; CI platforms supply it)";
    /// A pull request whose body the platform did not supply.
    CI_BODY_UNSUPPLIED = Step::Codeflow("codeflow ci"),
        "give the body to the check: `codeflow ci --pr-body-file <body.md>`, or set CODEFLOW_PR_BODY in the pipeline";
    /// A change that lowers or removes a target security level.
    CI_SECURITY_LEVEL_LOWERED = Step::Edit(".codeflow/policy.json"),
        "restore git.{key} to {was} in .codeflow/policy.json; a change kept on purpose prints this note until it lands, so the operator reviews it as the target's own";
    /// A project setup hook change that runs with the gate's authority.
    CI_SETUP_HOOK_CHANGED = Step::Edit(".codeflow/ci-setup.sh"),
        "restore .codeflow/ci-setup.sh to its target state; a change kept on purpose prints this note until it lands, so the operator reviews it as they would the CI file";
    /// A change to a managed workflow or the release workflow (TSK-336).
    CI_WORKFLOW_CHANGED = Step::Edit("{path}"),
        "review {path} as a change to who judges pull requests, and restore it to its target state if that was not meant; the default branch's copy judges until this change lands there, and the operator lands it";
    /// A codeflow build whose embedded scaffold manifest does not load.
    SCAFFOLD_MANIFEST_BROKEN = Step::Codeflow("codeflow doctor"),
        "this codeflow build is damaged: install a release build, then `codeflow doctor` reports its managed files again";

    // Secrets.

    /// A name or path refused by the object-only path gate.
    PATH_POLICY = Step::Edit(".codeflow/policy.json"),
        "remove the refused path from the change, or land a narrow explained except_under/allow in the target's .codeflow/policy.json";
    /// A dotenv file staged.
    ENV_FILE_STAGED = Step::Edit(".gitignore"),
        "unstage it with `git restore --staged <file>` and keep env files out of git through `.gitignore`; commit a .env.example instead";
    /// A staged diff the scan could not read.
    SECRET_SCAN_INCOMPLETE = Step::Git("git commit"),
        "retry `git commit` once the staged diff can be scanned completely";
    /// A possible secret staged.
    SECRET_STAGED = Step::Git("git restore"),
        "remove the secret from the staged content, or unstage it with `git restore --staged <file>`; rotate it if it was ever committed";
    /// The gitleaks engine of the staged secret scan cannot run the pinned
    /// binary (TSK-412).
    SECRET_ENGINE_UNAVAILABLE = Step::Codeflow("codeflow doctor"),
        "download the pinned gitleaks release build ({archive}) over the network from https://github.com/gitleaks/gitleaks/releases, check it against that release's checksums file and put its gitleaks binary on PATH; `codeflow doctor --check secret-engine` then reports it pinned";

    // The push set.

    /// A `codeflow ci` run in the push set that found problems.
    PUSH_SET_CI = Step::Codeflow("codeflow ci"),
        "fix the findings above, then push again; `codeflow ci {args}` reruns this check on the range as pushed";
    /// A push set that could not start its checks.
    PUSH_SET_BY_HAND = Step::Codeflow("codeflow ci"),
        "run `codeflow ci` by hand";
    /// A new branch whose `codeflow ci` range has no base.
    PUSH_RANGE_UNRESOLVED = Step::Git("git fetch"),
        "fetch the destination's protected branches (`git fetch <remote>`) so the range has a base, then push again";
    /// A destination whose default-branch lookup could not be used.
    PUSH_DESTINATION_SILENT = Step::Git("git ls-remote"),
        "make `git ls-remote --symref <remote>` answer (network access, remote credentials), repair the remote's advertised default branch if needed, then rerun the command or push; when it answers but slowly, raise `git.remote_query_timeout_seconds` or `git.remote_query_attempts` on the default branch through a reviewed pull request";
    /// A push that rewrites the destination's branch.
    PUSH_REWRITE = Step::Git("git pull"),
        "push without the rewrite (`git pull --rebase` onto the destination's branch first), or let CI check the whole range";
    /// A push set over its time budget, slowest at a built-in check.
    PUSH_OVER_BUDGET_BUILTIN = Step::Edit(".codeflow/policy.json"),
        "run the slowest step alone to see what makes it slow, or set `git.test_gate_on_push` to off in .codeflow/policy.json to drop the push set";
    /// Pending id reservations not published by this push.
    IDS_PENDING_LOCAL = Step::Codeflow("codeflow ids sync"),
        "publish them to the authority with `codeflow ids sync`, or push to the authority remote";
    /// An id sync that could not run.
    IDS_SYNC_FAILED = Step::Codeflow("codeflow ids sync"),
        "rerun `codeflow ids sync` once the authority answers";
    /// A release preflight finding short of a broken tree.
    RELEASE_PREFLIGHT_NOTE = Step::Edit("changelog.d/"),
        "resolve what the note names (most often the pending entry, a fragment under `changelog.d/`), then rerun `python3 {script} preflight --branch {branch}`";
    /// A release preflight that could not run.
    RELEASE_PREFLIGHT_UNRUN = Step::Edit("scripts/release.py"),
        "make `python3 scripts/release.py preflight --branch {branch}` run (python3 on PATH, the script intact), then push again";
    /// A push that breaks the release tree.
    RELEASE_PREFLIGHT = Step::Edit("changelog.d/"),
        "fix the release state the preflight names above (the pending entry's fragment under `changelog.d/` or the release files it lists), then rerun `python3 {script} preflight --branch {branch}`";

    // Doctor.

    /// Git hooks that do not run the codeflow shims.
    DOCTOR_HOOKS_PATH = Step::Git("git config"),
        "run `git config core.hooksPath {hooks}` so git runs the codeflow shims in each worktree";
    /// A project without its codeflow configuration.
    DOCTOR_INIT = Step::Codeflow("codeflow init"),
        "run `codeflow init` in the project root";
    /// A project without the Outcome section's adoption marker (TSK-435).
    DOCTOR_OUTCOME_MARKER = Step::Codeflow("codeflow update"),
        "run `codeflow update`, which writes `outcome_present_uids` to .codeflow/project.toml once, listing the task and epic records present now; those only warn without an `## Outcome` section, and later ones must state it";
    /// A tool doctor looks for on PATH and does not find.
    DOCTOR_TOOL_MISSING = Step::Codeflow("codeflow doctor"),
        "install {tool} on PATH, then `codeflow doctor --check {check}` confirms it";
    /// Git hooks another hook manager owns, whose stages do not call the
    /// codeflow shims.
    DOCTOR_HOOK_MANAGER = Step::Edit("{path}"),
        "make each hook named in {path} executable, calling its codeflow shim on a live line (its pre-commit hook runs `.codeflow/git-hooks/pre-commit \"$@\"`, and so on for {hooks}); `codeflow doctor --check hooks` then stops warning; confirm both hooks run on a scratch branch: stage a fresh text file with the conflict marker size that holds for its path (default seven `<` and a space, or the path's `conflict-marker-size` attribute), then `git commit -m \"chore: check the hooks\"` must be refused under `git.conflict_markers` (which blocks by default unless lowered in `.codeflow/policy.json`, and is off only before the first commit of a new project), proving the pre-commit hook runs; unstage and delete that file with `git reset HEAD -- <file>` and remove it; then `git commit --allow-empty -m \"unknown: check the hooks\"` (a type outside `git.commit_types`) must show the `git.commit_format` warning (or a refusal where the project sets `git.commit_format` to `block`), proving the commit-msg hook runs; delete the scratch branch afterwards";
    /// Manager hooks that name every shim: reading cannot show they run it.
    DOCTOR_HOOK_WIRING_UNSEEN = Step::Git("git commit"),
        "confirm the hooks in {path} run the codeflow shims with real git events on a scratch branch: stage a fresh text file with the conflict marker size that holds for its path (default seven `<` and a space, or the path's `conflict-marker-size` attribute), then `git commit -m \"chore: check the hooks\"` must be refused under `git.conflict_markers` (which blocks by default unless lowered in `.codeflow/policy.json`, and is off only before the first commit of a new project), proving the pre-commit hook runs; unstage and delete that file with `git reset HEAD -- <file>` and remove it; then `git commit --allow-empty -m \"unknown: check the hooks\"` (a type outside `git.commit_types`) must show the `git.commit_format` warning (or a refusal where the project sets `git.commit_format` to `block`), proving the commit-msg hook runs; delete the scratch branch afterwards; `codeflow doctor` reads the hook files and cannot verify that they run";
    /// Hooks in the common git dir that git stops running once the codeflow
    /// shims are wired: the adopter's choice; codeflow moves nothing.
    DOCTOR_GIT_DIR_HOOKS = Step::Edit("{path}"),
        "for each hook named in {path}, choose one: (1) move its check into the project's CI or a supported hook manager (husky, lefthook), then delete the file from {path}; (2) keep it: set core.hooksPath to a project-relative hooks folder the project owns, whose hooks call both the check and the CodeFlow shim (the files in {path} may stay if those hooks call them). This warning then stops. After (2), `codeflow doctor --check hooks` reads that folder instead: it warns until its executable hooks name all five CodeFlow shims, then asks for one refused commit to confirm they run";
    /// Hooks that another harness runs only once approved there.
    DOCTOR_HARNESS_APPROVAL = Step::Codeflow("codeflow doctor"),
        "{step} (an approval inside that harness), then `codeflow doctor --check {check}` confirms it";
    /// Directories a full gate writes that this process cannot write.
    DOCTOR_GATE_DIRS = Step::Edit(".claude/settings.json"),
        "make {paths} writable for the process that runs the full gate: inside the Claude Code sandbox the operator adds a lock folder to `sandbox.filesystem.allowWrite` in `.claude/settings.json` (the shipped presets allow `~/.codeflow/locks`, and `codeflow update` adds it); the evidence folder `~/.codeflow/gate-runs` is never granted to a session, so the primary runs `codeflow test --mode full` outside the sandbox, in the operator's terminal or as an approved unsandboxed run; then `codeflow doctor --check permissions` confirms it";
    /// Gate directories a Codex seat cannot write (TSK-337).
    DOCTOR_GATE_DIRS_CODEX = Step::Codeflow("codeflow doctor --preflight"),
        "this runs in a Codex sandbox, which cannot write {paths}. A review seat's `cf-guard` profile grants none of them, by design, so run `codeflow reserve` and quick-mode heavy targets in a builder seat; full gates stay with the primary. The operator, or the session that launched the seat, relaunches the builder seat with the Codex builder launch in cf-model-orchestrator's `resources/routing/transport.md`, from the main checkout root: its override grants `~/.codeflow/locks` and its `cf-builder` profile writes the common `.git`. Outside the seat, `codeflow doctor --preflight` checks that launch, and `codeflow doctor --check permissions` in the relaunched seat confirms it";
    /// A state the sandbox hides from doctor.
    DOCTOR_SANDBOX_UNSEEN = Step::Codeflow("codeflow doctor"),
        "the operator runs `codeflow doctor --check {check}` outside the sandbox, in a separate terminal, to confirm {what}";
    /// Grok hook commands that grok skips in a file `codeflow update`
    /// manages, or a grok shell guard that does not refuse the doctor
    /// canary.
    DOCTOR_GROK_HOOKS = Step::Codeflow("codeflow update"),
        "install the current CodeFlow binary when `codeflow doctor --check hooks` reports it missing or older, then run `codeflow update` so the CodeFlow hook commands in {path} match the shipped ones, which carry no `$`. It keeps your own edits: Claude settings by merging their hook entries, other files by a 3-way merge that applies on its own when your edit does not overlap the shipped change. Where it overlaps, update leaves the file as it is and writes a `.new` file beside it holding the merge: resolve its conflict markers in favour of the shipped CodeFlow hook commands, keeping your own changes, replace your file with it and delete the `.new` file. Then `codeflow doctor --check grok` reruns the guard canary, and a dangerous shell command in a live grok session should be refused";
    /// Stale `CodeFlow` hook commands in a hook file grok reads that
    /// `codeflow update` does not rewrite: one it does not manage, such as
    /// `.claude/settings.local.json`, one it skips, or an edit it keeps.
    DOCTOR_GROK_UNMANAGED_HOOKS = Step::Edit("{path}"),
        "`codeflow update` does not rewrite {path}: in it, replace each CodeFlow hook command that carries a `$` with the matching command from the shipped hook file (.grok/hooks/codeflow.json, or .claude/settings.json for Claude settings), or remove it where that file already runs that hook; then `codeflow doctor --check grok` confirms it, and a dangerous shell command in a live grok session should be refused";
    /// No `CodeFlow` exec-guard is bound where grok's shell tool hits it,
    /// and `codeflow update` would not bind it again in any file it
    /// manages.
    DOCTOR_GROK_MISSING_GUARD = Step::Edit("{path}"),
        "`codeflow update` does not restore the shell guard in {path}: in it, add the shipped guard group this finding quotes to the `PreToolUse` list under `hooks`, exactly as quoted, creating the file with that list if it does not exist; then `codeflow doctor --check grok` reruns the guard canary, and a dangerous shell command in a live grok session should be refused";
    /// A `CodeFlow` guard hook entry a harness reads without the shipped
    /// `timeout`, or a Claude one without `"onFailure": "block"`, so a
    /// guard that does not answer in time can let the tool call through
    /// (TSK-1082).
    DOCTOR_GUARD_TIMEOUTS = Step::Codeflow("codeflow update"),
        "run `codeflow update`, which gives the CodeFlow guard entries in `.claude/settings.json` the shipped fields and moves `.grok/hooks/codeflow.json` and `.codex/hooks.json` to them by a 3-way merge (where your edit overlaps, it writes a `.new` file beside the file: resolve it in favour of the shipped fields and delete it). In a file update does not manage, such as `.claude/settings.local.json`, set each named entry's `timeout` to {timeout}, and in Claude settings its `onFailure` to `block`, by hand. Codex asks you to approve a changed hook again in `/hooks`. Then `codeflow doctor --check guard-timeouts` confirms it";
    /// A network doctor cannot reach.
    DOCTOR_NETWORK = Step::Codeflow("codeflow doctor"),
        "restore network access to github.com, then `codeflow doctor --check network` confirms it";
    /// Delegation prerequisites missing on this machine: a tool, the Codex
    /// plugin in Claude Code, or an MCP inventory that does not answer.
    DOCTOR_DELEGATES = Step::Codeflow("codeflow doctor"),
        "install, enable or repair each missing piece named, then `codeflow doctor --check delegates` confirms it";
    /// A delegate CLI that is not signed in.
    DOCTOR_DELEGATES_SIGN_IN = Step::Codeflow("codeflow doctor"),
        "sign in with `codex login` (the operator's own account), then `codeflow doctor --check delegates` confirms it";
    /// A model binding whose harness or settings changed since it qualified.
    DOCTOR_REQUALIFY = Step::Codeflow("codeflow doctor"),
        "requalify each binding named with the /cf-evaluate-model skill, whose promotion needs a human's explicit approval, then `codeflow doctor --check model-bindings` confirms it";
    /// Harness trust doctor cannot read: the manual confirmation.
    DOCTOR_UNSEEN = Step::Manual("{step}"),
        "{step} (inside that harness); `codeflow doctor` cannot verify it";
    /// A model binding doctor cannot observe: the manual confirmation.
    DOCTOR_CANARY = Step::Manual("confirm each binding named with a native canary"),
        "confirm each binding named with a native canary (/cf-evaluate-model) when freshness matters; `codeflow doctor` cannot verify it";
    /// A policy or release setting that awaits a project decision.
    DOCTOR_POLICY_DECISION = Step::Edit(".codeflow/policy.json"),
        "record the decision in .codeflow/policy.json ({decision}), then `codeflow doctor --check adopter-fit` confirms it";
    /// A release backend that disagrees with the release tools found.
    DOCTOR_RELEASE_BACKEND = Step::Edit(".codeflow/project.toml"),
        "set `[release] backend` in .codeflow/project.toml to the one version authority this project uses";
    /// A CI workflow whose install step is still the placeholder.
    DOCTOR_CI_PLACEHOLDER = Step::Edit("{path}"),
        "replace the PLACEHOLDER install step in {path} with the release installer, so the test and validate gates run";
    /// A checkout that pins no codeflow version for CI to install.
    DOCTOR_CI_PIN_MISSING = Step::Edit(".codeflow/project.toml"),
        "set scaffold_version in .codeflow/project.toml to the codeflow version CI installs";
    /// A target branch that pins no codeflow version.
    DOCTOR_CI_PIN_TARGET = Step::Edit(".codeflow/project.toml"),
        "land a scaffold_version pin in .codeflow/project.toml on {target} first, in a pull request that changes only that line";
    /// A checkout that lowers the pin of the branch it lands on.
    DOCTOR_CI_PIN_LOWERED = Step::Edit(".codeflow/project.toml"),
        "set scaffold_version in .codeflow/project.toml back to {pin}, the version {target} pins";
    /// An upgrade that carries `codeflow update` before its raised pin lands.
    DOCTOR_CI_PIN_ORDER = Step::Edit(".codeflow/project.toml"),
        "upgrade in two pull requests, in order: first raise only scaffold_version in .codeflow/project.toml (`codeflow update --pin <version>` also pins its release digests) and land it; then run `codeflow update` on a new branch";
    /// A pinned release digest table the CI installers refuse.
    DOCTOR_CI_DIGEST = Step::Codeflow("codeflow update"),
        "run `codeflow update --pin {version}` so .codeflow/project.toml pins that release's digests, and land it with the pin";
    /// A project state line the CI installers refuse to read.
    DOCTOR_CI_DIGEST_LINE = Step::Edit(".codeflow/project.toml"),
        "rewrite or remove line {line} of .codeflow/project.toml, which the CI installers refuse (a name outside printable ASCII, a control character, or a table written another way than `codeflow update --pin` writes it)";
    /// A tracking setting that does not read.
    DOCTOR_TRACKING_UNKNOWN = Step::Edit(".codeflow/project.toml"),
        "repair .codeflow/project.toml so durable-work tracking reads as on or off";
    /// Id registry findings.
    DOCTOR_ID_REGISTRY = Step::Codeflow("codeflow ids check"),
        "resolve each finding named (`codeflow ids admit` registers an unplaced id, `codeflow ids retarget <id>` renumbers a collision), then `codeflow ids check` confirms";
    /// An id registry without host rules.
    DOCTOR_REGISTRY_UNPROTECTED = Step::Codeflow("codeflow remote protect"),
        "run `codeflow remote protect` to apply the host rules for codeflow/registry";
    /// A default branch whose live rules let a pull request merge on checks
    /// that did not run on its current tip (TSK-261).
    DOCTOR_REMOTE_PERIMETER = Step::Codeflow("codeflow remote protect"),
        "run `codeflow remote protect`, or have the repository owner turn on \"Require branches to be up to date before merging\" with every check in git.required_checks in the host rules for {branch}; then `codeflow doctor --check remote-perimeter` confirms it";
    /// Remote force-update or deletion protection doctor cannot verify.
    DOCTOR_REMOTE_REF_PROTECTION = Step::Codeflow("codeflow remote protect"),
        "run `codeflow remote protect`, or have the repository owner block force updates and deletions in the host rules for each named branch with no bypass actors; then `codeflow doctor --check remote-ref-protection` confirms it";
    /// Host merge rules doctor could not read.
    DOCTOR_REMOTE_UNREAD = Step::Manual("read the host rules for the default branch"),
        "read the host rules for the default branch in the host's settings and confirm they require every check in git.required_checks on an up-to-date branch; `codeflow doctor` cannot verify them here";
    /// Managed regions edited by hand.
    DOCTOR_MANAGED_DRIFT = Step::Codeflow("codeflow update"),
        "move the hand edits outside the codeflow markers (or accept losing them), then `codeflow update` rewrites the blocks";
    /// Project context still at its template placeholders.
    DOCTOR_CUSTOMIZATION = Step::Edit("{path}"),
        "replace the template placeholders in {path} with this project's context (the /cf-customize skill checks it against the project)";
    /// Harness settings without the shell startup class (TSK-242).
    DOCTOR_STARTUP_PRESETS = Step::Codeflow("codeflow update"),
        "run `codeflow update` so .claude/settings.json and .codex/config.toml carry the shell startup class and the Claude edit-guard hook, resolving any `.new` file it writes";
    /// Multi-worktree Linux `bwrap` placeholder race advisory when
    /// `.claude/settings.json` lists `.git/config.lock` or other ephemeral
    /// lockfiles in `denyWrite` (TSK-1746).
    DOCTOR_STARTUP_BWRAP_RACE = Step::Manual("cap concurrent Linux seats and use retry/backoff"),
        "keep .git/config.lock protection intact; the operator should cap concurrent Linux seats and use retry/backoff across linked worktrees sharing one .git directory (doctor cannot verify runtime seat concurrency or harness bwrap scheduling here)";
    /// The text rule the exec guard applies (TSK-397, H-6).
    DOCTOR_TEXT_RULE_UNSEEN = Step::Edit(".codeflow/policy.json"),
        "nothing is needed for the strict rule; to relax it, the operator sets `security.text_guard` to `relaxed` in .codeflow/policy.json and lands it on every protected ref the hook reads, accepting that no sandbox is verified";
    /// Git include paths that need operator inspection.
    DOCTOR_GIT_CONFIG_INCLUDES = Step::Git("git config"),
        "The operator inspects git config --show-origin --includes --list and secures or removes its include paths; rerun codeflow doctor --check git-config-includes after repair.";
    /// Files the home's startup files source from outside the class.
    DOCTOR_STARTUP_SOURCED = Step::Edit("{path}"),
        "the operator, in {path}, moves what each named line sources into a protected startup path (such as ~/.zsh/, ~/.bashrc.d/ or ~/.config/fish/conf.d/) or inlines it, so the guards and sandboxes protect it; an agent session may not edit a startup file";
    /// `ZDOTDIR`, `XDG_CONFIG_HOME`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME` or
    /// `APPDATA` moved away from where the denies point. Only the operator
    /// changes them or the settings: they are set in a startup file.
    DOCTOR_STARTUP_RELOCATED = Step::Edit("~/.zshenv"),
        "the operator either sets ZDOTDIR, XDG_CONFIG_HOME, CLAUDE_CONFIG_DIR, CODEX_HOME and APPDATA back to their defaults in ~/.zshenv or wherever they are exported, or adds `Edit` denies and `sandbox.filesystem.denyWrite` entries for the moved files to .claude/settings.json and read entries to the Codex profile; an agent session may not edit a startup file or the settings, and until then the generated rules cover only the default locations";
    /// An instruction chain over Codex's limit.
    DOCTOR_INSTRUCTIONS = Step::Edit("AGENTS.md"),
        "move project detail out of the project section of AGENTS.md into files it points at";
    /// Reading sizes above their advisory guidelines (a note, TSK-267).
    DOCTOR_READING = Step::Edit("{path}"),
        "move detail in {path} behind a trigger (an index entry or a conditional read), never cutting a duty";
    /// A `[reading]` section doctor could not read (TSK-267).
    DOCTOR_READING_CONFIG = Step::Edit(".codeflow/project.toml"),
        "repair the [reading] section of .codeflow/project.toml so each key it sets is a positive integer, or remove the key";
    /// A skill or agent description over the API limit (TSK-267).
    DOCTOR_DESCRIPTION = Step::Edit("{path}"),
        "shorten the description in {path} to 1,024 characters or fewer, the API limit, keeping what it does and when to use it";
    /// The root checkout, nested repositories and linked worktrees
    /// (ADR-0074); each finding names its own next step.
    DOCTOR_ROOT_CHECKOUT = Step::Codeflow("codeflow doctor"),
        "take the next step each finding above names, then `codeflow doctor --check repo-integrity` confirms it";
    /// Test configuration health findings.
    DOCTOR_TEST_CONFIG = Step::Edit(".codeflow/test-config.json"),
        "fix the named checks in .codeflow/test-config.json; `codeflow doctor --check test-config` rechecks it";

    // Session guards.

    /// A git command the guard cannot classify.
    GUARD_UNCLASSIFIABLE = Step::Git("git commit"),
        "write the git command, its options and its targets literally; generated text belongs only in a quoted message (`git commit -m \"$(…)\"`), or compute a value first and pass it as a literal";
    /// A git command whose target repository the guard cannot resolve.
    GUARD_UNRESOLVED = Step::Git("git -C"),
        "name the repository with a literal path (`git -C /path/to/repo …`) or change to it first (`cd /path/to/repo && git …`), so the guard can read its branch and policy";
    /// A git alias the guard cannot resolve.
    GUARD_ALIAS = Step::Git("git config"),
        "write the git command the alias stands for, or make the alias readable: a git-command alias (not a `!` shell alias) set with `git config`, not through `--config-env` or configuration environment variables";
    /// Effective configuration cannot be reproduced for an outward action.
    GUARD_GIT_CONFIGURATION = Step::Git("git config"),
        "inspect the named input with git config --show-origin --includes --list, then run with readable configuration and without environment overrides; the operator repairs the named input";
    /// A headless peer run.
    HEADLESS_PEER_RUN = Step::Codeflow("codeflow delegate"),
        "run the peer as an interactive seat instead: the other family's own CLI in a named Herdr tab, a Claude seat's turns tracked with `codeflow delegate` (cf-delegate; the rule is cf-model-orchestrator's resources/routing/transport.md). Text that only mentions a peer, such as a brief, a commit message or a pull request body, goes in a file written with the editor tool and passed by path (`git commit -F <file>`, `gh pr create --body-file <file>`, `gh api … -F body=@<file>`); a heredoc or inline string that names a peer with a headless flag is flagged by design whenever the line cannot be fully parsed, and the policy level decides whether it is refused; {enforcement} (policy security.headless_peer_runs)";
    /// A command that ends programs by name or pattern (TSK-1830).
    PROCESS_KILL = Step::Manual("end only a process that you started, by its number"),
        "end only a process that you started, by its number: `kill <pid>` or `kill -TERM <pid>` with the number written literally, or `pkill -P <pid>` for the children of that one process; never take the numbers from `pgrep`, `pidof`, `xargs` or a variable; an inline program that starts commands and names such a program, in a comment too, is refused as a whole: write it in a file, or end the process by its number; {enforcement} (setting security.process_kill in `.codeflow/policy.json`: block, warn or off; a change takes effect only after the operator lands it on the default branch and fetches it)";
    /// A hook that could not evaluate and let the operation through.
    HOOK_UNEVALUATED = Step::Codeflow("codeflow doctor"),
        "fix the cause named above (a hook manager must pass git's arguments and stdin through to the codeflow shim), then rerun the git command; `codeflow doctor --check hooks` checks the hook wiring";
    /// A git hook that could not read its input from git.
    HOOK_STDIN_UNREAD = Step::Git("git push"),
        "rerun `git push` so git hands the hook its refs on stdin: a hook manager must pass its stdin through to the codeflow shim, and a branch whose name is not UTF-8 is pushed under a UTF-8 name (`git branch <new> <old>`, then push <new>); server-side CI stays authoritative meanwhile";
    /// A session guard input that is not a JSON hook payload, or whose
    /// known field has the wrong type: the harness entry that runs the guard
    /// does not pass the payload through unchanged.
    GUARD_PAYLOAD_MALFORMED = Step::Edit("{path}"),
        "make the hook entry that runs `codeflow hook {guard}` pass the harness payload on stdin unchanged, in {path}; the next tool call is then read";
    /// A session guard that reached no decision before its own deadline,
    /// so it refused rather than let the harness time it out (TSK-1082).
    GUARD_DEADLINE = Step::Codeflow("codeflow doctor"),
        "retry the command; if the guard stalls again, something it reads blocks, such as a FIFO or device a git configuration include names, or a hung filesystem: `codeflow doctor --check git-config-includes` names the include files, and the operator repairs or removes the one that blocks";
    /// A session summary that could not be written.
    SESSION_SUMMARY_UNWRITTEN = Step::Edit("{path}"),
        "{repair}: {path}; the session ledger lives under git's common directory, and the next session end writes it";
    /// A refusal the hook or guard could not write to the refusals ledger.
    REFUSAL_UNRECORDED = Step::Edit("{path}"),
        "{repair}: {path}; the refusals ledger lives under git's common directory, and the next refusal writes it";
    /// The per-user project registry that could not be written.
    REGISTRY_UNWRITTEN = Step::Edit("{path}"),
        "repair or delete {path}, the per-user project registry; the next codeflow command writes it again";
    /// A candidate project root whose `CodeFlow` state could not be
    /// inspected, so the per-user registry was not updated.
    REGISTRY_ROOT_UNREADABLE = Step::Edit("{path}"),
        "repair {path} or its parent directories, or remove it where that directory is no CodeFlow project; the next codeflow command then records the project in the per-user registry";

    /// An action reserved for the operator, including a secret-store read.
    OUTWARD_ACTION = Step::Edit(".codeflow/policy.json"),
        "the operator runs this action personally in a separate terminal; prepare and inspect its inputs here, without retrying another spelling; operator-owned relief is configured in `.codeflow/policy.json`; session policy relaxations take effect only after the operator lands them on the default branch and fetches it, or commits them to HEAD where the repository has no remote or its remote advertises no refs";

    /// A recursive read or glob whose complete selected paths cannot be inspected.
    SECRET_SELECTION = Step::Edit(".codeflow/policy.json"),
        "narrow the search roots or file selection to paths the guard can inspect within its metadata budget, without including secret stores; the operator runs an intended secret read personally in a separate terminal; operator-owned relief is configured in `.codeflow/policy.json`; session policy relaxations take effect only after the operator lands them on the default branch and fetches it, or commits them to HEAD where the repository has no remote or its remote advertises no refs";

    /// A `grep` or `git grep` search refused under `security.text_guard` or
    /// `security.secret_reads` (TSK-1752).
    GREP_SEARCH = Step::Git("git grep"),
        "use the harness's Grep tool instead of shell grep or git grep, or narrow the search to literal single-quoted patterns and paths (`git grep '<pattern>' -- '<path>'` or `grep -rn '<pattern>' '<path>'`) without shell expansions, pathspec magic, or secret stores";

    /// A branch push that would include tags because of effective Git config.
    PUSH_WITHOUT_FOLLOW_TAGS = Step::Git("git push"),
        "push only the intended branch with `git push --no-follow-tags <remote> <branch>`; tag publication remains operator-owned";

    /// A privilege escalation proposed from a session.
    PRIVILEGE_ESCALATION = Step::Edit(".codeflow/policy.json"),
        "privilege escalation needs applicable operator authority: an operator runs it outside the session; {enforcement}; text that only quotes a launcher word is not refused when the whole line is `echo`, `printf` (a `%s`-only format), `grep`, `cat` and `git grep` (common options only) with single-quoted words, document-file redirects and a quoted heredoc delimiter (`cat <<'EOF' > notes.md`), so write such text that way or with the editor tool and pass the file by path; the effective harness may show no permission prompt (security.privilege_escalation in `.codeflow/policy.json`); session policy relaxations take effect only after the operator lands them on the default branch and fetches it, or commits them to HEAD where the repository has no remote or its remote advertises no refs";
}

#[cfg(test)]
mod tests {
    #[test]
    fn policy_relaxation_routes_name_the_default_branch() {
        for remedy in [
            &super::PROTECTED_DELETE,
            &super::PR_MERGE_PROTECTED,
            &super::OUTWARD_ACTION,
            &super::SECRET_SELECTION,
            &super::PRIVILEGE_ESCALATION,
        ] {
            assert!(
                remedy.text.contains("on the default branch and fetches it"),
                "{}: {}",
                remedy.name,
                remedy.text
            );
            assert!(remedy.text.contains(
                "HEAD where the repository has no remote or its remote advertises no refs"
            ));
        }
    }

    /// `Clearing::pieces` reads every `{` as a placeholder; each entry's
    /// braces pair up around a plain key.
    #[test]
    fn every_catalogue_brace_opens_a_named_placeholder() {
        for clearing in super::CATALOG {
            let mut rest = clearing.text;
            while let Some(open) = rest.find('{') {
                let close = rest[open..]
                    .find('}')
                    .unwrap_or_else(|| panic!("{}: an unclosed brace", clearing.name));
                let key = &rest[open + 1..open + close];
                assert!(
                    !key.is_empty() && key.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                    "{}: {{{key}}} is not a placeholder",
                    clearing.name
                );
                rest = &rest[open + close + 1..];
            }
            assert!(
                !rest.contains('}'),
                "{}: a lone closing brace",
                clearing.name
            );
        }
    }

    /// TSK-1029 review: a path is copied as it is. Braces and control
    /// characters in it neither fill nor trip a placeholder, and a debug
    /// build does not panic, for both registry remedies.
    #[test]
    fn a_brace_in_a_filled_path_is_copied_as_text() {
        let path = "/home{label}/x{path}\u{1b}[31m{";
        for clearing in [&super::REGISTRY_UNWRITTEN, &super::REGISTRY_ROOT_UNREADABLE] {
            let shown = clearing.shown_for(std::path::Path::new(path));
            assert_eq!(
                shown.matches(path).count(),
                clearing.text.matches("{path}").count()
            );
            let remedy = clearing.with(&[("path", path)]);
            assert_eq!(
                remedy.matches(path).count(),
                clearing.text.matches("{path}").count()
            );
        }
    }
}
