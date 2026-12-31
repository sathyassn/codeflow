# Git rules

The detail behind the git floor in `AGENTS.md`. Managed by `codeflow update`.

Shared history is read by everyone and cannot be repaired once it is wrong.
Everything here serves that.

## Enforcement

Four layers check the same rules from `.codeflow/policy.json`: the git hooks;
the guards inside a session (`git-guard` and `exec-guard` in
`.claude/settings.json`, the `.codex/` starter and `.grok/hooks/`); CI
(`codeflow ci`); and the remote's branch protection (configured per repository).
Every tier ships the same armed policy and all five git-hook shims:
**pre-commit** (protected-branch commits, commits at the root checkout off its
root branch, staged secrets, conflict markers), **commit-msg** (commit format,
AI attribution, emoji), **pre-push** (branch naming; protected-branch pushes,
force-pushes and deletes), **pre-merge-commit** and **reference-transaction**
(the protected-branch merge and ref backstops).

| Refuses | Only notes, unless the project sets the key to `block` |
|---|---|
| commits, merges, pushes, force-pushes and deletes on a protected branch | length and shape of a title or commit body |
| an agent's commit at the root checkout off its root branch | branch name outside the pattern |
| staged secrets, unresolved conflict markers | a missing pull request section, the shape of its Summary |
| a wrong commit type, AI attribution, emoji | work out of its planning order |
| a failed test gate | |

More than one task in a pull request (`git.pr_one_task`) is refused in new
projects (`block`) and warns in existing projects whose policy omits the key
(`warn`). Fix a note when it costs nothing; never hold work for it. The commit
type, AI attribution, emoji, secrets, protected branches and the test gate
still refuse.

- **A refusal names the rule and the allowed way.** Fix the cause. Never use
  `--no-verify`, edit a hook, or set override envs (`CODEFLOW_HUMAN_OVERRIDE`,
  gate tokens): override envs (`CODEFLOW_HUMAN_OVERRIDE`, gate tokens) are not
  authentication and create no boundary. Gates exist only where mistakes are
  irreversible or invisible.
- **Local layers can be skipped on the host.** Required CI and remote rules
  are the server-side boundary only where they are configured for and bind the
  acting account; a rule and green CI alone prove nothing about that account.
  Before you call a branch protected, read the live rules and check that they
  bind the account that acts: `codeflow doctor --check remote-perimeter`.
  Arm the remote layer with `codeflow remote protect` where the host supports
  it, within the authority this task has: the checks in
  `git.required_checks` must then pass on a branch that is up to date with its
  base.
  Report a missing layer and work as carefully as before.
- **Installed is not active.** Before you call a guard active, check three
  things live: that the hook actually runs for this event, the trust of the
  harness (interactive Codex runs hooks only after the one-time `/hooks` trust,
  which a person gives), and the remote's real rules and CI results. Report a
  missing layer without relaxing task safety or review.
- **No headless task runs** (CodeFlow ADR-0018), whether or not hooks run
  there. No program enforces this one. At the standard and full tiers,
  cf-method's "Why the git boundary is remote" gives the full rationale.
- **Policy** belongs to the project. A weaker commit rule can break a release
  process that reads commits, so look at who uses it first.
- **Releases** belong to the project too: its release units, version
  calculator, changelog and publication approval. Installing CodeFlow does not
  install its repository release pipeline or make scaffold metadata the
  project's version. Agents never publish or move tags. Find the project's
  release policy first; where automation is missing, propose it, and never
  switch publishing on without being asked.

## Claude settings

Use the fail-closed sandbox: outside it a slip reaches the whole machine. Read
this before you change the permission preset or retry a failed sandboxed
command.

With the preset in `.claude/settings.json`, Bash runs inside the sandbox, with
public web research and local development ports. A trusted
installed tool that needs the host, such as Herdr or the official Codex
plugin, may get one auto-classified retry outside it. Destructive, privileged
and secret boundaries still apply.

