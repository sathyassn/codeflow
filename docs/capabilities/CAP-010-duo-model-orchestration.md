# Duo model orchestration

<!-- WHAT layer, graduated from docs/capabilities.md. The registry keeps the
     machine-read yaml block, a summary, and a link here; this file holds the
     full contract for CAP-010. Update both in the PR that ships the work. -->

## Concept

**Two model families discover the same work independently, then one plan is
challenged once.**

`/cf-model-orchestrator` is the host-neutral entry for routed repository work.
The paths a change touches decide what is routed:

- an adopter-facing path (product code, managed instructions, hooks, policy,
  CI, shipped templates, watched contracts)
- research or analysis that will drive such a change
- plan, design, security or irreversible work

Other edits go direct. The orchestrator selects the smallest complete outcome
mode, so research or planning-only work settles an evidenced artifact and stops
before implementation. In the first stage, the two lanes share no context edge.
How the work it plans then reaches `main` is on
[how work moves to main](../delivery.md).

It is for the two primary seats and the host that runs them. It is not a
model router and not the unattended pipeline, which stays single-vendor.

## Architecture

The flow from brief to review:

```text
  immutable brief; its scope is where each seat starts
        |                       |
        v                       v
  Claude seat discovers   Codex seat discovers     (no context edge)
        |                       |
        +-----------+-----------+
                    v
  host records both outputs, disagreements kept
                    |
                    v
  Claude drafts one plan; Codex or a different lineage challenges it
                    |
                    v
  Claude and the challenger approve one version, or the host stops
                    |
                    v
  executor first-verifies -> primary inspects and accepts
                    -> another lineage reviews independently
```

Discovery stays separate until both outputs exist. One plan follows, and each
unit is reviewed by a lineage other than its author's.

Both seats independently discover from the same immutable brief, whose
scope is where each starts, and neither sees the other's findings first. Each seat covers:

- source and documentation evidence
- assumptions verified or still unresolved
- edge, error and security cases
- risks to compatibility, data, UX and operations

The host records both outputs without collapsing disagreements. Then:

- Claude drafts the one plan from its native session, and Codex challenges it
  against its own findings. Codex is the preferred cross-family seat, not a
  required one: when it is unavailable, any other family's seat takes the
  challenge and review, and reduced assurance means no other family was
  available. There is no second plan and no reconciliation round.
- The plan names each task's responsible primary, actual binding-or-route
  executor, execution mode, routing reason and provenance, and cross-lineage
  reviewer.
- Settlement ends when Claude and the challenging seat approve one version or
  the host stops for the operator. Approval of an older version does not carry forward.
- A task inside an approved epic does not repeat discovery. It starts from the
  epic plan.

After approval, only a change of outcome, cross-task interface, dependency
graph or safety boundary creates a new plan version. A reassignment is
recorded where the assignment lives. For an unstarted task, it rides in the
batched epic amendment (ADR-0076). Each unit then goes through three steps:

- The actual executor first-verifies the unit.
- The responsible primary inspects and accepts it.
- A lineage different from the actual author's reviews it independently.

The selected `claude-judgment-primary` owns integrated Claude quality judgment
without claiming independent review of its own unit.

Each seat is reached through its vendor's own native interactive harness, so
the host a session starts in decides the transport, not the contract:

| Host | How it reaches the other seat |
|---|---|
| Claude Code | Reaches Codex through the interactive Codex CLI on its app-server, in a Herdr tab; the official plugin is an optional fallback |
| Codex App or interactive CLI | Reaches Claude through the interactive Claude CLI in a Herdr tab, the named-tab terminal host for an interactive peer CLI |
| Grok Build | Reaches Codex and Claude the same way, each in a Herdr tab |

Any host may drive a reachable Herdr server, and tmux is the last fallback
when none is reachable. The rule is stated once in
`cf-model-orchestrator/resources/routing/transport.md` (ADR-0077).

Grok and extra families:

- Grok-hosted lane canaries are in the repository at
  `docs/verification/grok-host-duo-canary-2026-09-07.md`. They are not a
  qualified binding.
- Claude and one cross-family seat remain the quality floor; any other family
  can take the cross-family seat.
- Extra catalog families (today Grok) are named when a routing-policy trigger
  fires and the family is available. Unavailable is an evidenced limitation,
  never a silent third vote (architecture decision record ADR-0054).

