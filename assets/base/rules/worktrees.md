# Worktrees and branches

The full text behind the start, landing and cleanup rows of the map in
`AGENTS.md`. Managed by `codeflow update`.

## Where work happens

Develop in a worktree per session: a linked worktree on a feature branch,
under `.worktrees/<slug>` (gitignored) or in the folder a harness manages
for its own worktrees. Never use a sibling folder.

The root checkout, the repository's main working tree, stays on its root
branch and takes no task work. The root branch is the repository's default
branch unless `git.root_branch` in `.codeflow/policy.json` names another.
Change it only for an umbrella repository whose root is a working checkout
(workspace mode): its convention is `{{WORKSPACE_ROOT_BRANCH}}`, and
`codeflow init --workspace` sets it up.

In an umbrella, a change lands this way:

- The umbrella's own files: a small edit is a commit on
  `{{WORKSPACE_ROOT_BRANCH}}` at the root checkout. Larger or parallel
  work uses a short-lived branch in the umbrella's own
  `.worktrees/<slug>`, cut from the root branch and merged back with
  `codeflow integrate`.
- With no remote, the root branch is the landing line and `main` is a
  protected checkpoint: at a milestone the operator moves it forward with
  `codeflow integrate {{WORKSPACE_ROOT_BRANCH}} --into main`; agents
  never do. With a remote the same holds, the root branch is pushed, and a
  change into `main` is a pull request a human merges.
- A nested repository: every change goes through that repository's own
  flow, a worktree under its own `.worktrees/<slug>` and a pull request
  into its integration branch or its `main`. The umbrella never commits
  nested files, which it ignores, and agents never merge into any
  repository's `main`.

git-guard refuses an agent's commit at the root checkout on any other branch
(`git.root_checkout_commits`). The git hooks refuse it too when a harness
marks the session, and only warn a human at their own terminal. `codeflow
doctor` reports the root branch, a root checkout off it or holding task
edits, and a linked worktree outside `git.worktree_locations`.

## Where a branch starts

All work starts from the latest `main`. Only an epic has an integration line.
Its tasks start from the latest head of that line and go back to it. Nothing
starts from another task's branch, from an old line or from a local copy.

- **Latest** means the head just fetched from the remote, such as
  `origin/main` or `origin/<line>`. Only a repository with no remote uses its
  own branch.
- **`main`** here is the repository's default branch. Where `git.root_branch`
  in `.codeflow/policy.json` names another branch, as in an umbrella, the
  repository's own work starts from the latest head of that branch until the
  repository moves its work to `main`.
- **A task of an epic goes straight to `main`** in two cases only: later
  checks of the epic's line need it on `main` first, or it repairs a failing
  `main`. It goes in this order:
  1. Its planning record on `main` says `integration_target: main`. When the
     record names the epic's line, a planning pull request from a `plan/`
     branch into `main` changes that field first. The line's copy then still
     names the old target, and the line can take the change only when both
     hold: the task is `todo` or `blocked` with no acceptance block, before
     and after the change; and the line has not changed its copy of the
     record since the commit the check compares with. That is normally the
     merge base, the last commit the line and `main` have in common. If a
     later planning merge on the line, with planning records only, took over
     a version of the record that `main` held since then, it is that merge.
     Otherwise `codeflow ci` refuses the merge of `main` into the line.
  2. From a checkout of the latest `main`, run `codeflow work claim <id>`,
     which reads the target from the record in that checkout. Then run
     `codeflow work start <id>` in the task's worktree.
  3. Its pull request goes into `main`. Right after it lands, the epic's line
     merges `main`.
- **A task whose predecessor has not landed** has three ways forward:
  - It waits until the predecessor is on `main`, then starts from there. An
    epic's line first merges `main`, and its task starts from the line's new
    head.
  - Both tasks belong to one epic: the predecessor lands on the epic's line,
    then the task starts from the line's new head.
  - The two are one task, when neither can land without the other.
