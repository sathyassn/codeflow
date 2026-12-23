## Blocker navigation and gate redness

Do not confuse missing evidence with missing operator intent. The
classification of an impediment, the bounded probe and the escalation form are
stated once in the workflow discipline rules, "Navigate blockers". What this
section adds:

- for a defect that resists a first glance, that probe is one command
  already run that fails on the **exact reported symptom** before
  hypothesising;
- an external dependency or enforced gate is recorded with the exact evidence
  or input that clears it;
- a choice that `cf-method/references/autonomy.md` reserves to the operator
  goes to them as one question with a recommendation; check its "What belongs
  to the operator" list at this point, not from memory;
- the departure form, for a change that newly departs from the approved
  contract, scope, authority or risk boundary (a public contract break, a
  moved security boundary, growth of the change's scope, an irreversible
  action): situation with evidence, the boundary crossed, options with cost
  and reversibility, and one recommendation. An already approved departure is reused and not
  asked again. Compatibility is judged by the git rules' breaking-change rule
  and the cf-ship release-policy reference (affected consumers, migration or
  deprecation, mixed-version operation, recovery).

A red check, a missed criterion or a blocker is decided by "When a check
fails or an issue turns up" in the workflow discipline rules. A red check is
not automatic evidence that the operator must decide. What counts as a
result:

- A **gate** is the verification check (`codeflow test` target, coverage
  floor, OSV/security scan, `validate --docs`), not the CI job that runs it.
- A job that never finished (lost runner, shutdown, out of memory, billing
  cutoff, timeout with no test result) is missing *job* evidence, not a failed
  check. A green result of the same check from a sibling job or a local run
  is the gate's evidence.
- A failing or missing gate cannot be overridden by model consensus.
- A check with no completed result anywhere is a missing gate, never a pass.
  `cf-ship`'s `references/pr-evidence.md` says how to report it.