| Rule | Behavior |
|---|---|
| Effort | Primaries default to high, use proportionate worker effort when useful, and obtain same-family xhigh reasoning on trigger mid-session rather than restarting the host (ADR-0056) |
| UI work | Claude executes and runs the implementer check, and Codex runs Computer Use QA on the app-server. If Codex produced the UI, Claude QAs independently |
| Other harnesses | Another harness, including Hermes (an outer coordinator, not a native CodeFlow host), normally delegates the repository task to one native CodeFlow host. Direct coordination requires both native lanes and the full contract |
| Roles | Explicit host, peer and worker roles prevent recursive orchestration |

## Technical

The operating rules this capability enforces once a plan exists.

### Design direction

For material product, UX, interaction, or visual-direction work, the
orchestrator loads `cf-design` and records a proportionate `DESIGN_INTENT`
inside that same plan (ADR-0043, ADR-0051).

| Situation | What the orchestrator does |
|---|---|
| Cosmetic change | may collapse as not applicable |
| Bounded work in an established system | may conform to it |
| New surface | settles a direction |
| Materially open novel work | compares two or three viable directions first |
| Language, voice and appearance modes | resolved only where applicable, from project evidence. Localized quality needs localized evidence. Mode claims need rendered preference and persistence evidence. CodeFlow utility defaults do not become product design authority |
| After selection | further variants require one named unresolved material choice and stop when it is settled |
| References and assets | material ones retain proportionate authority, rights/privacy, transformation, and product-use provenance |
| Material feedback | names the exact reviewed version in Plan vN+1 rather than a parallel design database |

Who holds which design duty:

- The Claude judgment role leads intent, owns real design implementation and
  fidelity, and directly executes until a matching Claude design route is
  scoped-qualified.
- Candidate design routes are limited to controlled disposable qualification
  fixtures.
- Scoped-qualified routes execute only exact evidenced tuples and never acquire
  direction or fidelity-approval authority.
- Another family designs only under an explicit task-specific operator
  override. Claude absence alone is not one.
- A project may name a later line of the Claude design owner seat as a
  standing design co-owner or consultant in `.codeflow/model-selection.json`
  schema 2, committed on the task's integration target. The co-owner designs
  after the first line and gives the `design-approval` duty, which is
  separate from the cross-family review and never counts as it; when both
  are configured, both are required.
- Codex challenges feasibility and fidelity, and both approve the exact plan.
- Review anchors blocking design findings in the accepted brief, intent,
  accessibility target or observed behavior rather than taste.

The design-direction eval pack covers:

- selection and operator precedence
- evidence-grounded design-choice review
- bounded refinement
- sourcing and privacy
- reviewed-version retention
- distinct evidenced product voices
- localization honesty
- utility and product isolation
- appearance-mode behavior
- accessibility
- rendered fidelity

### Quality floor and routing evidence

The shared quality and routing resources require:

- reproducible evidence
- relevant unit, integration, e2e and UI tests
- the project's configured coverage gate (CodeFlow's own is
  `--fail-under-lines 90`)
- security review on its trigger
- review that ends on evidence rather than a round count (ADR-0076)

They also block material avoidable complexity:

| Who | Duty |
|---|---|
| Both seats | review design proportionality |
| Every executor | first-verifies the smallest coherent implementation |
| The accountable primary | inspects it |
| A lineage different from the actual author's | independently reviews it |
| The directly invoked Claude judgment primary | reviews the settled design and actual integrated diff for the final quality verdict |

Substantial prose additionally loads `cf-editorial-review`. Both seats protect
technical meaning and evidence, and the Claude judgment primary owns the final
contextual voice and editorial verdict.

Cross-model callers invoke both primary seats directly. They use the
selectors, default and escalation effort, triggers, and permitted internal
routes in the current ensemble record: `current-ensemble.json`, the managed
list of primary selectors and effort defaults.

- Primary seats retain their plan, integration and approval duties.
- Each owning primary controls its internal routes.
- The selected Claude primary owns Claude-side judgment.

A natively proven candidate may execute bounded non-design work under primary
review without becoming qualified. A scoped-qualified claim is limited to its
evidenced tuples and remains distinct from full primary promotion or an
economy/default claim.

Each run records actual model versions, applied effort and route,
requested-versus-observed provenance, and scoped usage evidence. It does not
infer availability, application, quota or savings.

### Whole-flow and UI isolation

For a material changed journey, the end-to-end plan maps:

