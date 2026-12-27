---
name: cf-plan
description: Turn a brief into a clear, evidence-grounded plan and materialize the agreed epic, spec, task, or ADR records. Use when clarifying, planning, or allocating epics, specs, tasks, or ADRs after independent Claude+Codex discovery. Use when the operator asks to plan work, write a spec, or break work into tasks. Do not use to implement, merge, or re-interview ground the settled plan already covers; still ask live operator-owned questions. Routed work (decided by touched paths; when unsure, route) goes through cf-model-orchestrator first.
---

# cf-plan: plan work, do not build it

You are clarifying and materializing planned work, not building it. Planning
happens once, when a brief or spec is broken into an epic and its tasks, or
when a single outcome becomes one standalone task.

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
   clear and when to ask the operator. Ask the operator only what
   `cf-method/references/autonomy.md` reserves to them. After the seats have settled the plan,
   **synthesize that settled ground**: do not open a second interview on
   boundaries, landing shape, or reversible implementation choices already
   approved. Still ask every *live* operator-owned question the brief and the
   plan do not answer, all unblocked ones in one round. Check the request
   against `product.md` non-goals; surface conflicts instead of planning
   around them. Before materializing records, check that every epic and
   task states its value line under `## Outcome` (checklist item 2), that
   every task names its deliverables and their homes (checklist item 6)
   against the project's structure authority where one exists, and that an
   epic names its own `## Deliverables` and the homes its tasks write.
   For each spec, epic and task, state the observable outcome for its user.
   If the brief names only a command or passing gate, ask for the user result
   before drafting. In `## Failure boundaries`, say when work must stop, what
   the caller sees and what must stay intact. Pair each edge case with its
   expected result. Verifiable criteria name the trigger, expected result and
   evidence for success and relevant failures; steps alone are insufficient.
4. Use the exact approved plan; never add scope or design silently. In a
   recorded solo degradation, perform the same clarity and evidence work and
   name the missing cross-vendor assurance.
   Before allocating, check whether active tracking or approved adoption assigns
   CodeFlow execution. Otherwise retain the approved external or native/session
   plan at earned durability; create no CodeFlow records or gate claims.
   For CodeFlow multi-task work, load the orchestrator's
   `resources/task-graph.md` and put the approved topology in `depends_on` task
   frontmatter; its mutation rules say which later change needs a new plan
   version and which rides in the batched epic amendment.
