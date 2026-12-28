### Fixed

<!-- codeflow:release-impact patch -->
- **The in-session guards stop refusing some harmless commands, and allow nothing new that reads a secret, changes a hook or pushes elsewhere.** These now pass: the text of a message option such as `orca orchestration send --body` or `gh pr comment --body` when every option and positional before it is literal and listed; and plain standalone `echo $?` or `echo "$?"` with no other operand. Reading a secret file, changing a hook, the policy or the guard, pushing to a protected branch or another remote, and using another credential helper are refused as before.
<!-- codeflow:release-impact patch -->
- **`git archive` into a local file passes.** An archive without `--remote`, `--exec` or an unresolved option no longer draws the credential helper's refusal; `--remote`, unresolved options and `gh repo archive` are refused as before.
<!-- codeflow:release-impact patch -->
- **The size limit for a script the guard reads goes from 256 KiB to 1 MiB.** Scripts up to 1 MiB go through the same full inspection as before; a larger script is refused with the limit named.
<!-- codeflow:release-impact patch -->
- **Some harmless commands remain refused in this version.** `sed` replacement text naming an interpreter or command-like phrase, oversized recursive globs under `security.shell_startup`, `opa test -r` with a folder named `test` or a pattern matching a directory holding a secret, piped filters on an admitted push or fetch (`2>&1 | grep ... | tail -15`), dotted field accesses in inline program text (`theme.key`), `echo exit=$?` or `printf` exit-status lines outside the existing certified read-only checks, `cd ui && git apply`, a script that sets `GIT_CONFIG_GLOBAL` or `GIT_CONFIG_SYSTEM` to `/dev/null`, a `GIT_CONFIG` name that an inline program only writes as text or keeps in a comment, and a `GIT_CONFIG_COUNT` list of harmless keys remain refused as before.
