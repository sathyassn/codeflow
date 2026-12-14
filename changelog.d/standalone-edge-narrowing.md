### Fixed

<!-- codeflow:release-impact patch -->
- **A standalone task's open dependency edges can be removed in a pull
  request of their own.** `codeflow ci` read a task's edges from the
  merge-base, so a pull request whose only change removed an open edge
  was refused for the edge it removed. A range whose only change is one
  standalone task's own record, and there only its `depends_on` edges
  (removing an edge, turning a code edge into a pinned `research` or
  `decision` edge, or adding a missing pin), is now admitted without
  requiring those edges to be met, since it starts no work. Code work on
  the task is still refused while the target's edges are open, also when
  the same range removes them. The dependency refusal no longer tells the
  author to commit the record on the task branch, which could not help; it
  names the routes that work: wait for the predecessor, stack on its
  reviewed head with `--on`, or land the edge change first.