- the affected entry
- in-project components
- persistence or queue
- the external seam
- infrastructure and runtime wiring
- the observable result
- the recovery path

One faithful vertical run crosses every applicable changed boundary.
Disconnected unit or integration passes and a mocked changed service are not
whole-flow proof.

Parallel UI tasks allocate the following, without attaching to the operator's
browser or active desktop:

- task-owned isolated browser state
- applicable listening and application endpoints
- namespaced test data
- run-scoped artifacts
- teardown evidence

The project supplies its own allocator and ranges, namespace, artifact,
retention and cleanup commands during customization (ADR-0044).

### Task graphs and durable records

Planning happens once, when an approved brief or spec is broken into an epic
and its tasks (ADR-0076). The flow from there to `main` is on
[how work moves to main](../delivery.md).

- For one obvious task, the settled plan records
  `TASK_GRAPH: N/A (single task)`.
- For multi-task work, `/cf-plan` turns the approved assignments and real
  dependencies into one acyclic Plan vN graph that both approvals cover.
- Every durable task lists its direct structural predecessors in
  non-executable `depends_on` frontmatter. The metadata preserves topology and
  does not execute the plan.

| Rule | Behavior |
|---|---|
| Edges | ordinary completion uses bare edges, and bare active predecessors must land. Only genuine pre-approved decisions use observable guards |
| Guards | select mutually exclusive branches. A later join may list every structural candidate while waiting only for active predecessors plus resolution evidence for the alternatives. Missing or ambiguous guard evidence creates Plan vN+1 rather than an improvised route |
| New plan version | a change of outcome, cross-task interface, dependency graph or safety boundary forces Plan vN+1 and both approvals. An ownership change and a task's own criteria change do not (ADR-0076 narrows ADR-0040) |
| Same plan version | ordinary steps, bounded rework, extra strengthening tests, in-node implementation detail, or another safe topological order inside the same contract remain execution-ledger evidence |
| A later change of scope | a follow-up, a new or split outcome, a reassignment or another task's criteria ride in one batched epic amendment on a `plan/` branch with one other-lineage reviewer. One amendment may span several epics and names each (ADR-0078). Nothing plans again per task |
| `validate --docs` | checks canonical identities and filenames, references, relationship shape, parent-or-standalone ownership, spec readiness, stable integration targets, completed acceptance criteria, and malformed, dangling, self-referential, duplicate, or cyclic topology |
| `codeflow work start` | checks the planning anchor of the task the branch carries on any work prefix (`task/`, `fix/`, `feat/`, `spike/` and the rest; not `plan/` or `integration/`). The anchor is the epic's planning change for an epic task, or the record at head for a standalone task whose record arrives in its own pull request. The check covers the parent or standalone rationale, approved specs and completed predecessors, and does not mutate repository state |
| CI, once per pull request | applies the same read-only merge-base check when full-tier or recognizable historical task tracking is active, proving validated planning is present on the declared stable target. The per-commit hook does not. CI shares the structural core of the check and not the start gate, so it admits a standalone task's own record that arrives complete with a valid acceptance block |
| Planning level | both report at the `git.work_planning` level: `warn` by default, which reports the finding and lets the work continue, or `block`. A declared target whose local branch is strictly behind its configured upstream anchors on that upstream, with a note, and a diverged pair is refused |
| Acceptance | the acceptance block rides in the task's own pull request as its last commit. A closeout cannot retroactively approve a material change |

#### Pull request classes

With tracking on, `codeflow ci` classifies every pull request as one of:

- tracked: `Task: TSK-NNN`, or the id the branch carries
- a planning amendment: `Task: EPC-NNN`, or `Task: EPC-001, EPC-002` naming
  every epic it changes, with records, `docs/plan/`, other docs outside the
  adopter-facing set, and `AGENTS.md` with its managed block unchanged
  (ADR-0078)
- an epic's integration line: `Task: EPC-NNN`. A task of the epic, or of an
  epic whose record declares the line as its `parent_line`, targets it, it
  lands on the default target, and it holds merges or direct commits with
  landed `line_adoptions` entries in its epic record (SPC-013 R-52). One
  level only: `parent_line` names the anchor epic's own line. When the
  anchor epic itself declares a `parent_line`, a declaring epic's task is
  refused, and once the anchor holds such a task the whole line refuses,
  its own epic's tasks included (TSK-1286)
