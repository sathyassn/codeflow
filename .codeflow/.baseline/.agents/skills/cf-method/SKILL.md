---
name: cf-method
description: How CodeFlow work is shaped - how much process a change needs, what an epic must answer, how several tasks land together, when an ADR is due, and how specs and the capability list are kept. Use when planning, landing or closing a body of work, for a new dependency, schema or boundary change, or when unsure how much process fits.
---

# cf-method: how work is shaped

**Clear input, light rails, checked result.** What is scarce is knowing what is
wanted and proving that it works, not supervision in between. A gate exists
only where a mistake cannot be undone or would not be seen.

| You want to | Page |
|---|---|
| know which stages a routed change needs | [workflow lifecycle](references/workflow-lifecycle.md) |
| shape a body of work, land a batch, handle a change midway | [delivery process](references/delivery-process.md), the whole flow from request to `main` |
| know what belongs to the operator | [autonomy](references/autonomy.md) |
| set up a project, or decide which tool or record owns the work | `references/project-organization.md`, for new-project boundary choices, brownfield adoption, monorepos and which source is binding |
| change a skill | When authoring or editing a skill, read `references/skill-authoring.md` |
| give an estimate, or make a guide for a repository | `/cf-estimate`; `/cf-docs-portal` |

## Choosing process weight

Take the lightest form that fits, and a heavier one only when it does not
carry the work.

| Work | Form |
|---|---|
| Talk, a trivial change on a path that is not routed | Answer or edit, done |
| Routed work | `/cf-model-orchestrator` with the stages the outcome needs. Make the weight call inside the orchestrator and materialize durable planning with `cf-plan`, not mid-build. Research or planning alone ends with its result. Solo is only a recorded degradation after an interactive seat is unavailable; `/cf-develop` used alone is the recorded solo fallback |
| One outcome | A standalone task: record and code in one reviewed pull request |
| Several tasks for one outcome | An epic on an integration line, see "Managing a body of work" |
| Many unattended runs (Claude Code only) | `.claude/workflows/pipeline.workflow.js`; stages and models live in `args.stages` and `args.models`, never hardcoded. Its assurance is explicitly single-vendor and never claims the interactive duo's dual approval. On another harness this rung is unavailable; use that harness's native task composition |

**Settled work is not opened again.** Check quickly that the records are still
current, then go on at the next stage. Go back to planning only when outcome,
scope, authority, a criterion or interface, the dependency or decision graph,
a security limit or something that cannot be undone changes. A changed
authority boundary goes to its decision owner even when the task graph stays.

## Planning an epic

An epic exists to answer one question before code is written: what does done
look like, and how does one see it? Warrant an epic only when the work fails
the standalone test in the work lifecycle reference; otherwise it is a single
task with acceptance criteria and no epic, and an epic never gates a single
task. Do not draft the plan or its records, for an epic or a single task,
until all six answers are clear:

1. **Problem and audience.** What hurts, for whom.
2. **Outcome.** What users notice afterwards, as one line under `## Outcome` of
   the epic and of each task: "after this merges, <who> can <do what>".
   `codeflow validate --docs` refuses an open record without it that was
   created after the project adopted the section.
3. **Limits.** What is in, and what is out. Look at the non-goals in
   `docs/product.md`; a conflict goes to the operator. Name limits of
   authority, security and recovery.
4. **Criteria.** Sentences that can be tested, best as "When <trigger>, the
   system shall <response>" or Given/When/Then, each with its evidence. Good:
   "When a capability entry names an epic that does not exist, `codeflow
   validate --docs` shall exit non-zero in CI." Bad: "validation works", or a
   list that repeats the implementation.
5. **Touched surface.** Which areas and which entries of
   `docs/capabilities.md`.
6. **Deliverables and homes.** What each task produces and its path, under
   `## Deliverables`; for the epic, what it delivers as a whole. Check the
   paths against the document that says where things live, where there is one.
   A home not yet known is marked provisional, with what decides it.

Find facts yourself. When a missing answer changes something that
[autonomy](references/autonomy.md) reserves to the operator, ask the smallest
question that settles it, with evidence, options, consequences and your
recommendation.

Two outcomes are two epics. On a shared line, the epic that does not own it
names it in `parent_line: integration/<epic-id>-<slug>`. How to size epics and
tasks: `/cf-plan`. An epic gets its finished part to `main` as soon as it is
ready, through checkpoint pull requests where needed.

