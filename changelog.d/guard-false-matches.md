### Fixed

<!-- codeflow:release-impact patch -->
- **The in-session guards stop refusing some harmless commands, and allow nothing new that reads a secret, changes a hook or pushes elsewhere.** These now pass: a `sed` replacement text that GNU and BSD `sed` both read as script (on macOS write `sed -i '' -e 's/a/b/' file` or `sed -i.bak 's/a/b/' file`); the text of a message option such as `orca orchestration send --body` or `gh pr comment --body` when every option before it is one the guard knows; a field access such as `theme.key` in Python, Node or Ruby code when the same name is not also quoted, opened or in a comment in that program; and `echo exit=$?` / `printf 'exit=%s\n' $?` standalone or after a certified read-only check. Reading a secret file, changing a hook, the policy or the guard, pushing to a protected branch or another remote, and using another credential helper are refused as before.
<!-- codeflow:release-impact patch -->
- **A quoted test pattern below a folder of the project, such as `"src/**/*.test.mts"`, no longer draws the shell startup refusal.** It passes when no startup file, protected name, link out of the folder or unreadable folder lies below it; otherwise the refusal names the folder, the guard's limit of 4096 entries and how to narrow the pattern.
<!-- codeflow:release-impact patch -->
- **An agent's admitted push or fetch may pass its output through text filters, and `git archive` into a local file passes.** A line such as `git push origin <work branch> 2>&1 | grep -v x | tail -15` is admitted as the bare push is, and a file such a filter names is still checked as a read. An archive without `--remote` no longer draws the credential helper's refusal; `--remote` and `gh repo archive` are refused as before.
<!-- codeflow:release-impact patch -->
- **The size limit for a script the guard reads goes from 256 KiB to 1 MiB.** A larger script is refused with the limit named.
<!-- codeflow:release-impact patch -->
- **`opa test` no longer searches its test-name pattern as a folder.** The pattern after `-r`/`--run` and the `--timeout` value are not searched; the folders and the files given to options that read files (`--schema`, `--capabilities`, `--data`) are still checked.
<!-- codeflow:release-impact patch -->
- **Some harmless commands are still refused in this version.** `cd ui && git apply` and a `for` loop reported on 28 December did not reproduce, so nothing changed for them. A script that sets `GIT_CONFIG_GLOBAL` or `GIT_CONFIG_SYSTEM` to `/dev/null`, a `GIT_CONFIG` name that an inline program only writes as text or keeps in a comment, and a `GIT_CONFIG_COUNT` list of harmless keys are refused as before; making them pass safely is planned for 4.4.0.
