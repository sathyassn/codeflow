## Completion: the acceptance block and PR body

A task is complete when its acceptance block, the task PR's last commit, and
its PR body show:

- one approval of the plan's shape, with any recorded settled dissent on
  named reversible items, and for a mode without implementation the
  final research, analysis, plan or review artifact in its place;
- every acceptance criterion not marked deferred is evidenced or has its
  decision, with an owner and a follow-up task, under the discipline rules' "When a
  check fails or an issue turns up", and the result
  the task exists to produce is reached: criteria that pass while that result
  is missed are a finding that returns to `cf-plan`, not a pass;
- each check the host requires has passed, and a full test owed at this point
  has run to its end on exactly this version, with a decision on each failed
  test ([what counts as a result](blockers-and-gates.md)); a release tag
  needs a full run that passed;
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
  verdict) as finding, severity, disposition and evidence;
- changed prose that meets the `cf-editorial-review` trigger has its
  editorial approval;
- no unresolved critical/high security issue or material assumption remains;
- every catastrophic action, if any, has the human authorization and recovery
  evidence required in
  [irreversible actions](irreversible.md); without it, the action was not executed.

Apply only the gates relevant to the mode. A batch lands on each member's targeted tests, quick gate and review; the
full gate runs nightly and before the merge into `main`, never for each
batch.
