### Changed

<!-- codeflow:release-impact minor -->
- **Tightened the `cf-review` standard into five layers and reduced
  `cf-reviewer` to a fail-closed pointer.** Reorganized `cf-review` around
  five explicit layers (mechanical and deterministic gates, goal, outcome, and
  contract, cross-cutting review and call-site tracing, adversarial review,
  and project-specific checks), adding tracker verification for every work-item
  reference and a `Ticket-check` verdict section, requiring a dedicated
  single-PR/MR deep review at each newly raised feature branch head against its
  actual target tip, and loading user-owned `.codeflow/review-notes.md` checks
  from the trusted target branch tip as add-only guidance that `codeflow
  update` preserves. Simplified `cf-reviewer` into a read-only pointer to the
  installed `cf-review/SKILL.md` standard so review rules stay in one place.
