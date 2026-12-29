# CodeFlow capabilities

<!-- WHAT layer: the registry of what the system does. Consult before building
     ("does this exist? what does it touch?"). Updated in the same PR that
     ships the work; the ship flow carries that discipline, and there is no
     blocking gate.
     The yaml fence under each capability is the machine-read authority: the
     portal generates the summary table and each definition table from it, and
     `status`, `orient` and `validate --docs` parse it. The four-column table
     in Architecture is a placeholder the adapter replaces at render time and
     must stay in fence order. Do not add any other registry table.
     The Technical section keeps one short operating summary per capability
     and links to the page that owns the detail; put operating detail on that
     owner page, not here.
     `validate --docs` enforces referential integrity (each entry's epics[] and
     adrs[] resolve to real files) and a non-empty verified_by on shipped
     entries; it does not verify that the test tags resolve, and it does not
     block an epic from closing.
     Statuses: planned, then building, then shipped, then deprecated (never
     delete).
     Keep this registry while it remains easy to scan; graduate to
     docs/capabilities/CAP-*.md when navigation or merge costs materially
     outweigh a single overview. -->

## Concept

**Check this registry before you build something new.**

The registry lists each CodeFlow capability once, with its status and the page
that owns its detail. It is for a contributor who needs to know whether a
capability already exists and what it touches. A capability's group says what
it is for, not which tier installs it. The tier table on the
[adoption](adoption.md) page says that.

## Architecture

