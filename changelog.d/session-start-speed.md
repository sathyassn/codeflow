### Fixed

<!-- codeflow:release-impact patch -->
- **The session start is fast in a repository with many branches.** The
  session start text, `codeflow orient`, `codeflow work next` and
  `codeflow status` walked the history of `main` again for every task branch,
  and read every work record again for each integration line and each
  dependency on another line. Each commit and each record is now read once per
  run, and one Git process names the changed paths. The answers are the same:
  what the shared read cannot settle, such as a shallow clone or a missing
  object, goes to the earlier check for that branch or line. Nothing is kept
  between runs. A branch that landed as a squash or a rebase still takes one
  `git cherry` process each.