- a sync of the default branch into a line: `Task: EPC-NNN` naming the
  epic of the integration line it targets, from a branch that carries no
  task, when every commit beyond the line and the default branch's trusted
  commit is a two-parent merge whose second parent is on that commit and
  whose tree is the clean merge of its parents; its criteria stay frozen,
  it takes the default branch's version of records whose home is not the
  line, and it never changes a record whose home is the line (TSK-1312)
- an automation profile

Related rules:

- With tracking on, a pull request that names no task and no epic, on a
  branch that carries none, is refused (every pull request names its task or
  epic). A release range, an `integration/` branch and a change covered by a
  secret-scan exemption are also refused without one. The `Task: none` route
  is gone, and `git.direct_changes` is accepted and ignored.
- Where tracking is inactive, the `Task:` line names the harness's tracked
  unit.
- The range is one diff from the merge-base, and tracking is read at the
  target as well as the head.

Refused:

- an unclassified range
- a mismatched `Task:` line
- a pull request that adds an epic task's record and claims it
- any record added beside a standalone task's own
- a spike that lands anything but `docs/research/` findings and its own record
- a planning amendment that changes a record of an epic it does not name

A standalone task's own record, added in its pull request on a branch carrying
its id, is admitted through the structural checks of readiness and may arrive
complete.

Task and record commands:

- `task new --standalone-reason` may run on the task's own branch.
- `task new --follow-up-of` runs on a `plan/` branch for an epic task.
- A standalone task never uses a `plan/` branch. Its follow-up is a standalone
  task, filed on a task branch cut from the target with its record filled in
  and committed, then claimed with `work claim`. It lands with its work in its
  own pull request (TSK-214).
- `epic new --integration` and `adr new` (numbered, written `proposed`) are one
  command each.
- `init` writes a stack default for `git.product_paths`, and `update` adds it
  once. That default, with `git.breaking_watch_paths` and the embedded contract
  path table, decides which ranges count as code for the pull request section
  rules.

#### Readiness

One readiness core judges a task for `work next`, `work claim`, `work start`,
`status`, `orient` and CI. A task is ready when:

- its status is `todo`, with no Blocker and no `awaiting_selection`
- its specs are approved
- its epic is open, or it is standalone
- its code dependencies are complete in the execution base
- its research or decision dependencies (`{id, kind, pin}`, the pin quoted) are
  complete at their pinned commit, which is on the predecessor's target, this
  task's target or the default branch; with any remote, each is read at a
  remote-tracking ref (a configured upstream on a configured remote, else
  `origin/<branch>`), and a local branch counts only with no remote

A pin that YAML reads as a number or as null is refused with the quote remedy.
A pin left out keeps the edge unmet.

- `work next` lists ready tasks first (the task a person marked with `work
  first` and the ready tasks it needs, then by the feature's place, an epic's
  `place` that an earlier feature waiting on the task can lift, then by how
  many open tasks wait on them directly or through others, most first, then by
  id, reporting the place, the mark and that count in text and `--json`), then
  landed, waiting and blocked tasks in id order, with
  reasons from the refs as last fetched. A task whose branch has landed with
  work beyond its own record while the record is open is `landed`, never
  `ready` (TSK-1038).
- Each state has one key for programs and one cf-ui sign and label for people,
  backed by `ui/look/states.json` and `ui/look/terminal.json` (embedded under
  `crates/codeflow-core/src/look/` and pinned by a contract test). Text output
  of `work next`, `status`, `orient`, and `estimate outcomes` prints the sign
  and label (coloured on a colour terminal when `NO_COLOR` is unset or empty,
  and in plain ASCII with zero escape bytes otherwise); `--json`, Markdown,
  record files, and command arguments keep the key:

  | Key | Label |
  |---|---|
  | `ready` | To do |
  | `active`, in a record `in_progress` | In progress |
  | `waiting` | Waiting for others |
  | `blocked` | On hold |
  | `landed` | Merged |
  | `complete` | Done |
  | `cancelled` | Cancelled |
  | `invalid` | Record error |

  `status` counts what the records say on its `work (as recorded)` line and the
  derived states on its `tasks` line, so one word can show two numbers there.
- `work claim` fetches, refuses a task a visible branch already carries, and
  pushes `task/TSK-NNN-<slug>` as an advisory claim.
