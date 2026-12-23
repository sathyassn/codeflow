### Added

<!-- codeflow:release-impact minor -->
- **Outcomes, failure boundaries, and project review notes in planning templates and `cf-plan`.**
  Updated the `spec`, `epic`, and `task` templates and the `cf-plan` skill to
  require observable user outcomes, `## Failure boundaries` (stop conditions,
  caller-visible responses, and invariants that stay intact), and `## Edge
  cases` paired with concrete expected results and verifiable acceptance
  criteria. Documented project-owned `.codeflow/review-notes.md` outside the
  managed scaffold so projects can keep invariants, pitfalls, and custom checks
  preserved across `codeflow update`, backed by record-generation, update, and
  manifest-parity tests.
