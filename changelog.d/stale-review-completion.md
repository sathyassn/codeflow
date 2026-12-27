### Fixed

<!-- codeflow:release-impact patch -->
- A stale review blocks task completion with the default `git.work_records`
  setting and with `warn` or `block`. With `off` from TSK-1822, completion
  skips review binding and records `binding: not checked`.