5. Materialize by route. Write each record plainly: simple, straightforward
   and clear, no mannered prose (see `.codeflow/rules/writing.md`), in short
   prose and bullets, with a fenced ASCII figure where a flow or structure
   carries the point. Partition a task set by coherent durable outcomes and
   direct dependencies; a batch is not an epic boundary. Size epics and tasks
   by these rules:
   - Epic: one outcome a named person can walk from start to end on main. It
     is as short as possible, and main is valid with the whole of it and
     nothing else. Usually 3 to 8 tasks; above 12, look for the second
     outcome. One task that is valid alone is a single task, not an epic.
   - First task: the thinnest path that can be walked through all layers, one
     normal case with its right and its record. Each further task adds one
     thing a person notices: a further case, a refusal, a recovery, another
     width, scale.
   - Never a task for one layer only ("the tables", "the API", "the
     screens"). The exception is an interface that several slices need
     before they can start. It names those slices and is as small as they
     need.
   - Each epic states what becomes reachable, what stays inert and how, and
     what every other line must do afterwards (expected: nothing).
   - Each task states its step in the flow, all layers with "not applicable"
     and the reason, success, refusal, failure and recovery, its tests, and
     the walk that shows it.
   - Numbers stay a guide, never a reason to split.

   Siblings that share a cause, a code path or a proof merge, keeping every
   criterion; a helper-only task folds into the task it helps; a misfiled
   task moves to the epic that owns its outcome. Each merge, fold or split is
   a stated judgement. Grade tasks by judgement: most are Medium or Hard, an
   Easy task usually belongs with a sibling that shares its cause, code path
   or proof, and a Very Hard task is split before claim. Every task carries
   its own outcome and proof. A target date says when we expect to be
   finished. It never says when to start. Ready work starts at once when a
   place is free, and goes to main when it is ready, however early. Only a
   named real dependency holds work: another task it needs, a machine that is
   taken, or a person's step. For a task of an epic, going to main means
   landing on the epic's integration line as soon as it is ready; the line
   reaches main as the epic breakdown below says. When a work item is planned,
   started, blocked, completed or cancelled, follow
   [the work lifecycle](../cf-method/references/project-organization.md#the-work-lifecycle):
   its standalone test decides between an epic and a standalone task, and it
   names the allocation verbs and dependency forms.
   - **Epic breakdown:** on a `plan/` branch, one planning PR creates the epic,
     every task with its criteria, and the edges. For each multi-task epic,
     a task normally names the epic's line, the shared
     `integration/<epic-id>-<slug>` branch, with `--into`. Its branch lands
     there, and the integrated body reaches the protected target through one
     human-reviewed PR. Select this shape without asking the operator to
     choose the routine landing mechanism; a different landing shape needs an
     explicit rationale in the approved plan before allocation. A task under
     the exception in `.codeflow/rules/worktrees.md` "Where a branch starts"
     names `main` instead; that section gives the two cases and the steps.
     Nothing later plans again.
   - **Standalone task:** on the task branch, allocate the record with
     `codeflow task new --standalone-reason "<why>"`; the record and its code
     are reviewed together and land in one PR.
   - **Batched epic amendment:** follow-ups, re-sizing, reassignment and
     criteria changes of other tasks ride together in one amendment on a
     `plan/` branch, reviewed by one other-lineage seat. A task's own criteria
     change rides in its own PR.
   - **Retarget of records already on the default branch:** an amendment that
     changes the integration target of records the default branch already holds
     records the retarget on the line, in one planning pull request. The hooks
     read nothing from task records (TSK-1077), so the retarget cannot refuse a
     command, and `codeflow ci` reports the records whose target differs from
     the default branch's copy. Example: the EPC-024 move of 2026-10-31.
     A retarget of an epic's task to the default branch itself lands on the
     default branch, as the worktree rules' "Where a branch starts" says.
   - **Estimation, optional:** at the project's first breakdown, when no
     `.codeflow/estimate.json` exists, offer the `cf-estimate` time-box
     profile once: as the recommended choice when the project uses no other
     proper estimation method, and without that recommendation when it has
     one. On a decline, write `.codeflow/estimate.json` with status
     `declined`, the reason and the re-offer event, add no block, and do not
     offer again until that event. On acceptance, write the adopted record
     and the version 1 profile file in its root (the `cf-estimate` records
     reference). Under an adopted profile, write the spec's Delivery size
     block while the spec is brought to readiness, and at
     breakdown the epic's Estimate section and each task's Estimate block
     from the shipped templates: the grade from the rubric, the band frozen
     with the profile revision, a move of one step at most with its reason.
     Split a Very Hard task before allocation.
   Add a spec only where interfaces, formats, or behavior need pinning down,
   and an ADR draft if a Tier-3 decision is involved. Do not hand-invent IDs.
   If another method owns product specs or task decomposition, link the
   settled source with its revision (an opaque link in the record, or an SPC
   body); `specs` arrays contain only SPC IDs. Do not mirror status or copy
   its tree. Active full/historical tracking nevertheless requires distinct
   anchored repository-execution tasks; an external artifact cannot satisfy
   or waive those gates.
6. For CodeFlow records, run `codeflow validate --docs`; the planning PR is
   reviewed once by the other lineage, and presented for approval only where
   the operator owns the decision. Implementation begins from
   `task/TSK-NNN-<slug>` only after `codeflow work start TSK-NNN` passes. That
   preflight is read-only; this skill does not create implementation branches
   or worktrees, change task status, or build code.

Failure paths are explicit: repair allocation collisions and links on the
planning branch; resolve cycles, missing parents, draft specs, and incomplete
predecessors rather than bypassing validation; return a material discovery to
the plan under the task-graph mutation rules; move a proved unavailable seat's
challenge to another model family's seat when one is available, and only
when none is, record a proved unavailable seat as reduced assurance, never
as approval. If a CodeFlow task is
cancelled, stop product work, preserve its evidence and cancel it as the work
lifecycle states; never label cancellation complete or shipped. Close or
cancel other work at its declared authority.

**Project review notes.** Keep CodeFlow core generic. Projects own
`.codeflow/review-notes.md` (aim for 30 lines, cap at 50). `codeflow update`
never overwrites it. Record project invariants, common pitfalls and paths or
commands for custom checks. When planning, read it if present and link the
relevant checks to the criteria they verify.
