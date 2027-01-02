# Worktrees and branches

The detail behind starting, landing and cleaning up work. Managed by
`codeflow update`.

Two sessions in one folder overwrite each other, and work that starts from an
old or unfinished state has to be done twice. This page prevents both.

## Where work happens

Each session works in its own linked worktree on its own branch: under
`.worktrees/<slug>` (gitignored) or in the folder the harness manages for its
worktrees, never in a sibling folder.

The root checkout stays on its root branch and takes no task work. That is the
default branch, unless `git.root_branch` in `.codeflow/policy.json` names
another. Change it only for an umbrella repository (workspace mode), whose
root is a working checkout: by convention `{{WORKSPACE_ROOT_BRANCH}}`, set up
with `codeflow init --workspace`.

In an umbrella:

- **Its own files:** a small edit is a commit on `{{WORKSPACE_ROOT_BRANCH}}`
  at the root checkout. Larger or parallel work uses a short-lived branch in
  the umbrella's own `.worktrees/<slug>`, cut from the root branch and merged
  back with `codeflow integrate`.
- **Its `main`:** without a remote, the operator moves it forward at a
  milestone with `codeflow integrate {{WORKSPACE_ROOT_BRANCH}} --into main`;
  agents never do. With a remote, the root branch is pushed and a change into
  `main` is a pull request that a person merges.
- **A nested repository** has its own flow: a worktree under its own
  `.worktrees/<slug>` and a pull request there. The umbrella never commits
  nested files, which it ignores, and agents never merge into any
  repository's `main`.

git-guard refuses an agent's commit at the root checkout on any other branch
(`git.root_checkout_commits`). The git hooks refuse it too when a harness
marks the session, and only warn a human at their own terminal. `codeflow
doctor` reports the root branch, a root checkout off its
branch or with task edits, and a worktree outside `git.worktree_locations`.

## Where a branch starts

All work starts from the latest `main`. Only an epic has an integration line:
its tasks start from the latest head of that line and go back to it. Nothing
starts from another task's branch, an old line or a local copy.

- **Latest** is the head just fetched, such as `origin/main` or
  `origin/<line>`. Only a repository without a remote uses its own branch.
