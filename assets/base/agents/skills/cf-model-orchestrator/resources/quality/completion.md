## Completion: the acceptance block and PR body

A task is complete when its acceptance block, the task PR's last commit, and
its PR body show:

- one approval of the plan's shape, with any recorded settled dissent on
  named reversible items, and for a mode without implementation the
  final research, analysis, plan or review artifact in its place;
- every acceptance criterion not marked deferred is evidenced or has its
  decision, with an owner and a date, under the discipline rules' "When a
  check fails or an issue turns up", and the result
  the task exists to produce is reached: criteria that pass while that result
  is missed are a finding that returns to `cf-plan`, not a pass;
- each required check owed at this point has passed: the repository's own
  full test and every check the host requires. A decision settles only a
  missed criterion or a check that is not required, never the red required
  check that showed it ([what counts as a result](blockers-and-gates.md));
- the PR's required evidence exists and is cited, hosted checks awaited only
  as `cf-ship` step 7 says, never an open-ended poll; the operator received
  the readiness report with the PR URL the tool printed; no agent merged a
  protected branch;
- coverage meets the applicable floor;
- UI/design evidence is present or explicitly N/A;
- every unit has approved cross-lineage review of the whole unit at its
  `reviewed` commit, at the stages "Review verdicts" names, and the selected Claude judgment primary has approved the integrated design/code judgment;
- design and implementation proportionality are approved;
- every finding from every review, material and minor, is recorded in the
  one findings record linked from the PR's review row (the reviewer's
  verdict) as finding, severity, disposition and evidence: fixed, with the
  commit; tracked once, with its task, owner and date; or dropped, with the
  reason;
- changed prose that meets the `cf-editorial-review` trigger has its
  editorial approval;
- no unresolved critical/high security issue or material assumption remains;
- every catastrophic action, if any, has the human authorization and recovery
  evidence required in
  [irreversible actions](irreversible.md); without it, the action was not executed.

Apply only the gates relevant to the mode. A batch lands only on a green full
gate of its exact candidate, not on a collection of green task branches.