Work has an order and needs. Ready work starts at once. An estimate is agent
hours left. A day stands only where the user sets it, or an outside party
does; name who set it.

## Project organization and work authority

At the full tier, epics, specs and tasks have independent IDs (EPC, SPC, TSK)
and link to each other in their frontmatter, flat under `project-management/`;
older nested records stay readable. An epic or task stands for an outcome, not
for a team or a folder. The records in Git are the truth for everybody; a
local database is only a copy. Where another tool owns the product work,
CodeFlow still needs its own tasks for the changes in Git: `work start`, the
commit hook and CI look for them.

When a work item is planned, started, blocked, completed or cancelled, follow
[the work lifecycle](references/project-organization.md#the-work-lifecycle).

## Managing a body of work

Sort a set of tasks by outcome and real dependency first. A batch can become
several epics, single tasks, or both. A multi-task epic collects its tasks on
an integration line and reaches `main` through one pull request that a person
reviews. A line never collects tasks that have nothing to do with each other.
Once the outcome, acceptance boundaries and dependency graph are clear, you
choose this shape without asking; another one needs its reason recorded in the
approved plan before tasks are allocated, and the line is created before
allocation. If the operator asks for another shape, that counts, but it
cannot waive the clarity, safety, review or protected-branch conditions. A task
that goes to `main` first: `.codeflow/rules/worktrees.md` "Where a branch
starts".

1. **Break down once.** Cut and push `integration/<epic-id>-<slug>` from the
   protected target (`codeflow epic new --integration`). One planning pull
   request brings the epic, every task with its criteria, its
   `integration_target` and `depends_on`; it is validated, reviewed once and
   merged there. Later changes ride in the batched epic amendment.
2. **One pull request per task,** on `task/<task-id>-<slug>` from its own
   worktree and the latest head of its target, running `codeflow work start
   <task-id>` before product edits, with code, tests, docs, any change to its
   own criteria, its status and its acceptance block. It merges the target in
   before review and completes producer verification and cross-lineage review
   before it joins a batch.
3. **Land in batches.** When a line lands, the primary puts everything
   reviewed and ready on one candidate, in order of dependency; what comes
   later joins the next one, never held behind another pull request's landing
   or hosted run. One candidate per
   line at a time; different lines land side by side. The primary looks at each
   merge: a review carries through a merge only when the merge's tree equals
   the re-merge of its parents, as `codeflow ci` binds it; a hand-resolved
   product hunk returns that task to a whole-unit review at its new head, and
   a path that two tasks changed is looked at on the candidate, and that look
   is not a unit review. The candidate, the combined version itself,
   is checked before the line moves. Each member's own tests and review do not
   replace that check. Before a landing on an integration line, targeted tests
   and `codeflow test --mode quick` with those candidate checks are enough;
   before a merge to `main`, the full test runs on exactly the version merged
   (locally or by manual CI start, since shipped `codeflow-ci.yml` runs
   `essential` on pull requests), and the long suites run at night.
   It lands in one of two ways:
   - **Local:** `codeflow integrate <candidate> --into integration/<...>`. It
     runs the non-selective full gate on the candidate, keeps the tested tip,
     and rebases by default. With `--merge`, from a linked worktree, it gates a
     no-fast-forward merge commit that keeps the reviewed head and advances
     only the local line. Neither variant pushes. Local mode runs every target
     and refuses failed, skipped or incomplete tests.
   - **Pull request** into the line, merged by the primary once the pull
     request's required hosted checks pass on the candidate's exact head.

   A repository without test targets gets a loud warning that nothing was
   tested and may land.
4. **A red batch:** diagnose it first, by the discipline rules' "When a check
   fails or an issue turns up". A task leaves only when evidence points at it,
   together with those that depend on it; it is repaired in its own pull
   request, and the rest is tested again.
5. **Long lines:** merge `origin/main` into the line now and then. Never rebase
   a shared branch. A conflict goes through a task of the epic.
6. **Finish once.** After the last batch, prove the epic on the line: its
   criteria and the user's journeys, the full gate, `codeflow validate
   --docs`, capability, docs and epic record. With the `cf-estimate` profile,
   `codeflow estimate outcomes --epic <id>` writes and commits `<estimate
   root>/outcomes/<epic id>.md` and closes the Estimate section with the
   comparison so the record reaches `main` in that PR before the line ref is
   deleted. Then `codeflow epic status <id> complete` and one pull request from
   the line to `main`, which the operator merges. `codeflow ci` judges each
   task of the line, and of a verified epic line that joined it, at the task's
   landing on its line, so a task reopened and re-completed in its own PR
   passes as it did there. An early checkpoint PR from the line gets the same
   judgment. Clean up when the merge is proven (`.codeflow/rules/worktrees.md`
   "Cleanup"). An open upkeep epic stays open and sends each ready batch to
   `main` in its own pull request.

The line is no side door: every other check applies there too, and what is on
it reaches `main` only through that reviewed pull request.

## Why the git boundary is remote

Local hooks are quick feedback; an agent on this machine could change or skip
them. Only required CI and rules on the server hold, and only when they are set
up and bind the account in question (`codeflow remote protect` sets the
supported ones). Look at the required checks, bypass rights and actual results
before you call a repository protected; report a missing boundary and keep the
project's safety and review duties. The override variables prove nothing about
who set them; agents never set them. Setting one in a session is laundering:
the in-session guard blocks it wherever a PreToolUse guard binds (Claude Code
always; interactive Codex after the one-time `/hooks` trust), while the
git-hook layer honours it by design as the approved path for a human; the
remote perimeter is the hard line. `.codeflow/rules/git-rules.md`
"Enforcement" says what each layer checks.

## When an ADR is warranted: Tier-3 triggers

Write one when the decision is made, for:

- **a new dependency:** package, service or outside tool;
- **a changed schema:** a stored format, configuration or API contract means
  something else;
- **a moved boundary:** responsibility goes to another module, layer or system,
  or is split, merged or re-owned.

Not for a name, an internal refactoring or a plain fix. In doubt: would
somebody in six months need to know why? Many small ADRs bury the few that
matter.

Use `docs/decisions/template.md`. If `architecture_impact` is not `none`, the
same pull request updates `docs/architecture.md`. An accepted ADR is never
edited; a new one replaces it, and the old one gets `superseded_by`. A draft may
change until it is accepted. Do not mislabel exploratory notes as an accepted
decision.

## Capability registry discipline

`docs/capabilities.md` lists what the system does. People look there before
they build something that exists. One entry per ability a user would name: `id`
(CAP-###), `name`, `area`, `status` (planned, building, shipped, deprecated),
`verified_by` (test tags), `epics[]`, `adrs[]` and one paragraph.

- The pull request that ships the work updates the entry; the discipline is the
  ship flow itself, not a blocking gate, and `codeflow validate --docs` does
  not gate an epic from closing.
- A shipped entry needs `verified_by`. `codeflow validate --docs` checks that
  it is filled, not that the tests exist; the reviewer does that.
- Mark as deprecated, never delete: other records point at the ID.

## Spec lifecycle

A spec is input for work, not a living document. `codeflow spec new --for
EPC-NNN|TSK-NNN` creates and links it. It becomes `approved` when no question
is open; a draft blocks `codeflow work start`. `implemented` follows from its
finished tasks and is never written by hand. After that the truth is in
architecture, capabilities and tests, and the spec stays as it was.

## Graduation rules

Grow when it hurts, not before. Each step only adds.

| Sign | Step |
|---|---|
| Work and planning outlive a session | `codeflow init --full` |
| About 15 capabilities | `docs/capabilities/CAP-*.md`, with the old file as index |
| A section of `docs/architecture.md` outgrows a screen | `docs/architecture/<area>.md`, with one line left behind |
| A documentation set or small tool becomes a code project | `codeflow init --standard` over `--minimal` |

Going back means that CodeFlow stops managing files, not that it deletes them.

## Anti-patterns

- A plan heavier than the work, or progress notes nobody reads.
- Duplicate changelogs, or a task tracker mirrored by hand.
- A status page kept by hand. `codeflow status` computes it.
- Docs "in a later pass". They change with the code that made them untrue.
  Standalone documentation, planning records, draft ADRs and contemporaneous
  evidence stay in their own applicable stages and do not require a fictional
  code change.
- A new agent, skill or template because it might help one day.
- Guessing what only the operator can decide, or asking what you could look up.
