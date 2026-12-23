### Changed

<!-- codeflow:release-impact minor -->
- **The rules now say where every branch starts: the latest `main`, or for an
  epic's task the latest head of that epic's integration line.** They no longer
  tell an agent to build on another task's reviewed branch before it lands.
  A repository whose `git.root_branch` names another branch starts from that
  branch, and an epic's task goes straight to `main` in two named cases only.
  `codeflow work claim --on` still works in this version, but the rules say not
  to use it: a later release warns about it, and the one after that refuses it.
