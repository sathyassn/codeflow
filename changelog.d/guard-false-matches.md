### Fixed

<!-- codeflow:release-impact patch -->
- **The in-session guards stop reading three kinds of text as commands or secret file names.** A `sed` replacement text, the text of a message option such as `orca orchestration send --body` or `gh pr comment --body`, and a field access such as `theme.key` in Python, Node or Ruby code now pass.
<!-- codeflow:release-impact patch -->
- **A quoted test pattern below a folder of the project, such as `"src/**/*.test.mts"`, no longer draws the shell startup refusal.** It passes when no startup file, protected name or link out of the folder lies below it; otherwise the refusal names the folder and how to narrow the pattern.
<!-- codeflow:release-impact patch -->
- **An agent's admitted push or fetch may pass its output through text filters, and `git archive` into a local file passes.** A line such as `git push origin <work branch> 2>&1 | grep -v x | tail -15` is admitted as the bare push is, and an archive without `--remote` no longer draws the credential helper's refusal.
