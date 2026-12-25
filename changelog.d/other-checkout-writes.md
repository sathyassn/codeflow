### Added

<!-- codeflow:release-impact minor -->
- **The edit guard keeps a session's file edits in its own work folder.** An
  edit in another worktree of the same repository, or in its main folder, is
  refused. This includes a session in the main folder that edits a file in a
  linked worktree: start the session in that worktree instead, and let it make
  the change there. If your sessions edit across worktrees on purpose, set
  `git.other_checkout_writes` to `warn` or `off` in your policy.