The registry has one row per user-meaningful capability, keyed by its
capability id (CAP-###).

- Each rendered row is generated from that capability's yaml fence in
  Technical, so a row cannot disagree with its entry.
- In the portal the adapter replaces the table below with the generated one.
  The copy in this file is a placeholder the adapter needs; keep its rows in
  fence order.
- `codeflow validate --docs` checks referential integrity: every epic (EPC)
  and architecture decision record (ADR) an entry names must resolve to a real
  file, and a shipped entry needs a non-empty `verified_by`.
- `codeflow status` and `codeflow orient` also parse the fences.

`Area` is the `area` field of the yaml fence. It names the part of the codebase
that owns the capability. The six headings in Technical are reading groups, so
the two answer different questions. Five rows sit under a group that differs
from their area:

- CAP-017 reads under Scaffold with area `engine`.
- CAP-009, CAP-010, CAP-013 and CAP-015 read under Delegate and Present with
  area `scaffold`.

| Capability | Name | Area | Status |
|---|---|---|---|
| CAP-001 | scaffold-init | scaffold | shipped |
| CAP-002 | scaffold-update | scaffold | shipped |
| CAP-012 | scaffold-customize | scaffold | shipped |
| CAP-017 | optional-agentic-estimation | engine | shipped |
| CAP-003 | git-policy-gates | engine | shipped |
| CAP-008 | remote-protect-doctor | engine | shipped |
| CAP-011 | security-redteam-review | engine | shipped |
| CAP-004 | test-gate | engine | shipped |
| CAP-005 | integrate | engine | shipped |
| CAP-007 | orient-session-summary | engine | shipped |
| CAP-006 | recall-registry | engine | shipped |
| CAP-018 | work-board-export | engine | building |
| CAP-009 | cross-vendor-delegation | scaffold | shipped |
| CAP-010 | duo-model-orchestration | scaffold | shipped |
| CAP-013 | model-binding-evaluation | scaffold | shipped |
| CAP-014 | transport-neutral-delegate-lifecycle | engine | building |
| CAP-015 | opt-in-documentation-portal | scaffold | shipped |
| CAP-016 | interactive-presentation-review | engine | building |

Statuses run planned, then building, then shipped, then deprecated. Entries are
deprecated, never deleted. Each entry's full field set, including the epics,
decisions and test tags that prove it, is the definition table beside its
summary in Technical.

Two capabilities cover a subsystem large enough to carry its own page. Both
keep their registry entry here:

- [duo model orchestration](capabilities/CAP-010-duo-model-orchestration.md)
- the [opt-in documentation portal](capabilities/CAP-015-opt-in-documentation-portal.md)

## Technical

Each capability has a definition table from its yaml fence, a short summary and
a link to the page that owns the detail.

### Scaffold

#### scaffold-init

```yaml
id: CAP-001
name: scaffold-init
area: scaffold
status: shipped
verified_by: ["cargo test scaffold::init", "cargo test scaffold::detect", "codeflow-core tests/scaffold_test.rs", "codeflow-core tests/workflow_timeouts.rs", "codeflow-cli tests/tier_floor_e2e.rs", "codeflow-cli tests/settings_presets.rs", "codeflow-cli tests/codex_config.rs"]
epics: [EPC-001, EPC-005, EPC-009, EPC-011, EPC-012, EPC-020, EPC-022, EPC-023, EPC-024, EPC-063]
adrs: [ADR-0019, ADR-0025, ADR-0026, ADR-0054, ADR-0055]
```

`codeflow init [--minimal|--standard|--full] [--yes]` lays the discipline layer
into a repository (ADR-0019).

- `--minimal` installs the enforcement floor: git hooks, in-session guards and
  the CI check. Remote branch protection stays a repository setting.
- `--standard` adds the method skills, reviewer agents, pipeline and docs spine.
- `--full` adds `project-management/`.

Init is idempotent, non-destructive and offline, and it keeps conflicting
content for reconciliation. A re-run at a higher tier is an additive upgrade.
Its harness starters are executable policy (ADR-0025, ADR-0026).

| Written file | What it holds |
|---|---|
| `AGENTS.md`, every tier | a moment-keyed rule map rendered from one kernel, `assets/base/rule-map.toml`: always rules of one line each with a pointer, a "when you are about to" table, and pointers one hop away to the references in `.codeflow/rules/`; it leaves at least 16 KiB for the project section under Codex's 32 KiB limit |
| Claude starter | no ask rules: the actions the operator performs are denied by rules generated from one action table, which also generates the Codex command rules (ADR-0075) |
| Grok starter | a sandbox profile (ADR-0075) |
| `CHANGELOG.md` and `changelog.d/`, every tier | the empty changelog of the [standard](changelog-standard.md) and an empty folder for notes that wait for the next version. Only the first `init` writes them, and only when the top folder holds no release notes yet, such as a changelog or `HISTORY.md` |

Detail: [adoption](adoption.md) and [harness posture](harness-posture.md).

#### scaffold-update

```yaml
id: CAP-002
name: scaffold-update
area: scaffold
status: shipped
verified_by: ["cargo test scaffold::update", "cargo test scaffold::release_pin", "codeflow-core tests/scaffold_test.rs", "codeflow-cli tests/release_pin.rs", "codeflow-cli tests/update_plan.rs", "cargo test scaffold::state::tests", "cargo test scaffold::settings_merge", "cargo test scaffold::region", "cargo test scaffold::manifest", "codeflow-cli tests/tier_floor_e2e.rs"]
epics: [EPC-001, EPC-005, EPC-012, EPC-018, EPC-020, EPC-022, EPC-023, EPC-024, EPC-063]
adrs: [ADR-0011, ADR-0019]
```

`codeflow update` refreshes managed scaffold files:

| Case | Update action |
|---|---|
| Unmodified file | Replaces it |
| User-modified file | Three-way merge from `.codeflow/.baseline/`; a conflict produces a `.new` file and saves the pending shipped content. After resolution, the next update records that shipped baseline, so the conflict does not repeat |
| Checksum-only or binary managed file (`cf-ui` under `.codeflow/ui/`) | Opt-in via `[ui] parts` (`skill`, `terminal`, `web`; empty by default; another value warns and installs nothing, and is refused before writes once parts are installed). Tracked by SHA-256 in `.codeflow/manifest.json` with no `.codeflow/.baseline/` copy and no 3-way merge: unmodified files replace cleanly, local edits stay untouched, upstream conflicts land beside the file as `<name>.new`, and removing a part deletes unmodified files no remaining part needs while keeping and naming modified ones |
| Managed region | Updates it in place |
| User-owned schema-versioned file | Adds new keys with defaults |
| Missing in-tier manifest entry | Installs it |
| All classes | Never clobbers or silently skips |

`codeflow update --plan` lists what the update would add, change, delete and
keep, for people or as JSON, and writes nothing. A binary plans only its own
version.

| Version case | What update and a repeated init do |
|---|---|
| Binary older than the project's `scaffold_version` | Refuses before writing project files, preserving the pin, release digests and managed files; names both versions and the pinned version to install |
| Unparsable pin | Refuses before writing project files and names the value, file and correction to make |
| Binary released before this safeguard | Can still lower the pin |

| Policy scalar | On update |
|---|---|
| A rule of form at `block` | kept, whatever the prior default was; the update lists it, and `codeflow update --lighter-rules` moves every such rule to `warn` |
| A rule of form with no key | follows the new default; the update names the line that sets it to `block` |
| Still equal to the prior shipped default | moves to the new default and is reported, except that no `block` is moved |
| Differs from the prior shipped default | kept |
| No baseline recorded | the settings and policy are compared with the copies 2.1.0 shipped |

Detail: [adoption](adoption.md).

#### scaffold-customize

```yaml
id: CAP-012
name: scaffold-customize
area: scaffold
status: shipped
verified_by: ["codeflow-core tests/manifest_consistency.rs", "cargo test doctor::tests::test_customization", "codeflow-core tests/scaffold_test.rs", "docs/verification/whole-flow-ui-isolation-canary-2026-07-26.md"]
epics: [EPC-003, EPC-004, EPC-005, EPC-009, EPC-010, EPC-011, EPC-012, EPC-020, EPC-024]
adrs: [ADR-0025, ADR-0044]
```

`/cf-customize` tailors a project after `codeflow init`, or after an update
that ships new defaults. It does three things:

- It verifies the tools each flow the project uses needs.
- It reconciles the project's real README, manifests, code and CI against its
  project-owned docs, instructions and policy.
- It checks the effective harness sandbox and approval posture instead of
  trusting comments.

It reports first, then applies fixes through a PR. It never auto-installs a
tool or silently changes global harness settings.
Detail: [adoption](adoption.md).

#### optional-agentic-estimation

```yaml
id: CAP-017
name: optional-agentic-estimation
area: engine
status: shipped
verified_by: [estimate, estimate_cli, estimate_adoption_e2e, estimate_outcomes_cli, manifest_consistency]
epics: [EPC-006, EPC-023]
adrs: [ADR-0057, ADR-0079]
```

SPC-007 defines the optional `cf-estimate` method; adoption is opt-in.

| Part | What it holds |
|---|---|
| Estimates | evidence-anchored grades, full-delivery scenarios and resource-feasible allocations |
| The skill | managed by the standard and full tiers |
| Profiles, forecasts and outcomes | project-owned |
| Allocation checker | read-only, supplied by EPC-006 |
| `estimate outcomes` | compares git-derived task timings with frozen forecasts (ADR-0079) |
| Limit | this registry does not establish calibrated delivery predictions |

Detail: [commands](cli.md).

### Enforce

#### git-policy-gates

```yaml
id: CAP-003
name: git-policy-gates
area: engine
status: shipped
verified_by: ["codeflow-core tests/path_policy.rs", "codeflow-cli tests/path_policy_cli.rs", "cargo test hooks::git_hook", "cargo test hooks::conflict_markers", "cargo test changelog::", "cargo test hooks::git_guard", "cargo test hooks::policy", "cargo test hooks::policy_schema", "cargo test hooks::standards", "codeflow-core tests/managed_leak_scan.rs", "codeflow-core tests/policy_key_placement.rs", "codeflow-cli tests/hooks_cli.rs", "codeflow-cli tests/policy_cli.rs", "codeflow-cli tests/ci_cli.rs", "codeflow-cli tests/ci_pin.rs", "codeflow-cli tests/ci_pin_platforms.rs", "cargo test release_local", "codeflow-cli tests/release_journey.rs", "codeflow-cli tests/release_impact_corpus.rs", "scripts/test_release.py", "cargo test ledger::refusal", "cargo test ceremony::", "codeflow-cli tests/report_cli.rs", "codeflow-cli tests/refusal_journey.rs", "cargo test hooks::git_discard", "cargo test hooks::edit_guard", "cargo test security::outward", "cargo test security::interpreter"]
epics: [EPC-001, EPC-011, EPC-017, EPC-020, EPC-022, EPC-023, EPC-024, EPC-063]
adrs: [ADR-0002, ADR-0006, ADR-0007, ADR-0017, ADR-0062, ADR-0067]
```

Git discipline is enforced across four planes that read one config, the `git`
section of `.codeflow/policy.json`.

- Git client hooks and the in-session `git-guard` give fast local feedback.
- CI re-runs the same checks through `codeflow ci`. Together with remote branch
  protection, it forms the authoritative perimeter (ADR-0017).
- The anti-bypass layer has no off switch. It is the strict policy validator,
  the gate-context token for protected-branch advances, and the guard's refusal
  of override variables set in-session.
- Secret scanning fails closed.
- Agent sessions are judged by the landed policy on the remote, so a local
  edit, commit or branch cannot relax the session checks. The authority is
  the default branch at one commit, never a line or a guess (ADR-0091).

Other checks on these planes:

| Check | Key and default | What it judges |
|---|---|---|
| Blocked names and protected paths (TSK-322) | `git.path_policy`, block | Staged changes and every introduced commit; two-parent merges use remerge changes. `git.blocked_names` matches at any depth, `git.protected_paths` at the root. Landed denials persist when a branch removes them; branch-only exceptions grant no access. Gate inputs remain exempt, and the existing secret scan stays separate |
| Ignored and large files (TSK-323) | `git.ignored_files`, warn; `git.max_file_bytes`, absent | The same introduced files, judged with the key, the project kind and the `.gitignore` files at the policy authority, never the change. An ignored file warns, and a tracked one is still judged. A file over 1 MiB warns and one over 10 MiB is refused in a new scaffold; in an updated project both are report lines until it sets `git.max_file_bytes`. Sizes are of the recorded blob, so a Git LFS path passes by its pointer. A refusal names the admission routes |
| A task's record follows its merged work (TSK-1859) | always on, never refuses; no key | `codeflow work settle --write` on the default branch closes a task by itself only when its record says it is finished (one filled acceptance block, no open line), the reviewed commit that block names exists, is an ancestor of the default branch and is the task's own work (a commit message names the task as the work it lands, or it changes a file the record names under `## Deliverables`; a commit that changes only records never counts), and every file outside `project-management/` it changed still holds the reviewed content or a newer one, never the content from before the task and never no file, unless the reviewed change deleted it. It writes status `complete` and the Closeout item `- landed: <commit> on <target>, <day>`. A complete task with an `Open: AC-n: <why>` line opens again through `task status`, and an epic closes when its tasks read back closed and `epic status` accepts the close. Every other open task with work that names it gets one line: close it or write what is open. The program holds one lock while it reads, decides and writes, writes only into a record whose id and `uid` are those the listing read, reopens by the criteria and reason the file gives as read under the lock, and compares each record with the file it replaces directly before the rename; an edit made in the instant between that comparison and the rename is replaced. The landing hooks (`pre-merge-commit`, and `pre-commit` when `git commit` concludes a merge) print one line per named task and write and stage nothing. `codeflow validate` reports each wrong state as a note. A task is named by `(TSK-NNN)` in a commit subject, a `Task:`, `Tasks:` or `Refs:` line, or a merged task branch, and counts only when the commit that names it changes a file outside `project-management/`. It cannot see work whose names never carry its task, or whether criteria are met beyond what the acceptance block records |
| Unresolved conflict markers (TSK-170) | `git.conflict_markers`, block | The lines a change adds to a text file: in pre-commit over the staged diff, and in `codeflow ci` over the range, which also catches a marker left while resolving `git rebase --continue`. A separator line counts only between an opening and a closing marker, so a Markdown heading underline passes. A file that must hold markers sets `conflict-marker-size` for its path in `.gitattributes` |
| New changelog notes (TSK-1773) | `git.changelog_standard`, off | In `codeflow ci`, over the range from the merge-base: a version the change adds or alters in `CHANGELOG.md`, an entry the old changelog did not hold, and notes in `changelog.d/`. Refused at block are a missing date, link or summary, a wrong group, a newly double or misplaced version, a changed archive and a file that cannot be read; wording and notes only warn. [The changelog standard](changelog-standard.md#let-codeflow-check-new-notes) has the lists |
| En and em dashes (ADR-0067) | `policy_characters`, warn; CodeFlow's own policy sets block | Added lines. The scan skips a file only when its bytes equal the whole-file managed asset the running binary ships for that path, so unmodified scaffold content never trips it and a project record proves nothing |
| Rules of form (decided 2026-12-23) | `git.commit_length`, `git.commit_body`, `git.branch_naming`, `git.pr_sections`, `git.pr_summary`, `git.work_planning`, `git.pr_one_task`: all warn | The length of a commit title and the shape of its body, the branch name, the sections and Summary of a pull request, the planning order, and one task for each pull request. Each prints a note and the work goes on; a project that has `block` refuses it, and the refusal names `codeflow update --lighter-rules`. The exception is `git.pr_one_task`, which since 4.4.0 only warns at `block` too. The commit type follows `git.commit_format`, which warns by default since 4.4.0; a footer the project requires is still refused. The lengths never run at a stricter level than `git.commit_format` |
| Pull request sections by change class (TSK-135) | `pr_sections`, warn | Read from one checked merge-base tree diff that includes merge resolutions, deletions, both rename sides and file modes. A range of only regular Markdown under `docs/` or `project-management/`, outside every shared path set (product and watched contract paths from the checkout and the target, shipped templates, the record schema, dependency manifests, hooks, instructions and CI), needs Summary and Changes, under a mapped heading where the project accepted a mapping. An absent Release impact there reads as no impact unless a commit is marked breaking. The Release impact section is required only on a pull request into a protected branch or one that carries a breaking commit; elsewhere it is optional and checked when present (ADR-0076). A range that cannot be listed is code |
| Pull request body length (TSK-228, TSK-267) | `git.pr_body_max_words`, always warn | The words of the whole body as a reader sees it, with HTML comments left out and fenced blocks and tables counted. Over the key's number (1,000 by default; `0` turns it off) it warns, naming the count, the limit and the three largest `##` sections, and says to rewrite the body to its final state and link records. It follows `pr_sections` being active and never blocks |
| Pull request Summary shape (TSK-218) | `git.pr_summary`, warn | The one Summary section, under its mapped heading: one prose paragraph, then a list or a table, then at most one closing paragraph, read from the visible blocks only, so an HTML comment never supplies the lead or the list. It judges shape, never a word or sentence count (ADR-0071, notes of 2026-10-03 and 2026-12-23). Where a project sets block, it still runs at warn while a kept PR template is diagnosed, and a trusted automation profile skips it |
| Managed CI release digests (TSK-225) | `[scaffold_sha256]` in `.codeflow/project.toml`, written by `codeflow update --pin`; none by default | The archive each managed CI installer downloads must match the digest the target pins for its platform, whatever the release's own `sha256.sum` says, and must match `sha256.sum` too. A table from another version, a missing platform, a table declared or keyed twice or written in another TOML form, a table line other than a plain entry, and any escaped table name or key or multi-line string in the state fail closed. With no table the install checks `sha256.sum` alone and warns |
| Managed CI project setup (TSK-225) | `.codeflow/ci-setup.sh`, project-owned; none by default | The gates job and the shared script of the other templates source it under `set -eu` just before `codeflow test`, after any lowered-pin refusal. It is the project's own code with the gate's authority; doctor names its first command but does not audit it |
| Managed CI run record (TSK-1305) | the `Keep the gate's run record` step of `.github/workflows/codeflow-ci.yml`; 7 days | After `codeflow test`, pass or fail, the gates job uploads `target/codeflow-gate/*/run.json` as `codeflow-gate-<job>-attempt-<n>`, so the API returns each target's state, duration and captured output from its `outcomes` and `results`. The step never changes the job's result and warns when no record was written; edit or remove it in your copy, and `codeflow update` keeps the edit |
| Managed CI job timeouts (TSK-1150) | `jobs.<job>.timeout-minutes` in `.github/workflows/codeflow-ci.yml`; gates and candidate default to 45 minutes | Edit the job value for the project's setup and gate durations; `codeflow update` preserves project edits through its three-way merge. A project that already added the key keeps its value and gets one conflict proposal on its first update |
| Commit-time secret scan engine (TSK-412) | `git.secret_scan_engine`, builtin | The staged diff: the built-in patterns always, then with `gitleaks` the gitleaks release the managed CI scan pins, run only when its checksum and version match the pin, with the working tree's `.gitleaksignore` and `.gitleaks.toml`; a missing or mismatched binary is a finding at the `git.secret_scan` level. `pre-commit` scans plain and hand-concluded commits, and `commit-msg` scans a merge Git concludes itself (`MERGE_MSG`) under both engines ([policy reference](policy-reference.md#the-commit-time-gitleaks-engine)) |
| Managed CI project exception hook (TSK-294) | `.codeflow/audit-exceptions.sh`, project-owned; none by default | When the trusted commit holds it and the dependency audit finds advisories, the hook runs from an export of the trusted commit and prints the findings it accepts; the step passes only when it accepts every one. A pull request cannot accept its own findings, and the failure advice names the hook when it exists |
| Passed review date of a dependency exception | `ignoreUntil` of an `[[IgnoredVulns]]` entry in the trusted commit's `osv-scanner.toml`; managed GitHub workflow only | The entry still applies, and the dependency audit prints a warning with the `codeflow task new` line, due 14 days after the date; a person runs it. The step reads the file as TOML and leaves what it cannot read that way to osv-scanner. A new advisory, a failed or incomplete scan and an advisory whose `[[PackageOverrides]]` entry ended at its `effectiveUntil` fail the job only where `git.dep_audit` or `git.security_review` is `block`; the shipped `warn` reports them. Dates in a project's own register are judged by its own exception hook |
| Managed CI secret scan range (TSK-225, TSK-292) | the gitleaks job of `codeflow-ci.yml`; `git.secret_scan_inline_allow`, trusted | A pull request's own commits or a push's pushed range; the full history on a weekly schedule, on manual dispatch, for a push that creates the branch and for one whose previous tip is gone. Resolved commit ids and a final `--` keep a path named `HEAD` unambiguous. Exemptions come only from the trusted commit; its inline-allow key can be `never` to ignore every inline allow while keeping other trusted exemptions. Bounded diagnostics offer reviewed replacements for legacy remerge fingerprints only for readable two-parent commits after checking both paths, distinguishing one-parent commits, real `b/` paths and unreadable commits without rewriting exemptions |
| Local release state | `release.backend = "codeflow"` with `scripts/release.py`, for a project that adopted CodeFlow's release calculator | Pre-push runs the preflight for each pushed branch: warnings for a behaviour change with no pending entry and, with a PR draft, release-impact mismatches; a block only for a push that breaks a tree its base kept valid. `codeflow integrate` runs the structural state check in its test stage. Both say what was not checked against the host; `release.py check-local` gives the hosted verdict for an explicit range and body, and the pull request's `release impact` job stays the gate. `codeflow ci` reads the Release impact block with the calculator's parser, and both pass one shared fixture set. The release jobs live in the project's own workflow, never in the managed CI file |

| Refusal record and report | Behaviour |
|---|---|
| Ledger `refusal` event | each operation a git hook or session guard stops appends one to the clone's ledger, naming the plane, the effective level and the rules, never the command; a finding at warn stops nothing and is not written |
| `codeflow report ceremony` | reads the events with the merge history over a window of pull requests or dates |
| Pull requests per logical change | from the merge history |
| Record status pull requests | on their own row |
| Review rounds asked of the host | `unknown` when the host cannot answer; the one host-backed read of SPC-013 R-103 |
| Refusals | from the ledger; `unknown` before the clone began recording |
| Baseline | pull requests 568 to 644 in `docs/verification/ceremony-baseline-2026-09-28.md`; the release checklist compares each release's window with it |

Detail: [enforcement planes](architecture/enforcement-planes.md) and
[policy reference](policy-reference.md).

#### remote-protect-doctor

```yaml
id: CAP-008
name: remote-protect-doctor
area: engine
status: shipped
verified_by: ["cargo test remote::", "cargo test doctor::", "codeflow-cli tests/recall_remote_cli.rs"]
epics: [EPC-001, EPC-002, EPC-003, EPC-020, EPC-022, EPC-023, EPC-024]
adrs: [ADR-0006, ADR-0007, ADR-0025, ADR-0054, ADR-0081]
```

- `codeflow remote protect` writes GitHub rulesets it owns: one role moves
  the default branch, and pull requests with strict, pinned checks guard it,
  the integration lines and each other protected branch. It never weakens a
  rule and reports what the plan cannot apply.
- `codeflow doctor` runs twenty-seven health checks on the repository and the
  tools around it, including the default branch's host rules.

| Doctor check | Reports |
|---|---|
| Remote ref protection | a warning for each existing protected branch whose remote force-update and deletion protection is missing or cannot be verified; names the exposure when the push hook is skipped and the host settings or `codeflow remote protect` that clear it; separate from the merge-check assessment |
| Sandbox configuration (ADR-0088) | the text rule the exec guard applies in this project, decided by the hook's own function: strict with its reason, or relaxed by operator choice with the ref it was read from; a failure when the policy cannot be read or when a Claude write grant reaches the CodeFlow state root; otherwise a note |
| Git configuration includes | Included files that may be writable, and configuration the bounded reader cannot verify; include-file writes remain unguarded |
| Always-loaded instruction size | a warning when the `AGENTS.md` chain Codex loads for any directory, root to nested, exceeds Codex's instruction limit: `project_doc_max_bytes` from the project's `.codex/config.toml` when set, else 32 KiB |
| Reading sizes (ADR-0083) | the kernel and the per-task reading chain in bytes, each shipped skill and agent body and the always-loaded instruction set in lines, against advisory guidelines with a stated basis (500 lines for a body, 200 for the always-loaded set, 160 KiB for the chain, the kernel derived from the Codex limit), or a project's own `[reading]` values in `.codeflow/project.toml`: information within them, a note above them that names the detail to move behind a trigger, never a warning or a failure; a skill or agent description over the API's 1,024 characters warns; when the installed skills' read edges differ from the map the binary ships, the chain is information naming both versions |
| Orchestrator preflight (`--preflight`) | the evidence the orchestrator preflight reads: each standing seat's catalog binding and the project sandbox settings as configured, executables on `PATH` as observed (never run, except `codex` for the builder profile line), whether the installed Codex accepts the builder launch overrides and, under `codex sandbox` with the managed config from the main checkout root, whether they let a builder seat write both gate lock folders and the common `.git` objects and refs, and the live model, effort and enforced boundary as unavailable, since doctor cannot observe a running session. It exits 1 when Codex refuses the builder overrides or a builder write is refused, and says builder readiness is not established when the write probe gives no result |
| Permissions and the sandbox | a warning naming each gate directory outside the worktree (essential and full locks, and full-run evidence) that this process cannot write; when `SANDBOX_RUNTIME` is set it notes that, probes the network over HTTPS and checks the HTTP status, and reports a failed Codex sign-in probe as unconfirmed, quoting it, unless it says signed out |

Doctor leaves live interactive account and tool canaries to the harness
(ADR-0023).
Detail: [troubleshooting](troubleshooting.md) and [commands](cli.md).

#### security-redteam-review

```yaml
id: CAP-011
name: security-redteam-review
area: engine
status: shipped
verified_by: ["cargo test hooks::policy", "codeflow-core tests/manifest_consistency.rs"]
epics: [EPC-003, EPC-012]
adrs: [ADR-0016]
```

The duo develop flow includes a mandatory security and red-team stage
(ADR-0016).

- The CI `security-review` job runs `osv-scanner` for software composition
  analysis (SCA) over every lockfile ecosystem. It blocks only when
  `security_review` or `dep_audit` is `block`; the shipped default is warn.
- Secrets found by gitleaks always block, with exemptions read from the trusted
  commit.
- The unified `cf-review` skill (`references/security.md`, with `cf-reviewer` as
  the same-family fallback) runs a two-vendor adversarial security review inside
  the single whole-unit review pass. Its findings warn locally and force bounded
  rework, with the human merger as the backstop (ADR-0007).

Detail: [enforcement planes](architecture/enforcement-planes.md).

### Verify

#### test-gate

```yaml
id: CAP-004
name: test-gate
area: engine
status: shipped
verified_by: ["cargo test testing::gate", "cargo test testing::config", "codeflow-core tests/integration_testing_setup.rs", "codeflow-cli tests/test_gate_cli.rs", "cargo test testing::delivery", "cargo test testing::evidence"]
epics: [EPC-001, EPC-022, EPC-023, EPC-024, EPC-063]
adrs: [ADR-0021, ADR-0031, ADR-0085]
```

`codeflow test [--mode full|quick|essential] [--strict] [--since <rev>] [--all] [--only <targets>]`
runs the generic test engine against the targets in `.codeflow/test-config.json`
or a detected stack.

- With no stack detected it is a loud no-op that exits 0. `--strict` turns that
  into a non-zero exit for unattended callers.
- With a stack it is a real gate, re-run in CI. Coverage thresholds count toward
  the verdict (ADR-0021).
- Every run executes every eligible target: no local run record earns
  selection credit (ADR-0089). The [test-gate reference](test-gate.md)
  defines the fields a record holds.
- `codeflow test setup` fills absent configs and never auto-replaces populated
  ones.

| Pre-push case | Behaviour |
|---|---|
| The push set | `quick` names the targets with a `quick` mode; a manual run aliases it to `essential`, the lighter mode, when no target defines it |
| Every push | runs the push set, `codeflow ci` on the pushed range and no test-config target or `codeflow validate --docs`, blocking by default under `test_gate_on_push`; `codeflow ci` judges every pushed branch with the strictly validated `.codeflow/policy.json` at the destination default branch's advertised tip, a candidate destination authority, not the known pull request target, and that policy's `test_gate_on_push` decides whether and at what level the check gates the push, so a branch that loosens its own policy is refused before the push; a branch that carries its task (`task/TSK-NNN-…`) is held to the journey criterion rule (R-53) over its range, as its pull request is; for a head that shares history with that tip, its commit checks run over everything the head adds to the tip, whatever history the destination already holds or target a task record declares, so a branch on an integration line has the line's inherited commits judged by the default branch's policy too, stricter than the hosted job for a pull request into the line; a head whose recorded history shares nothing with the tip, such as a deployment branch, is never diffed against it: a fast-forward of an existing branch keeps its own new commits and a new branch keeps the commits the destination does not hold yet, under that policy, named not default-target parity, while a shallow clone (including a linked worktree), a graft, any ref under a replace-ref base or a commit-graph that disagrees with commit objects refuses the history check; ordinary commit-graphs remain allowed; no other branch is an authority, even a protected one, so a pull request into an integration line is judged locally by the default branch's policy and the host may differ; a policy there that this codeflow cannot read or validate refuses the push whether or not its range resolves; a default branch whose tip holds no policy file is judged by the shipped defaults; a destination that does not answer or a failed fetch refuses the push; a destination that advertises no branches is initialization, where no check runs, unless this clone still holds its tracking refs, which refuses with `git fetch --prune` (TSK-1077); the release preflight follows the working copy's gate; hosted CI is the enforcement; it blocks on what it can see, and the quick gate is cited when the pull request is made ready |
| Existing protected or `integration/` branch, fast-forward | the range starts at its advertised tip |
| Branch with a declared target | the merge base with that target's advertised tip, reading the target from the task record at the pushed commit; the hook names that target |
| Line rewrite, undeclared branch, unavailable target | the advertised-history fallback; an advertised target missing locally is noted |
| Unresolved range | named as left to CI |

| Full gate | Behaviour |
|---|---|
| CI suite placement (ADR-0097) | Each hosted event runs a declared set of suites. A push to an integration line starts no hosted run. A pull request into a line runs only the short checks (the secret scan and security review, provenance, and the policy check with commit standards and release impact), and while `main` is relaxed a pull request into `main` runs the same short checks. A push to `main` runs the secret scan, security review and `release state`. The full Linux suites, coverage included, the full Windows suites and the release gates run only on the daily run of `main`'s tip and on a manual dispatch. No run takes over another run's result, so a short run is never evidence of the full suites. Local full gates stay instrumented. [Where CI suites run](releasing.md#where-ci-suites-run) gives the table for each event and the workflows that apply it |
| Scheduling | a target may declare `requires`, `outputs`, `narrow` inputs and `exclusive`: producers and prerequisites run first, targets with no producer and consumer relation run in parallel up to `max_parallel`, a dependent of a red target reports "not run: prerequisite failed", and a missing or cyclic prerequisite fails the run before any target starts. The run names its candidate tree after the producers ran and fails when generation changed what Git tracks for a file: its bytes, its kind or its owner execute bit, or an added or removed tracked path (TSK-1554). When those are unchanged and the file reads, it does not compare owner read and write, group and other permission bits, setuid, setgid or sticky, so it does not enforce filesystem permission safety; setuid and access-permission changes can be security-relevant elsewhere. It also does not measure owner identity, ACLs, extended attributes or timestamps, does not see a change restored before the next snapshot, takes the owner execute bit from the index on Windows, refuses every tracked path that is not a link on a platform that is neither Unix nor Windows because the file kind cannot be classified there, still fails an owner execute change under `core.fileMode=false`, and can block reading a FIFO or some devices in place of a tracked file |
| Change-aware selection | withdrawn: every run executes every eligible target, since no local run record can prove a check passed when an agent session or the candidate's tests can write it (ADR-0089); `--since` narrows nothing and says so. Integration refuses incomplete runs, and summaries distinguish executed and skipped counts |
| Split across runners | `--only` runs the named targets and their prerequisites, so one gate can run as parallel CI jobs; a limited run is recorded as not complete, so no single part serves as a green base, and a name that is not an enabled target of the mode is refused before any target starts. CodeFlow's own CI runs its full gate as such parts behind one `codeflow gates` check: two landing parts, a release-tier job (the exhaustive prose oracle, the read benchmark and the present browser and binary-delta checks) and three coverage parts with their report, all of them only on the nightly schedule and on manual runs; `scripts/gate-parity.py` refuses a full-mode target that both paths leave out |
| Preflight | refuses before targets when the temp directory is not writable or a required tool is missing. Essential and full also refuse before targets when a lock cannot be taken; quick reports heavy refusals alongside its light results |
| Concurrency | heavy runs (essential and full gates, heavy quick targets, `codeflow reserve -- <command>`) share the host by capacity: each takes a free slot in the machine and repository lock folders, so gates in several worktrees and projects run at once and none waits for another. A run that finds more runs active than the host's job budget (cores lowered by available memory, or `execution.host_jobs`) starts with a smaller job count. `codeflow reserve` hands its command's programs a quarter of the processors as their number of jobs, at least one, or the number given with `--jobs`; a program's own option and the settings of `codeflow test` go before it. Only a target that declares `host_exclusive` runs alone; heavy work waits for it up to `--wait-seconds` (default zero). Quick runs light targets without a slot; projects can choose the default class of undeclared quick targets. `codeflow test --lock-status` reads holder records without starting work. On Unix a `codeflow test --mode quick` run under `codeflow reserve` uses the reserve's slot. An optional `execution.worker_budget` caps one run's jobs under the host budget and divides nested workers among its concurrent heavy targets. Two runs that write the same report or coverage file take turns on that target |
| Cargo | a gate that runs cargo warns about a `CARGO_TARGET_DIR` outside the worktree |
| Progress | each target prints a start line and a completion line on stderr |
| Result artifact | a full run writes a result bound to its revision, tree hash and config digest and copies it to `~/.codeflow/gate-runs/<repo>/<run-id>/`, outside any worktree, for pull request bodies to cite; every evidence write refuses links, junctions and planted names, and the copy refuses links, hard links and special files in the run folder (TSK-1044). CodeFlow's own gate runs the Rust suite once, instrumented, and its journey check reads that run's results |
| Killed gate on Unix | the slot stays busy until the target's process group exits, and a `host_exclusive` target's host lock stays held, so no heavy run starts beside it |
| Killed gate on Windows | the target's job object ends its process tree with the gate; if Windows cannot put a suspended target in that job, it ends the target and reports a failed test before the target command runs |

Detail: [commands](cli.md).

#### integrate

```yaml
id: CAP-005
name: integrate
area: engine
status: shipped
verified_by: ["cargo test integrate::", "codeflow-core tests/integrate_merge.rs", "codeflow-cli tests/integrate_merge_cli.rs", "codeflow-cli tests/acceptance_journey.rs"]
epics: [EPC-001, EPC-022]
adrs: []
```

`codeflow integrate <branch> [--into <target>]` is the sanctioned local landing
path for protected branches.

| Mode or rule | Behaviour |
|---|---|
| Default | under a file lock, rebases and fast-forwards |
| `--merge` | gates a no-fast-forward merge commit that preserves the reviewed source head and its acceptance binding; runs from a linked worktree |
| Both modes | advance only the local target ref after every stage succeeds; neither pushes |
| Gate-context token | lets the protected ref advance only through integrate or a human-merged PR |

Detail: [commands](cli.md) and
[enforcement planes](architecture/enforcement-planes.md).

### Remember

#### orient-session-summary

```yaml
id: CAP-007
name: orient-session-summary
area: engine
status: shipped
verified_by: ["cargo test workgraph::line_drift", "codeflow-cli tests/orient_cli.rs", "cargo test hooks::orient", "cargo test hooks::guidance", "cargo test hooks::session_summary", "cargo test status::", "codeflow-cli tests/hooks_cli.rs", "codeflow-cli tests/codex_hooks.rs", "codeflow-cli tests/init_e2e.rs", "codeflow-core tests/rule_reinjection_update.rs", "docs/verification/whole-flow-ui-isolation-canary-2026-07-26.md"]
epics: [EPC-001, EPC-004, EPC-023, EPC-025]
adrs: [ADR-0013, ADR-0044]
```

`codeflow orient` builds the session-start digest live: product, branch,
worktree, work counts, ADRs and gates. Its 30-line base guideline excludes
the complete [integration-line and open-epic inventories](session-orientation.md).
`git.line_sync_interval` optionally enables overdue reminders. The
`session-summary` SessionEnd hook records sessions for recall. Claude wires
both through `.claude/settings.json`; interactive Codex gets the digest
through `.codex/hooks.json` (ADR-0013).

Rules return after context loss and where a prompt needs them (TSK-128). One
advisory command, `session-orient`, is wired on `SessionStart` and
`UserPromptSubmit` and reads the event from the payload. Sizes are guidelines.

| Event | What it adds |
|---|---|
| Compaction, resume or Claude fork (source `compact`, `resume` or `fork`) | a short guidance block after the digest: the always rules by title, the "when you are about to" moments with their first pointer, and every skill and agent the tier installs, from the rule-map kernel and the scaffold manifest |
| A prompt that asks for a duration, a status or a complex explanation | one rule line, about 300 bytes |
| Any other prompt | nothing |

| Setting or host | Behaviour |
|---|---|
| `guidance.prompt_reminders` | defaults to `warn`; `off` or `allow` silences it; every path exits 0 |
| An older binary receiving the prompt event | prints its digest and exits 0, so a machine that has not upgraded loses the reminder, not the prompt |
| Claude and Codex | carry the text to the model |
| Grok Build 1.0.41 | has the events but ignores their output, so the Grok hook file wires only the guards |

`codeflow status` also prints a read-only cleanup inventory of linked worktrees
and unattached local branches (ADR-0044). Detail: [commands](cli.md).

#### recall-registry

```yaml
id: CAP-006
name: recall-registry
area: engine
status: shipped
verified_by: ["cargo test recall::", "cargo test registry::", "codeflow-cli tests/recall_remote_cli.rs"]
epics: [EPC-001]
adrs: [ADR-0046]
```

`codeflow recall [--all] "<query>"` searches project memory.

| Part | Behaviour |
|---|---|
| What it searches | ledger events, session summaries, ADRs, epics, tasks, frozen specs and capabilities |
| Search engine | bundled SQLite full-text search (FTS5); it discloses coverage gaps |
| Cross-repository view | from `~/.codeflow/registry.json`, a locked registry updated on every command run and read lazily at query time, with no daemon |

Detail: [commands](cli.md).

#### work-board-export

```yaml
id: CAP-018
name: work-board-export
area: engine
status: building
verified_by: ["codeflow-core tests/board_export.rs", "cargo test board::"]
epics: [EPC-064]
adrs: [ADR-NNNN]
```

`codeflow board export` writes one `board/v1` JSON document for the
repository: its goal, its epics and tasks, and the state of each task.

- Every state is calculated from Git, local test runs, review records and,
  online, the Git host. No person or model types a state, and the format
  has no field for one.
- A source that is missing or old gives `unknown` with a fixed reason key.
  A task whose record says `complete` with no merge found on `main` is
  marked `not_proven`.
- Each fact says whether another machine can see it: `repository`, `host`
  or `this_machine`.
- `--offline` starts no network or host process, and the same repository
  gives the same bytes. `codeflow board check` refuses a document with an
  unknown field or a digest that does not match.

Detail: [the board/v1 format](architecture/work-boards.md) and
[commands](cli.md).

### Delegate

#### cross-vendor-delegation

```yaml
id: CAP-009
name: cross-vendor-delegation
area: scaffold
status: shipped
verified_by: ["cargo test doctor::tests::test_check_delegates", "cargo test --test orchestration_contract", "codeflow-core tests/herdr_host_contract.rs", "evals/skill-triggers/test_triggers.py", "docs/verification/host-neutral-duo-canary-2026-07-15.md", "docs/verification/herdr-primary-consult-canary-2026-08-30.md"]
epics: [EPC-002, EPC-011, EPC-012, EPC-018, EPC-022, EPC-023, EPC-024, EPC-025]
adrs: [ADR-0005, ADR-0018, ADR-0023, ADR-0036, ADR-0054, ADR-0059, ADR-0077]
```

Consult or delegate a unit of work to another vendor's coding CLI at the
process boundary, each under its own subscription auth.

| Rule | Behaviour |
|---|---|
| Gates | CodeFlow's gates judge the output whoever wrote it (ADR-0005) |
| Transport | interactive only, stated once in `cf-model-orchestrator/resources/routing/transport.md` (ADR-0077): another family runs its own interactive CLI in a Herdr tab that `cf-herdr` hosts, Codex on its app-server; the Codex plugin is an optional fallback and tmux the last |
| Headless task execution | prohibited |
| Where delegates edit | only inside a worktree on a feature branch, under the same gates |

Detail: [delegation](delegation.md).

#### duo-model-orchestration

```yaml
id: CAP-010
name: duo-model-orchestration
area: scaffold
status: shipped
verified_by: ["codeflow-cli tests/work_cli.rs", "codeflow-core tests/manifest_consistency.rs", "codeflow-core tests/model_eval_contract.rs", "codeflow-core src/model_qualification.rs", "codeflow-cli tests/orchestration_contract.rs", "cargo test validate::docs::tests", "cargo test models::task::tests", "docs/verification/task-graph-verification-canary-2026-07-25.md", "docs/verification/design-direction-canary-2026-07-26.md", "docs/verification/design-language-appearance-canary-2026-08-01.md", "docs/verification/whole-flow-ui-isolation-canary-2026-07-26.md", "cargo test doctor::tests::test_check_delegates", "docs/verification/grok-host-duo-canary-2026-09-07.md", "cargo test workgraph::redaction", "codeflow-cli tests/ci_cli/acceptance_fix.rs", "codeflow-cli tests/ci_cli/cancelled_standalone.rs", "cargo test workgraph::lifecycle", "cargo test workgraph::record_text", "codeflow-cli tests/record_lifecycle_journey.rs", "cargo test -p codeflow-cli --test models_cli", "cargo test -p codeflow-core --test model_catalog_surfaces", "cargo test -p codeflow-cli --test models_managed_catalog", "cargo test -p codeflow-cli --test models_design_authority", "codeflow-cli tests/acceptance_cli.rs", "codeflow-cli tests/acceptance_journey.rs", "codeflow-cli tests/release_line_cli.rs", "codeflow-cli tests/feedback_cli.rs", "cargo test feedback::tests"]
epics: [EPC-002, EPC-003, EPC-004, EPC-005, EPC-008, EPC-009, EPC-011, EPC-012, EPC-017, EPC-018, EPC-020, EPC-022, EPC-023, EPC-024, EPC-025]
adrs: [ADR-0015, ADR-0018, ADR-0023, ADR-0024, ADR-0025, ADR-0028, ADR-0030, ADR-0032, ADR-0034, ADR-0035, ADR-0040, ADR-0041, ADR-0042, ADR-0043, ADR-0044, ADR-0045, ADR-0046, ADR-0051, ADR-0054, ADR-0055, ADR-0060, ADR-0069, ADR-0084]
```

`/cf-model-orchestrator` is the host-neutral entry for routed repository work.
Touched paths decide what is routed:

- adopter-facing paths
- research that will drive such a change
- plan, design, security or irreversible work

It selects the smallest complete outcome mode, so research or planning work
stops before implementation. Planning, review and batch landing follow
[how work moves to main](delivery.md) (ADR-0076).

Both seats independently discover from the same immutable brief before either
sees the other's findings. Claude then drafts the one plan, Codex (or another
family when Codex is unavailable) challenges it, and both approve one version
before implementation.

Material product or visual work also records a `DESIGN_INTENT` in that plan
(ADR-0043, ADR-0051).

The work records a plan produces are judged by one core (SPC-013):

| Work record rule | Behaviour |
|---|---|
| Planning anchor | `codeflow work start` checks the anchor of the task the branch carries on any work prefix except `plan/` and `integration/`: the epic's planning change, or the record at head for a standalone task whose record arrives in its own pull request; CI applies the same read-only merge-base check once per pull request, and the per-commit hook no longer does. Both report at the `git.work_planning` level, `warn` by default or `block`. Old behaviour kept for compatibility, not for new work: a reviewed but incomplete predecessor is accepted, only through `--on TSK-NNN@<sha>` at its tip, reviewed directly or followed only by changes to its own record's status and Closeout |
| Unlanded standalone cancellation | A `plan/` range can add one standalone task record at `cancelled`, absent from the merge-base, with its Closeout reason and scope and `Task: TSK-NNN`. CI and pre-push accept the planning amendment without a start claim; the range stays inside `project-management/`. See [troubleshooting](troubleshooting.md#a-cancelled-standalone-task-has-no-planning-anchor) |
| Record redaction (ADR-0084) | `codeflow task redact` preserves acceptance results and review provenance while replacing criteria or acceptance wording; CI and pre-push require a record-only range with the original digest and a separate redaction review. Superseded blocks remain usable for later completion. See [delivery](delivery.md#acceptance-waivers-and-redactions) |
| Pull request class | with tracking on, `codeflow ci` classifies every pull request as tracked, a planning amendment of the epics its `Task:` line names (records, plans, docs, exact document index files declared by `git.document_indexes` on the target, and the `AGENTS.md` project section, ADR-0078; product and watched paths stay excluded), an epic's integration line, a [secret-scan exemption](policy-reference.md#secret-scan-exemption-pull-requests) adding or modifying only the regular file `.gitleaksignore` without a mode change, or an automation profile; one that names more than one task, or another than its branch, draws a warning by default (`git.pr_one_task`) and is judged by its branch's task, else by the first one named, except that a secret-scan exemption is then refused; one that names no task and no epic on a branch that carries none draws a warning and is judged as code, so docs-only work passes and product work blocks without a task whose journey criterion covers it, while a release range, an `integration/` branch and a change covered by a secret-scan exemption are still refused without one; a task may change only its own criteria, which CI prints for the reviewer, or, in a range of planning records only, the wording of a completed standalone task's criteria when it names that task or its follow-up (ADR-0080) |
| Readiness | one readiness core judges a task for `work next`, `work claim`, `work start`, `status`, `orient` and CI; `work next` lists ready tasks by the `first` mark a person sets with `work first`, then by the feature's place (an epic's `place`, lifted by an earlier feature that waits on the task), then by how many open tasks wait on them (most first), then by id, and reports the place, the mark and that count in text and `--json`, while other states keep their id order; the name in a mark is the one the caller gives and is shown as "named by the caller", unchecked; a record it cannot read is left out and named, and the exit is 1 |
| State words | text output shows each state with one cf-ui sign and label (To do, In progress, Waiting for others, On hold, Merged, Done, Cancelled, Record error) from `ui/look/states.json` and `ui/look/terminal.json`, coloured on colour terminals and plain under `NO_COLOR` or when piped; `--json`, Markdown, record files, and arguments keep the keys. [The table](capabilities/CAP-010-duo-model-orchestration.md#readiness) |
| Claim base | Claim fetches and chooses the target's live tip. Old behaviour kept for compatibility, not for new work: when a completed code predecessor is only on one other line, it chooses that line's tip. Git stores the fixed base independently of the ledger; start fetches and checks containment, preserving the planning anchor. Missing shared planning or two unmerged sources require line sync. CI warns until the head contains its target's current tip. [Command details](cli.md#verify-notes). |
| Claim scope | local branches, `origin`, the target's fetch remote and `git.claim_remotes` count as advisory claims; branches on other remotes remain information in `work next` and `work claim`, without making a task active or conflicting |
| Branch name words | `work claim` and `epic new --integration` leave the words in `git.branch_name_omit_words` out of a generated branch name and say which ones, so a sandbox that refuses a file by its name cannot make the ref unreadable. `doctor --check repo-integrity` names a ref, reflog or tracked file this process is refused, `status` names a refused ref or reflog, and both say that this is not evidence of damage |
| Record status | `task status`, `epic status` and `spec status` move records only by legal transitions; the same judge rules on hand edits (`validate --docs --since <ref>`) and on each record a pull request changes |
| Deliverables | a task record lists each output and its home as a path in the project's structure under `## Deliverables`, after its Description, and an epic names the homes its tasks write or points to the project's structure authority; `validate --docs` warns, and never blocks, about an open task with no filled section and no path in its Description, and never reads a complete or cancelled record for it. The warning is advisory, so it errs toward silence: any token with `/` or `\` that is not a URL, a version or a slash word such as and/or counts as a path, as do a file name with an extension, a local link target and a common extensionless file such as `README`; in the section, a heading, an empty or checkbox-only item, `TODO` or the template's `<output>` and `<path>` count for nothing |
| Outcome | a task or epic states under `## Outcome`, between its Description or Summary and its Deliverables, one line saying what someone can do once it lands ("after this merges, <who> can <do what>"); an epic also carries its own `## Deliverables`. `validate --docs` reads the adoption marker `outcome_present_uids` in `.codeflow/project.toml`, which `codeflow update` writes once (and a fresh `codeflow init` writes empty) with the uid of every task and epic present then: an open record not listed and without a filled section is refused, a listed one warns (a filled line has a word beyond the template's tokens and words in its visible text, and a template token in it must be in a code span: a raw one, including an escaped, entity-encoded or respaced one, leaves it unfilled), a project with no marker only warns, and a complete, cancelled or archived record is never read for it. An open epic not listed that names no Deliverables warns. `codeflow ci` judges the list against the target's file: a change may keep or drop listed uids, never add one or remove the marker, except the adoption write into a target with none. See [the adoption marker](policy-reference.md#the-outcome-adoption-marker) |
| Operator feedback | at the full tier, `codeflow feedback new` issues an `FB-NNN` from the shared registry for feedback that sets a standing rule, declines or reorders planned work, or spans several units, one file per item with the operator's words verbatim; `feedback status` moves it only by its table (received, placed, closed, declined with the operator's confirmation, superseded); `validate --docs` fails a malformed item and warns about a stale written index; `status` counts open items and `recall` searches them |
| Completion and release | a completion is bound to the reviewed commit, at a batch landing at the commit that introduced its block; on a release branch each change is judged where it was introduced. After the review, only the record's status and Closeout may change, apart from one landed planning move of its epic that a clean merge of the target brings: the `epic_id` line and plain added lines outside the criteria, acceptance blocks, Deliverables and Closeout, made by one commit on the first-parent line of the target tip the run is judged against, with the new epic landing on the same line; the task branch's own commits never count as that commit, and on an amendable range (a line pull request into `main`, a push to the line, a root-branch range or a planning amendment) the range head is also a trusted tip, so that head is the move's authority (TSK-1320). A sync of `main` into a line accepts a task's home that `main` moved only when every move since the line's merge base with `main` is a reviewed planning merge of records on `main`'s trusted first-parent history, and the line already names the last move's home or, for a `todo` or `blocked` task, has not changed its copy; a later change on `main` never clears a refused move, and every refused record is named (TSK-1378) |
| Release integration workflow | CodeFlow's own workflow imports verified epic-line tips into the release branch; it is not a task pull request gate and is not installed for adopters |

Detail:
[duo model orchestration](capabilities/CAP-010-duo-model-orchestration.md).

#### model-binding-evaluation

```yaml
id: CAP-013
name: model-binding-evaluation
area: scaffold
status: shipped
verified_by: ["codeflow-core tests/model_eval_contract.rs", "codeflow-core model_qualification + doctor::tests::model_bindings", "evals/model-artifacts/test_eval_kit.py", "codeflow-cli tests/live_eval_pack.rs (with the live delivery holdout checked out)", "cf-evaluate-model scripts/test_fake_effects.py + test_configure_fake_endpoint.py + test_security_sim.py", "codeflow-cli tests/init_e2e.rs", "evals/model-artifacts/test_retention_pack.py", "codeflow-cli tests/retention_pack.rs", "docs/verification/model-role-layered-verification-diagnostic-2026-07-25.md", "docs/verification/model-role-quality-diagnostic-2026-07-26.md", "docs/verification/design-language-appearance-canary-2026-08-01.md", "docs/verification/whole-flow-ui-isolation-canary-2026-07-26.md", "cargo test -p codeflow-cli --test models_cli", "cargo test -p codeflow-core --test model_catalog_surfaces", "cargo test -p codeflow-cli --test models_managed_catalog"]
epics: [EPC-003, EPC-004, EPC-005, EPC-008, EPC-010, EPC-011, EPC-012, EPC-017, EPC-018, EPC-020, EPC-022, EPC-023]
adrs: [ADR-0027, ADR-0032, ADR-0034, ADR-0039, ADR-0041, ADR-0042, ADR-0044, ADR-0054, ADR-0055, ADR-0060, ADR-0069]
```

`/cf-evaluate-model` qualifies a new model or version, native harness release,
permission profile, or material CodeFlow instruction change as the complete
system users will run. The standard and full skill carries:

- stable requirement IDs
- balanced regression and capability cases
- a native-interactive run protocol
- a standard-library tool for validation, scoring, baseline comparison and
  fail-closed cleanup

Focused diagnostic packs do not qualify a model binding.

| Evaluation part | What it does |
|---|---|
| `guidance-retention` pack | uses the scripted multi-turn case kind: the fixture supplies warm-up turns and only the probe turn is graded. Three hard probes (a landing time asked for in a plan, a status report, a multi-part explanation) and their paired negatives each run in a fresh arm and an after-compaction arm on the Claude host. Offline checks prove the kit, not live behaviour |
| `expected.files` and `expected.effects` | `eval_kit.py grade` checks them against the work a session left. This does not prove CLI use, readiness checks or review before completion; those need the harness's own record of the session (TSK-116) |
| Graded suites | live outside the shipped kit and binary: a public development suite in `evals/grader-dev/`, and the live delivery holdout of SPC-013 R-105 on a private archive ref that is never merged, recorded in `evals/holdout.json` |
| Trial results | a timed-out or errored session is kept and graded as a failure, and a pack result keeps every trial (TSK-111) |
| Qualification tooling | `evals/qualification/` uses the kit's isolated HOME, TMPDIR and CODEFLOW_HOME, records the exact requested launch flags and compares metadata snapshots of declared directories: a new, changed or removed entry or an incomplete read invalidates the observation. It does not observe writes outside those directories. Its judge controls cover process-round and R-105 evidence; native judge calibration and subject trials stay separate from tooling tests |
| Closeout fixture | creates the clean landed, dirty active and unmerged worktrees its inventory describes |

Detail: [model and harness upgrades](model-upgrades.md).

#### transport-neutral-delegate-lifecycle

```yaml
id: CAP-014
name: transport-neutral-delegate-lifecycle
area: engine
status: building
verified_by: ["cargo test delegate::", "codeflow-cli tests/delegate_cli.rs", "codeflow-cli tests/delegate_pty_stress.rs", "cargo test doctor::tests::test_delegate_roundtrip", "docs/verification/delegate-lifecycle-canary-2026-07-23.md", "docs/verification/delegate-lifecycle-canary-2026-07-24.md"]
epics: [EPC-002, EPC-019]
adrs: [ADR-0036, ADR-0037]
```

`codeflow delegate init|arm|wait` and the `hook delegate-turn --state-dir` mode
drive a delegated harness turn through durable, owner-only protocol records
instead of tmux signalling.

- The binary never launches a harness or delivers a prompt. The host does both,
  and the current event adapter is Claude hooks.
- `arm` records one turn as the SHA-256 of the exact prompt bytes. Acceptance
  requires a matching `UserPromptSubmit`.
- `wait` has a stable exit contract.
- Poison is durable. Recovery is a new run in a fresh directory.

| Background task notice | Check |
|---|---|
| Admission | a task the turn backgrounds, such as a Workflow or a background Bash command, can finish after the turn's Stop, and Claude Code then submits its notice as a new prompt; the hook admits it without an armed turn only as a continuation of the current turn |
| Prompt hook | the prompt is exactly one `<task-notification>` envelope, the turn stopped with no other continuation open, and the transcript shows the tool call that launched that task within the turn or one of its continuations; the record under `turns/<turn>/continuations/<task>/` keeps the notice's `prompt_id` and the SHA-256 of its bytes |
| Stop carrying that `prompt_id` | Claude Code 2.1.283 gives the prompt hook nothing that tells a real notice from typed text, so the proof waits for this Stop: the transcript must record the prompt with origin `task-notification`, `promptSource` `system` and `turnOrigin` `task_notification`, bytes matching the digest, and an earlier queue enqueue of the same bytes |
| Failure | a typed copy, a changed body or a missing entry poisons the run and writes no result |
| Residual risk | the model may act on a forged notice within that continuation turn; the check keeps it from being recorded as a clean result |

The status stays building while broader native-platform and stress evidence
is open. Detail: [delegation](delegation.md).

### Present

#### opt-in-documentation-portal

```yaml
id: CAP-015
name: opt-in-documentation-portal
area: scaffold
status: shipped
verified_by: ["codeflow test --mode full --strict", "cargo test scaffold::portal", "cargo test validate::portal", "codeflow-core tests/manifest_consistency.rs", "node --test docs-portal/tests/adapter.test.mjs", "node --test docs-portal/tests/folder-name.test.mjs", "npm run build --prefix docs-portal", "codeflow validate --portal docs-portal", "docs/verification/tsk-009-docs-portal/", "docs/verification/tsk-020-portal-ownership.md"]
epics: [EPC-005, EPC-007, EPC-013, EPC-014, EPC-016, EPC-017, EPC-022, EPC-023]
adrs: [ADR-0048, ADR-0058]
```

- `codeflow portal setup --path <repository-relative-directory>` explicitly
  adopts the pinned Starlight and Pagefind repository guide. Ordinary
  initialization never installs it.
- Setup preserves user-owned configuration. Runtime drift or a collision stops
  all portal writes.
- `codeflow portal transfer --confirm` hands runtime maintenance to the project.
- The adapter generates pages, Markdown twins, `llms.txt` and search output from
  one clean committed snapshot. It fails closed rather than publish mixed
  content.
- `codeflow validate --portal` runs no project code, writes nothing and checks
  the generated evidence.

Detail: [opt-in documentation portal](capabilities/CAP-015-opt-in-documentation-portal.md).

#### interactive-presentation-review

```yaml
id: CAP-016
name: interactive-presentation-review
area: engine
status: building
verified_by: ["cargo test -p codeflow-present", "cargo test -p codeflow-cli --test present_cli", "npm run check:browser --prefix crates/codeflow-present/web", "codeflow-core tests/manifest_consistency.rs"]
epics: [EPC-005, EPC-014, EPC-016, EPC-020, EPC-022]
adrs: [ADR-0049, ADR-0050, ADR-0052, ADR-0053]
```

`codeflow present` turns a closed, versioned JSON and Markdown document into
one bounded local review surface with anchored feedback.

- The standard and full tiers supply the `cf-present` authoring skill and its
  schemas.
- The runtime serves an authenticated loopback-only page to an isolated browser
  profile. It keeps immutable revisions and append-only feedback in
  owner-private state, and it retains ambiguous state rather than deleting it.
- The `diagram` block was removed with Mermaid. New input carrying one is
  refused with its conversion named. A revision stored with one loads read only,
  with a notice and its escaped source.

Task TSK-010 took over the full native platform and browser matrix from the
cancelled TSK-007. The status stays building until task TSK-348 brings the
narrower proof still open: native Windows, WSL2, and Firefox on macOS.
Detail: [present architecture](architecture/present.md) and
[present guide](present-guide.md).
