### Fixed

<!-- codeflow:release-impact patch -->
- **The in-session guards stop refusing some harmless commands, and allow nothing new that reads a secret, changes a hook or pushes elsewhere.** These now pass: a `sed` replacement text with no shell expansion that GNU and BSD `sed` both read as script (on macOS write `sed -i '' -e 's/a/b/' file` or `sed -i.bak 's/a/b/' file`; putting `-e`, `-f` or `-i` after an operand stays refused); the text of a message option such as `orca orchestration send --body` or `gh pr comment --body` when every option and positional before it is literal and listed; and plain standalone `echo $?` or `echo "$?"` with no other operand. Reading a secret file, changing a hook, the policy or the guard, pushing to a protected branch or another remote, and using another credential helper are refused as before.
<!-- codeflow:release-impact patch -->
- **A quoted test pattern below a folder of the project, such as `"src/**/*.test.mts"`, no longer draws the shell startup refusal.** It passes when no startup file, protected name, link out of the folder or unreadable folder lies below it and its last segment cannot match a protected name; otherwise the refusal names the folder, the guard's limit of 4096 entries and how to narrow the pattern.
<!-- codeflow:release-impact patch -->
- **`git archive` into a local file passes.** An archive without `--remote`, `--exec` or an unresolved option no longer draws the credential helper's refusal; `--remote`, unresolved options and `gh repo archive` are refused as before.
<!-- codeflow:release-impact patch -->
- **The size limit for a script the guard reads goes from 256 KiB to 1 MiB.** A larger script is refused with the limit named.
<!-- codeflow:release-impact patch -->
- **`opa test` no longer searches its test-name pattern as a folder.** The pattern after `-r`/`--run` and the `--timeout` value are not searched when no option holds a shell expansion; the folders and the files given to options that read files (`--schema`, `--capabilities`, `--data`) are always checked recursively.
<!-- codeflow:release-impact patch -->
- **Some harmless commands are still refused in this version.** Piped filters on an admitted push or fetch (`2>&1 | grep ... | tail -15`), dotted field accesses in inline program text (`theme.key`), `echo exit=$?` or `printf` exit-status lines outside the existing certified read-only checks, `cd ui && git apply`, a script that sets `GIT_CONFIG_GLOBAL` or `GIT_CONFIG_SYSTEM` to `/dev/null`, a `GIT_CONFIG` name that an inline program only writes as text or keeps in a comment, and a `GIT_CONFIG_COUNT` list of harmless keys remain refused as before.
