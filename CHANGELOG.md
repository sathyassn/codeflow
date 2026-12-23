# Changelog

This file says what changes for the users of CodeFlow, newest version first. It
follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

Versions up to 4.2.0 are in the [archive](CHANGELOG-ARCHIVE.md), unchanged.

## [4.2.0] - 2026-12-23

The guards now allow several harmless commands they used to refuse, and refuse
more commands whose program text names a protected file. Two steps of `codeflow
ci` are much faster on large merges. If you use the docs portal, follow the
steps under Security to replace packages with known vulnerabilities.

### Added

<!-- codeflow:release-impact minor -->
- **You can check a review receipt offline.** Run
  `codeflow review receipt-check receipt.json --head <head-sha> --base <base-sha>`
  with full commit ids; add `--strict` to make it fail when the receipt has an
  error or is for another revision.

<!-- codeflow:release-impact minor -->
- **The planning templates ask for the result a user sees, for failure cases
  and for edge cases.** You can mark each acceptance criterion `(must)` or `(can
  follow)`, and one without a mark counts as "must".

<!-- codeflow:release-impact patch -->
- **`codeflow doctor` warns when the Claude sandbox settings list Git lock
  files, which can make parallel sessions on Linux fail.** The warning says how
  to avoid this while you keep the protection.

<!-- codeflow:release-impact none -->
- **The adoption guide says how to go back to the earlier version after an
  update.**

### Changed

<!-- codeflow:release-impact minor -->
- **One guide says what to do when a check fails or an issue turns up.** Small
  faults may ship with a task, an owner and a date, while security faults and
  data loss still block.

<!-- codeflow:release-impact patch -->
- **The guard refuses more commands whose program text names a protected file,
  and this can include a harmless one.** The message says how to write a path
  outside the project so that this check accepts it.

<!-- codeflow:release-impact minor -->
- **`git apply` and `git am` accept patch files of up to 512 MiB in a guarded
  session.** The limit was 64 MiB, and a refusal now states the file's size and
  the limit.

<!-- codeflow:release-impact patch -->
- **Presentations and the docs portal have slightly different default colors.**
  This affects borders, figure lines, status colors and the dark green accent.

<!-- codeflow:release-impact none -->
- **On a private GitHub repository, `codeflow ci` needs `CODEFLOW_CI_TOKEN`, as
  it has since 4.0.0.** If you wrote or edited the workflow yourself, add it as
  "Read token for `codeflow ci`" in `docs/adoption.md` shows.

### Fixed

<!-- codeflow:release-impact patch -->
- **Several commands that only mention a protected file in a `sed` pattern or
  in printed text are no longer refused.** Commands that would change such a
  file are still refused.

<!-- codeflow:release-impact patch -->
- **You can quote file names with characters such as `#`, `*` or `[` in
  commands such as `rm`, `mv` and `cp`.** The guard used to refuse them.

<!-- codeflow:release-impact patch -->
- **`chmod -R` with redirected output is no longer mistaken for a change to a
  system folder.**

<!-- codeflow:release-impact patch -->
- **Searching a large data file with `grep` or `rg` is no longer mistaken for
  running it.**

<!-- codeflow:release-impact patch -->
- **`git grep` accepts a quoted pattern such as `'foo|suite'`.** The guard used
  to read the text after the bar as the command `su`.

<!-- codeflow:release-impact patch -->
- **A refused search now tells you how to write it so that it is accepted.**
  `flock --version` and `flock --help` are no longer refused.

<!-- codeflow:release-impact patch -->
- **The guard no longer refuses a command because another session removes its
  Git worktree at that moment.** It now skips a worktree whose `gitdir` file
  disappears while the guard reads the list.

<!-- codeflow:release-impact patch -->
- **The `work-records` and `work-checks` steps of `codeflow ci` are much faster
  on large merges.** In three tests with 20 or 100 commits and 55 new records,
  the whole command took 1 to 3 seconds instead of 10 to 50.

<!-- codeflow:release-impact patch -->
- **On Windows, an older CodeFlow version can no longer start a full test run
  before a stopped one has ended.**

<!-- codeflow:release-impact patch -->
- **`codeflow update` no longer removes the last line break of
  `.codeflow/docs-portal.json`.**

### Security

<!-- codeflow:release-impact patch -->
- **The docs portal gets versions of `parse5`, `domutils` and
  `postcss-selector-parser` without the known vulnerabilities.** Run `codeflow
  update` and then `npm run deps:install` in the portal folder; if you took the
  portal over with `codeflow portal transfer`, you update its packages yourself.

<!-- codeflow:release-impact patch -->
- **The `codeflow` program no longer contains a `git2` version with a known
  vulnerability.** CodeFlow does not use the affected function.

[4.2.0]: https://github.com/sathyassn/codeflow/compare/v4.1.0...v4.2.0
