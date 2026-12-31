---
name: cf-plan
description: Turn a brief into an evidence-grounded plan and create its records (epic, tasks, spec or ADR) before implementation. Use when the operator asks to plan work, write a spec, break work into tasks, or stop after planning a technical choice. Do not use to implement, merge, or ask again what a settled plan already answers; still ask live operator-owned questions. Routed work goes through cf-model-orchestrator first.
---

# cf-plan: plan work, do not build it

**The result:** somebody who was not in the conversation can build each task,
and everybody can tell when it is done. A gap in the plan is built into every
task after it, so the care belongs here. Planning happens once: a brief or
spec becomes an epic with its tasks, or one standalone task.

Routed work comes here from `/cf-model-orchestrator` with its plan settled by
two model families. If it did not, and no solo run is recorded, start there; do
not recurse when it already supplied the immutable brief and plan. Then load
`cf-method` for artifact discipline. A recorded solo run does the same work and
names the family that is missing.

## Settle what is open

- **Use what discovery already read.** Look into `docs/product.md` (purpose and
  non-goals), `docs/capabilities.md`, the recent ADRs or `codeflow recall` only
  for what is missing. An ADR counts only while it is in force: see its
  `status`, `superseded_by` and `docs/decision-map.md` where there is one.
- **The six points** in `/cf-method` "Planning an epic" say what must be clear
  before the plan or a record is drafted.
- **Questions:** Ask the operator only what
  `cf-method/references/autonomy.md` reserves to them, all open ones in one
  round. Do not ask again about what the plan has settled. When the brief names
  only a command or a green check, ask what a user gets from it. A conflict
  with a non-goal goes to the operator, not around it.
- **Before you create a record:** does this repository track its work with
  CodeFlow, or has the operator approved that it should? If neither, the
  approved plan stays where it is (another tool or this session), with no
  CodeFlow records and no claim that a CodeFlow gate was passed. Records nobody
  asked for look like a decision nobody made.
- **Nothing new on the way:** the records say what was approved. A new idea goes
  back to the plan. Before you create the records, compare each outcome,
  deliverable and home with the approved plan.
- When work spans areas/teams, crosses a source, build, runtime, release, data
  or trust boundary, or belongs to another method, read
  `cf-method/references/project-organization.md`. If another method owns the
  work, link its settled source with the revision, copy no status and no tree,
  and create no CodeFlow record in its place. Active full or historical
  tracking still requires distinct anchored repository-execution tasks; an
  external artifact cannot satisfy or waive those gates.

## What good records look like

- **Outcome:** what a named person can do afterwards. Steps alone are not
  enough.
- **Criteria:** trigger, expected result and evidence, for success and for the
  failures that matter. Each edge case has its expected result.
- **`## Failure boundaries`:** when work must stop, what the caller sees, what
  must stay intact.
- **`## Deliverables`:** what the task or epic produces and its path.
- **An epic** is one outcome that somebody can walk from start to end on
  `main`, as short as possible, with `main` valid with the whole of it and
  nothing else. Partition a task set by coherent durable outcomes and direct
  dependencies; a batch is not an epic boundary. It says what becomes
  reachable, what stays inert and how, and what other lines must do afterwards
  (normally nothing). Usually 3 to 8 tasks; above 12, look for the second
  outcome. One task that is valid alone needs no epic.
- **The first task** is the thinnest path through all layers: one normal case
  with its right and its record. Each further task adds one thing a person
  notices: a further case, a refusal, a recovery, another width, scale.
- **Every task** names its step in the flow, all layers ("not applicable" with
  the reason), success, refusal, failure and recovery, its tests and the walk
  that shows it. It has its own outcome and proof.
- **No task for one layer** ("the tables", "the API"), except an interface that
  several tasks need before they can start; it names them and stays as small as
  they need.
