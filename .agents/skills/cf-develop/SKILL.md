---
name: cf-develop
description: Implements a planned feature or change through a build → review → verify loop. Use when acceptance criteria are settled and implementation is authorized, either inside cf-model-orchestrator or as its recorded solo fallback after every other-family interactive seat is unavailable. Do not use as an alternate entry point for routed work.
---

# cf-develop: build, review, verify

For routed work this skill supports `cf-model-orchestrator`; it runs alone
only after orchestrator preflight records every other-family interactive seat
unavailable and the reduced assurance.

1. Locate the work and its acceptance criteria (epic, task, spec, or the user's
   prompt). No stated criteria → stop and run the clarity gate from `cf-plan`
   first. For a durable task, use `task/TSK-NNN-<slug>` and run
   `codeflow work start TSK-NNN` before product edits; its refusal returns to
   planning, never a bypass. When a work item is planned, started, blocked,
   completed or cancelled, follow
   [the work lifecycle](../cf-method/references/project-organization.md#the-work-lifecycle).
2. Reuse the current evidence set; consult `docs/capabilities.md` and
   `docs/architecture.md` for what it lacks, then name the bounded impact
   set (quality contract). For a material product, UX, interaction, or
   visual-design change, require the plan's settled `DESIGN_INTENT`; if it is
   absent, apply `cf-design` before implementation. A valid `N/A` or
   `conform` record does not add ceremony.
3. Work on a correctly prefixed branch in a worktree, never on the root
   protected-branch checkout. Follow the approved assignment from
   `cf-model-orchestrator`'s canonical capability-routing resource; the
   responsible primary inspects, integrates and accepts a permitted
   candidate's return and records actual execution and authored lineage
   rather than assuming the host or primary wrote it.
4. Before editing code, record what you read: the approved task or spec,
   the existing tests that cover the change, and the call sites of each
   symbol you expect to change. Read `.codeflow/review-notes.md` if present
   and carry its project-specific invariants into the implementation.
   Check that the task or spec states observable outcomes and explicit
   failure boundaries, including what happens when an input or operation
   fails. Resolve missing behavior through the clarity gate before coding.
5. Run the loop:
   a. **Build**: implement the smallest clear, idiomatic, durable scoped change
      with tests through the plan's named interfaces first, and internal unit
      tests where they carry the risk. Apply the neighbour rule in the
      discipline rules' "Write only what earns its keep". Keep modular
      boundaries and explicit failure handling; add no speculative
      behavior, abstraction or dependency. Name each identifier, flag,
      message, log line, comment, test and example value with the ordinary
      word for what it does, and check what a plausible reader takes it to
      mean (`.codeflow/rules/writing.md` "Meaning the reader takes"). Apply the
      quality contract's
      typed-interface and runtime trust-boundary rule and test accepted
      invalid-input behavior; never force a stricter compiler, dependency,
      language, or stack migration merely for compliance. When the change fixes
      a defect, apply Repair in
      `cf-model-orchestrator/resources/quality/findings.md`: state the
      evidenced mechanism and add a regression test that fails before the fix
      and passes after; for a defect that resists a first glance, first run one
      command that fails on the exact reported symptom (a cheap local failing
      test, else the closest executable check). Use small conventional
      commits and push once, at ready, as the git rules' "One push at ready"
      says. Planned work moves at the pace
      [the workflow lifecycle](../cf-method/references/workflow-lifecycle.md)
      sets in "Planned work keeps to its band". At a multi-task node transition,
      verify predecessor and decision evidence against the approved graph;
      stop for Plan vN+1 on a material graph mutation, and log only a
      material dependency or decision change in the task.
   b. **Review**: before review, merge the latest head of the task's declared
      target into its branch and resolve conflicts on the task branch
      (`.codeflow/rules/worktrees.md` "Where a branch starts"). For a class
      fix, sweep for siblings first. Then get the independent review of the whole unit at
      this head that `.codeflow/rules/workflow-discipline.md` "Review
      verdicts" defines, by the other lineage, with `cf-reviewer` only as the
      fallback it names. When that fallback runs, for lifecycle-tracked
      Claude runs invoke `cf-reviewer` in the foreground
      (`run_in_background: false` when offered) and collect its actual
      verdict before the primary turn ends; never defer it to a later
      callback or bypass review. Claude Code
      unattended/batch runs use `.claude/workflows/pipeline.workflow.js` for
      the same build/review/verify stages.
   c. On `changes_requested`, act on the findings as
      `cf-model-orchestrator/resources/quality/findings.md` sets out: one
      batch, fixed in this PR, each material fix confirmed by its finder on
      the delta. After the repair, a finding's failed probe and the affected
      tests run again on the repaired revision. That is
      one review, one repair and one check of the repair. If the check still finds a
      material fault, cut the work smaller or let it go out with an owner, a
      date and a follow-up task for the repair; privacy, security and loss of
      data still hold the merge. Surface an operator-owned
      decision. If the workspace has the `hill-climbing` skill installed,
      follow its producer contract inside that one repair and keep earlier
      fixes covered by regression tests.
   d. **Verify**: targeted tests, the checks that read what changed as
      "Prove it at every surface" says (for example `cargo test -p <crate>`,
      `codeflow test --mode essential --only <target>`),
      `codeflow test --mode quick` once before ready (a push runs
      no test) and `codeflow validate --docs`, each cited with revision and
      command. Before a landing on an integration line, targeted tests and
      `codeflow test --mode quick` with the candidate's own checks are
      enough; before a merge to `main`, the
      full test runs on exactly the version merged (locally or by manual CI
      start, since shipped `codeflow-ci.yml` runs `essential` on pull
      requests), and the long suites run at night. Run a
      property, mutation or fitness check only where verification-selection
      earns it. A passing test is the proof and needs no paper beside it; a
      fault of form alone (spelling, wording, order, layout or a count in a
      text, where nothing a user, program or contract relies on changes) is a
      remark and never stops a merge, while every other check before a merge
      stays.
6. Report completion: first the result for its consumer and what still
   depends on other work, then the evidence (test output, review verdict,
   file:line for each criterion). Write the report plainly: simple,
   straightforward and clear, no mannered prose (see
   `.codeflow/rules/writing.md`). Hand off to `cf-ship` to land it.
