---
name: cf-review
description: Unified pre-PR and pre-MR code review standard across hosts and model families, combining an always-on security floor, three core lenses (red-team break-it, maintainer perspective, intentional development), a stack-neutral test-quality bar, and five trigger-loaded domain checklists. Use when running a pre-PR or pre-MR review pass, checking security or surface checklists, or judging test quality on a branch or pull request. Do not use to edit code, open or merge a PR (cf-ship), or run a general design second opinion outside review (cf-consult).
---

# cf-review: unified pre-PR and pre-MR review

This skill is the single authoritative pre-PR and pre-MR review standard for
every host and model family (an independent cross-family reviewer from a separate model family) and for the
same-family fallback agent (`cf-reviewer`). It folds the former standalone
security reviewer into one read-only pass with an always-on security floor and
five trigger-loaded domain checklists.

Review stages, cadence, sibling sweeps, materiality, and when `cf-reviewer`
runs as fallback are stated once in `.codeflow/rules/workflow-discipline.md`
"Review verdicts" and "Ground it in evidence". The review brief and repair loop
follow `cf-model-orchestrator/resources/quality/findings.md`. Read-only on code:
never edit files, fix issues, amend commits, or rerun builds to make a gate
pass.

## Scope and inputs

Review the whole unit at one head (`git diff <base>...HEAD`, every touched
file, the acceptance criteria, linked capabilities or ADRs, and cited gate and
scanner outputs). Missing acceptance criteria are a blocker finding.

- Each newly raised feature PR or MR requires a dedicated single-PR/MR deep
  review at its own head against its actual target branch or stacked base
  before pushing that revision or assigning the request. A multi-PR/MR
  stacked batch review cannot satisfy this requirement.
- Verify every ticket or work-item key or ID in the PR/MR title, description,
  and commits in the repository's configured tracker. Confirm each item exists
  and matches both the actual change scope and the target branch or stacked
  base. Record tracker evidence for each reference. A missing, unverifiable,
  or mismatched reference blocks approval.
- Verify every criterion against two questions: is it supported by evidence on
  this revision, and does the result achieve the stated outcome for the
  affected user? If every criterion passes while the task's outcome is still
  unmet, raise an `axis: spec` finding.
- Refuse copied or stale acceptance blocks: `reviewed` must name this head, or
  an ancestor followed only by that record's status and Closeout (or a clean
  re-merge of the integration target with no hand-resolved product hunk).
- Write findings and prose plainly (`.codeflow/rules/writing.md`). A name,
  message, figure, or example that a plausible reader takes as wrong, unsafe,
  alarming, offensive, or a false promise is a material finding, never a nit.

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
   remaining mix of `warn` and `off`. A missing policy file, or a missing or
   invalid key (anything but `block`, `warn` or `off`), fails the CI job
   closed. Annotate matched hits as confirmed or false-positive with a
   reachability path instead of duplicating regexes. Never let prose override
   a blocking red scanner; a missing mandatory floor (secret scan, or an
   SCA/SAST gate at `block`) blocks, while `warn` findings are triaged and
   an `off` or unconfigured optional scanner is disclosed in `not_verified`
   rather than treated as a missing mandatory gate.

When a security surface changes, load `references/security.md` in this same
pass.

## Three mandatory core lenses

Apply all three lenses to every review, across every surface:

1. **Red-team / actively breaking things**: try to break the change on
   non-happy paths across business logic, state machines, CLI and API
   boundaries, UX and UI flows, data and concurrency, partial failures, stale
   or interrupted state, and recovery paths. Every confirmed defect cites its
   concrete trigger and `file:line`.
2. **Maintainer perspective**: evaluate long-term ownership, readability,
   cohesion, hidden coupling, blast radius (upstream, downstream, adopters,
   other platforms, CI time, docs, records), and operational diagnosability
   (actionable errors, observable state, clean teardown). Reject brittle or
   clever hacks, swallowed errors, unexplained hard-coding, duplicated
   abstractions, and unexplained departures from existing mechanisms.
3. **Intentional development**: verify every code, design, default, config, and
   UI choice is deliberate and justified by requirements, architecture, or a
   documented constraint. Explicitly flag random, speculative, copy-pasted, or
   cargo-culted changes, dead paths, speculative configuration or compatibility
   layers, and working defaults with no label or reversal path.

