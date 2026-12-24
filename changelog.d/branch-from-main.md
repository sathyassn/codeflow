### Changed

<!-- codeflow:release-impact minor -->
- **The rules now say where every branch starts: the latest `main`, or for an
  epic's task the latest head of that epic's integration line.** They no longer
  tell an agent to build on another task's reviewed branch before it lands.
  A repository whose `git.root_branch` names another branch starts from that
  branch, and an epic's task goes straight to `main` in two named cases only.
  They also say how a conflict is resolved before a task lands.
  `codeflow work claim` still allows two old starts in this version, `--on` and
  another line's head. The rules say to use neither: the release planned for
  8 January 2027 warns about both, and the release after it refuses both.
