### Added

<!-- codeflow:release-impact minor -->
- **Local PR preflight (`codeflow pr preflight`) and `cf-develop` updates.**
  Added `codeflow pr preflight` (`--strict`, `--base`, `--spec`) to report
  local pull request readiness (worktree cleanliness, branch and commit
  hygiene, diff size thresholds, optional `.codeflow/review-notes.md` line
  limits, and Markdown outcome and failure-boundary checks) as advisory
  `SHADOW` warnings by default. Updated `cf-develop` to record read specs,
  tests, call sites, and optional review-notes invariants before editing,
  verify observable outcomes and failure boundaries up front, and apply the
  workspace `hill-climbing` skill when installed.
