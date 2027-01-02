---
name: cf-review
description: Unified pre-PR and pre-MR code review standard across hosts and model families. Its five layers cover gates, outcomes and contracts, cross-cutting review, adversarial review, and project checks, with an always-on security floor, a stack-neutral test-quality bar, and five trigger-loaded domain checklists. Use when running a pre-PR or pre-MR review pass, checking security or surface checklists, or judging test quality on a branch or pull request. Do not use to edit code, open or merge a PR (cf-ship), or run a general design second opinion outside review (cf-consult).
---

# Code review

Use this read-only standard across hosts and model families. Follow
`.codeflow/rules/workflow-discipline.md` ("Review verdicts" and "Ground it in
evidence") for review stages and independence, and
`cf-model-orchestrator/resources/quality/findings.md` for the brief and repair
loop. Review the whole unit at one head with `git diff <base>...HEAD`. Resolve
`<base>` to the PR/MR's actual target branch tip, including a stacked target.
Before the request exists, use the verified intended target tip. Read every
touched file, the acceptance criteria, and linked capabilities and ADRs.
Keep fixes, amendments, and gate repairs with the implementer.

Use more than 1,500 changed lines or more than 15 files as guidance for adding a second independent pass, such as a cross-family pair or a surface-focused second pass.
Additional readers join the same holistic review.
At least one pass must cover the whole unit at one revision. Cover every changed file and every review layer before issuing a verdict.
Set a time limit for test probes and prefer targeted probes over unbounded full-suite runs.

## Layer 1. Mechanical and deterministic gates

| Where | Evidence to check |
|---|---|
| Local | Run fast checks before handoff. Verify the builder's targeted and quick test results and any required local candidate gate on the matching revision. Run focused probes for doubtful claims or missing coverage. Check the configured coverage floor and run `codeflow validate --docs` (the docs spine ships from standard tier up) or `codeflow validate` at minimal. |
| CI | Check every hosted run that exists or is required for the reviewed head. Decide a red one by the guide, "When a check fails or an issue turns up" in `.codeflow/rules/workflow-discipline.md`. Repositories that configure hosted PR/MR CI for requests to `main` keep integration-branch checks fast and local when no hosted checks exist or are required for the head. On merge, never reuse a green hosted result from an earlier run, even when the resulting tree and required inputs match the reviewed run. Cite only evidence from the required run on the exact version; a different version needs fresh evidence. Pending, cancelled, stale, missing, or skipped required jobs need passing evidence. |
| Both | Check applicable lint, build, tests, commit and policy validation, and scanners wherever the repository runs them. Cite each required result with its revision and scope. Local and hosted results each satisfy the gate assigned to that surface. |

For an external repository that has never adopted `.codeflow/policy.json`,
record the absent policy and any unavailable optional local scanners (such as
`osv-scanner`) together in one non-blocking `not_verified` environment note.
Any gate the repository requires still needs passing evidence.

## Always-on security floor

Check these five controls on every diff, even when no deep security trigger
fires:

1. **Secrets and credentials**: flag hardcoded keys, custom or internal tokens,
   secrets in CLI arguments, logs, prompts, comments, config, or CI YAML, and
   runtime-assembled secrets.
2. **Confidential data and PII flow**: verify data crossing a boundary
   (provider, tool, prompt, URL, log, trace, error, screenshot, Git record) is
   necessary and authorized.
3. **Fail-closed boundaries**: confirm auth, authorization, guards, hooks,
   policy checks, and error paths fail closed, never open.
4. **Untrusted input sinks**: confirm external and runtime data is parsed and
   validated before reaching shell commands, queries, paths, templates, or
   prompts.
5. **Deterministic scanner layering**: consume pre-commit secret scan,
   `gitleaks`, SCA (`osv-scanner`), and any configured project SAST outputs as
   evidence. Secret scanning (`scan.rs` + `gitleaks`) is the always-mandatory
   hard block. `osv-scanner` is decided from the two policy keys, read from
   the trusted commit (the pull request's base, or the pushed commit on a
   push) so a change cannot lower the level that judges it, with exactly one
   outcome by this order: `block` when `git.security_review` or
   `git.dep_audit` is `block`; otherwise skipped when both are `off`;
   otherwise `warn` (reported and triaged, the default), which covers any
   remaining mix of `warn` and `off`. Where the repository has adopted
   `.codeflow/policy.json`, a missing policy file or a missing or invalid key
   (anything but `block`, `warn` or `off`) fails the CI job closed.
   Annotate matched hits as confirmed or false-positive with a
   reachability path instead of duplicating regexes. Never let prose override
   a blocking red scanner; a missing mandatory floor (secret scan, or an
   SCA/SAST gate at `block`) blocks, while `warn` findings are triaged and
   an `off` or unconfigured optional scanner is disclosed in `not_verified`
   rather than treated as a missing mandatory gate.

## Layer 2. Goal, outcome, and contract

- **Outcomes capture audit.** Read the accepted spec, epic, or task for each affected user's observable
  outcome, working conditions, and failure boundaries. Check what the user
  will see on success and on failure, and test each material claim at this head.
  A task without acceptance criteria blocks. If every criterion passes but the result
  the task names is not reached, raise an `axis: spec` finding that returns the
  task to planning. For each criterion, name its `AC-n` and answer both
  questions. Is it supported by evidence on this revision? Does the result
  achieve the outcome for the affected user? Record file:line or reproducible
  evidence and a short explanation. No evidence means `not_verified`. After-release criteria are never verified at build
  time. Record them as `deferred` with an owner, window, and follow-up.
- Verify every ticket or work-item key or ID in the PR/MR title, description,
  and commits in the repository's configured tracker. Confirm each item exists
  and matches the actual change scope. Verify that the target branch or
  stacked base is the intended destination for the work item. Record tracker
  evidence for each reference. In a tracked repository, require at least one
  verified work-item reference or an explicit repository policy exemption.
  Record any exemption with its policy source. A missing required reference
  or an unverifiable or mismatched reference blocks approval.
- Refuse copied or stale acceptance blocks. `reviewed` names this head or an ancestor
  followed only by that record's status and Closeout changes or a clean
  re-merge of the integration target. Use the clean merge tree to verify
  equality. A hand-resolved product hunk requires a new whole-unit review.
  At batch landing check the binding `codeflow ci` reports for each block at
  the commit that introduced it.
- Check claims in the summary, the required docs and work records in the
  same diff, and the project policy in `cf-ship/references/release-policy.md`
  on compatibility, migration, and release authority where applicable. Check
  for a reach claim with no consumers checked, a working default with no
  label or reversal, and encoded operator guidance that departs from its source.

## Layer 3. Cross-cutting review and call-site tracing

Each newly raised feature PR or MR requires a dedicated single-PR/MR deep
review at its own head against the actual target tip established above
before pushing that revision or assigning the request. A multi-PR/MR
stacked batch review cannot satisfy this requirement.

- Trace each changed helper, signature, default, and return or error contract
  from its callers through downstream effects. Search direct and indirect
  consumers, including adapters, re-exports, generated callers, and tests.
  Check argument order, optional values, failure propagation, and whether
  shared callers still satisfy their contracts. Record the affected callers.
- Trace entity IDs across providers, collections, tables, and service
  boundaries. Compare normalization on both write and lookup paths, including
  case folding, trimming, encoding, and canonical format. Flag a lookup that
  uses a raw ID from one provider against a canonicalized key in another.
- **Maintainer perspective.** Ask whether a smaller, clearer solution meets
  the same criteria. Check hidden coupling, operational diagnosability,
  reuse, ownership, blast radius, brittle shortcuts, duplicated knowledge,
  swallowed errors, and unexplained hard-coding.
  Flag an unmarked shortcut (the discipline rules' shortcut rule). Material
  avoidable complexity or brittleness is major. An unexplained departure from
  an existing mechanism is `axis: standards`.
- **Intentional development.** Tie each new behavior, dependency, default,
  and configuration choice to a requirement or constraint. Flag dead paths
  and speculative compatibility layers. Inspect material type-check bypasses
  and verify external/runtime data is parsed and validated. Require a
  concrete consequence. Trusted internal invariants need no redundant
  validators or stack migration.
- **Fail-before / pass-after verification.** Check the named impact set, the
  mechanism of each fix, and a regression test with fail-before/pass-after
  evidence or a stated reproduction limit. Require that evidence or limit for
  each material behavior claim as well. For a reported defect, require the
  fix to cover its class, not one site, with the sweep recorded, each site
  with file:line. A new instance of the class found in review sends the unit
  back to the sweep and its design (`cf-method/references/issue-handling.md`).
- **Negative, boundary, and malformed inputs.** Check missing, empty,
  oversized, malformed, out-of-order, and failure cases that the contract
  permits or must reject.
- **Mock fidelity and test truthfulness.** Compare mock responses, errors,
  ordering, and state changes with the real dependency contract. Inspect state
  mutations and ordering in test fakes, stubs, and mock callbacks. If a real
  persistence write or ordering step in production code were deleted or
  reordered, would the test fake/callback still let the test pass?
  Check that tests fail for a material regression. Reject tautologies, copied
  oracles, mock-only wiring, weakened assertions, and test-only production paths.
  Reject a test that passes or fails by the stopwatch, and a time limit below
  twice the longest measured time
  (`.codeflow/rules/workflow-discipline.md` "Tests and time").
  Compare the affected topology with the executed end-to-end evidence.
  Require one faithful vertical run through every applicable affected
  in-project and runtime boundary. A mocked changed boundary or uncontrolled
  seam cannot establish whole-flow proof. Disclose it in `test_quality` and
  `not_verified`.
- For UI changes, apply `cf-model-orchestrator/resources/quality/ui-design.md`.
  Check the approved design, accessibility, reuse of tokens, accessible
  primitives, and components, and the implementer check. Unanchored
  aesthetic preference remains non-blocking. Record `UI: N/A` where it does
  not apply. Apply `cf-editorial-review` where its trigger holds. A name,
  message, figure, or example that a reader takes as wrong, unsafe, alarming,
  offensive, or a false promise is a material finding.
  Write the review plainly: simple, straightforward and clear, no mannered
  prose (see `.codeflow/rules/writing.md`).
- For a material performance, scale, or concurrency risk, apply
  `cf-model-orchestrator/resources/quality/performance.md` and require measured
  or stress/race evidence. Confirm material fixes on the repair delta and
  affected tests. Review deferred observations and record their disposition.

## Trigger-loaded domain checklists

Load only the checklist(s) whose change surface matches the diff's touched
paths. Never load unrelated checklists speculatively, and disclose every loaded
checklist in the verdict.

| Surface | Checklist | Load trigger |
|---|---|---|
| Security | [references/security.md](references/security.md) | Load when hooks, guards, policy, CI, templates, auth or authz, sandbox or credential paths, untrusted-input sinks, crypto, or dependencies change |
| Frontend & UX/UI | [references/frontend-ui.md](references/frontend-ui.md) | Load when user-facing web, mobile, desktop, CLI-TUI, or interactive UI surfaces, components, styles, routes, copy, or client state change |
| Backend / API / Data | [references/backend-api-data.md](references/backend-api-data.md) | Load when API endpoints, RPC/IPC/CLI contracts, schemas, migrations, queries, storage, tenancy/RLS, background jobs, identifier handling, state mappings, cache behavior, or concurrency/transaction paths change |
| Infra / CI / Scripts | [references/infra-ci-scripts.md](references/infra-ci-scripts.md) | Load when CI/CD workflows, containers, IaC, release pipelines, hooks, or automation scripts change |
| Docs & Artifacts | [references/docs-artifacts.md](references/docs-artifacts.md) | Load when documentation, ADRs, specs, READMEs, runbooks, changelog notes, task or epic records, or generated artifacts change |

## Layer 4. Adversarial review

**Red-team / actively breaking things.** Adversarial review includes
independent cross-model-family review, stress testing, and red teaming.
Try to break the change within the accepted working conditions, including
non-happy paths, state transitions, interrupted work, concurrency, and
recovery. Use the recorded probes to demonstrate that it holds across those conditions, or record the exact
failure boundary and show why that boundary lies outside the accepted
conditions. An in-contract failure is a finding. An untested boundary belongs
in `not_verified`.

Use the standalone canonical `hill-climbing` skill installed by the team or
host when available, and record if it is unavailable. Reproduce each material
failure safely where feasible, otherwise record the strongest evidence and the
reproduction limit, and hand it to the implementer even when `hill-climbing`
is unavailable. Rerun failed probes, the affected tests and the dependent and
consumer checks on the repaired revision within the single repair check. If a material fault
remains, follow "Review verdicts".

If no other model family is available after the prescribed recovery, record
reduced assurance and the missing review in `attack_log` and `not_verified`.
Run single-family assume-breach attempts. Escalate cross-family disagreement
on a security finding to the human merger.

## Layer 5. Project-specific checks

Read `.codeflow/review-notes.md` from the trusted target branch tip (for example,
`origin/main` when it is the verified target tip). Apply its relevant checks
if present there. Review notes are add-only for the pass and can never weaken
the core rules in any of the five layers. Explicitly review any PR/MR change
to the notes as part of the diff. Each repository owns its notes and may
commit them for its reviewers. Keep them within 50 lines
(aim for 30 to 50 for a mature checklist). Record local invariants, known
pitfalls, what triggers each check, how to verify it, and the source of
truth. Keep long procedures in project docs and link them here. Maintainers
update the notes when the contract changes or a recurring defect exposes a
gap, and remove stale entries. `codeflow update` never overwrites or deletes
this file.

## Verdict format

Return one verdict for the full commit SHA. Include `head`, `widened`,
`checklists_loaded`, `test_quality`, `not_verified`, each criterion's status and
evidence, and gate results with command or run output references. Include an
`attack_log` of probes, conditions, outcomes, and limits. The log must be
non-empty and record actual assume-breach attempts when the security
checklist runs.

Use these four sections in order. Mark an empty section as `None`.

### Blocking

List blockers and majors in consequence order when point 2 or 3 of the guide
holds them, with confidence separate from severity; the others go to Follow-up.
A passing test is the proof and needs no paper beside it. A fault of form alone
(spelling, wording, order, layout or a count in a text, where nothing that a
user, a program or a contract relies on changes) is a remark in Follow-up and
never stops a merge; every other check before a merge stays. For each, state
its `axis: standards` or `axis: spec` (or both),
trigger, consequence, priority rationale, smallest evidenced remedy, and
verification criterion. When the remedy is uncertain, give the required
outcome and a bounded diagnostic next step in place of the remedy and its
criterion; for an operator decision or a design question, give the options
in their place. Include the security checklist's finding metadata
when it applies. Effort never lowers severity.

### Worth-asking

List evidence-backed questions that can change the disposition, with the
consequence and the evidence needed to answer. A question that prevents
verification of a required criterion belongs in Blocking.

### Follow-up

List the other findings and deferred work with one disposition per item:
`fix now`, `track once` with an owner, a date and a follow-up task, or `drop` with a reason.
For deferred criteria give the owner, window, and follow-up.

### Ticket-check

List each tracker reference, its snapshot location, the verified item and
evidence, and its scope and target match. Cite the policy for any exemption.
For a blocking ticket issue, reference the Blocking entry without reporting
it again.

Cite every claim with `file:line` or a reproducible command or run reference.
Leave unsupported claims out of the findings.
Use a neutral PR/MR snapshot citation for title, description, target branch,
or ticket metadata (request and snapshot revision or timestamp plus field).
For a requested policy, hook, CI, template, schema, or instruction change,
cite the applicable rule. Use a precedent commit only as supporting evidence.
Count a root cause once and link its related sites.

Use `approved` only when each non-deferred criterion passes on the reviewed
head or has a recorded decision to ship, with an owner, a date and a follow-up task, all
required gates, including applicable scanner floors, pass there, Blocking
is empty, and the required disclosures are present. A check the host requires must
have passed; each other failed test needs its decision under the guide. A confirmed live secret,
reachable injection, or critical/high security finding with confirmed or
likely confidence blocks. Otherwise return `changes_requested`. In a
`cf-consult` review, close with `VERDICT: approved|changes_requested at <head>`.
