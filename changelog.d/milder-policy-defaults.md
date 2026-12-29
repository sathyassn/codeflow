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
  A pull request body that git-guard cannot read follows the strongest of
  those three checks that is switched on, and it only warns where a project
  has all of them at `"warn"`. The hosted policy check reads the body itself
  and fails when it cannot read it, whatever the levels. Attribution or emoji
  in a body it can read only warns in the hosted check too, where a project
  has those levels at `"warn"`. A project that has set `git.pr_one_task` to
  `"block"` gets only a warning from 4.4.0 until 4.4.1; from 4.4.1 on its
  setting blocks again. A pull request whose class cannot be worked out is
  judged as code, the strictest class. Taking an acceptance criterion out of a
  task without a reason in the pull request body only warns, and the reviewer
  decides on the scope.
