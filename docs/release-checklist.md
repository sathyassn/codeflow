# CodeFlow release checklist

## Concept

**This checklist is the approval record for every CodeFlow release.**

Tick a box only when its evidence already exists, and record a link or pasted
output for it. Work through the five sections in order.

A named human makes the release decision. A green job, model agreement or peer
approval is evidence for a box, never a substitute for that decision.

Commands, rationale and policy live in [the release runbook](releasing.md).

## Architecture

Each section is bound to the runbook section that owns its procedure.

| Section | What it must establish | Runbook |
|---|---|---|
| 1. Scope and version | One cumulative target that the notes, stamps, tag and proposed merge tree all agree on. Pending entries are labelled, the notes are read before the tag, and the ceremony report is recorded | [codeflow's own releases](releasing.md#codeflows-own-releases), [pending entries, local checks and repairs](releasing.md#pending-entries-local-checks-and-repairs), [ceremony check before a release](releasing.md#ceremony-check-before-a-release) |
| 2. Source and security gates | The code gates pass from a clean checkout: format, workspace tests, clippy, rustdoc, the full CodeFlow test mode, documentation validation and the coverage floor. Scanning, audit, policy, integrity and provider-surface findings either pass or carry a documented human-approved disposition that never weakens a non-relaxable floor | [same-PR preparation and deliberate publication](releasing.md#same-pr-preparation-and-deliberate-publication), [re-verification before tagging](releasing.md#re-verification-before-tagging) |
| 3. Distribution and platform assurance | Every claimed archive, installer and platform has native evidence, and the publication guards fail closed | [cross-build toolchain](releasing.md#cross-build-toolchain), [presentation renderer assets](releasing.md#presentation-renderer-assets), [portal ownership migration](releasing.md#portal-ownership-migration), [when publication stops](releasing.md#when-publication-stops) |
| 4. Harness and model qualification | The bindings and both interactive lanes are qualified for this release, with routing and review evidence per task | [re-verification before tagging](releasing.md#re-verification-before-tagging) |
| 5. Publish, canary and rollback | A human merges, a human dispatches, the public artifacts agree, and a rollback path is named before the announcement | [same-PR preparation and deliberate publication](releasing.md#same-pr-preparation-and-deliberate-publication), [public version baseline](releasing.md#public-version-baseline) |

## Technical

Each box says what must be true and what counts as evidence. Longer
explanations sit in the detail table after each section, keyed by box number.
Each section's runbook links are in the [section table](#architecture) above.

### 1. Scope and version

Details: [scope and version details](#scope-and-version-details).

- [ ] 1.1 The normal work PR holds reviewed pending notes in its own `changelog.d/` fragment and every warranted coupled stamp change. Evidence: the PR link and `release.py check-pr` output.
- [ ] 1.2 The cumulative version is the verified public baseline bumped once by the highest remaining pending impact, with breaking changes and migrations explicit. Evidence: `release.py sync` output.
- [ ] 1.3 A reviewed `release.py assemble` PR (`Impact: none`) assembled the notes, with a changelog archive also their date, summary and comparison link, and the release files and the proposed tag agree. Evidence: the assemble PR and `release.py check-pr` output.
- [ ] 1.4 PR validation used the current target and the actual proposed merge tree. Evidence: the fresh PR CI run.
- [ ] 1.5 Every shipped behavior change links its capability or epic and its accepted architecture decision record (ADR). Evidence: those links.
- [ ] 1.6 The notes rendered from the final assembled source were read twice before the tag, as a new user and as an upgrading user. Evidence: both reads and their fixes.
- [ ] 1.7 No published section changed, and no byte of `CHANGELOG-ARCHIVE.md` when there is one; any correction is a dated `## Errata` entry. Evidence: the `CHANGELOG.md` diff, that of the archive, and `release.py check-state` output.
- [ ] 1.8 The ceremony report over the release's window is pasted with a one-line comparison against the recorded baseline. Evidence: the report output.
- [ ] 1.9 TSK-1145 ships only with TSK-1256. Evidence: the ancestry check.

#### Scope and version details

| Box | Detail |
|---|---|
| 1.1 | The fragment holds one labelled entry with an adjacent impact annotation per item |
| 1.1 | Every label is unique, and a removed or lowered entry carries its `Withdrawal` |
| 1.2 | Conventional markers do not understate the version |
| 1.3 | The assemble PR wrote every fragment into `CHANGELOG.md`, and no `changelog.d/` fragment remains at the source |
| 1.3 | `Cargo.toml`, `Cargo.lock`, `CHANGELOG.md`, the release notes and the proposed `vX.Y.Z` tag agree |
| 1.3 | With a changelog archive, the date is the day the release was prepared. A stopped publication is tried again with the same date |
| 1.4 | A clean result is not a fresh one, so recheck immediately before the human merge |
| 1.5 | Documentation describes current behavior, never an aspiration |
| 1.6 | The new-user read checks what the release does. The upgrade read checks what to do, in order |
| 1.6 | Rendering: step 3 of [same-PR preparation and deliberate publication](releasing.md#same-pr-preparation-and-deliberate-publication) |
| 1.8 | The report informs the release decision and never blocks it |
| 1.8 | Procedure: [ceremony check before a release](releasing.md#ceremony-check-before-a-release) |
| 1.9 | A release whose source includes c1481a51a (TSK-1145) also includes the TSK-1256 gate lock fence. Check: `git merge-base --is-ancestor` for both commits against the release commit |
| 1.9 | Builds with TSK-1145 but not TSK-1256 take a later slot when `full-gate.lock` is busy, so a 3.1 gate or a newer 4.0 run on the same machine does not keep them out. See [older CodeFlow binaries on the same machine](troubleshooting.md#older-codeflow-binaries-on-the-same-machine) |

### 2. Source and security gates

Details: [source and security details](#source-and-security-details).

- [ ] 2.1 The code gates pass from a clean checkout. Evidence: pasted output.
- [ ] 2.2 Secret scanning, dependency audit, policy validation and the repository integrity and managed-drift checks pass, or carry a documented human-approved disposition that keeps every non-relaxable floor. Evidence: output or disposition.
- [ ] 2.3 A fresh authenticated mirror of every fetchable ref passes raw and redacted Gitleaks scans. Evidence: the ref digest and both scan outputs.
- [ ] 2.4 The operator-approved publication boundary is complete before visibility changes. Evidence: the boundary record and a rescan of the resulting public refs.
- [ ] 2.5 Every provider-owned hosted surface has an audited or removed disposition. Evidence: the disposition record.
- [ ] 2.6 Private vulnerability reporting is enabled before `docs/SECURITY.md`'s channel or a public release is advertised. Evidence: **Report a vulnerability** visible to a logged-out visitor or non-maintainer.
- [ ] 2.7 Presentation schemas and service matrices pass the checks in the detail table. Evidence: test output.
- [ ] 2.8 The committed presentation web distribution rebuilds byte-identically and passes its integrity, budget, license, audit and binary-delta limits. Evidence: `npm run supply-chain` and `npm run check` output.
- [ ] 2.9 CodeQL state is honest for the repository's visibility, as the [CodeQL rows](releasing.md#re-verification-before-tagging) require. Evidence: the tool status page.
- [ ] 2.10 Catastrophic-action blocked and allowed canaries pass for macOS, Linux and WSL2, and native Windows command forms, including supported privilege and shell launch wrappers. Evidence: canary output.
- [ ] 2.11 Claude and Codex settings validate in their current native harnesses and match the documented contract. Evidence: validation output.

#### Source and security details

| Box | Detail |
|---|---|
| 2.1 | The code gates: format, workspace tests, warning-free clippy and rustdoc, the full CodeFlow test mode, documentation validation and the 90% line coverage floor |
| 2.3 | The mirror inventories every remote branch and tag, hosted pull-request head and merge ref, and any other fetchable or servable ref |
| 2.3 | Record its ref digest and inventory forbidden runtime paths |
| 2.3 | Run both raw and configured redacted Gitleaks scans |
| 2.3 | Both scans run with no broad allowlist of any kind, such as a broad path, directory or pattern allowlist |
| 2.3 | Reject broad path or directory allowlists that could hide a future secret |
| 2.4 | For a sanitized public repository, keep the original remote as a sealed private archive and publish only selected clean refs, never a mirror push |
| 2.4 | For a history rewrite, separately purge retained hosted PR refs and caches |
| 2.4 | Rescan the resulting public refs and regenerated exact fingerprints instead of reusing pre-rewrite commit IDs |
| 2.5 | The surfaces: hosted PR, issue and review text, releases and assets, Actions logs and artifacts, Pages and packages, each with its own disposition |
| 2.5 | An ordinary branch scan does not prove these provider-owned surfaces safe |
| 2.6 | Open the repository's Security tab while logged out or as a non-maintainer |
| 2.6 | An API 404 leaves the feature state unverified. It is evidence of neither enabled nor disabled |
| 2.6 | `docs/SECURITY.md` never points reporters at a channel the repository has not enabled |
| 2.7 | Presentation schemas match the Rust contracts and adversarial fixtures |
| 2.7 | The service matrices pass without exposing secrets or private state |
| 2.7 | Document, token and history schemas match |
| 2.7 | Service request, auth, bootstrap, sandbox and export matrices, crash recovery, concurrent feedback, retention and identity-scoped cleanup pass |
| 2.8 | The rebuild uses the exact lockfile and toolchain |
| 2.8 | The checks cover integrity hashes, Brotli and export budgets, the license inventory, the CycloneDX software bill of materials (SBOM), the package audit and release binary-delta limits |
| 2.8 | Consumer builds still need no Node toolchain. Commands: [presentation renderer assets](releasing.md#presentation-renderer-assets) |
| 2.11 | The checks cover secret-store denies, public research access, permission prompts and the host-specific sandbox boundary |

### 3. Distribution and platform assurance

Details: [distribution and platform details](#distribution-and-platform-details).

- [ ] 3.1 Pinned cargo-dist regenerates the workflow except job timeouts. Evidence: `generate --check` on a `git archive` export without `allow-dirty`.
- [ ] 3.2 The dispatched authority job enforces every check in the runbook's [Dispatch and authority rows](releasing.md#architecture) and fails closed. Evidence: the authority job log.
- [ ] 3.3 Generated host dependencies reject a failed or cancelled authority or main-recheck job. Evidence: the generated workflow and a run log.
- [ ] 3.4 The post-announce verifier binds the public tag and release to the selected main source and matches every asset exactly. Evidence: the verifier log.
- [ ] 3.5 A stopped attempt is retried or recovered only as [when publication stops](releasing.md#when-publication-stops) allows. Evidence: the attempt record.
- [ ] 3.6 `cargo dist plan --output-format=json` lists every claimed archive and installer on native runners. Evidence: the pasted plan.
- [ ] 3.7 Optional `cargo-xwin` and `cargo-zigbuild` target checks pass. Evidence: their output, with tool versions and host recorded.
- [ ] 3.8 Native macOS, Linux and Windows build and test canaries pass. Evidence: OS, architecture, Rust version and exact command, with WSL2 recorded as Linux.
- [ ] 3.9 Each claimed presentation platform passes the isolated browser review journey and teardown, and an unqualified adapter fails closed. Evidence: journey output per platform.
- [ ] 3.10 Presentation platform evidence covers every [native case](releasing.md#presentation-renderer-assets) for Windows, Linux and WSL2, and macOS. Evidence: native run output per platform.
- [ ] 3.11 Browser evidence covers long-task behavior, including budget exhaustion. Evidence: browser run output.
- [ ] 3.12 Presentation adversarial evidence covers every case in the adversarial table below. Evidence: test output per case.
- [ ] 3.13 Each installer selects the right artifact, and each installed binary reports the release version and passes `codeflow doctor` in a disposable greenfield repo. Evidence: installer canary output.
- [ ] 3.14 A brownfield update canary preserves user-owned files and intentional sidecars, reports conflicts, and is idempotent when repeated. Evidence: output of two runs.
- [ ] 3.15 Portal size limits hold and the non-adopter, adopter and CodeFlow portal checks pass. Evidence: size measurements and test output.

#### Distribution and platform details

| Box | Detail |
|---|---|
| 3.2 | The latest exact-source `main` results come from `codeflow-ci` (`push`, `workflow_dispatch`, or `schedule`) and `codeflow-release` (`push` only) |
| 3.2 | The release-state check runs in `codeflow-release` |
| 3.3 | Publishing cannot skip either job |
| 3.3 | A dry run creates no draft and performs no hosting |
| 3.3 | Recheck timing and the one-publication-at-a-time rule are in [the Architecture bullets](releasing.md#architecture) |
| 3.4 | Every asset name, size and SHA-256 digest matches the same-run staged artifact set, with no missing, duplicate or extra asset |
| 3.6 | The claimed set: both macOS archives, the Linux x86-64 archive, the Windows x86-64 MSVC archive and both installers |
| 3.7 | These are static-analysis, compile and link evidence only ([cross-build toolchain](releasing.md#cross-build-toolchain)) |
| 3.9 | The platform opens only a task-owned isolated browser and profile |
| 3.9 | It passes the qualified Brotli and full review journey and preserves light, dark and system themes and accessibility behavior |
| 3.9 | It exports offline and proves close, crash and retention teardown. `--no-launch` remains usable |
| 3.11 | Budget exhaustion leaves escaped source and does not block feedback, export, close or cleanup |
| 3.13 | The shell installer selects the correct macOS or Linux artifact |
| 3.13 | The PowerShell installer selects `codeflow.exe` on native Windows |
| 3.13 | WSL2 selects the Linux artifact |
| 3.15 | Portal starter bytes, archive-equivalent bytes and release-binary delta stay within ADR-0048 |
| 3.15 | A non-adopter receives no portal workspace, lockfile or baseline |
| 3.15 | An adopter passes setup, update, conflict and idempotence; locked install, build, audit and upgrade; `validate --portal`; source and manifest negative fixtures; and Chromium, Firefox and WebKit accessibility journeys |
| 3.15 | CodeFlow itself runs the `docs-portal` target through `codeflow test --mode full --strict` locally and on Ubuntu, selected when its inputs change and always under `--all` at epic close, plus the authority and path suite on Windows |
| 3.15 | Generic consumer CI stays portal-free until adoption. These checks publish no generated output |

Presentation adversarial cases for box 3.12:

| Case | What the evidence shows |
|---|---|
| Native paths | Invalid native-path bytes are handled |
| Collection amplification | Per-block and aggregate amplification are bounded |
| Project quotas | Impossible and concurrent quotas across create, update, runtime and feedback mutations |
| Project over quota | Zero-growth retries and cleanup in a project already over its quota |
| Feedback transitions | Malformed, duplicate, post-terminal and concurrent transitions |
| Feedback re-anchoring | Exact, ambiguous and missing re-anchoring |
| Resolution | Stale and cross-session resolution, and concurrent identical and conflicting terminal retries |
| Review limits | Client and server review-limit parity |
| Export | Relative and Unicode owner-private export creation |
| Runtime separation | Derived-runtime separation during live browser-profile writes |
| Create and trash recovery | Exact-name create and trash recovery with matching transaction proof |
| Eviction | Size recomputation across multiple evictions |
| Cleanup | Selected cleanup isolation with an actionable retained-session result, and structured bulk partial failure |
| Crash convergence | A service crash, then close, then clear, converge |
| Leader loss | Cleanup through one serialized, consumed record per launch attempt |
| PID reuse | The reused PID is never signalled, and state is retained unless bounded exact marker, process and native resource absence is proven |
| Windows resources | Resource proof walks real profile handles without assuming a POSIX lock file |
| Forced cleanup | Qualified forced cleanup re-proves the exact identity after its graceful-stop window |

### 4. Harness and model qualification

Details: [harness and model details](#harness-and-model-details).

- [ ] 4.1 The host-neutral Claude and Codex contract and evaluator fixtures pass with the currently supported model and harness bindings. Evidence: fixture test output.
- [ ] 4.2 A material orchestration, task-graph or verification-selection change updates its evaluation corpus. Evidence: the PR and retained native canaries.
- [ ] 4.3 A material design-contract change exercises the required design cases. Evidence: retained same-environment artifacts and blinded paired judgments.
- [ ] 4.4 Whole-flow and concurrent-browser canaries cover every applicable changed boundary with isolated resources and proven teardown. Evidence: the canary records.
- [ ] 4.5 The mixed closeout canary removes only the clean proven-landed worktree and retains every other entry. Evidence: canary output.
- [ ] 4.6 `codeflow status` classifies linked worktrees and unattached local branches as removable, preserve-dirty or retain-unproven without mutating anything. Evidence: its test output.
- [ ] 4.7 The ensemble selectors, effort and worker policy and catalog entries match the [ensemble rows](releasing.md#re-verification-before-tagging). Evidence: the ensemble record and native results.
- [ ] 4.8 `codeflow doctor --check model-bindings` passes for each retained local promotion record, or records the native canary still needed. Evidence: doctor output.
- [ ] 4.9 Both native interactive directions complete a scoped tool and Model Context Protocol (MCP) canary. Evidence: versions, effort, tool access and graceful degradation.
- [ ] 4.10 Each task records its producer and cross-lineage reviewer, and every blocking finding is resolved or stops the release. Evidence: verified routing evidence per task.
- [ ] 4.11 Host, peer and worker role canaries pass every role check in the detail table. Evidence: canary output.

#### Harness and model details

| Box | Detail |
|---|---|
| 4.2 | The change updates its stable requirements, paired positive and non-ceremony cases, fixtures, packs and managed mirrors |
| 4.2 | Applicable new behavioral cases have retained native interactive Claude and Codex canary evidence |
| 4.2 | Deterministic corpus validation alone is never reported as model behavior |
| 4.3 | The cases are proportional routing, operator-direction precedence, counterfactual evidence-grounded choice review, accessibility and fidelity |
| 4.3 | Rendered comparisons retain same-environment artifacts and blinded paired judgments |
| 4.3 | Taste or category familiarity alone is never reported as a defect |
| 4.4 | The canaries exercise an affected journey through every applicable changed boundary and disclose controlled external seams |
| 4.4 | They allocate an isolated browser, endpoints, data and artifacts per task, and prove teardown |
| 4.4 | A listening MCP port is required only for a listening transport |
| 4.4 | Headed evidence uses a test-owned browser and session, never the operator's existing browser or desktop |
| 4.5 | The canary inventories active, proven-landed, dirty and unproven worktrees |
| 4.5 | Every retained entry carries ownership and recheck evidence |
| 4.5 | Age and `git worktree prune` metadata never stand in for merge proof |
| 4.6 | Classification uses locally known ancestry and patch evidence |
| 4.6 | Tests cover squash-equivalent, dirty and unlanded states |
| 4.6 | The report does not replace the active-owner check |
| 4.10 | Producers verify first, the other lineage reviews each unit independently, and the selected Claude judgment primary owns the integrated design and code judgment |
| 4.11 | The canaries reject nested orchestration and observe usage state |
| 4.11 | They record a reassignment where the assignment lives, reviewed by one other-lineage seat and never carrying an old approval (ADR-0076) |
| 4.11 | Usage state is observed, never inferred |

### 5. Publish, canary and rollback

Details: [publish and rollback details](#publish-and-rollback-details).

- [ ] 5.1 A human approves and merges the normal work PR after its release-state check is fresh, and no agent merges or tags it. Evidence: the merged PR and fresh check.
- [ ] 5.2 The operator tags current `main` as `vX.Y.Z`, then a human dispatches; the workflow publishes only after the guarded build succeeds. Evidence: the tag and run link.
- [ ] 5.3 Archives, installers, checksums and attestations from the pinned workflow, and the release notes, are complete and consistent before announcement. Evidence: the release page.
- [ ] 5.4 Fresh public-network install canaries pass without private credentials or repository access. Evidence: canary output.
- [ ] 5.5 Rollback is ready, with the prior release still installable and a corrective release owner named. Evidence: the rollback record.
- [ ] 5.6 Downstream Agent OS work starts only from this verified public release. Evidence: the release link.

#### Publish and rollback details

| Box | Detail |
|---|---|
| 5.5 | The bad release must be withdrawable without rewriting tags; marking it is a separate option and never replaces withdrawal |
| 5.5 | The bad release can be marked or withdrawn without rewriting tag history |
| 5.5 | For CodeQL, rollback removes any required check before disabling default setup |
| 5.5 | The findings and last healthy tool status stay linked in the release record |
| 5.6 | Agent OS is the companion repository that consumes CodeFlow |
| 5.6 | The Agent OS portal updates only after the matching Agent OS release |
