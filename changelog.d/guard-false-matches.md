### Fixed

<!-- codeflow:release-impact patch -->
- **The in-session guards stop reading three kinds of text as commands or secret file names.** A `sed` replacement text that GNU and BSD `sed` both read as script (write `sed -i '' -e 's/a/b/' file` or `sed -i.bak`), the text of a message option such as `orca orchestration send --body` or `gh pr comment --body` when every option before it is known, and a field access such as `theme.key` in Python, Node or Ruby code where the same name is not also quoted or opened now pass.
<!-- codeflow:release-impact patch -->
- **A quoted test pattern below a folder of the project, such as `"src/**/*.test.mts"`, no longer draws the shell startup refusal.** It passes when no startup file, protected name or link out of the folder lies below it; otherwise the refusal names the folder, the guard's limit and how to narrow the pattern.
<!-- codeflow:release-impact patch -->
- **An agent's admitted push or fetch may pass its output through text filters, and `git archive` into a local file passes.** A line such as `git push origin <work branch> 2>&1 | grep -v x | tail -15` is admitted as the bare push is, and an archive without `--remote` no longer draws the credential helper's refusal.
<!-- codeflow:release-impact patch -->
- **Scripts of up to 1 MiB are read whole, up from 256 KiB.** A larger script is refused with the limit named.
<!-- codeflow:release-impact patch -->
- **Three more harmless forms pass.** A `GIT_CONFIG` name that a Python, Node or Ruby one-liner only writes as text or keeps in a comment, `echo exit=$?` after a command, and the test-name pattern of `opa test -r` are no longer refused.
