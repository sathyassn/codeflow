---
name: cf-plan
description: Turn a brief into a clear, evidence-grounded plan and materialize the agreed epic, spec, task, or ADR records. Use when clarifying, planning, or allocating epics, specs, tasks, or ADRs after independent Claude+Codex discovery. Use when the operator asks to plan work, write a spec, or break work into tasks. Do not use to implement, merge, or re-interview ground the settled plan already covers; still ask live operator-owned questions. Routed work (decided by touched paths; when unsure, route) goes through cf-model-orchestrator first.
---

# cf-plan: plan work, do not build it

You are clarifying and materializing planned work, not building it. Planning
happens once: a brief or spec becomes an epic and its tasks, or one standalone task.

1. Confirm routing. If this routed task did not arrive from an active
   `cf-model-orchestrator` run and has no recorded solo degradation, invoke the
   orchestrator first; do not recurse when it already supplied the immutable
   brief and plan. Then load `cf-method` for artifact discipline.
2. Reuse the current evidence set: what discovery or the epic plan already
   read. Read `docs/product.md` (scope and non-goals), `docs/capabilities.md`
   and the recent `docs/decisions/` ADRs, or run `codeflow recall`, only where
   that set lacks them. Check that an ADR is still in force: use `docs/decision-map.md` if the project has one, and the ADR's own `status`, `superseded_by` and notes.
   When work spans areas/teams, involves source/build/runtime/release/data/trust
   boundaries, or an external method may own it, load
   `cf-method/references/project-organization.md`. Identify each item's
   authority and the actual installed CodeFlow tracking state before records.
3. Apply the input clarity checklist in `cf-method` ("Planning an epic")
   before drafting durable records; it is the one statement of what must be
   clear and when to ask. Ask the operator only what
   `cf-method/references/autonomy.md` reserves to them. Once the seats settle
   the plan, **synthesize that settled ground**: no second interview on
   boundaries, landing shape or approved reversible choices, but every *live*
   operator-owned question the brief and plan leave open, all unblocked ones in
   one round. Raise a conflict with a `product.md` non-goal instead of planning
   around it. Before materializing, check each epic's and task's value line
   under `## Outcome` and each task's deliverables and homes (checklist items 2
   and 6, against the structure authority where one exists), and the epic's
   own `## Deliverables` and its tasks' homes. State each record's observable
   outcome for its user; if the brief names only a command or passing gate, ask
   for the user result first. `## Failure boundaries` says when work must stop,
   what the caller sees and what must stay intact. Pair each edge case with its
   expected result. Verifiable criteria name trigger, expected result and
   evidence for success and relevant failures; steps alone are insufficient.
4. Use the exact approved plan; never add scope or design silently. A
   recorded solo degradation does the same clarity and evidence work and names
   the missing cross-vendor assurance. Before allocating, check whether active
   tracking or approved adoption assigns CodeFlow execution; otherwise keep
   the approved external or native/session plan at earned durability, with no
   CodeFlow records or gate claims. For CodeFlow multi-task work, load the
   orchestrator's `resources/task-graph.md` and put the approved topology in
   `depends_on` task frontmatter; its mutation rules say which later change
   needs a new plan version and which rides in the batched epic amendment.