- **Conflicts:** Before review, merge the latest head of the task's declared
  target into its branch and resolve conflicts on the task branch. The review
  covers the whole task at the result. When the target moves later and
  conflicts, do the same again, review included. Never resolve in
  the landing merge itself: `codeflow integrate` stops at a conflict, and
  `codeflow ci` refuses a landing merge that resolved one. When `main`
  conflicts with an epic's line, a task of that epic merges the latest `main`
  into its branch and resolves it the same way.

`codeflow work claim` still allows two old ways of starting: from a
predecessor's reviewed head that has not landed, named with `--on`, and from
another line's head, when a completed predecessor is only there. Use neither.
The CodeFlow release planned for 8 January 2027 warns about both, and the
release after it refuses both.

## Work-start check

Before a task's first branch, worktree, commit, merge, rebase, push, or
delete mutation, make three ordered work-start assertions:

1. **IDENTITY:** establish where you actually are: the worktree path and
   checked-out branch, read from `git worktree list` and
   `git branch --show-current`, never from memory or the prompt.
2. **INTENT-MATCH:** confirm this is the worktree and branch *this task* was
   assigned. On a mismatch, stop and surface it; never silently adapt to
   where you happen to be, and never accept name resemblance as a match.
   Wrong-branch is the failure to prevent; it outranks stale-branch. If the
   assignment explicitly calls for creating a worktree that does not exist
   yet, the protected root may only create that exact named branch and
   worktree after the currency check; do no task edits there, then rerun all
   three assertions inside the new worktree. Absence alone never authorizes
   repair.
3. **CURRENCY:** `codeflow work claim <id>` fetches and selects the live
   base, and reports its branch and commit. Before you edit, check them
   against the freshly fetched head that "Where a branch starts" asks for. If
   they differ, stop: do not build on that base. The claim records its base
   and source in Git. `work start`
   fetches and refuses a HEAD missing that base; a source advancing after the
   claim does not revoke it. Without claim metadata, start requires the base
   selected from the current fetched refs. A failed fetch refuses admission.
   Before review, merge the target's current tip into the task branch;
   `codeflow ci` warns until it is contained.

Work claims count local branches, branches on `origin` when configured, and
branches on the target's fetch remote. Other remote branches are reported as
information and do not make a task active or conflicting. A project that uses
another remote to carry work can name it in `git.claim_remotes`, for example
`["mirror"]`. The default is empty. `work next` reads last-fetched refs;
`work claim` also lists the claim remotes live so a narrow fetch cannot hide work.

## Cleanup

This section is the one home of the cleanup rules; the skills point here.

At orientation and after a landing, use `codeflow status` to inventory
linked worktrees and unattached local branches. Before any removal, read
`CODEFLOW_STATUS.txt` when supplied, then verify its paths and merge evidence
against current Git state. A saved inventory may be stale. Treat the
removable/dirty/unproven classification from `codeflow status` as local Git evidence, not ownership
authorization: confirm the owner is inactive before promptly closing a
proven-landed resource. Retain active, dirty, and unproven work with an
owner, reason, and recheck event; never use age, name resemblance, or
`git worktree prune` as merge proof.

Cleanup runs after every landing, onto an integration branch or `main`, in
the same step as the landing, by whoever landed it: the primary after it
lands a batch or a PR on the integration line, and the session that
confirms the landed state after a human merge into `main`. It is part of
the landing, never deferred to a later sweep.

A landed task ends with cleanup that proves the merge and inspects worktree
state first. Ancestry never proves a squash merge: require PR state `MERGED`
and match the branch tip to its recorded head SHA, or show that `git cherry`
against the updated target has no unapplied `+` entry, before any branch
force-delete; ancestry proves only a normal merge. Never force-remove a
dirty worktree; preserve or harvest dirty or untracked work first. Unproven
work is retained, never guessed safe.

With that proof, cleanup removes each of these that the task made:

- the clean task worktree, with `git worktree remove` and never `--force`;
- the local branch, with `git branch -d`, or `-D` only after the squash
  proof;
- the pushed branch, with `git push origin --delete <branch>` from the
  repo root, only when the PR state is `MERGED` and the remote tip
  (`git ls-remote origin refs/heads/<branch>`) equals the PR's recorded
  head SHA. The merge command never deletes it: never
  `gh pr merge --delete-branch`;