- **`main`** is the default branch, or the branch `git.root_branch` names.
- **The task before yours has not landed:** wait until it is on `main` and
  start there (an epic's line merges `main` first); or, inside one epic, start
  from the line once it has landed there; or, when neither can land alone,
  make the two one task.
- **Conflicts** are resolved on the task branch. Before review, merge the
  latest head of the task's target into it, so that the review covers what
  will land. If the target moves later and conflicts, do it again, review
  included. Never resolve one in the landing merge: `codeflow integrate` stops
  there and `codeflow ci` refuses it. When `main` conflicts with an epic's
  line, a task of that epic merges the latest `main` into its branch and
  resolves it the same way.
- **A task of an epic goes straight to `main`** only when later checks of the
  line need it there first, or when it repairs a failing `main`:
  1. Its planning record on `main` says `integration_target: main`. If it
     names the line, a pull request from a `plan/` branch into `main` changes
     that field first. The line can take this over only while the task is
     `todo` or `blocked` without an acceptance block, before and after, and
     the line has not changed its copy of the record since the commit the
     check compares with. That is the merge base, or a later merge on the line
     with planning records only that took over a version `main` held since.
     Otherwise `codeflow ci` refuses the merge of `main` into the line.
  2. `codeflow work claim <id>` from a checkout of the latest `main`, then
     `codeflow work start <id>` in the task's worktree.
  3. Its pull request goes into `main`, and the line merges `main` right
     after.

`codeflow work claim --on` (start from a reviewed head that has not landed)
and a start from another line's head still work. Use neither: the release
planned for 8 January 2027 warns about both, and the next one refuses them.

## Work-start check

Before a task's first branch, worktree, commit, merge, rebase, push or delete,
check three things in this order. Wrong-branch is the failure to prevent; it
outranks stale-branch.

1. **Identity:** where am I? Read `git worktree list` and `git branch
   --show-current`, never memory or the prompt.
2. **Intent-match:** is this the worktree and branch of this task? If not,
   stop and say so; do not adapt to where you happen to be. A similar name is
   no match. When the task asks for a worktree that does not exist yet, do step
   3 first: only after it may the root checkout create exactly that named branch
   and worktree, and nothing else. Then check all three again inside it. That a
   worktree is missing is no permission by itself.
3. **Currency:** does it stand on the head that "Where a branch starts" asks
   for? `codeflow work claim <id>` fetches, picks the base and prints branch
   and commit. Before you edit, check them against the freshly fetched head;
   if they differ, stop and do not build on that base.
   `codeflow work start <id>` refuses a branch without that base, and refuses
   when the fetch fails. A source that moves on after the claim changes
   nothing. The claim is kept in Git; without one, `start` asks for the base
   chosen from what was just fetched. Before review, the target is merged in,
   and `codeflow ci` warns until it is.

Claims count local branches, those on `origin` and those on the target's
remote. Other remote branches are reported as information and do not make a
task active or conflicting. A project that carries work on another remote names
it in `git.claim_remotes`, for example `["mirror"]`; the default is empty.
`work next` reads last-fetched refs; `work claim` also lists the claim remotes
live so a narrow fetch cannot hide work.

## Cleanup

This is the one place for the cleanup rules. Whoever landed the work cleans up
in the same step: the primary after a landing on a line, the session that
confirms it after a person merged into `main`. It is part of the landing, never
deferred to a later sweep. Run `codeflow status` at the
start of a session and after every landing: it lists the worktrees and loose
branches, also those that everybody has forgotten. When a
`CODEFLOW_STATUS.txt` is supplied, read it before removing anything and check
it against Git, because it may be old. What the list calls removable is evidence from Git, not
permission: be sure that the owner has finished.

**Proof first.** Lost work cannot be brought back.

- **Merged:** the branch is an ancestor of the target, or for a squash merge
  the pull request says `MERGED` with exactly this head SHA, or `git cherry`
  against the updated target shows no `+`. Ancestry never proves a squash
  merge. Age, a similar name or `git worktree prune` prove nothing.
- **Clean:** no changed or untracked file. Save such files first; never
  force-remove a dirty worktree.
- **Cited evidence resolved before removal:** Before a worktree or its
  `target/` is removed, every run artifact and review reference the PR cites
  must already resolve in its durable home: the CodeFlow home
  (`~/.codeflow/gate-runs/<repo>/<run-id>/`) for a gate run, the PR itself for
  the review verdict. Cleanup checks that the citations resolve before it
  removes anything.

Retain active, dirty and unproven work with an owner, reason and recheck event.
Unproven work is retained, never guessed safe.

**Then remove** what the task made:

- the worktree: `git worktree remove`, never `--force`;
- the local branch: `git branch -d`; `-D` only after the squash proof;
- the pushed branch: `git push origin --delete <branch>` from the repository
  root, only when the pull request is `MERGED` and `git ls-remote origin
  refs/heads/<branch>` shows its recorded head SHA. Never
  `gh pr merge --delete-branch`;
- build output: the worktree's `target/`, any build folder made for the task
  outside it, builds made to review it, and the task's scratch folder.

A folder that another task uses stays, and so does a remote branch whose tip
moved after the recorded head. Cargo output belongs in `<worktree>/target`, one
for each worktree, never shared and never one for each run. Scratch evidence
lives in one directory per task and leaves with it.

**In a sandbox:** Claude Code's sandbox forbids writes to parts of `.claude/`
and `.git/`. A removal inside it deletes half the worktree and stops with
`Operation not permitted`. Only where the effective sandbox denies the writes
the removal needs: make the proof first (merge, clean worktree, inactive
owner), then run the removal once through the harness's approved way outside
the sandbox (in Claude Code the unsandboxed retry with its normal permission
check), with no first try inside. Otherwise remove inside the sandbox.
If that way is closed or refused, keep the worktree and give the operator the
proof and the exact command, also when a removal has already stopped halfway.
Never use `--force`, and never change sandbox or permission settings for it.

## Parallel work and integration

Work side by side where that gets the result sooner, with the dependency
graph, the owners of files and the landing order settled first. Use the
orchestrator's canonical node and edge notation for multi-task work (standard
and full tiers). One owner, branch and worktree for each task. Two sessions
never write to one worktree, or at the same time to a shared interface, schema,
migration or other merge hotspot. The host sets a bounded concurrency cap from available CPU,
memory, disk and tool limits, monitors pressure, and reduces fan-out before
swapping, duplicate heavyweight builds or context sprawl degrade quality.
Dependent work stays sequential.

A new version of the plan is needed only when the outcome, an interface
between tasks, the dependency graph or a safety limit changes. The planning
and the challenging seat both approve it before work that depends on it goes
on. A new assignee, a follow-up or another task's criteria go together in one
amendment to the epic, read by one reviewer of another family; ordinary in-node
detail needs neither. Swapping two independent tasks needs no approval.

An epic lands in batches on `integration/<epic>`:

1. Every reviewed and ready pull request goes on one candidate from the line's
   tip, in order of dependency. What is ready later joins the next one; nobody
   waits for another pull request's hosted run. One candidate for each line at
   a time; different lines land side by side.
2. A head that conflicts goes back to its task. The primary looks at each
   merge. A clean one keeps its review; a hand-resolved product hunk returns
   its task to a whole-unit review at its new head (`cf-method` "Land in
   batches" where installed).
3. The candidate, the combined version itself, is checked before the line
   moves: `codeflow integrate` runs every target on it, and a pull request into
   the line runs the project's hosted pull-request checks on it (in the shipped
   CI the short tests, the secret scan, the security review and the policy
   checks). Each member's own tests and review do not replace that check.
   Before a landing on an integration line, targeted tests and `codeflow test
   --mode quick` with those candidate checks are enough; before a merge to
   `main`, the full test is always run (locally or by manual CI start) on
   exactly the version merged, and the long suites run at night
   (`workflow-discipline.md` "Tests and time"). If a check is red: "When a
   check fails or an issue turns up" in `workflow-discipline.md`.
4. When it is green, the line moves to a tree equal to the candidate.

Generated files are generated again, never merged by hand. Rebase only task
branches, never a shared line. `codeflow integrate` serves where there is no
pull request.
