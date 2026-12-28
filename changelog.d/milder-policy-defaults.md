### Changed

<!-- codeflow:release-impact minor -->
- **Four commit and hygiene defaults now warn instead of blocking.** Compared
  with 4.3.1, the shipped default policy and built-in defaults now set
  `git.root_checkout_commits`, `git.commit_format`, `git.ai_attribution` and
  `git.commit_emoji` to `"warn"` instead of `"block"`. A project's own
  `.codeflow/policy.json` settings stay as they are; `codeflow update` does
  not overwrite values a project already set. When `gh pr create` or
  `gh pr edit` passes a pull request body (`--body-file` or `-F`) that
  git-guard cannot read, the `git.pr_body` finding follows the strongest
  active check it stops (`git.ai_attribution`, `git.commit_emoji` or
  `git.policy_characters`): it blocks when any of those three is `"block"`
  and warns when all active ones are `"warn"`. To set blocking again, set
  `"root_checkout_commits": "block"`, `"commit_format": "block"`,
  `"ai_attribution": "block"`, `"commit_emoji": "block"` or
  `"policy_characters": "block"` under `"git"` in `.codeflow/policy.json`.
