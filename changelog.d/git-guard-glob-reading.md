### Fixed

<!-- codeflow:release-impact patch -->
- **git-guard closes a fail-open bypass for line-continuation ANSI-C dollar-quoted redirects under `git.hook_integrity`.** `redirect_writes` and `redirect_reads` now decode ANSI-C and locale dollar-quotes (`$'...'`, `$"..."`) both before and after joining line continuations, so a write onto an enforcement file split across a line continuation (for example `$\` followed by a newline and `'\x2ecodeflow/\x70olicy.json'`) decodes to its target path and is refused instead of passing the guard. Added unit and hook-binary regression checks covering this fix alongside the already-shipped `#960` and `#953` behaviors for quoted `$'` or `$"` regexes near redirects and grammar-scoped `sed` backup suffix pairing.