- Claim selects the live target tip and records its base in Git
  independently of the ledger. Old behaviour kept for compatibility, not for
  new work: when a completed code predecessor is only on one other line, claim
  selects that line's tip.
  Start fetches and checks containment while preserving the planning anchor.
  Missing shared planning or two unmerged sources require line sync.
  Source advancement keeps a recorded base valid. Explicit replacement pins
  renew only reviewed claims after current review, ancestry and planning
  checks and a successful Git write.
  CI warns until the head contains its target's current tip and names the
  verified commit to merge. See [the command details](../cli.md#verify-notes).
- Old behaviour kept for compatibility, not for new work: `work claim` and
  `work start` accept a code predecessor that is reviewed but not complete,
  only through `--on TSK-NNN@<sha>`. The pin must equal the
  predecessor branch's tip. The Reviews section must approve that tip or an
  ancestor whose later commits change only the predecessor's own record path,
  read from the pinned work graph, and in that record only its status and
  Closeout.
  Every commit is checked, so a change later reverted still needs a new
  review, and a merge after the review is refused: the predecessor's own
  acceptance binding refuses a merge unless it is a clean re-merge of its
  target, and that re-merge changes more than the record, so this check
  refuses it too. A review may name a full revision or a uniquely resolved
  hexadecimal abbreviation of at least 7 characters. Repository owner,
  name and branch must match, and a cross-repository pull request is refused.
  - `claim` checks the pins and cuts the branch from the pin that contains the
    others. Incomparable pins refuse.
  - `start` checks each pin is an ancestor of HEAD.
  - CI still requires the predecessor complete at the merge-base when the task
    lands.
- `status` shows derived active, ready, landed and conflicting branches and
  epic progress. It never calls a live integration line removable.
- A selection that removes `awaiting_selection` lands only from `plan/`, and
  `spec new --for` links every consumer in one change.

#### Record transitions and frozen specs

Record status moves only by legal transitions (SPC-013 R-30 to R-35).
`codeflow task status`, `epic status` and `spec status` write the status and
only the sections the transition needs:

- a `## Blocker` with reason, owner and revisit for a blocked task
- Closeout lines `- cancelled:` and `- scope:` for a cancelled record
- a fenced `yaml` acceptance block on completion
- on reopening a closed task, the removal of its ended `first` mark, which the
  verb reports; the new text is read back and every other field compared
  first, and a mark the line edit cannot take out (an explicit `? first` key,
  an anchor another field uses) refuses the reopen with why

The status verbs and `codeflow work first` check the record's hash, then
replace the file. Known limit: a save by an editor between that check and the
replacement can be lost. The window exists for every record CodeFlow writes
and is not repaired by TSK-1838.

`codeflow work first --by <name>` writes the name the caller gives. CodeFlow
does not check who that is, and `work next` shows it as "named by the caller".

A complete task can be fixed in one PR:

1. Reopen it with a reason.
2. Fix it.
3. Complete it again with a reviewed commit inside that PR.

Rules for a reopened task:

- The old block and criteria are compared with the anchored target.
- Copied review blocks and a stale review carried by an earlier landing merge
  are refused.
- The separate planning-reopen path remains valid (TSK-140).
- Reopening keeps the old block under `acceptance_superseded:` with its reason.
  A task completed before the migration, with no block, records a Closeout line
  `- reopened: <reason>` instead.
- Sections and blocks inside HTML comments or enclosing fences never count.

Rules for specs:

- A spec is approved or superseded only in a planning-only change, and
  supersession adds its successor in that change.
- Approval reads the spec's `open_questions` frontmatter list and needs it
  present and empty. The `## Open questions` prose is context and is not
  parsed.
- A spec written before the field stays valid, but it is approved only once it
  carries the list. Null or a value that is not a list is an error (TSK-135).
- An approved spec is amended in place until it is `implemented`. After that,
  its text below the frontmatter is frozen and a change to it is refused, so a
  changed contract is a new spec.
- The judge reads the spec's history, so a later supersession or consumer
  reopen does not thaw it.
- `spec status <id> draft` is never written. It gets the same refusal as the
  hand edit, naming both routes (TSK-169).

The verbs are safe editors, not the only writers. One core judge rules on a
verb's proposal, on a hand edit (`validate --docs --since <ref>`) and on each
record a pull request changes (`codeflow ci`).

- No verb writes `in_progress`.
- Spec `implemented` is derived from the consumers, so an approved spec whose
  consumers are done is healthy and draws no warning.
- A Closeout item `- acceptance: historical evidence unavailable; ...` that
  names the landing merge stands in for the acceptance block of a task
  completed before the migration baseline and never reopened since
  (SPC-013 R-101).
- Epic close needs every task terminal, every criterion verified and every
  consumed spec implemented or still consumed.
- A cancelled task never verifies a criterion. One served only by cancelled
  tasks is verified, like an unserved one, in the epic's own acceptance block
  with its evidence.
- The verb, CI and the release judge bind that block as a task's. Its reviewed
  commit exists with only the epic's status and Closeout changed after it, and
  a waiver names a planning-only amendment of that criterion inside the
  reviewed commit (TSK-214).
- New records list criteria as `- AC-n` without a checkbox.
- The rules apply from the `work_records_baseline` commit in project config,
  which `codeflow update` records once, and by transition. An unchanged older
  record keeps its exact-blob exemption.
- `git.work_records` accepts `block` or `warn`, never `off`.
- The ledger's producerless work-graph event types are retired.

#### Completion binding

A completion is bound to the reviewed commit (SPC-013 R-52 to R-54, R-60 to
R-62): `task status complete` and `codeflow ci` check that the block's
`reviewed` commit, named by object id, is the head or an ancestor after
which only the record's status and Closeout changed, apart from a merge from
the integration line whose tree equals the clean re-merge, and that each
waiver names the commit that changed that criterion: a planning-only
amendment on the target, or a record-only commit in the pull request's own
range before the reviewed commit; the verb also refuses uncommitted changes
outside the record. A clean task landing can carry that reviewed source onto
its line, including when only status and Closeout changed between the review
and the landed task head; unrelated line work before the landing does not
invalidate that source. Direct work and transported work use the same
binding predicate. At a batch landing each completion binds at the commit
that introduced its block, so reviewed heads land together on one candidate.
When such a merge brings a landed planning move of the task's epic, the
record may also differ by that edit alone: the `epic_id` line and plain
added lines outside the criteria, acceptance blocks, Deliverables and
Closeout, made by exactly one commit on the first-parent line of a target
tip the run is judged against, with the new epic landing on the task's
unchanged `integration_target`; any other difference, or anything it cannot
read, refuses and names the commit and the part (TSK-1320). The task
branch's own commits after the review never count as that commit. The
check proves the commit is on a trusted tip's first-parent line, not that a
reviewed planning pull request made it. On any amendable range (a line pull
request into `main`, a push to the line, a root-branch range or a planning
amendment) the range head is also a trusted tip, so that head is the move's
authority there; at a line pull request into `main` the operator reviews
and merges it.
A task pull request that merges its moved target after the review keeps its
binding when each merge brings a commit on the first-parent line of a target
tip the run is judged against, and the merge's recorded result equals the
conflict-free automatic merge of its parents (TSK-220). The target tips come
from the run, never from a local branch or its upstream configuration: the
base `codeflow ci` is given (in hosted CI, the pull request's base commit),
and in the pre-push hook also its candidate authority, the destination
default branch's advertised tip; a planning or line range also accepts its
own line, for the tasks that target that line. Any other merge, a merge
of more than two parents, a later commit beyond the record's status and
Closeout, a history overlay (grafts or replace refs) or a shallow cut on
the walked chain refuses, even when the net change cancels out, and the
refusal names that commit. The status verb, which has no run base, previews
the same rule against the task's target as `work start` anchors it. A task
completed, reopened and completed again inside its own pull request may
change its own criteria while no record with its id or uid is on the
target, under any path and file name the record reader accepts; when the
target cannot be read, the task keeps the criteria it was completed with.
The criteria to keep come only from the range anchor and the run's own
bases; a line range's own head may carry merges but never supplies
criteria, and another tip of the task's targets, a local branch or a
remote-tracking ref, that holds the task can only keep the criteria it was
completed with. It still reviews its own range.
A task pull request may change its own criteria, and CI prints the change
for the reviewer; a reopened task whose record is on the target keeps its
criteria, and another task's criteria change only in its own pull request,
a planning-only change or a checked epic line. A completed standalone task
has no epic amendment: a range of planning records only whose `Task:` line
names it, or a follow-up of it, may correct the wording of its criteria,
keeping every criterion and tag, while CI prints the delta for the reviewer
(ADR-0080). A range touching
the adopter-facing path set needs a `(journey)` criterion or one serving the
epic's journey, and a leaf serving it says what ran or its narrower path. A
criterion tagged `(after release)` is `deferred` with owner, window and a
listed follow-up; at epic close that line also closes the criterion when its
follow-up is a serving task that is still open. A tag opens or closes its
criterion, trailing sentence punctuation included; a tag inside the text does
not count. Tags are read without the criterion's amendment notes: indented
dash sub-bullets whose first word is exactly `Amended` or `Moved`, followed by
a `YYYY-MM-DD` date. An amended criterion keeps its closing tag, other
sub-bullets stay criterion text, the refusal names a sub-bullet or note that
still hides a tag, and a reflow that changes which tags count is a criteria
change (issue #199).
`git.work_records` sets the binding and journey rules; the frozen criteria of
other records always block.

#### Release rules

A release branch (SPC-013 R-120) is one whose name matches
`git.release_branch_pattern` in the policy at the destination's default
target, or `integration/release-*` when the key is absent. The policy check
refuses a pattern that matches the default target or an epic line.

On a push to a release branch, a pull request into one, or its pull request
into the default target, pre-push, `codeflow ci` and `task status complete`
judge each change where it was introduced.

- A merge whose other parents lie on a verified epic line's or the default
  target's first-parent chain is an import.
- In an import, a path equal to the expected import's tree entry is brought,
  and its completions bind where they were introduced.
  - Only a later completion from the task's own line that binds there, and
    that the line landed after the earlier ones, supersedes them.
  - A direct completion is judged as it was made.
- A brought criteria change is judged again where it landed on its line.
- The records rule judges a brought record where it was introduced too. A spec
  approved on its line counts where it landed there, which must have been
  planning-only. A record whose only change is a `uid` backfill landed on its
  line is not judged again.

Two project-config tables, read at the default target, exist only for the 2.x
to 3.0 transition. Each applies to the line the task targets and on its
first-parent chain, and is listed as information.

- `release_rule_baseline`: a brought criteria change landed at or before the
  cutoff.
- `release_records_baseline`: a brought complete task without an acceptance
  block whose record last changed at or before the cutoff.

Rules for the marker and the tables:

- `codeflow init` and `update` write the adoption marker `release_rules = 1` in
  project config and never a table.
- The marker never decides whether these rules apply. Once the default target
  carries it, removing it or changing its value, there or in the judged range,
  makes every release check refuse.
- A table is honoured only as a one-time bridge for CodeFlow's own history. It
  must be:
  - added in one commit and never changed
  - at or before the marker's first commit on the default target
  - after project config without the marker
  - with every cutoff from before the rule
  - on its line's first-parent chain
  - one of CodeFlow's approved cutoffs, which the judge compiles in

  Otherwise every release check refuses.
- A consuming project, a fork that keeps CodeFlow's root commit included, gains
  no relief for its own work. No flag, variable or policy key skips the rule or
  a table.
- The marker's history is read from the parents each commit records.
- History the check needs that it cannot read in full, cut by a shallow
  boundary or missing a config object, refuses as well. Adoption is never
  inferred absent from it. A graft file or a replace ref, which would change
  the commits a release check walks, refuses too.
- Anything else is direct work. It freezes criteria, and beyond planning
  records it belongs to the one open task with `role: release-integration`,
  whose completion binds to the release head.

Pre-push judges a push to a release branch on everything it adds to the
default target's tip, as its pull request is.

- Whether the release rules apply is read at the checkout, the pushed commit
  and the default target's tip, fetched when missing. A push is refused when
  the destination does not answer or any of these cannot be read.
- The hook asks the destination once per push and hands that answer to its own
  `codeflow ci` through a hidden input. A run given that input is advisory
  only, and hosted CI, the authority, never takes it.
- When the default target's policy or objects cannot be read, the check fails
  closed.
- The check states that it proves structure and binding only. cf-reviewer,
  cf-consult and cf-ship ask whether each criterion is supported on this source
  and achieves the outcome.

CodeFlow's own repository no longer runs a release integration workflow or
runner. Its releases ship from `main`, and TSK-310 retired the repository-only
workflow and its `release_integration` example on 2026-10-14. The release-line
judge above stays, and a project that configures its own release branch and
workflow still follows the conditional `cf-ship` guidance, which `init_e2e`
checks. A later release branch for CodeFlow itself would restore a runner
through a reviewed change.

#### Durable work and external trackers

For active CodeFlow durable work, the flow is on
[how work moves to main](../delivery.md):

- one planning change at the breakdown
- one pull request per task from `task/TSK-NNN-<slug>`
- reviewed heads landing in small checked batches on an integration line
  (targeted, quick and candidate checks); the long suites run nightly, and
  every merge to `main` (including a pull request that holds only records)
  runs the full test on the exact version merged
- the operator merging `main`

CodeFlow is the natural authority for finite repo-local gated work. Project
organization keeps one authoritative work-item home and links, rather than
mirrors, external planning methods or trackers.

| Situation | Where authority stays |
|---|---|
| Multi-team or cross-repo work, or work driven by assignment, roadmap or service-level agreement (SLA), or already owned by an established method | the team's external tracker, for its own portfolio and product items |
| Active full or recognizable historical CodeFlow task tracking | distinct repository-execution records and planning anchors are still required. An external ticket or approved spec cannot satisfy or waive `work start`, pre-commit, or CI |
| External references | opaque IDs or URLs in epic and task `external_refs` metadata, not gate inputs. Status, specs and task trees are never mirrored |
| Durable tracking inactive | the approved external method or native/session plan at earned durability, without claiming these workgraph guarantees or silently upgrading tier |
| A foreign tasks folder alone | does not activate the durable gates. Malformed relevant tracking state yields a diagnostic instead of a silent opt-out |
| A host-local database | may cache or index records but is not shared team authority |

- `/cf-customize` records this post-init project choice. The agent-facing
  decision model lives in `cf-method/references/project-organization.md`.
- New projects earn structure from accepted ownership and interface boundaries.
  Existing projects retain credible native layouts.
- Current requirements stay living authority, while specification (SPC) files
  freeze only warranted change agreements.
- External approval never waives active CodeFlow execution gates.

### Verification strength

Normal stack tests, integration/end-to-end checks, regressions, and coverage
remain the baseline. The plan adds a stronger technique only when its evidence
fits:

| Technique | Evidence that earns it |
|---|---|
| Property or generative tests | a stable invariant, a meaningful input or state space, reproducibility and shrinking, plus a material combination risk |
| Mutation testing | targeted and time-bounded to consequential guard, decision, state, security, or recovery logic after the base suite is reliable |
| Architecture fitness check | protects a current project-owned invariant through a deterministic observable rule tied to a decision or repeated risk |

`/cf-stack` and `/cf-customize` reuse or propose the consuming project's own
reviewed commands only when earned. They do not install every technique, create
whole-repository score targets, or turn architectural taste into a gate.
CodeFlow adds neither a scheduler nor mandatory consuming-project tools.

### Selecting deterministic code analysis

CodeFlow does not impose one static application security testing (SAST)
service on every stack. During `/cf-customize`, `cf-stack` inventories
languages, trust boundaries, hosting, existing tools, and CI constraints, then
records the smallest maintained lane that provides relevant source/data-flow or
taint evidence.

| Choice | Fits |
|---|---|
| CodeQL default setup | a low-maintenance choice for an eligible GitHub-hosted repository and a supported language |
| Semgrep, Sonar, or a language-native analyzer | other stacks or governance requirements |
| Software composition analysis (SCA) and secret scanning | separate evidence. They do not substitute for SAST |

Verify the chosen analyzer rather than only installing it. Record:

- applicable rules
- scanned-file and tool status
- extraction errors
- suppressions
- owner
- cadence
- whether it gates locally, in CI, or through branch protection

If no relevant lane is available, record the residual risk and disposition.
CodeFlow's own CodeQL setting is repository-specific and is not copied into
consuming projects by `init` or `update`.

### Parallelism

Independent implementation tasks use bounded, host-resource-aware parallelism:

- one owner, branch and worktree per task
- a single owner for shared files
- landing on `integration/<epic>` in small batch candidates, in dependency
  order

At each batch landing:

- The primary inspects each landing merge: a clean merge does not reopen
  unit review; a hand-resolved product hunk returns its task to a whole-unit
  review at its new head.
- The primary checks the candidate, the combined version itself, before
  the line moves; the members' own checks do not replace that.

Missing seats degrade legibly to solo, and a mid-run failure blocks and
escalates. Deterministic gates and the human-merged PR remain authoritative.

### What pins this contract

| Pin | What it holds |
|---|---|
| Manifest parity tests | Byte mirrors of the skill across its managed copies |
| `orchestration_contract.rs` | The two-draft anti-anchoring rule, design and review roles, hard coverage floor, security lenses, always-loaded reasoning duties, host, UI, and reverse-lane contract markers |
| The hook unit and CLI tests of capability CAP-009 | Runtime adapter behavior |
