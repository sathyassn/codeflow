### Fixed

<!-- codeflow:release-impact patch -->
- **A redirection no longer reads as a recursive `chmod` operand.** The
  dangerous-command check refused `chmod -R u+w <worktree>/.dev/lanes/...
  2> /dev/null` as a recursive permission change on a system directory,
  because it read the redirection target `/dev/null` as an operand. It now
  removes unquoted redirections and their targets before judging the
  operands of `chmod`, `chown` and `chgrp`. Real system directories such as
  `/dev`, `/etc` and `/usr` stay refused with or without a redirection, a
  quoted or escaped `>` stays a literal argument, and an operand fused to a
  redirection (`/etc>/dev/null`) is now judged on its own.
<!-- codeflow:release-impact patch -->
- **`codeflow update` keeps the final newline of the portal state.** The
  docs portal state, `.codeflow/docs-portal.json`, was written without a
  trailing newline, so each update removed the one a committed copy carried.
  Setup, update and transfer now write it ending in exactly one LF.
