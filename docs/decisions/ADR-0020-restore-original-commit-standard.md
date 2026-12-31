---
id: ADR-0020
uid: 3cb29038-ac1b-4d80-81a4-1f1635bf8856
title: "restore the original commit standard: 50/72 subject, bullet only body, block enforced"
date: 2026-07-12
status: accepted
superseded_by: null
architecture_impact: The four enforcement planes are unchanged in shape; this adds two subject-length checks, a body-shape check, and a warn-only contract-surface tripwire to the existing commit-msg / `codeflow ci` standards module, plus six default-armed policy keys. A later amendment (same decision) keeps the strict default body shape but adds per-project opt-in escape hatches — allowed footer trailers, required footers, and an allow-vs-require ticket reference — for five more empty/off-by-default policy keys (`commit_footer_tokens`, `commit_required_footers`, `commit_ticket_keys`, `commit_ticket_required`, `commit_ticket_pattern`). docs/architecture.md's enumeration of the CI checks is updated to name them. No engine module, ownership class, or boundary moves.
---

<!-- ADRs are append-only: written at the moment of decision, never edited
     afterwards except to set superseded_by. -->

# ADR-0020: restore the original commit standard

## Context

The v1 CodeFlow commit standard (`CONTRIBUTING.md`, introduced at PR #328)
specified a bounded shape, verbatim:

> - **Subject:** `type: description` (max 50 chars)
> - **Body:** `- Optional bullet points` (max 3), each bullet max 72 chars

The v2 rebuild carried the conventional-format check, the type whitelist, the
no-trailing-period rule, the attribution and emoji rules — but silently dropped
the two length limits and the body-shape rule. Nothing enforced a 50-char
description, a 72-char subject line, or a bullet-only body, so commit messages
drifted: over-long subjects that wrap in every git tool, and multi-paragraph
"story" bodies that narrate rather than record. The dilution was invisible
because the rule was never declared anywhere the checker could read it. The
operator ordered the original standard restored and mechanically enforced, so
the drift cannot recur.

## Decision

The v1 standard is restored, block-enforced at every tier, and adapted for
scopes:

- **Subject:** `type(scope): description` — scope optional; description ≤ 50
  chars (measured after `type(scope): `); the whole subject line ≤ 72 chars.
  The existing conventional-format, type-whitelist, no-trailing-period, and
  breaking-footer rules stand unchanged.
- **Body:** only `- ` bullets — at most 3, each a single line ≤ 72 chars —
  interleaved with blank lines, optionally followed by a Conventional-Commits
  `BREAKING CHANGE:` / `BREAKING-CHANGE:` footer block. A prose paragraph, a
  numbered list, or a story is a violation naming the offending line.
- **Merge commits (>1 parent) are exempt as a class**, alongside the existing
  auto-generated exemptions (`Merge `, `Revert `, `Reapply `, `fixup!`,
  `squash!`); the `codeflow ci` range enumeration already excludes merges with
  `--no-merges`.

**Scope is optional by design.** Conventional Commits treats a scope as a *MAY*,
not a *MUST*; forcing one on every commit would be noise on repo-wide changes.
Where a change belongs to an area, that area maps naturally to a scope, and
git-cliff groups the changelog by type first, so a missing scope never breaks
the derived CHANGELOG or the version bump.

**Enforcement rides the floor (ADR-0019).** The rules live in the one shared
`standards` module the commit-msg git hook, the `git-guard`, and `codeflow ci`
all call, so the four planes cannot drift from each other (ADR-0017), and the
armed policy ships at every tier — the checks are block-level from `--minimal`
up. Five new `git` policy keys carry the limits, all serde-defaulted so an older
`policy.json` gains them without a manual migration: `commit_desc_max_len` (50)
and `commit_subject_max_len` (72), governed by `commit_format`; and `commit_body`
(`block`) governing the body-shape rule with `commit_body_max_bullets` (3) and
`commit_body_bullet_max_len` (72).

**Rebase-only landings preserve the per-commit contract.** This repo's merge
settings are rebase-only — merge commits and squash are disabled, branch
auto-delete is off (`gh repo view`: `mergeCommitAllowed=false`,
`squashMergeAllowed=false`, `rebaseMergeAllowed=true`,
`deleteBranchOnMerge=false`). Every commit lands on `main` exactly as authored,
so each one passing the standard is meaningful — the gate is not papered over by
a squash at merge time.

**Breaking changes: judgment detects, a glob nudges, the footer validates and
versions.** Whether a change breaks a consumer is *semantic* — it depends on what
downstream code relies on, which no diff can know — so detection cannot be fully
mechanical, and the primary control is a judgment call the contract asks for on
every commit: does this change an API, a CLI flag, a config schema, a file
format, a default, or managed-file semantics? If so, the author marks the subject
`type!:` and writes a `BREAKING CHANGE:` footer with the migration path; that
footer is the machine-readable signal git-cliff turns into a MAJOR bump (the
mechanics that *validate* the marker's casing and *version* from it already
exist — see `check_breaking_footer` in `crates/codeflow-core/src/hooks/standards.rs`). Because judgment can lapse, a sixth `git`
policy key `breaking_watch_paths` (path globs, serde default empty) adds a
mechanical *tripwire*: when a commit stages a file matching a declared contract
surface with no breaking marker, the commit-msg check — and `codeflow ci`, which
reuses it via `commit_msg_with_files` — emits a **WARN, never a block**. It must
not block: a touched surface is not proof of a break (most edits to it stay
backward-compatible), so the glob can only prompt a confirm, not veto. This repo
declares its own surfaces (`policy.rs`, `scaffold-manifest.toml`, the shipped
`policy.json`, `main.rs`); consumers declare theirs. The tooling supports the
judgment; it does not replace it.

## Consequences

- **This branch's history is rewritten to the restored standard
  (operator-ordered).** The `feat/tier-enforcement-floor` branch was unmerged;
  its commits were rebuilt as an atomic sequence, every message conforming to the
  new shape, and force-pushed with `--force-with-lease`. A history rewrite is
  normally out of bounds, but the branch had not landed and the operator directed
  it explicitly.
- **Existing consumers gain the gates on their next `codeflow update`.** The five
  keys arrive with their shipped defaults via the standard policy-key
  reconciliation (values already set are never mutated), and the enforcement
  machinery is already installed at every tier by ADR-0019 — so restoring the
  standard needs no new install path, only the newer binary.
- **A prose-heavy commit body is now a blocked mistake, not a style choice.** The
  "why" that used to live in a paragraph goes in the bullets, in the PR body, or
  in an ADR — the durable homes — not in a story the changelog cannot use.
- **The limits are policy, not code.** A repo that genuinely wants a different
  budget edits `.codeflow/policy.json`; softening the commit rules is
  discouraged, because git-cliff derives the version bump and CHANGELOG from the
  commit history.
- **The breaking-change signal is mechanized where it can be, and left to
  judgment where it cannot.** The footer drives versioning; the contract asks the
  judgment on every commit; `breaking_watch_paths` warns when a declared surface
  is touched unmarked. Because the tripwire is advisory, a genuinely
  non-breaking edit to a watched file is confirmed and proceeds without friction —
  the cost of a false nudge is one moment of thought, never a blocked commit.

## Architecture impact

The four enforcement planes are unchanged in shape. The change adds two
subject-length checks, a body-shape check, and a warn-only contract-surface
tripwire inside the existing `standards` module that the commit-msg hook and
`codeflow ci` share (the latter now feeds per-commit changed files through
`commit_msg_with_files`), plus six default-armed `git` policy keys.
`docs/architecture.md`'s enumeration of the CI checks is updated to name the
subject-length budget and body-shape rule. No engine module, ownership class, or
boundary moves.

## Amendment — opt-in footer trailers, ticket references, and required footers

The first cut of the body-shape rule accepted only `- ` bullets and a
`BREAKING CHANGE:` footer. That is the right *default*, but it left no escape
hatch: a project with a genuine need — a ticket reference on every commit, a DCO
`Signed-off-by` — had no sanctioned way to express it, and a stray trailer just
blocked. This amendment (one decision with the restore above, appended before the
ADR merged) adds that escape hatch **without loosening the default**. The
tempting move — ship a populated whitelist of "common" trailers — was rejected:
in an agent-driven, no-attribution project every default-allowed trailer is a
noise slot an agent will fill, so the baseline must stay bullets +
`BREAKING CHANGE:` only, and every relaxation is a deliberate per-project opt-in.

**The strict default is unchanged.** The body is `- ` bullets (≤3, ≤72 each) then
an optional footer that, out of the box, is only the always-allowed
`BREAKING CHANGE:` / `BREAKING-CHANGE:` footer (which keeps its wrapping
multi-line description). Any other trailer-shaped line blocks. The no-stories
guarantee is preserved by two constraints that hold regardless of opt-ins: a
`<Token>` is a single word (letters/digits/hyphens), so a prose line like
`This change: …` is not a trailer and still blocks; and a trailer value is a
single line that cannot span into prose.

**Allowed and required are independent, configurable dimensions.** Five
serde-defaulted `git` keys, all empty/off by default:

- `commit_footer_tokens: []` — extra trailer tokens *allowed* (optional) in the
  footer beyond `BREAKING CHANGE:` (e.g. a project adds `Signed-off-by`). Matched
  exactly, case-sensitively. A trailer whose token is not allowed (`Note: …`)
  blocks, naming the line.
- `commit_required_footers: []` — trailer tokens that *must* appear on every
  non-exempt commit (e.g. `["Signed-off-by"]` for DCO). A required token is
  implicitly allowed; a commit missing one blocks under `commit_body`.
- `commit_ticket_keys: []` — ticket tokens the project recognizes (e.g. `["Refs",
  "Closes"]`). Non-empty *allows* those ticket trailers; empty (default) means a
  `Refs:` line is not auto-allowed and blocks on shape.
- `commit_ticket_required: off` — whether a *matching* ticket trailer is
  required. `off` = allowed-but-optional (present passes, absent is fine);
  `warn`/`block` = at least one required, at that level. Only meaningful when
  `commit_ticket_keys` is non-empty.
- `commit_ticket_pattern: ""` — a regex a ticket value must match (e.g.
  `^PROJ-\d+$`). A present ticket whose value fails it is a malformed reference
  and blocks even when optional; a required ticket must match. An unparseable
  pattern degrades to no format check (fail-open).

Merge/revert/fixup/squash commits are exempt from the ticket and required-footer
checks, as with the rest of the standard.

**AI-attribution interaction is preserved.** Even when a project opts
`Co-authored-by` into `commit_footer_tokens`, the separate `ai_attribution` check
still runs over the whole message and still blocks an AI co-author (`Claude`,
`GPT`, `noreply@anthropic`, …). A *human* co-author passes only when the project
opted the token in; an *AI* one passes the shape check but fails attribution. The
two checks are orthogonal by design: shape validates structure, attribution
validates identity — and by default `Co-authored-by` is not allowed at all, so it
blocks on shape before attribution even matters.

All five keys are serde-defaulted, so an older `policy.json` gains them (empty/off
— no behavior change) on the next `codeflow update`; the checks live in the same
shared `standards` module, so the git hook and `codeflow ci` inherit them
identically (ADR-0017), and they ride the enforcement floor (ADR-0019) — the
strict body shape is block-level from `--minimal` up, and every relaxation is a
per-project opt-in on top. **This repo keeps all five at their strict defaults**
— it references CAPs and ADRs inside bullets, not as trailers, and forbids AI
attribution outright.

## Correction — 2026-07-13: ticket-pattern validation is fail-closed in effect

The Amendment above says an unparseable `commit_ticket_pattern` "degrades to no
format check (fail-open)." That still describes the *enforcement loader's*
internal fail-safe, but it is no longer the effective behavior. The strict
`policy.json` validation shipped since (CHANGELOG [Unreleased]) makes an
unparseable pattern a loud, hard error at the commit-msg hook, `codeflow ci`, and
`codeflow validate` (`validate_policy_str`,
`crates/codeflow-core/src/hooks/policy_schema.rs`), so the loud pre-check rejects
the config before enforcement runs — effective behavior fails **closed**. The
fail-open path survives only as the loader's fallback behind that pre-check.
(Append-only note; the decision body above is unchanged.)

## Note (2026-12-23): the rules of form warn

On 2026-12-23 the operator decided that the rules of form only warn at this
stage. They come up again for tightening before the first new developers
merge. The text above stays as the record of what was first decided.

- **Warn by default:** the length of the commit title, the shape and length
  of the commit body, the branch name, the sections and Summary of a pull
  request, the planning order, and one task for each pull request. Each
  prints a note and the work goes on.
- **Still refused:** the commit type, the blank line after the subject and
  the breaking footer, AI attribution, emoji, secrets, protected branches and
  the test gate.
- **Two new keys.** `git.commit_length` separates the two title lengths from
  the commit type, which shared one level. It is never stricter than
  `git.commit_format`. `git.pr_one_task` gives the one-task rule a level; at
  `warn` the other checks judge the pull request by the task its branch
  carries, else by the first one named, so none is skipped. The shipped
  policy file lists neither key, because an older binary rejects a file with
  a key it does not know.
- **A required footer keeps its refusal.** `commit_required_footers` shared
  the body's level. A sign-off that a project asks for is not a rule of
  length. Its level is in the next note.
- **Two cases stay refusals.** With work tracking on, a pull request that
  names no task or epic on a branch that carries none has nothing the checks
  could judge. A secret-scan exemption must name exactly its own work.
- **Existing projects.** The next note says what an update does there. The way
  back is one line for each key: set it to `block`.

## Note (2026-12-24): a project keeps the `block` it has

The owner decided that a project keeps each `block` it has, also when the
value equals the one an earlier release shipped. The file does not show who
chose a value, so an update that lowered it could undo a project's own choice.
This ships with 4.3.0.

- `codeflow update` changes no rule of form from `block`. It lists each one
  that could warn and prints one command.
- `codeflow update --lighter-rules` moves the listed rules to `warn`. Only a
  person or a project's own change starts it. It changes the named keys and
  nothing else, prints a line for each, and says so when there is nothing to
  move. It replaces the policy file as a whole, so an interrupted run leaves
  the old file or the new one. It reads the file again directly before the
  replacement; if somebody has saved it meanwhile, it changes nothing and
  names the command to repeat. Two limits are accepted: an edit saved in the
  instant between that look and the replacement is lost, and a hard stop
  before the replacement can leave a temporary copy of the policy beside it.
- A key that is missing was never set in that project, so it follows the new
  default, `warn`. The update names it with the line that sets it to `block`.
- A required footer has the stricter of the level it had before and
  `git.commit_format`. The level before was `git.commit_body`, and `block` in
  a file without that key. So no project loses this refusal unless it changes
  its own policy. Where the body is at `warn` and the format at `block`, a
  warning becomes a refusal at the commit and in `codeflow ci`. The check
  before a push keeps the level it had there, because a push also carries
  commits made before the footer was required. The finding names
  `git.commit_required_footers`.

What this costs: a project that wants the relief has to ask for it, so some
projects keep refusals they do not need until somebody reads the note.

## Note (2026-12-29): a minor release keeps 4.3.1's discipline

4.4.0 keeps `git.root_checkout_commits`, `git.commit_format`,
`git.ai_attribution` and `git.commit_emoji` at `block` by default, as in
4.3.1. New projects receive `git.pr_one_task` at `block`, while existing
projects that omit the key keep `warn`. That rule judges a pull request
body, so an explicit `block` refuses only where `codeflow ci` classifies a
pull request: in the hosted check of a pull request, or when `codeflow ci`
is given the body.

- At a push, 4.4.0 refuses more than 4.3.1: rules at `block` stop the push
  also when `git.test_gate_on_push` is `warn`, `off` or `allow`, and so does
  a range check that gives no verdict. A missing required footer keeps its
  own level at a push, as in 4.3.1, so there it can warn or not show at all
  while CI refuses it.

- The commit type and the breaking-change marks follow `git.commit_format`,
  as in 4.3.1. At `warn` an unknown type is noted and the commit goes on.
- `git.commit_length` stays never stricter than a `git.commit_format` the
  file sets. In a file without that key an explicit length level applies as
  written, since the default is `block`.
- A check 4.3.1 did not have warns by default. A project sets it to `block`.
- The rule holds in the other direction too: what 4.3.1 refused in git,
  commit, task, record, validation, waiver and journey discipline stays
  refused in 4.4.0. An unclassified pull request without a valid `Task:` line,
  a coordination ledger id in a pull request body or record, and a criterion
  taken out of a task without a reason in the pull request body all stay
  refused.
- `crates/codeflow-cli/tests/last_release_compat.rs` runs projects with the
  settings of the last release through the new binary on every run. It runs
  them through the 4.3.1 program only in a test enabled on its own
  (`CODEFLOW_LAST_RELEASE_BIN` and `--include-ignored`). Together they hold
  this rule in both directions.