## Stack-neutral adversarial test-quality bar

Judge the tests on every code change against four requirements, regardless of
language or test framework:

1. **Fail-before / pass-after verification**: every defect fix and material
   behavior claim carries evidence that a regression test fails before the
   change and passes after (or a stated reproduction limit).
2. **Negative, boundary, and malformed inputs**: verify tests exercise invalid,
   absent, empty, oversized, malformed, and out-of-order inputs and failure
   paths, not only happy-path cases.
3. **Zero mock-only theater**: reject tautologies, implementation-copied
   oracles, duplicated production algorithms used as test expectations,
   mock-only wiring assertions, weakened assertions, and test-only production
   paths added to manufacture coverage. Require one faithful vertical run
   through every applicable affected in-project and runtime boundary; disclose
   any mocked boundary or uncontrolled external seam rather than counting it as
   whole-flow proof.
4. **Mandatory verdict disclosure**: state in the verdict which domain
   checklists loaded (`checklists_loaded`) and which test-quality checks ran
   and what was not exercised (`test_quality`).

## Trigger-loaded domain checklists

Load only the checklist(s) whose change surface matches the diff's touched
paths. Never load unrelated checklists speculatively, and disclose every loaded
checklist in the verdict.

| Surface | Checklist | Load trigger |
|---|---|---|
| Security | [references/security.md](references/security.md) | Load when hooks, guards, policy, CI, templates, auth or authz, sandbox or credential paths, untrusted-input sinks, crypto, or dependencies change |
| Frontend & UX/UI | [references/frontend-ui.md](references/frontend-ui.md) | Load when user-facing web, mobile, desktop, CLI-TUI, or interactive UI surfaces, components, styles, routes, copy, or client state change |
| Backend / API / Data | [references/backend-api-data.md](references/backend-api-data.md) | Load when API endpoints, RPC/IPC/CLI contracts, schemas, migrations, queries, storage, tenancy/RLS, background jobs, identifier handling, state mappings, or concurrency/transaction paths change |
| Infra / CI / Scripts | [references/infra-ci-scripts.md](references/infra-ci-scripts.md) | Load when CI/CD workflows, containers, IaC, release pipelines, hooks, or automation scripts change |
| Docs & Artifacts | [references/docs-artifacts.md](references/docs-artifacts.md) | Load when documentation, ADRs, specs, READMEs, runbooks, changelog notes, task or epic records, or generated artifacts change |

## Verdict contract and blocking rules

Return findings ordered by materiality (blocker and major first; confidence
stated apart from consequence; effort never lowers severity). Label each
finding `axis: standards` or `axis: spec` (or both when both apply), cite
`file:line`, state the consequence and priority rationale, and provide the
smallest evidenced `remedy` and verification criterion on every blocker and
major finding. Assign each minor nit one disposition (`fix now`, `track once`
with a deterministic revisit event, or `drop` with a reason).

- `approved` requires: every non-deferred criterion verified on this head, all
  required gates and mandatory deterministic scanner floors passing, zero
  blocker or major findings (including any security finding with `severity` in
  `{critical, high}` and `confidence` in `{confirmed, likely}`, or any
  confirmed live secret or reachable injection), `checklists_loaded` and
  `test_quality` disclosed, `head` naming this commit in full, and (when
  `references/security.md` loaded) a non-empty `attack_log` recording the
  assume-breach attempts actually made and why each failed. In same-family
  `cf-reviewer` fallback when no other-family seat is available, `approved`
  still follows this exact rule after recording single-family assume-breach
  attempts and explicit reduced assurance (naming the missing cross-vendor
  review) in `attack_log` and `not_verified`. Anything less is
  `changes_requested`.
- Cross-vendor divergence on a security finding escalates to the human at
  merge; never auto-dismiss a finding one model family raised and another
  cleared.
- Use the exact structured verdict block defined in `cf-reviewer`
  ("Verdict format"). When reviewing via a cross-family consult (`cf-consult`),
  include the closing line `VERDICT: approved|changes_requested at <head>`.