5. Materialize by route. Write each record plainly: simple, straightforward
   and clear, no mannered prose (see `.codeflow/rules/writing.md`), in short
   prose and bullets, with a fenced ASCII figure where a flow or structure
   carries the point. Partition a task set by coherent durable outcomes and
   direct dependencies; a batch is not an epic boundary. Size by these rules:
   - Epic: one outcome a named person can walk from start to end on main, as
     short as possible, with main valid with the whole of it and nothing else.
     Usually 3 to 8 tasks; above 12, look for the second outcome. One task
     that is valid alone is a single task, not an epic.
   - First task: the thinnest path through all layers, one normal case with
     its right and its record. Each further task adds one thing a person
     notices: a further case, a refusal, a recovery, another width, scale.
   - Never a task for one layer only ("the tables", "the API", "the
     screens"), except an interface several slices need before they can
     start; it names those slices and is as small as they need.
   - Each epic states what becomes reachable, what stays inert and how, and
     what every other line must do afterwards (expected: nothing).
   - Each task states its step in the flow, all layers ("not applicable" with
     the reason), success, refusal, failure and recovery, its tests, and the
     walk that shows it.
   - Numbers stay a guide, never a reason to split.

   Siblings sharing a cause, code path or proof merge, keeping every criterion;
   a helper-only task folds into the task it helps; a misfiled task moves to
   the epic owning its outcome; each merge, fold or split is a stated
   judgement. Grade tasks by judgement: most are Medium or Hard, an Easy one
   usually joins such a sibling, a Very Hard one is split before claim. Each
   task carries its own outcome and proof. A target date says when we expect
   to finish, never when to start: ready work starts once a place is free and
   goes to main when ready, however early (a task of an epic, onto its line).
   Only a named real dependency holds work: another task it needs, a machine
   that is taken, or a person's step. When a work item is planned, started,
   blocked, completed or cancelled, follow
   [the work lifecycle](../cf-method/references/project-organization.md#the-work-lifecycle):
   its standalone test decides between an epic and a standalone task, and it
   names the allocation verbs and dependency forms.
   - **Epic breakdown:** on a `plan/` branch, one planning PR creates the epic,
     every task with its criteria, and the edges. A task of a multi-task epic
     normally names the epic's line, the shared `integration/<epic-id>-<slug>`
     branch, with `--into`; its branch lands there, and the integrated body
     reaches the protected target through one human-reviewed PR. Select this
     shape without asking the operator; another landing shape needs an
     explicit rationale in the approved plan before allocation. A task under
     the exception in `.codeflow/rules/worktrees.md` "Where a branch starts"
     names `main`; that section gives the cases and steps. Nothing later plans again.
   - **Standalone task:** on the task branch, allocate the record with
     `codeflow task new --standalone-reason "<why>"`; the record and its code
     are reviewed together and land in one PR.
   - **Batched epic amendment:** follow-ups, re-sizing, reassignment and
     criteria changes of other tasks ride together in one amendment on a
     `plan/` branch, reviewed by one other-lineage seat. A task's own criteria
     change rides in its own PR.
   - **Retarget of records already on the default branch:** one planning pull
     request records it on the line. The hooks read nothing from task records
     (TSK-1077), so the retarget cannot refuse a command, and `codeflow ci`
     reports the records whose target differs from the default branch's copy
     (example: the EPC-024 move of 2026-10-31). A retarget of an epic's task to
     the default branch itself lands there, as "Where a branch starts" says.
   - **Estimation, optional:** at the project's first breakdown, when no
     `.codeflow/estimate.json` exists, offer the `cf-estimate` time-box profile
     once, as the recommended choice only when the project uses no other
     proper estimation method. A decline writes `.codeflow/estimate.json` with
     status `declined`, the reason and the re-offer event, adds no block, and
     is not offered again until that event. An acceptance writes the adopted
     record and the version 1 profile file in its root (the `cf-estimate`
     records reference). Under an adopted profile, write the spec's Delivery
     size block at readiness, and at breakdown the epic's Estimate section and
     each task's Estimate block from the shipped templates: the rubric grade,
     the band frozen with the profile revision, a move of one step at most
     with its reason. Split a Very Hard task before allocation.
   Add a spec only where interfaces, formats or behavior need pinning down,
   and an ADR draft for a Tier-3 decision; never hand-invent IDs. If another
   method owns product specs or task decomposition, link the settled source
   with its revision (an opaque link in the record, or an SPC body); `specs`
   arrays hold only SPC IDs; mirror no status and copy no tree. Active
   full/historical tracking still requires distinct anchored repository-
   execution tasks; an external artifact cannot satisfy or waive those gates.
6. For CodeFlow records, run `codeflow validate --docs`; the other lineage
   reviews the planning PR once, and it goes for approval only where the
   operator owns the decision. Implementation begins from `task/TSK-NNN-<slug>`
   only after the read-only `codeflow work start TSK-NNN` passes; this skill
   creates no implementation branch or worktree, changes no status, builds no code.

On failure: repair allocation collisions and links on the planning branch;
resolve cycles, missing parents, draft specs and incomplete predecessors
rather than bypass validation; return a material discovery to the plan under
the task-graph mutation rules; give a proved unavailable seat's challenge to
another family's seat, and only when none is available record that seat as
reduced assurance, never as approval. A cancelled CodeFlow task stops work,
keeps its evidence and is cancelled as the work lifecycle states, never marked
complete or shipped; close or cancel other work at its declared authority.

**Project review notes.** Keep CodeFlow core generic. Projects own
`.codeflow/review-notes.md` (aim for 30 lines, cap at 50), which `codeflow
update` never overwrites. Record project invariants, common pitfalls and paths
or commands for custom checks. When planning, read it if present and link the
relevant checks to the criteria they verify.
