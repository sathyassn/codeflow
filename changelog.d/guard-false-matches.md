### Fixed

<!-- codeflow:release-impact patch -->
- **The in-session guards stop refusing five harmless command forms.** A `sed` replacement text, the text of a message option such as `orca orchestration send --body` or `gh pr comment --body`, and a field access such as `theme.key` in Python, Node or Ruby code are no longer read as commands or secret file names.
<!-- codeflow:release-impact patch -->
- **An agent's admitted push or fetch may pass its output through text filters, and `git archive` into a local file passes.** A line such as `git push origin <work branch> 2>&1 | grep -v x | tail -15` is admitted as the bare push is, and an archive without `--remote` no longer draws the credential helper's refusal.