Select auto mode in the active host or user settings, and set
`autoMode.classifyAllShell` at user or CLI scope. Claude ignores a repository's
request for either, so a value there protects nothing. `/cf-customize`, where
installed, tests what really applies; report the mode you saw. Codex reads `.codex/config.toml`, Grok Build
`.grok/hooks/`.

The settings switch off `includeCoAuthoredBy` and clear the commit and PR
`attribution`, session links included. The hooks hold the rule if a host
ignores that.

## The rules

- **Branches:** `{prefix}/{kebab-name}`, prefix one of `feat/ fix/ docs/
  refactor/ test/ chore/ ci/ hotfix/ plan/ task/ spike/ experiment/
  integration/`. Tracked work uses `task/TSK-NNN-<slug>`; pick the others by
  work intent. `hotfix/` lands a marked shortcut (`workflow-discipline.md`,
  "Write only what earns its keep"), never an unmarked one.
- **Commits:** `type(scope): description`, imperative, lower-case type from
  the policy's list, description up to 50 characters, subject line up to 72,
  no full stop. A body, when present, is only `-` bullets, up to three of one
  line (72 characters), optionally followed by a `BREAKING CHANGE:` footer; no
  prose paragraphs. One logical change for each commit. Other git-trailer
  footers (`Refs:`, `Signed-off-by:`) are reported unless `policy.json` opts
  them in (allowed trailers, a required ticket reference or `Signed-off-by`
  DCO). The subject says what changed, so that whoever looks for a fault in a
  year finds it.
- **Breaking changes.** Judge it for every commit: someone relies on the API,
  flags, config, formats, defaults and these instructions. A change that
  breaks them carries `type!:` and a `BREAKING CHANGE:` footer that says how
  to migrate. Follow the project's one release-impact input and version
  calculator. An addition that fits is not breaking, even when it touches an
  interface; the warning about `breaking_watch_paths` marks a place to look,
  not a break, and independent review checks meaning.
- **No AI attribution:** no AI `Co-Authored-By`, no "Generated with", no robot
  emoji, in commits and pull requests. This overrides a harness that adds it.
  No other emoji in commit subjects and pull request bodies.
- **Secrets:** never stage credentials, API keys, tokens or `.env` files. The
  secret scan is never relaxed, also not in a new repository's grace period.
- **One push at ready.** Push the working branch when it is ready for review,
  and again only for a later change, so that each state is checked once.
  After a rewrite of your own branch use `git push --force-with-lease`, never
  bare `--force`; a project can forbid it with `git.force_push_unprotected`.
  A push is a backup, not a merge: the secret scan and every merge gate still
  stand.
- **Text in commits and docs:** `writing.md`, "Written content policy".

## Protected branches

`main`, `master` and the patterns in the policy. Agents never commit, merge,
push, force-push, delete or hard-reset there. Work gets there in two ways:

- a pull request with evidenced-green checks, merged by a person; or
- `codeflow integrate <branch> --into <target>`, run by a person.

Only a person advances a protected target, also through `codeflow integrate`.

A check proves something only for the base it ran on. A pull request is ready
when its required checks ran on the target's current tip; where the host does
not ask for that, merge the target in and wait for the new run.

Never `gh pr merge --delete-branch`: it can damage the root checkout. The
branch goes later, after proof of the merge (`worktrees.md` "Cleanup").

