### Fixed

<!-- codeflow:release-impact patch -->
- **The session start is fast in a repository with many branches.** The
  session start text, `codeflow orient`, `codeflow work next` and
  `codeflow status` walked the history of `main` again for every task branch,
  and read every work record again for each integration line and each
  dependency on another line. The branches now share one read of the history,
  the integration lines share another, and one Git process names the changed
  paths for each target. Within one such view, a record that many lines hold
  unchanged is opened, checked and parsed once; claiming and starting work
  and the `codeflow follow` commands still read every record themselves. The
  answers are the same: a shallow clone, a missing commit and anything else
  the shared read cannot settle go to the earlier check for that branch or
  line. Nothing is kept between runs. A branch that landed as a squash or a
  rebase still takes one `git cherry` process each, and a shallow clone is as
  slow as before.
