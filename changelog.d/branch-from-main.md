### Changed

<!-- codeflow:release-impact minor -->
- **The rules now say where every branch starts: the latest `main`, or for an
  epic's task the latest head of that epic's integration line.** They no longer
  tell an agent to build on another task's reviewed branch before it lands.
  `codeflow work claim --on` still works in this version; the rules say not to
  use it.