- the task's build output: the worktree's `target/`, a `CARGO_TARGET_DIR`
  or other build folder made for the task outside the worktree, and the
  builds made to review it.

Some harness sandboxes deny writes that `git worktree remove` needs:
Claude Code's denies writes to its protected paths, which include parts of
`.claude/` and `.git/`. Inside such a sandbox the removal deletes part of the
worktree, then stops with `Operation not permitted` and leaves it
half-removed. Where the effective sandbox denies those writes, make the proof
first (merge, clean worktree, inactive owner), then run the removal once
through the harness's sanctioned unsandboxed path, such as Claude Code's
unsandboxed retry under its normal permission check. Do not make a first
attempt inside the sandbox. If that path is disabled, refused or unavailable,
keep the worktree and hand the proven removal to the operator with the proof
and the exact command. Report a removal that already stopped partway the same
way. Never use `--force`, and never change sandbox or permission settings to
get past the denial.

A folder another active task still uses stays, and so does a remote branch
whose tip moved after the recorded head.

- The cargo target directory of a worktree is `<worktree>/target`, reused
  across that worktree's runs and deleted with it; never one per run and
  never one shared between worktrees. Scratch evidence lives in one
  directory per task and leaves with it.
- Before a worktree or its `target/` is removed, every run artifact and
  review reference the PR cites must already resolve in its durable home:
  the CodeFlow home (`~/.codeflow/gate-runs/<repo>/<run-id>/`) for a gate
  run, the PR itself for the review verdict. Cleanup checks that the
  citations resolve before it removes anything.

## Parallel work and integration

Parallelize independent work when it shortens the critical path, but make
the settled task graph, file ownership, and integration order explicit
first. Use the orchestrator's canonical node and edge notation for
multi-task work (standard and full tiers); a change of outcome, cross-task
interface, dependency graph or safety boundary creates a new plan version
that the planning and challenging seats approve (CodeFlow ADR-0076); a reassignment, a follow-up
or another task's criteria change rides in the batched epic amendment with
one other-lineage reviewer; ordinary in-node detail needs neither. Each
parallel task gets one owner, branch, and worktree; never let two sessions write the same
worktree or concurrently edit a shared contract, schema, migration, or other
merge hotspot. The host sets a bounded
concurrency cap from available CPU, memory, disk, and tool limits, monitors
pressure, and reduces fan-out before swapping, duplicate heavyweight builds,
or context sprawl degrade quality. Dependent work stays sequential.

For a multi-task body, integrate through `integration/<epic>` in batches.
When a line lands, every PR reviewed and ready at that moment goes on one
candidate, and a PR that becomes ready later joins the next candidate; no
PR waits for another PR's landing or hosted run. Only correctness
serializes: one landing candidate at a time on a line tip, while different
lines land in parallel. Before review, merge the latest head of the task's
declared target into its branch and resolve conflicts on the task branch
("Where a branch starts"). The primary assembles reviewed task
heads on a candidate from the line tip in dependency order, returns a head
that conflicts to its task, and inspects each landing merge: a clean merge
does not reopen unit
review; a hand-resolved product hunk returns its task to a whole-unit
review at its new head (cf-method "Land in batches" where installed). The candidate, the combined version itself, is checked before the line
moves: `codeflow integrate` runs every target on it, and a pull request
into the line runs the project's hosted pull-request checks on it (in the
shipped CI the short tests, the secret scan, the security review and the
policy checks). Each member's own tests and review do not replace that check.
Before a landing on an integration line, targeted tests and
`codeflow test --mode quick` with those candidate checks are enough; before a
merge to `main`, the full test is always run (locally or by manual CI start)
on exactly the version merged, and the long suites run at night
(`workflow-discipline.md` "Tests and time").
Decide a red check by "When a check fails or an issue turns up"
(`workflow-discipline.md`). The line then moves to a tree equal to the
candidate. Generated files are regenerated, never hand-merged. Rebase task branches,
never a shared integration branch; use `codeflow integrate` where no PR
path exists.