**Root checkout:** task work happens in a linked worktree; the root
checkout stays on its root branch (`git.root_branch`, by default the
repository's default branch). An agent's commit there on any other branch
is refused; a human at their own terminal is warned. See `worktrees.md`.

## Bodies of work

An epic with several tasks collects them on a non-protected
`integration/<epic>` branch, where agents may merge, and reaches `main`
through one pull request that a person has reviewed and the operator merges.
An open upkeep epic sends each ready batch from its line in a separate pull
request to `main`, also merged by the operator. A single task goes to `main`
before its epic only in the two cases in `worktrees.md`, "Where a branch
starts".

- Every reviewed task that is ready when the line lands goes on one candidate,
  one candidate for each line at a time (see `worktrees.md`, "Parallel work
  and integration"). What is ready later joins the next one. A pull request on
  its own is its own candidate.
- The candidate, the combined version itself, is checked before the line
  moves: `codeflow integrate` runs every target on it, and a pull request into
  the line runs the project's hosted pull-request checks on it (in the shipped
  CI the short tests, the secret scan, the security review and the policy
  checks). Each member's own tests and review do not replace that check.
  Before a landing on an integration line, targeted tests and `codeflow test
  --mode quick` with those candidate checks are enough; before a merge to
  `main`, the full test is always run (locally or by manual CI start) on
  exactly the version merged, and the long suites run at night
  (`workflow-discipline.md` "Tests and time"). The project's adopted gate
  policy sets the rest. Advance the line to the candidate's tree.
- A red candidate: a task leaves it, with those that depend on it, only when
  evidence shows that it caused the failure.
- A conflict resolved by hand in product code sends that task back to a review
  of its whole change.

`/cf-method`, "Managing a body of work", has the steps (standard and full
tiers).

**Commits made directly on an epic line** are refused at push, and on a
landing candidate before its gate by `codeflow ci --line-tip
integration/EPC-NNN-<slug>`, which judges the candidate from the line's fetched
tip.

- Not pushed yet: keep the commit on a task or planning branch, run `git reset
  --keep origin/integration/EPC-NNN-<slug>` on the line (before its first
  push: the default target), and open a pull request to the line.
- Already on the remote: the epic record takes an entry in `line_adoptions`
  with the full 40-hex `commit`, the `reason` and the `review`, a reference to
  where the commit was reviewed. CI refuses an entry in which one of the three
  is missing or empty. It lands by a reviewed planning pull request that names the epic, or
  is already on the target. CI prints each adoption.
- An adoption that has landed keeps the acceptance of tasks that landed before
  it, as long as the commit left their acceptance blocks unchanged. One that
  has not landed, or cannot be read, proves nothing.

## PR bodies

The body tells a reader without background what changes for whom, and shows
the evidence. Follow the template for the kind of change your pull request
makes; where `cf-ship` is installed it holds the format in full. `codeflow ci`
checks:

- **One `Task:` line.** With records in `project-management/`: `Task: TSK-NNN`,
  or `Task: EPC-NNN` for a breakdown and for the pull request to `main`; a
  planning amendment names every epic it changes, `Task: EPC-001, EPC-002`.
  Without records: the name of the harness's tracked unit. A second or different line is
  refused when `git.pr_one_task` is `block` (the default for new projects)
  and noted when `warn` (when omitted in an existing project); the checks go
  by the task the branch carries, else by the first one named
  (`git.pr_one_task`). With records, a pull request that
  names none, on a branch that names none, is refused.
- **`## Summary`:** one short paragraph (result, why it matters, where it
  stands), then a list or table, then at most one closing paragraph.
- **`## Changes`:** one bullet for each logical change.
- **`## Testing`** for code: the revision tested, the commands with their
  pasted results (targeted tests and the quick gate from the builder), new
  tests, and what was not tested. "Tests pass" is a claim, not evidence.
  A change to documents only names the checks that ran. Evidence counts only
  for the exact head it ran on; a full gate this pull request owes is cited by
  run id and revision, with its coverage. When a batch lands, the primary
  links the candidate-gate evidence its landing route requires, with run id,
  revision and coverage; a standalone pull request is its own candidate.
- **`## Reviews`** for code: one row for each current review with the reviewer,
  the scope (`whole unit at <commit>`) and the verdict, or "None: <reason>".
  On every pull request, code or not, include the standing reviews owed that
  `codeflow models resolve` identifies where model routing is installed, in
  the pull request and in the review verdict.
- **`## Release impact`** on a pull request into a protected branch or with a
  breaking commit. It agrees with the project's authoritative release input and
  is not a second calculator.

Code, tests, docs that became untrue and changed criteria travel in the same
pull request, with the reason for each criterion that was removed. Checks
follow effects. Match presentation to the shape of the data: tables for
matrices, fenced blocks for pasted output, one-line bullets for the rest, never
paragraph walls. Where the project keeps work records, the acceptance comes
last. The pull request stays a draft until its evidence is there.
