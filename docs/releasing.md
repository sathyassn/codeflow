# Releasing CodeFlow

## Concept

**A CodeFlow release is one deliberate decision by a named human, taken after
the evidence for it already exists.**

Humans merge the normal work PR that carries the release state, create the
release tag and dispatch
the publishing workflow, and no agent merges, tags or publishes.

This runbook covers two things:

- how a CodeFlow release is cut
- how a project that consumes CodeFlow can version its own releases

[The release checklist](release-checklist.md) is the approval record for each
run, with a link or pasted output for every item. A green job, model agreement
or peer approval counts there as evidence. It is never the named human release
decision.

## Architecture

Each release stage has one actor and one gate, and no later stage can
reinterpret an earlier decision.

- Architecture decision record ADR-0062 (release state lives in the normal
  work PR) is the one operative record for release state. A changelog archive
  changes one point of it:
  [the date of a written version](#why-the-old-changelog-is-an-archive).
- It superseded ADR-0061 (a maintained candidate PR), which superseded
  ADR-0012 (git-cliff calculates the version). Read those two as history,
  never as current procedure.

The stages, in order, with the actor for each:

```text
 PR author        human          human            workflow       cargo-dist
 work PR   --->   merge   --->   dispatch  --->   authority  --> upload,
 + notes                         dry run, then    job, builds,   announce,
                                 tag              recheck        verify
```

| Stage | Who acts | Gate it must satisfy |
|---|---|---|
| Pending notes and impact | The author of the normal work PR | One `Release impact` section per PR, and one `codeflow:release-impact none\|patch\|minor\|major` HTML marker directly before each new pending entry, in the PR's own fragment under `changelog.d/` |
| Release-state check | `scripts/release.py check-pr` | Compares the declaration with the current target, the actual proposed merge tree, pending annotations, coupled stamps and the conventional-marker floor |
| Merge | A human | PR CI checks the actual proposed merge tree; `main` requires an up-to-date branch (ADR-0081), and where `doctor` warns that it does not, the human merger requires the fresh check |
| Dispatch | The operator, with admin permission, creates the tag; a human with current write, maintain or admin permission dispatches | A dry run passes; the operator creates the `vX.Y.Z` tag at the exact `main` commit; then a dispatch with that tag |
| Local-artifact authority job | The generated workflow | Checks the dispatch rules, source, version, notes and prior results, then creates or resumes an empty draft on the existing tag |
| Global-artifact recheck | The generated workflow | Rechecks main after platform builds. Failed or cancelled guards block hosting and announcing |
| Upload and announce | cargo-dist | Uploads without `--clobber`, so a later host conflict is never overwritten, and announces last |
| Post-announce verification | cargo-dist's verifier | Compares tag and source, and every asset name, size and SHA-256 digest, with the same-run files |

### Stage details

Release-state check (`scripts/release.py check-pr`):

- It checks known contradictions and watched contracts. It does not infer
  compatibility.
- It refuses a pending section the publication could not carry. Two cases
  qualify:
  - The section would push the plan job output past 1 MB. That output carries
    the section twice, and GitHub counts it in UTF-16.
  - The notes exceed GitHub's release body limit even with each entry cut to
    its label.
- The main-push state check and `codeflow integrate` apply the same refusal.

Run the same verdict locally before pushing, with the current target, head
and saved PR body:

```sh
python3 scripts/release.py check-local \
  --base origin/main --head HEAD \
  --body-file target/pr-body.md --repository sathyassn/codeflow \
  --codeflow-bin target/debug/codeflow
```

`check-local` uses the same verdict as hosted `check-pr`, including the
conventional-marker floor and equality between the declared impact and the
entries added or edited. It reads published state from the host, returns
JSON on success, and exits 2 with the hosted error on a mismatch. Build the
body reader first with `cargo build -p codeflow-cli`, or name an installed
build with `--codeflow-bin`. Fetch the target first and pass its current tip
as `--base`. A task branch uses its recorded integration target instead of
`origin/main`. `--target-ref` defaults to that base and can name a separate
current target ref to detect a stale base. The verdict holds for those
inputs and host state, which can change before CI runs. `check-pr` remains
the hosted entry point and requires `--target-ref` explicitly.

Merge:

- PR CI checks the actual proposed merge tree, which is more than the absence
  of conflicts.
- Main-push CI repeats the state check without writing. A push to an
  integration line starts no run ("Where CI suites run").
- These release jobs live in `codeflow-release.yml`, outside the managed
  `codeflow-ci.yml` that every adopter receives. No scaffold installs them.
- A PR check tests the merge with `main` as it was when the run started, so
  a green from an older `main` says nothing about the current one. Under
  ADR-0081 the `main` ruleset requires branches to be up to date before
  merging, a setting the operator turns on: a PR that is behind is updated
  and its checks run again before it can merge. `codeflow doctor --check
  remote-perimeter` reads whether the setting is on; while it warns, the
  human merger must require the fresh check.

Dispatch:

- First dispatch with `--ref main` and `tag=dry-run`. It builds every artifact
  and publishes nothing. Wait for it, for current main's qualifying runs of
  `codeflow-ci` (`push`, `workflow_dispatch`, or `schedule`), and for its
  main-push run of `codeflow-release`, to pass.
- The operator then creates and pushes the `vX.Y.Z` tag at the exact `main`
  commit the dry run passed on; only an admin can create one.
- Then dispatch with `--ref main` and that tag. The authority job resumes on it
  and refuses a tag at any other commit.
- The actor and any rerunning actor must both be GitHub Users with effective
  permission.
- `GITHUB_SHA` must still equal current main and be the result of an ordinary
  PR human-merged into this repository's main.
- Contributor forks remain valid. No static allowlist or second-human role is
  implied.

Local-artifact authority job:

- It records `GITHUB_SHA` on main and checks the dispatch rules above, the
  source, the version and the notes. The notes are the curated section, or each
  entry cut to its label with a link to the full section when the section
  exceeds GitHub's 125,000-character release body.
- It checks the latest exact-source GitHub Actions results on `main` of
  `codeflow-ci` (`push`, `workflow_dispatch`, or `schedule`) and
  `codeflow-release` (`push` only) (`publication_workflows`) for
  `release state`, `codeflow gates`, `windows`, secret scan and security review.
  - `codeflow gates` is the one verdict over the gate's parallel parts, its
    coverage shards and their report, which applies the line floor.
  - `windows` is the one verdict over the Windows build, checks, test
    partitions and journeys.
  - Both run only on the night run and on a manual run. A push run of
    `codeflow-ci` skips them, and a skipped check never passes, so the
    release commit needs a passed full run of its own (see "A release needs
    a full run on its commit" below).
- It checks write-visible host collisions. Its write-scoped token can see draft
  releases.
- It fails closed on a wrong tag, source or public release, a foreign draft, or
  draft assets.
- It then creates or resumes only the exact source-bound empty draft.

Global-artifact recheck:

- First it reads every platform archive. It refuses one whose binary does not
  identify as `X.Y.Z source=<release commit> dirty=false` in
  `codeflow --version`. This check also runs on a dry run.

Concurrency:

- The authority job narrows the small scheduler and API race before hosting,
  but cannot close it atomically. A changed main fails the run and needs a
  deliberate redispatch.
- Its concurrency group covers the authority job only, not the whole generated
  workflow. Operate one deliberate publication at a time. If runs overlap, the
  no-clobber and partial-attempt checks remain the safety boundary.

### codeflow's own releases

- The version source of truth is the reviewed impact annotations next to the
  pending entries, in `changelog.d/` fragments or the assembled section.
- The cumulative target is the latest verified public version, bumped once by
  the highest remaining pending impact.
- `Cargo.toml [workspace.package] version` and the lock and scaffold stamps
  must match it.
- Conventional markers are conservative mismatch tripwires. They do not
  calculate a second version.
- cargo-dist is the only release and artifact publisher; the operator creates
  the tag. It builds four
  target binaries: macOS arm64 and x86-64, Linux x86-64 and Windows x86-64. It
  also builds shell and PowerShell installers. 3.0.0 published no Windows
  target.
- Its generated workflow runs only by explicit human dispatch on `main`.
- The generated workflow uses the repository's scoped `GITHUB_TOKEN`. It
  provisions no personal access token (PAT) or publication credential.
- Hosted settings can still prevent exact-source checks, workflow dispatch,
  drafts, uploads or releases. Treat a zero-step or permission failure as absent
  evidence and repair the repository setting. Never bypass the source and
  publication guards.

Release impact rules for each PR:

- The PR carries one `Release impact` section with `Impact`, `Breaking`,
  `Rationale` and `Migration`.
- `codeflow ci`'s one evaluator judges the section's fields, and `check-pr`
  calls it and judges nothing of the section separately (TSK-451).
  `Breaking: yes` needs `Impact: major` and substantive migration guidance;
  `check-pr` also refuses a major pending entry the PR adds or edits without
  `Breaking: yes`.
- An edit of a pending major entry is assessed at major, so it declares the
  break and keeps its migration guidance.
- A field left at the template's alternatives fails.
- `Breaking` replaces the older three-state `Contract` field. The checkers
  accept the legacy `Contract` field during the transition:
  - With `Breaking`, the two must agree.
  - Alone, `not-applicable` and `compatible` mean `Breaking: no`, and
    `breaking` means `Breaking: yes`. `Migration` is then needed only for a
    break.
  - `codeflow ci` and `release.py` read it alike.
- `check-pr` reads the PR body with the `codeflow` binary its caller names
  (`--codeflow-bin`, or `CODEFLOW_BIN`). This is the same reader `codeflow ci`
  uses, and `check-pr` never takes one from `PATH`.
  - CI builds the binary from the checked-out tree, so CI's reader is current.
  - The pre-push preflight passes the `codeflow` running the hook, so its
    reader is as current as the installed `codeflow` enforcing the push.
  - The answer carries a protocol version, and `release.py` refuses a binary
    that answers another. A binary answering the same version is trusted to
    read with its semantics.
- Withdrawing a pending entry before release removes that entry and its impact
  marker. The PR body explains why the remaining net contract permits the lower
  target.
- Use a plain `revert:` only when the resulting change has no shipped release
  impact. A revert that changes supported behavior or a public contract uses
  the `fix:`, `feat:` or breaking marker that describes the resulting release,
  with matching PR impact and curated pending notes.

### Where CI suites run

The event that starts a hosted run decides which suites it runs. A push to
an integration line starts no hosted run (permanent placement, operator
ruling 2026-11-11). Until the line gate ships, a pull request into a line
runs only the short checks below (Director ruling, 2026-11-11). While pull requests into `main` are relaxed (operator decision, 2026-11-11),
a pull request into `main` runs the same short checks. A push to `main` runs
the security checks among them and no suite (operator ruling, 2026-12-22).
The full Linux, Windows and release suites run every night on `main`'s tip
and on a manual run.
[ADR-0097](decisions/ADR-0097-ci-suite-placement-by-event.md) records the
placement by event and its dated history, and
[ADR-0102](decisions/ADR-0102-a-marked-epic-reaches-main-once-and-complete-and.md)
records the rulings that replace parts of it. Changing where a suite runs
is an operator decision; agents and Coordinators never rule on it.

Sathya ruled on the target placement on 2026-11-26. It replaces the
earlier target of every Linux gate and every Windows job on every pull
request into `main` (ADR-0102, 2026-11-11), and applies once `main`'s
relaxed checks are restored (TSK-1452):

1. The heavy suites (the full Linux gate and the Windows jobs) run nightly
   on `main`, skipped when `main`'s tip already has a green full run. An
   epic's pull request into `main` runs them only when it touches gate,
   build or workflow files. Every pull request into `main` runs the short
   checks.
2. A push to `main` reuses every check of its pull request's run, the
   security, policy and admission jobs included, only when the tree is
   strictly equal; anything else runs in full.
3. Before a task lands on its line: its targeted tests, the quick gate
   (`codeflow test --mode quick`) and a cross-family review. Before the
   epic's pull request into `main`: one local full gate on the line tip,
   with its result in the pull request body. No full gate runs per task
   landing.
4. Each failed test is decided by the guide, "When a check fails or an issue
   turns up" in `.codeflow/rules/workflow-discipline.md` (operator,
   2026-12-22). It replaces the bar of zero failing tests here and below. A
   release tag still needs a passed full run on its exact commit. A
   records-only pull request runs the short checks only. There is no merge
   queue and no hosted trigger on a line.

How the rulings apply:

- **Gate, build or workflow files** (ruling 1) are exactly these paths. A
  pull request into `main` that touches any of them runs the heavy suites;
  one that touches none runs the short checks only. TSK-1445 builds this
  list into the workflow's path filter and its parity check, and changing
  the list is an operator decision.
  - Workflow files: every file under `.github/workflows/`.
  - Gate files: `.codeflow/test-config.json`,
    `.codeflow/test-config.schema.json`, `scripts/gate-binary.py`,
    `scripts/gate-parity.py`, `scripts/journey-gate.py`,
    `scripts/contract-scans.py`, `scripts/coverage-merge.py`,
    `scripts/partition-check.py`,
    `scripts/windows-daily.py`, `scripts/ci-reuse.py`,
    `scripts/policy-admission.py` and `scripts/with-node.py`.
  - Build files: `Cargo.toml`, `Cargo.lock`, each crate's `Cargo.toml`
    under `crates/`, `rust-toolchain.toml`, `.cargo/config.toml` and
    `dist-workspace.toml`.
- **Reuse** (ruling 2) means the same tree and the same workflow files,
  with trust inputs read from the trusted base, never from the pushed
  tree. On a reuse miss the job runs in full. A pull request run that ran
  only the short checks has no heavy result to reuse; the nightly run
  covers it.
- **A skipped heavy job is never proof**, on a pull request, on a push or
  on the nightly run. A skipped nightly run names the green full run it
  relies on.
- **The daily records sync pull request** into `main`, which brings the
  lines' landed records to `main`, runs the short checks only. It never
  counts as a proof pull request, and it is never the "first pull request
  after switch-on" that a proof of the restored checks needs.

| Event, after the restore | Short checks | Linux gates and Windows jobs |
|---|---|---|
| Push to an integration line | no run | no run |
| Pull request into `main`, records only, the daily records sync included | yes | no; never a proof |
| Pull request into `main` that touches a gate, build or workflow file above | yes | yes |
| Any other pull request into `main` | yes | no |
| Push to `main` | reused from the pull request's run under strict equality, else run | when the pull request's run had them, reused under strict equality, else run; when it did not, the nightly run covers them |
| Nightly run, `main`'s tip | as the daily run below | yes, skipped when the tip already has a green full run |
| Manual dispatch | as the daily run below | yes |

The table below is what the workflows run today, while `main` is relaxed.

| Event | Short checks | Linux build, lint, tests and coverage | Windows checks, journeys and partitions | Release gates |
|---|---|---|---|---|
| Draft pull request, any base | yes; `commit standards` passes only on a ready run | no | no | no |
| Ready pull request into an integration line | yes | no | no | no |
| Push to an integration line | no run | no run | no run | no run |
| Ready pull request into `main`, while `main` is relaxed | yes | no | no | no |
| Push to `main` | secret scan, security review and `release state` | no | no | no |
| Daily run, `main`'s tip | secret scan of the full history and dependency audit | yes | yes | yes |
| Manual dispatch | as the daily run | yes | yes | yes |

- The short checks are the security jobs in `codeflow-ci.yml` (`secret
  scan`, the gitleaks canary and `security review`), provenance, the policy
  check (`codeflow-policy.yml`, pull requests only) with its `commit
  standards` and `trusted: release impact` jobs, and `release impact` in
  `codeflow-release.yml`. Merge admission in `commit standards` passes only
  on a successful ready run at the exact head whose `secret scan` and
  `security review` jobs passed.
- A suite that is not selected for an event never counts as a pass of a
  required check, since GitHub treats a skipped required check as a
  success. So a required list names only checks that run on every ready
  pull request into that branch: `commit standards`, `release impact`,
  `secret scan` and `security review`. Under ruling 1, `codeflow gates`
  and `windows` run only on some pull requests into `main`, so they do not
  return to `main`'s required list while that holds.
- A line has no hosted run of its own. A task lands on its line on its
  targeted tests, the quick gate and a cross-family review (ruling 3). One
  local full gate runs on the line tip before the epic's pull request into
  `main`, and its result goes in that pull request's body. Each failed test
  is decided by the guide in ruling 4. Windows proof comes from the night run
  or a manual run on `main`. After the restore it also comes from any pull
  request into `main` that touches gate, build or workflow files.
- No run takes over another run's result today. `codeflow gates` and
  `windows` pass only when every job they judge passed in the same run, so a
  short run is never evidence of the full suites. Reuse on a push to `main`
  (ruling 2) comes with the restore, only under strict equality.
- A push to an integration line starts no run (permanent placement,
  operator ruling 2026-11-11), so no line push run is cancelled. A newer
  pull request run on a ref cancels the older one (the `concurrency` block
  in `codeflow-ci.yml`). Each push to `main` gets its own concurrency group
  (`run_id` and `run_attempt`), so neither an in-progress nor a pending push
  run is cancelled or replaced; a scheduled run or a dispatched run is never
  cancelled in progress, though GitHub may still replace a pending run in
  the same group.
- Local full gates keep coverage instrumentation whatever the event.

The workflows apply the table as follows:

- `codeflow-ci.yml`, `codeflow-registry.yml` and `codeflow-release.yml`
  name no `integration/**` branch under `push`, so a line push starts none
  of them.
- While pull requests into `main` remain relaxed, every Linux gate job
  (including `gates-release`), every full-suite Windows job (the test build,
  the partitions, the checks and the journeys) and both verdict jobs in
  `codeflow-ci.yml` run only on `schedule` and on `workflow_dispatch`, never
  on a pull request or a `push`. The reduced Windows tier is removed. The
  provenance job runs on pull requests, on one Linux runner. Restoring
  `main`'s checks adds no clause for a line push or a line pull request.
- The scheduled run of `codeflow-ci.yml` is daily (05:37 UTC), tests
  `main`'s tip and does not block a merge. The separate daily Windows
  workflows (`windows-daily.yml`, `windows-daily-verdict.yml`) are switched
  off by the operator while `main` is relaxed, so no line has a scheduled
  run.

#### Reading the night run

What a short run can let through, and the run that finds it:

- A pull request and a push to `main` run none of the full suites: no Linux
  lint, tests or coverage, no release gate and no Windows job. A change that
  breaks one of them can reach `main` and stay there until the next night run.
  Other jobs of these events still compile the `codeflow` program on Linux,
  and a push to `main` builds the docs portal; neither runs the suites. The
  local full gate before an epic's pull request finds a Linux-visible fault
  earlier; it runs no Windows job.
- The night run tests `main`'s tip, with everything merged since the night
  before. When it is red, any of those merges can be the cause, or the
  runner itself.
- A red night run blocks no merge. No check that a pull request needs reads
  it, so somebody has to open the run the next morning, in the list of
  scheduled `codeflow-ci` runs, and get a failure repaired.
- The run's summary page shows the minutes of each part that left its times:

  | Part | When its times are there |
  |---|---|
  | Targets of a gate part, slowest first | When the part wrote its run record. A part that ran out of time may leave none |
  | Coverage shards | For each shard that wrote its report, when at least one of the three passed. A shard past its margin then has a warning |
  | Windows partitions | Only when all sixteen wrote their report. A partition past its margin then has a warning |

- When one Windows partition ends without a report, by a timeout or a
  cancellation, the page shows no partition time and no warning, for the other
  fifteen either. The `windows journeys` job names the partition without a
  report. When the Windows test build fails, no partition runs.
- The job list shows how long every job ran, in each of these cases too.

#### A release needs a full run on its commit

- `scripts/release.py verify-checks` refuses to publish until `codeflow
  gates` and `windows` have passed on the exact release commit on `main`. A
  push run skips both, and the check refuses a commit that has only skipped
  ones. Both must have passed in one and the same run: `codeflow gates` of the
  night run and `windows` of a manual run do not count together.
- The night run gives that proof when the release commit is `main`'s tip at
  that time. Otherwise start the full run by hand while the commit is the
  tip: `gh workflow run codeflow-ci.yml --ref main`. Check that the run's
  commit is the release commit, and wait until it has passed.
- A run that failed is repaired or, for a fault of the runner, rerun. An
  older green run on another commit does not count.

### Hash placement of hosted tests

Windows builds one nextest archive and runs it in sixteen `hash:M/16`
partitions. Linux coverage uses three `hash:M/3` shards. Neither reads a
measured timing plan. New tests need no plan refresh.

`scripts/partition-check.py check` compares the test listing with every
JUnit report. A listed test must execute once in its hash partition; a
missing report, skipped owed test, duplicate, wrong partition or unlisted
test fails the check. Test time plus setup past 24 minutes gives a warning
on the run's summary page, never a failure: 2 minutes of setup for Windows, 6
for coverage. "Reading the night run" says when the page has these times. A
partition can therefore grow until its job limit ends it. A
hung Windows test ends after 20 minutes under the `windows-hosted` profile;
local profiles keep their existing behavior.

These changes preserve the placement table above. The first full hosted
proof after the merge is a daily or dispatched full run on main, with its
exact SHA and every partition's result recorded in the pull request's
after-merge checklist and on EPC-028; whoever merges owes it. Main's relaxation returns only under the
conditions in the workspace's
`coordination/coordinators/parallel/notes/ci-relaxations-2026-11-11.md`:
the backlog, epic C templates and guard fixes must meet the recorded
condition and the operator decides. Jobs return before required checks.
Line pushes never return. The separate daily workflows stay disabled.

## Technical

Work through each section below that your release touches.

### Cross-build toolchain

Release CI uses native cargo-dist runners for macOS, Linux and Windows. Each
binary links against its platform SDK and can be exercised there. For an
earlier host-agnostic target lint and build check, the repository also provides
Cargo aliases.

```sh
cargo install --locked cargo-xwin --version 0.23.0
cargo install --locked cargo-zigbuild --version 0.23.0
rustup target add x86_64-pc-windows-msvc x86_64-unknown-linux-gnu
# Install the current stable Zig from https://ziglang.org/download/ or the
# host package manager, then record `zig version` with the release evidence.

cargo cross-check-windows
cargo cross-build-windows
cargo cross-check-linux       # requires Zig on PATH
cargo cross-build-linux       # requires Zig on PATH
```

- `cargo-xwin` acquires the Windows CRT and SDK inputs needed to lint and
  build MSVC targets from macOS or Linux.
- `cargo-zigbuild` uses Zig as the linker for a Linux GNU binary with a glibc
  2.17 floor.
- macOS artifacts still build on macOS, because Apple SDK redistribution and
  licensing prevent a generic bundled cross toolchain.
- A cross-build proves compilation and linking only. It never replaces a native
  Windows, Linux or macOS test and installer canary.

### Presentation renderer assets

The `cf-present` browser distribution is a release input and is never built at
install time. Use the exact Node and npm versions declared in
`crates/codeflow-present/web/package.json`, and run these from that directory.

```sh
npm ci
npm run supply-chain
npm run check
npm run check:browser
```

| Command | What it proves |
|---|---|
| `npm run supply-chain` | Refreshes the committed audit, CycloneDX software bill of materials (SBOM), and license inventory |
| `npm run check` | Proves two clean builds are byte-identical and enforces the raw, Brotli and export budgets and the integrity manifest |
| `npm run check:browser` | Exercises the renderer's accessibility, display modes, saved appearance, static export and review behavior (selection, comments and submit) in a task-owned browser whose network stays on loopback |

Review the generated diff. Never hand-edit the distribution or its evidence
files. Release builds consume only the committed assets, and consumer machines
do not need Node.

Repeat the runtime journey on every claimed native platform. Cross-compilation
is useful adapter-shape evidence but does not satisfy these native cases.

| Platform | Native evidence the journey must cover |
|---|---|
| Windows | Unicode known-folder and profile paths |
| Windows | Creation-time access control list (ACL) hardening |
| Windows | Read-only rejection of a weakened owner, or of a protected discretionary access control list (DACL), trustee or inheritance state |
| Windows | Trusted system tools, exact quoted command-line identity, file URLs, and process-tree cleanup |
| Linux and WSL2 | Bounded no-follow `/proc` identity and process-group cleanup |
| macOS | Its equivalent ownership boundary |
| Every platform | Every browser route, auxiliary tool route and other external child excludes provider-secret environment canaries through the shared restricted environment |

Measure the stripped release binary against the recorded pre-presentation
reference build. Record the embedded service and export payload contribution
using the procedure captured for the release, and enforce the per-payload and
combined limits in `codeflow_present::limits`. A debug binary, cross-build or
compressed archive size is not equivalent evidence.

### Portal ownership migration

Architecture decision record ADR-0058 and spec SPC-008 define the bundled
portal's ownership lifecycle. The migration breaks managed portal update
behavior only. General scaffold merging and Markdown authority do not change,
and a successful build implies no publishing.

| Existing state | Safe next step |
|---|---|
| No adoption | Remain unchanged; adopt explicitly only when useful |
| Managed, unchanged runtime | Setup or update installs the coherent release and migrates state |
| Missing managed runtime file | Managed setup or update repairs it |
| Local runtime edits or incoming collision | Preserve the work; choose a supported customization, a reviewed restoration or an explicit transfer |
| Unknown or changed baseline content from an earlier portal version | Stop and preserve; resolve journal recovery and inspect before manual recovery |
| Transferred runtime | The project owns maintenance; setup and update preserve edits and intentional deletions |

| Transfer rule | Detail |
|---|---|
| Scope | `codeflow portal transfer --confirm` operates on the whole adopted runtime. It does not install the new embedded release, repair missing runtime or configuration, or waive integrity checks |
| Release frozen | The release actually adopted, which may differ from the release in the current binary |
| A genuine fork after transfer | Update the actual generator and its state declaration together. Its evidence must still pass `codeflow validate --portal <dir>` |
| What a green verifier attests | Not visual quality, security, accessibility or runtime provenance |

| Recovery rule | Detail |
|---|---|
| Pending journal | The normal portal command recovers any pending journal from an earlier portal version under its lease, before full adoption parsing and migration |
| Journal, stage and lease data | Never delete them to make an error disappear |
| A remaining baseline-integrity failure | The new migration or transfer did not publish. Earlier journaled recovery may have completed, and you report it separately |
| Questionable content | Preserve and inspect it and the repository history |
| After pending recovery is settled | An explicit reviewed operation may move a verified preserved copy outside the reserved baseline directory or restore exact reviewed bytes. Keep a restore path |
| Shortcuts | Never normalize line endings or delete unknown files as a shortcut. Retry the intended command afterwards |
| Absent baselines | Benign. They do not waive managed runtime-drift checks |

Portal release evidence covers:

- fresh minimal, standard and full consumers
- brownfield and repeated updates
- preservation of project-owned bytes
- agreement between the generator and its state declaration
- locked builds and real browser journeys before and after transfer
- current dependency and secret scans
- measured unpacked, archive and release-binary size changes

Keep native macOS, Linux and Windows execution claims separate from
cross-target type checking. Missing native platform or installer evidence stays
explicit and blocks claiming that platform's release qualification.

### Policy key upgrade order

`codeflow update` adds each new `.codeflow/policy.json` key to an existing
consumer with its default. The git-hook shims run whichever `codeflow` is on
`PATH`. A binary older than the key rejects the policy file, so every commit
fails at `commit-msg`.

A release that adds a policy key tells users in its notes to:

1. Upgrade the `codeflow` on `PATH`.
2. Run `codeflow update`.

| Policy file | Hook binary | Result |
|---|---|---|
| Without the new key | older | passes, rule not checked |
| Without the new key | newer | rule checked at its default |
| With the new key | newer | rule checked as set |
| With the new key | older | every commit blocked: unknown key |

To recover from the last row, upgrade the binary on `PATH`. Never delete the
key to make the hook pass.

### Pending entries, local checks and repairs

| Fragment rule | Detail |
|---|---|
| Where | Each pull request writes its pending entries in its own fragment under `changelog.d/`, never in `CHANGELOG.md`, so open pull requests never meet in one section (ADR-0082). [Contributing](CONTRIBUTING.md#releasing) has an example and how an older open pull request moves its entries |
| Name | `changelog.d/<name>.md`, the name of letters, digits, `.`, `_` and `-`, by convention the task id (`TSK-264.md`); no other file and no subfolder under `changelog.d/` |
| Content | Only the kind headings `### Added`, `### Changed`, `### Deprecated`, `### Removed`, `### Fixed` and `### Security`, each at most once; under each, one or more labelled entries, each directly after its impact marker. No other `#` line, no text outside an entry, no `legacy-group` marker |
| Composition | `release.py` composes the fragments into the pending section every check reads: the kinds in the order above, empty kinds left out; under each kind the breaking entries first, those with a `major` impact or a label that starts with `Breaking:`, then the others; both by file name in byte order, then in file order. Its version is the published baseline bumped once by the highest impact. Zero-pad numbered names, as `000-01` |
| One carrier | A tree holds its pending entries in fragments or in one written pending section, never both; `check-pr` and `check-state` refuse both, naming the fragments and `assemble` |
| A refusal | Names the fragment: a label two fragments share, a heading or kind it does not allow, an entry without a heading, marker or label, or a misnamed file |
| `sync` | Stamps the version the fragments bump to and writes no section. Like `assemble`, it refuses a version whose section is too large to publish, and a `Cargo.toml` in which it cannot replace the version and nothing else, before its first write |
| `assemble` | `python3 scripts/release.py assemble --repository sathyassn/codeflow` writes the composed section into `CHANGELOG.md` above the newest published section, removes the fragments and runs `sync`. In a repository with a changelog archive, described below, it also needs `--date YYYY-MM-DD --summary-file <file>`, and writes them with the comparison link; without an archive it refuses both options. Its PR declares `Impact: none`: every entry keeps its label, impact and bytes. Run it last, just before publication: a PR that adds an entry after it lands writes into the section again, or runs `assemble` itself |
| One run at a time | `sync` and `assemble` share one lock for each work folder. While one runs, a second is refused and changes nothing. The lock ends with its process, also when that is killed. It is the file `codeflow-release.lock` in the folder's Git directory, and the file may stay there |
| Whole files | Both commands write `CHANGELOG.md` and `Cargo.toml` to a temporary file and rename it, so each is the old file or the new one, never a part. `assemble` removes the fragments only when `CHANGELOG.md`, read again, holds their exact entries. It moves each one to a private name first and compares it once more. A fragment that changed in the meantime goes back under its name, and the run stops and says what to do |
| A fragment added during the run | `assemble` reads the fragments once. One added later is not in the text and stays where it is, and the answer names it under `added_later`. Move its entries into the new section and remove it, because a tree holds pending entries in one carrier |
| Publication | `release-notes`, which the dispatch runs, refuses a source that still holds a fragment |

With an archive, a stopped `assemble` is finished by running the same command
again:

| The run stopped | What is there | The next run |
|---|---|---|
| Before `CHANGELOG.md` was replaced | The old file, and after a kill perhaps `.CHANGELOG.md.<random>.partial` | Starts again. It leaves the partial file and names it under `left_in_place` in its answer, because a person may have made it. Look at it, then delete it |
| Between two fragments | The new section and the fragments not yet removed; `check-state` refuses this tree | Removes a fragment only when the section holds all its entries unchanged, also when only `none` entries are left; refuses another date or summary |
| Between two fragments, in a repository without an archive | The new section and the fragments not yet removed | Can need a repair by hand: it accepts the section only when the fragments left compose all of it. If it refuses, check that the section holds their entries, remove them and run the command again |
| By a kill, just as a fragment was moved | `changelog.d/.<name>.md.<random>.removing` with the fragment's text | Refuses the misnamed file. Delete it if it is empty; otherwise rename it to `<name>.md`. If that file is there again, bring the two together, keep the edits and remove the `.removing` file. Then run the command again |
| Before `sync` ended | The new section and old version stamps, `Cargo.toml` old or new as a whole | Runs `sync` |

**A changelog with an archive.** The archive, `CHANGELOG-ARCHIVE.md`, is the old
changelog and never changes, and `CHANGELOG.md` follows the
[changelog standard](changelog-standard.md). A repository has an archive when
`changelog` in its `.release/config.json` names it: `archive`, its file name;
`archive_sha256`, the SHA-256 of its bytes; and `repository`, the address the
comparison links start with. The tool reads this from the tree it judges.
Until then the rules for one file hold, and a file named
`CHANGELOG-ARCHIVE.md` without the setting is refused. The reasons are under
[Why the old changelog is an archive](#why-the-old-changelog-is-an-archive).
With an archive, `check-pr`, `check-state`, `sync` and `assemble` refuse a tree
that breaks one of these rules, and change nothing:

| Rule | Detail |
|---|---|
| Plain files | Both are ordinary UTF-8 text files in the top folder. A missing or empty file, a link, a folder, a submodule and an executable file are refused, in a commit and in the working folder. Where git ignores the executable bit of the folder (`core.fileMode` is off), the one in its index counts |
| The archive stays | Its bytes have the SHA-256 the setting names, also those of a version that is not released yet. Only `check-pr` compares it with the target: it is byte for byte the same, and the pull request that adds it copies the target's `CHANGELOG.md` unchanged. It is never replaced or removed |
| The setting stays | Once the target has an archive, `check-pr` refuses any change of `changelog` in `.release/config.json`: the name, the digest and the address. So the comparison links keep their address too, also when the project moves |
| Released text | A release from before the archive has its text in the archive. A later release fixes both files: the archive, and every released version `CHANGELOG.md` held. The link lines of a version, such as `[guide]: docs/guide.md`, are part of its text; only its own comparison link is not. A named link in a frozen version also keeps its target when its definition stands elsewhere in the file. A new link needs another name |
| Names of versions | The heading of a version is a link by its name, so only the comparison line at the end of its own section defines that name. A version name in brackets with a colon behind it is refused everywhere else in `CHANGELOG.md` and in a fragment, for every version: in a quote, a list or a footnote, indented, and also in a sentence or an example. Give the link another name, such as `[version 2.0.0]`, or leave out the colon |
| Quoted link definitions | Definitions of other names in a quote, such as `> [guide]: docs/guide.md`, are also checked by eye: the tool does not notice when two for one name, outside the frozen version, change places |
| Rewritten versions | A released version may stand in `CHANGELOG.md` as a rewrite when the archive holds its original. It needs no impact comments. Once it is on `main` it is frozen too |
| Order | Newest first and no version twice, inside each file. A version may stand once in each |
| Form of `CHANGELOG.md` | A link to the archive before the first version; for each version a real date, a summary before the first group, and exactly one link line that compares it with the published version before it. An older version without a verified public release was withdrawn and is skipped, also when its tag is still there. The local checks do not ask the host and count each local stable tag as published |
| Links | A link into the archive leads to one of its headings. `CHANGELOG.md` defines each link name once, because a reader follows only the first definition. Every relative link in the archive leads to a file, so a page it links to stays or leaves a page behind. A symbolic link does not count as a file, whatever it leads to |

`check-pr` matches pending entries by label.

| Case | How `check-pr` treats it |
|---|---|
| Identity | A pending entry is identified by its bold label (`- **Label.** text`), which is unique among pending entries. A duplicate or an unlabelled entry blocks |
| Legacy group | The bounded legacy group keeps its explicit identity (`legacy:pre-policy-v3`) |
| Extent | An entry is the whole bullet as Markdown renders it, including unindented lines that continue its paragraph |
| Comparison | The checker cannot prove that a change keeps an entry's meaning, so entries compare byte for byte and a rewrap is an edit too. In code and nested Markdown, whitespace carries meaning |
| A new label | An addition |
| A missing label | A withdrawal, which needs the `Withdrawal` field. Removing a fragment withdraws its labels |
| A changed body or impact under a kept label | An edit of that item, assessed at its impact like an addition, whatever the declaration |
| The entry moves under another heading, or between a fragment and the written section, with its bytes unchanged | Not an edit |
| A lowered impact | Needs `Withdrawal` |
| A renamed label | A withdrawal plus an addition |
| A note outside entries, such as the upgrade steps | Carries no impact and is judged in review |

Three planes check release state, from cheapest to authoritative:

| Plane | What runs | Blocks |
|---|---|---|
| Pre-push | `release.py preflight` for each pushed branch | only a push that breaks a release tree its base kept valid, also with a version too large to publish |
| `codeflow integrate` | `release.py check-state --structural` in the test stage | an invalid tree |
| CI, `codeflow-release.yml` | `release impact` (full `check-pr`) on pull requests; `release state` on pushes to `main`; a line push starts no run | yes |

The first two planes are the local planes:

| Local plane rule | Detail |
|---|---|
| Where they run | Only in a project whose `.codeflow/project.toml` sets `release.backend = "codeflow"` and that carries `scripts/release.py` |
| What they judge against | The recorded bootstrap and the local stable tags. They say "not checked against the host" |
| Published tags | Every local stable tag counts as published, so a pending version never reuses one |
| Preflight range | The branch against its pull request target: a task branch's `integration_target`, else `main` |
| PR draft | Set `CODEFLOW_PR_DRAFT` to the saved body path; the hook passes it as `--body-file`. Direct preflight runs also accept `--body-file` |
| Declaration warnings | With a readable draft, preflight runs the shared PR verdict against its local baseline and range. Marker-floor and entry-equality errors name the rule and warn without blocking. Without a body it says these rules were not checked; an unreadable or invalid body warns |
| Limits | Preflight does not read host state or prove the target is current. Use `check-local` with a fetched target for the hosted verdict |
| Missing entry warning | The preflight warns when that range touches behavior paths with no pending entry added or edited, in a fragment or the section, and no `Impact: none` in the local PR draft named by `CODEFLOW_PR_DRAFT` |
| Work in progress | A missing entry never blocks a work-in-progress push |
| Base already invalid | The preflight only warns, so it does not catch every new break there. The pull request job does |
| Behavior paths | Every path outside `docs/`, `project-management/` and the record templates, with the skill trees always included |
| Path table | `crates/codeflow-core/src/workgraph/path_sets.toml`, which `codeflow ci` also reads for the adopter-facing set |

**Typed repair.** When the base fails its own release state and the proposed
merge passes, `check-pr` accepts a PR that changes only `CHANGELOG.md`, its
fragments and the version stamps of the coupled files. Any other PR onto a broken base is
refused until the repair lands.

| Typed repair rule | Detail |
|---|---|
| Coupled files | `Cargo.toml`, `Cargo.lock`, `.codeflow/project.toml`, `.codeflow/manifest.json`, `AGENTS.md`, `CLAUDE.md`, and the managed baselines of the last two with their manifest hashes, which `sync` writes together |
| Configuration | Comes from the base, so a repair that changes `.release/config.json` is refused. The output names the invariant repaired |
| Pending entries | A repair keeps every existing pending entry byte for byte. It may remove a whole fragment, a withdrawal of its labels, and never edits one. An edit waits for its own PR |
| Changelog archive | A repair may put back only the archive whose SHA-256 the configuration names |
| Rewritten versions | A repair never changes the words of a rewritten version or where its links lead, only its heading and its own comparison link. A changelog too broken to parse is read heading by heading. When the check cannot show that each released text stays the same, as after a lost heading or with two different texts for one version, it refuses the repair, and a person has to decide |
| Baselines and manifest | When a repair touches a managed baseline or the manifest, each baseline carries the one managed stamp of the release version and the manifest records its exact hash |
| Still enforced | Published sections are held to their exact public source. Version non-reuse and the impact floors still apply |
| Authority for history | The base is always judged by the configuration it carries. A PR never supplies the authority for the history it is judged against |
| Older shape | One older shape is read: a bootstrap record without its comparison tree, as `main` carries |
| Older shape tree | Its tree is derived from the recorded comparison commit when the tag carries the same tree, and the output says so |
| Other configuration | Any other configuration the checker cannot read refuses the PR |
| Checker version | A PR runs the checker in its own merge tree, so a line whose checker predates the typed repair cannot take a green repair PR. The TSK-106 review record replays that case |

**Errata.** Published sections stay byte-frozen. A correction is a dated
note in the `## Errata` block of `CHANGELOG.md`, before the first version
section, written as `- YYYY-MM-DD, X.Y.Z: note` and naming a published version.
With an archive, the version may stand in either file but not be a withdrawn one,
and an erratum from before the archive stays there.

#### Why the old changelog is an archive

Decided on 23 December 2026 (TSK-1772). The old changelog moves to
`CHANGELOG-ARCHIVE.md` byte for byte and never changes again. `CHANGELOG.md`
starts anew by the [changelog standard](changelog-standard.md) and may hold a
released version in new words when the archive holds its original.

| Decision | Reason |
|---|---|
| Keep the old text in an archive and rewrite beside it | The old entries describe source code, checks and task numbers, and readers could not use them. Each new statement can still be checked against its original |
| The configuration names the SHA-256 of the archive | A release from before the archive does not hold it, and the archive may hold a version that is not released yet. With the digest, every check sees a change of the archive alone. When both are changed together, in text no release holds yet, only `check-pr` sees it, which has a target to compare with |
| The tree that is judged says whether it has an archive | The job `trusted: release impact` judges a pull request with the `release.py` and the configuration of the default branch, and the pull request that adds the archive changes that configuration |
| `assemble` takes the date and the summary | The standard asks for both and for a comparison link. The date is the day the release was prepared. Nothing compares it with the clock, so a stopped publication can be tried again from the same source |
| The tool lands first, the archive in a second pull request | The job `release impact` runs the pull request's own `release.py`, and `trusted: release impact` that of the default branch. The one from before this decision refuses an archive |

What this changes:

| Where | Change |
|---|---|
| ADR-0062, only with an archive | The pending heading has a date once `assemble` has written it. Released text stays frozen |
| ADR-0082, only with an archive | `assemble` also writes the date, the summary and the link. Pending entries still live in fragments |
| Order of entries, also without an archive | In each group breaking entries stand first |
| Checks before the first write, also without an archive | `assemble` checks the released text. `assemble` and `sync` check the size of the new version and the new text of `Cargo.toml` |
| Size of a version, also without an archive | The pre-push preflight and `verify-publication` check it too, as `check-pr` and `check-state` already did |
| Runs of `sync` and `assemble`, also without an archive | One at a time in a work folder. `Cargo.toml` is replaced as a whole. Fragments go only after `CHANGELOG.md` was read again |
| Links in released text, also without an archive | Where a named link leads is part of the released text. Without an archive the links named after a version or `Unreleased` stay outside it, because the old changelog keeps them together at its end |
| `assemble` without a fragment, also without an archive | It runs `sync` when the version stamps or the heading are not those of the entries, which it did not do before |

What it costs:

| Cost | Detail |
|---|---|
| Two files | A reader finds the original of an old version in the archive |
| Linked pages | A page the archive links to can only be removed when a page stays in its place |
| The address | When the project moves to another address, the comparison links keep the old one. To change it, a person has to decide and change the tool first |
| Mistakes | A mistake in a rewritten version on `main` is corrected by an erratum |
| One check | When someone changes the archive and its digest together, in text no release holds yet, only `check-pr` sees it: it compares both trees, while `check-state` reads one |

### Releases ship from `main`

Releases ship from `main`. An epic line reaches `main` through its own
reviewed pull request, merged by a human, and the release is dispatched from
`main` as the sections below describe. The release-integration workflow, which
merged epic lines into `integration/release-3-0-0-r3`, was retired on
2026-10-13. A future release branch would bring it back through a reviewed
change.

### Same-PR preparation and deliberate publication

1. Add curated notes and adjacent impact markers in the normal work PR's own
   fragment, `changelog.d/<task id>.md`. Then run
   `python3 scripts/release.py sync --repository sathyassn/codeflow`.
   - It discovers public state read-only and calculates from the latest
     verified public release.
   - It updates coupled stamps through Cargo and `codeflow update` only when
     needed.
   - It never pushes, opens a PR, tags or publishes.
   - Read-scoped PR and main checks cannot see GitHub draft releases and do not
     claim to. The publisher guards check draft absence later with write scope,
     while behaving read-only.
2. Refresh against the current target before merge. The human merger requires
   the fresh check described in the Merge row of Architecture.
3. Before the tag, render the notes from the final assembled source:

   ```sh
   python3 scripts/release.py release-notes --ref <source> --source <source> \
     --tag vX.Y.Z --repository sathyassn/codeflow --output notes.md
   ```

   Read them twice, as a new user (what the release does) and as a user
   upgrading from the last release (what to do, in order). Record both reads in
   the release checklist.
4. When the evidence is complete, the operator tags and a human dispatches
   cargo-dist's generated Release workflow, as the Dispatch row describes.
5. The authority job, the recheck, and cargo-dist's upload, announcement and
   verification run as the remaining Architecture rows describe.

### Public version baseline

A baseline advances automatically only from a stable public release with an
exact-source marker and asset digests. A stable-looking prerelease, a draft, or
a tag without a verified public release is never a baseline.

3.0.0 is published, but `.release/config.json` still records the bounded
v2.1.0 bootstrap as historical provenance. The automatic baseline is the
highest verified public release, 3.0.0. It keeps v2.1.0's public source and tag
mismatch as recorded facts.

| Fact | Value |
|---|---|
| Live `v2.1.0` tag, the immutable comparison point | `d70c6f17d4bf199a545c843856b3ded4681aff20` |
| Commit identified by the published `source.tar.gz` | `3c3efdb91009361e18b0fabad699b5e875d4e4dd` |
| SHA-256 of that `source.tar.gz` | `1501e0d81716dadd3aa4dc1c56348dd7321abd9cdca90b8f5deb89ea20d54beb` |
| Tree of the `v2.1.0` tag in both repositories | `c00d62202df12d8aab2caf4ff90a81491f294a8f` |

- The release target and the published source agree with each other and
  differ from the tag. Never move the `v2.1.0` tag.
- The commit ids above belong to the original repository. The public
  repository's history is a path-filtered copy, so its `v2.1.0` tag has a
  different commit id with the same tree.
- The check therefore requires the tag to resolve to that tree, the host tag
  to match the local tag, and the public release to carry `source.tar.gz` with
  the recorded SHA-256. A tag moved to other content still fails.
- The bootstrap accepts the already-staged 3.0.0 pending section.
- The verified public 3.0.0 release replaces the bootstrap record as the
  automatic baseline.

### When publication stops

Never move or delete the tag of a stopped publication, and never overwrite its
assets.

| State after the stop | Next step |
|---|---|
| No tag and no release | Reverify current main, create the tag at it and redispatch |
| Exact empty draft, or the tag at the dispatched source with no release | Resume, only for the same source and notes |
| Draft with assets, or a mismatched draft, and no tag or the tag at the dispatched source | Delete the draft as described below, then reverify that current main is still that source and redispatch |
| Public release whose post-announce verification failed | Rerun only the failed job in the same run, which still holds the built files; never edit the release or its tag |
| Tag with another source | Leave the tag as it is; the operator decides the recovery |

A draft is not public, so it can be deleted:

1. Confirm `gh api repos/sathyassn/codeflow/git/ref/tags/vX.Y.Z` answers 404,
   or points to the dispatched source.
2. Delete the draft with `gh release delete vX.Y.Z --yes`, without
   `--cleanup-tag`.
3. Reverify current main and redispatch.

- A public version is spent forever. No tag or version is repurposed.
- Material work and withdrawals stay blocked while an attempt is unresolved.

### Critical issues

CodeFlow's routes for a critical defect:

| Step | CodeFlow's route | Who decides |
|---|---|---|
| Process | The issue-handling reference, `.agents/skills/cf-method/references/issue-handling.md`, defines a critical defect and the order of responses; the operator set the routes below on 2026-10-04 | the operator |
| Marking | The `critical` label at intake, naming the criterion that holds; the bug report template asks the reporter for the same criteria | the primary |
| Interim guidance | A workaround that is true now, tested before it is posted, in the issue the same day and in the release plan when adopters are affected; it needs no release and changes no guard | the primary |
| Prioritized fix | The fix moves ahead of planned work in its own epic | the primary; the operator when it moves another epic's planned work or work the operator ordered |
| Release | Only from the current tip of `main`, so every pending change rides with the fix; the fix lands first and `main` stays green and releasable. Issue 48 (the 3.0.0 managed secret scan covers every branch, so one branch's finding turns an adopter's pull requests red) is fixed in 3.1.0 this way, not in a 3.0.1 patch | the operator dispatches |
| Adopters told | The issue comment, the `CHANGELOG.md` entry with its `Migration` line and the release notes; a security defect goes through [private vulnerability reporting](SECURITY.md), never a public issue | the primary writes, the operator publishes |

#### Why there is no maintenance branch

| A maintenance branch, such as `release/3.0` for a 3.0.1 patch, would change | Where | What it needs |
|---|---|---|
| Publication guard: the dispatch must run on `main` | `.github/workflows/release-plan-authority.yml:41`; `verify_authority` in `scripts/release.py` | accept a second ref |
| Publication guard: the source must be the current `main` tip | `.github/workflows/release-plan-authority.yml:43`; `verify_publication` in `scripts/release.py` | accept a source that is not `main` |
| Publication guard: the source must be a PR merged into `main` | `verify_authority` in `scripts/release.py` | accept a merge into the branch |
| One pending section, bumped once from the published baseline | `expected_pending` in `scripts/release.py` | a second live `CHANGELOG.md` section and target |
| Branch protection | repository settings | rules for the new branch |
| A fix that applies to both lines | each such pull request | landed twice, once per line |
| Loosening a publication guard | the rows above | a security-relevant operator decision, taken with this cost stated, never a step taken under pressure |

### Re-verification before tagging

Before tagging, re-verify these claims against the currently installed harness
versions. These surfaces move fast, and the versions pinned in ADR-0008,
ADR-0013, ADR-0014 and the parity section of
[the harness posture](harness-posture.md) decay.

| Surface | What must still hold |
|---|---|
| PreToolUse payload contract | The `git-guard` and `exec-guard` contract still matches what Claude Code and an interactive Codex session send |
| Codex hooks | The Codex `hooks.json` events still fire as documented |
| Codex permission profile | The `cf-guard` permission-profile keys in `.codex/config.toml` still validate |
| Codex strict config | Run `codex --strict-config doctor` from a checkout with the shipped `.codex/config.toml` in place. `--strict-config` errors on any field the installed Codex no longer recognizes |
| Claude settings and hook schema | `.claude/settings.json` still matches what the installed Claude Code expects |
| Duo contract and interactive lanes | The host-neutral duo contract test passes. Both native interactive lanes complete a scoped canary with the task's required Model Context Protocol (MCP) tools: Claude Code to Codex through the interactive Codex CLI in a Herdr tab (the plugin only as a recorded fallback), and Codex to Claude through task-scoped Herdr (tmux as the last fallback) with the qualified tracked Stop/StopFailure lifecycle, as `cf-model-orchestrator/resources/routing/transport.md` states. Record versions, effort, exact commands, observed tool access and graceful degradation. Auth status output never replaces a working interactive session |
| Ensemble and model bindings | The current ensemble record, selectors and effort and worker policy name only bindings qualified for this release. Every `capability-supported` harness catalog entry still proves the full capability contract, and catalog support is never taken as concrete binding qualification. Any changed concrete binding has an approved full native result, not only a diagnostic pack. `codeflow doctor --check model-bindings` passes for each retained local promotion record, or the exact non-probeable native canary needed is recorded; requested and observed identity, harness version and declared settings drift are resolved. The repository's project selection is absent or empty, or resolves atomically to exact stable-role binding IDs; a diagnostic pack or parseable harness name is not promotion evidence |
| CodeQL | Before the repository is public, no committed CodeQL workflow has entered the portable scaffold and the CodeQL state stays pending. After it is public, enable GitHub CodeQL default setup for Rust with `security-extended`, and confirm tool status shows the intended files analyzed with zero extraction or configuration errors. Treat it as advisory until five consecutive applicable PR runs are healthy, then decide separately whether branch protection should require it. Roll back branch-protection requirements before disabling the setup |
| Coverage | The one instrumented run, `cargo llvm-cov nextest --workspace --no-fail-fast --fail-under-lines 90 --profile codeflow` (the `rust-coverage` target of the full gate), passes locally. CI runs the same command as three hash shards and applies the same floor to their merged count. CI billing or availability never substitutes for this evidence |
| Distribution plan | `cargo dist plan --output-format=json` lists all four archives, both installers and the native runner rows |
| Source archive | `source.tar.gz` comes from `git archive`, so it leaves out `docs/verification/` (`export-ignore` in `.gitattributes`). A contract test compares the real archive with the tracked files |
| Installers | Canary the shell installer on each macOS and Linux architecture and the PowerShell installer on Windows. Confirm WSL2 selects the Linux archive and native Windows installs `codeflow.exe` |

Record new verification in a current ADR or release note, and update
[the harness posture](harness-posture.md) if parity drifted. Historical ADR
bodies stay append-only.

### Ceremony check before a release

Before the tag, run the ceremony report over the release's window, from a
clone that has fetched every epic line:

```sh
codeflow report ceremony --since <the previous release's date>
```

- Compare it with the recorded baseline in
  `docs/verification/ceremony-baseline-2026-09-28.md` (pull requests per
  logical change, the record status count, review rounds and refusals).
- Paste the output with a one-line comparison into the release checklist.
- The report informs the release decision and never blocks it.

| Report field | When it prints `unknown` |
|---|---|
| Review rounds | The host cannot answer or holds no review |
| Refusals | Any part of the window before this clone began recording them |

Neither value is estimated.

### Versioning in a project that consumes CodeFlow

CodeFlow gives your repository the groundwork for clean releases. The
commit-msg gate enforces Conventional Commits, so your history supports SemVer
derivation. CodeFlow does **not** scaffold a release pipeline. Release, version
and changelog tooling is stack-specific and stays yours to choose. Because your
commits are already conventional, each of these tools gets clean input.

| Situation | Reasonable choice |
|---|---|
| Rust crate, published to crates.io | `release-plz` (the standard) or `cargo-release` |
| Rust binaries, not published | `git-cliff` + `cargo-dist`, or an equivalent reviewed policy |
| Any language, PR-based automation | `release-please` |
| Changelog only | `git-cliff` or `conventional-changelog` |

Release tooling is as stack-specific as a test runner. CodeFlow records
standards and enforces commit hygiene, and each consumer chooses the release
tool.
