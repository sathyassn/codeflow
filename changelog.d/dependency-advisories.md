### Security

<!-- codeflow:release-impact patch -->
- **The `codeflow` binary no longer links a `git2` release with a known
  advisory.** RUSTSEC-2026-0706 affects every `git2` release before 0.22.0: a
  function that reads the content of a changed binary file could use a null
  pointer. CodeFlow does not call that function. The lockfile now resolves
  `git2` 0.22.0 and `libgit2-sys` 0.19.0. No command or output changes.

<!-- codeflow:release-impact patch -->
- **The docs portal starter takes the fixed `parse5` release.**
  GHSA-wp8c-jm64-5g84 affects `parse5` from 7.0.0 up to, but not including,
  8.1.1: certain invalid characters in a page make the parser stop with an
  error, which can end the program that uses it. The starter's lockfile moves
  from `parse5` 7.3.0 to 8.1.1. `codeflow update` installs it.