- **Merge and split by judgment, and say why.** Tasks with the same cause,
  code path or proof become one and keep every criterion. A helper joins the
  task it helps. Grade tasks by judgement: most are Medium or Hard; an easy
  task usually joins a neighbour with the same cause, code path or proof, while
  an independent one stands alone. A misplaced one moves to the epic whose
  outcome it serves. A very hard task is split before anyone claims it. Numbers
  are a guide, never a reason to split.
- **Order comes from need.** Work has an order and needs. Only another task, a
  machine that is taken or a person's step holds work. Ready work starts at
  once (a task of an epic, onto its line) and lands as soon as it is ready. An
  estimate is agent hours left. A day stands only where the user sets it, or
  an outside party does; name who set it.

Write each record plainly: simple words (`.codeflow/rules/writing.md`), in short prose and
bullets, with a fenced ASCII figure where a flow or structure carries the
point.

## Create the records

The CLI gives every ID; an invented one collides. When a work item is planned, started, blocked, completed or cancelled, follow
[the work lifecycle](../cf-method/references/project-organization.md#the-work-lifecycle):
it has the commands, the test for epic or standalone task, and the dependency
forms.

| What | How it lands |
|---|---|
| Epic with tasks | One planning pull request from a `plan/` branch: the epic, every task with its criteria, and `depends_on`. The tasks name the line `integration/<epic-id>-<slug>` (`--into`). This is the normal shape, chosen without asking the operator once outcome, acceptance boundaries and dependency graph are clear; another one needs its reason in the approved plan before tasks are allocated, and the line is created before allocation. A task that goes to `main` first: `.codeflow/rules/worktrees.md` "Where a branch starts" |
| Standalone task | `codeflow task new --standalone-reason "<why>"` on the task branch. Record and code land in one pull request |
| Later changes to other tasks of an epic | Collected in one amendment on a `plan/` branch, reviewed once by another model family. A task's change to its own criteria rides in its own pull request |
| New target for records already on the default branch | One planning pull request on the line. The hooks read nothing from task records, so the new target cannot refuse a command; `codeflow ci` lists records whose target differs from the default branch. A move to the default branch itself lands there |
| Spec | Only where an interface, format or behaviour must be pinned down. `specs` holds SPC IDs only; an outside source is a link in the record or in an SPC body |
| ADR draft | For a Tier-3 decision (`/cf-method`) |

For CodeFlow multi-task work, `resources/task-graph.md` of
`cf-model-orchestrator` says how dependencies are written and which change
needs a new plan version.

**Estimates are optional.** At the first breakdown, when
`.codeflow/estimate.json` does not exist, offer the `cf-estimate` profile once;
recommend it only when the project has no other method. `cf-estimate` says what a yes or no
writes; a no is not asked again before the event it names. With the profile,
the spec gets its Delivery size block at readiness, so that the review of the
pinned spec covers it. The epic's Estimate section and each task's Estimate
block follow at breakdown from the shipped templates: the rubric grade, the
band frozen with the profile revision, and a move of one step at most with its
reason. Split a Very Hard task before allocation.

Keep CodeFlow core generic: project-specific invariants, pitfalls and checks
belong in the project's `.codeflow/review-notes.md` (about 30 lines, at most
50, never overwritten by an update). Where it exists, read it and link the
checks to the criteria they prove.

## Done

- `codeflow validate --docs` is green. Repair allocation collisions, links,
  cycles, missing parents, draft specs and incomplete predecessors on the
  planning branch rather than bypass validation; return a material discovery to
  the plan under the task-graph mutation rules.
- Another model family has read the planning pull request once. When one seat
  is gone, another family reads it; only when none is available, record the
  lower assurance, never an approval.
- The operator is asked only for a decision that is theirs.

This skill creates no implementation branch and no implementation worktree,
changes no status and builds no code. Building starts from `task/TSK-NNN-<slug>` once `codeflow work start
TSK-NNN` passes. A cancelled task stops, keeps its evidence, is cancelled as
the work lifecycle says, and is never marked complete or shipped. Work that
another tool owns is closed or cancelled there.
