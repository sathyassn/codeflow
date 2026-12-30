# How work moves to main

<!-- Guide layer. Reader: an operator who runs agents and wants to know what
     they do alone and what they merge, and a contributor landing a change.
     Sources: cf-method/references/delivery-process.md (TSK-184, sections 1,
     4 and 5), ADR-0076, SPC-013, docs/capabilities/CAP-010-duo-model-orchestration.md.
     The method reference carries the narrative for agents; this page is the
     one home for human readers. Other guide pages point here. -->

## Concept

**Work reaches `main` through one process: plan once, one pull request per
task, one holistic review, landing in checked batches, and one pull request into
`main` that the operator merges.**

Every piece of work attaches to a task before substantive work starts, an
existing one or a new one.

- The smallest unit is a standalone task, whose record and code land in the
  same reviewed pull request.
- A body of work starts from a brief or a spec and is broken down once into an
  epic and its tasks, in one planning pull request reviewed once by the other
  model lineage.
- Each task then goes the same way: one pull request that carries the whole
  change, one review by the other lineage, and a landing in a small batch.
- When the epic is done, one pull request carries it into `main`, and only a
  person merges there.
- An upkeep epic stays open while the operator merges each ready batch
  from its line to `main` in a separate pull request.

This page is for the operator who runs agents and wants to know what to
approve and merge, and for a contributor landing a change. ADR-0076 retired
two things without lowering any quality floor:

- a plan for every task
- a full gate for each pull request in a batch

It also removed the cap on review rounds. Its note of 2026-12-23 sets one
review, one repair and one check of the repair for this stage.

Every pull request into `main`, a standalone one included, owes a full run
on its exact commit, green or with a written decision on each failed test in
the pull request's text; the only exception is a pull request that holds
records only. Where
durable tracking is inactive (the standard and minimal tiers), the same flow
runs with the harness's tracked unit in place of the task record.

## Architecture

**Four actors take a task through its stages, and the operator holds the
last boundary.**

From request to `main`, the work passes through the actors in this order:

```text
  operator   settles intent at the breakdown
      |
      v
  planning   one PR creates the epic and its tasks, reviewed once
      |
      v
  builder    one PR per task
      |
      v
  reviewer   one review of the whole change; a material finding is
      |      fixed in the same PR
      v
  primary    batch candidate, checked as the combined version
      |      green: the integration line moves
      |      red: diagnose first, drop a member only on evidence
      v
  primary    proves the delivery and opens its PR into main
      |
      v
  operator   reviews and merges it; agents never merge into main
```

The builder and reviewer steps repeat for each task, and the primary lands each batch.

- **The builder**, an agent seat, takes the task from start to pull request.
  - It starts the task with `codeflow work claim` and `codeflow work start`,
    from the branch that the worktree rules name
    (`.codeflow/rules/worktrees.md`, "Where a branch starts").
  - It builds with the tests in the same change.
  - Before review, it merges the latest head of the task's declared target
    into its branch and resolves conflicts on the task branch.
  - It opens one pull request that carries the whole task: code, tests, docs,
    the task record with its status and criteria, and the acceptance block.
  - It cites its targeted tests and the quick gate in the pull request.
- **The reviewer**, a seat of the other model lineage, reads the whole change
  once. The guide "When a check fails or an issue turns up"
  (`.codeflow/rules/workflow-discipline.md`) decides each finding. What is
  fixed now is fixed in the same pull request and confirmed by its finder.
  There is one review, one repair and one check of the repair. If the check
  still finds a material fault, the work is cut smaller, or it goes out with
  an owner and a follow-up task for the repair. Privacy, security and loss of data
  still hold the merge.
- **The primary** assembles reviewed heads into a small batch candidate in
  dependency order and inspects each landing merge.
  - It checks the candidate, the combined version itself: `codeflow integrate`
    runs every target on it, and a pull request into the line runs its hosted
    checks. The members' own checks do not replace that; targeted tests and
    `codeflow test --mode quick` with those candidate checks are enough before
    landing on an integration line, while every merge to `main` owes the full
    test on exactly the version merged (locally or by manual CI start, since
    shipped `codeflow-ci.yml` runs `essential` on pull requests) and the long
    suites run at night.
  - A clean merge does not reopen unit review; a
    hand-resolved product hunk returns its task to a whole-unit review at its
    new head.
  - Green moves the integration line. Red is diagnosed first, and a
    member leaves the batch only when evidence attributes the failure to it.
  - For the final delivery, the primary proves the epic on the
    integration line, closes it and raises the one pull request into `main`.
- **The operator** settles intent at the breakdown, decides any change of
  intent midway, and reviews and merges the delivery into `main`.
  Agents never merge there.

- A standalone pull request is its own candidate. It goes to `main`, where
  the operator merges it. Its required checks count only when they ran on the
  current tip of `main`; under ADR-0081 the `main` ruleset requires an
  up-to-date branch, so a pull request that is behind is updated first. A
  clean update leaves a completed task's acceptance block standing, also
  when the pull request reopened its task; a hand-resolved update
  invalidates it (SPC-013 R-60, R-119).
- A task can be blocked, completed, reopened and completed again, and its
  epic closed after it, with ordinary commands that `task status`, the task
  pull request's `codeflow ci` and the line's pull request into `main` all
  accept:

  ```text
  task branch    review -> task status blocked -> task status todo
                 -> task status complete            (task PR, lands)
  fix branch     task status todo --reason -> fix -> review
                 -> task status complete            (fix PR, lands)
                 [a clean merge of the line after the review is allowed]
  planning PR    epic status complete               (closeout, lands)
  line -> main   codeflow ci accepts the whole sequence
  ```

  The Blocker that `task status` writes and removes is not reviewed scope.
  A task already blocked on the target is unblocked the same way in its
  own pull request, and `codeflow ci` shows the Blocker the range removes.
  Each status step is judged on its own commit and each merge against
  every parent, so a sync of `main` that brings legal steps passes in one
  merge or several, and a terminal status left inside one range is
  refused (TSK-1036).
  Each reopen appends the block it supersedes to one chronological
  archive, so the record reads the same against the line and against
  `main`. Archived blocks stay byte for byte (only a validated redaction
  rewords one), and the blocks the range archives are every completion
  its history made, in order, none missing (each completion is an
  occurrence, so an identical block completed again after a reopen
  counts twice), each with real provenance (a
  reviewed commit and waiver commits it contains). An archived
  completion is not judged again: reopening is how a completion that
  failed its binding is repaired. A reopening pull
  request takes the same clean target merge after its review as any task
  pull request, and the same per-commit walk: a post-review edit to any
  other path, even one reverted later, needs a new review. A waiver names
  an amendment the reviewed commit contains, on the target as in the
  branch, so no merge after the review, whichever way its parents run,
  brings one in. A completion's span ends at the completion, and the epic's Closeout rides its own
  planning pull request, since a completion commit changes only its own
  record. A reopen of a landed completion keeps its criteria, so its
  waiver names a planning commit on the target; a reopen of a completion
  that never landed is still the task's own pull request and keeps the
  in-branch waiver route, as does a task pull request on a branch whose
  name carries no task id.
- A task never builds on a predecessor that has not landed. It waits until the
  predecessor's accepted change is on the branch the task must start from. The
  worktree rules, "Where a branch starts", name that branch, the other ways
  forward, and the two cases in which an epic's task goes straight to `main`.
- Landing has priority: a new build starts only while no landing can proceed.

Only the operator adds process. A rule that adds a pull request, an approval,
a review pass or a record to every task needs the operator's explicit
approval, with what it protects and what it costs. Agreement between model
seats is never enough.

## Technical

**A task moves through four states, and every stage has one check that a verb
or CI runs.**

| Stage | What must hold | Checked by |
|---|---|---|
| Start | The task record is in the epic's planning change or at the head of its own standalone branch. Wait for each predecessor's accepted change to reach the branch the task must start from. For compatibility, the CLI accepts an unlanded predecessor at its exact reviewed commit with `--on TSK-NNN@<sha>` or the head of a line that alone holds a completed predecessor. A repository's stricter start rule takes precedence. | `codeflow work claim`, `codeflow work start`. CI applies the same read-only check once per pull request. |
| Pull request | A `Task:` line names the task (`Task: TSK-NNN`), or the epic for the breakdown PR and the PR into `main` (`Task: EPC-NNN`); a planning amendment names every epic it changes (`Task: EPC-001, EPC-002`); a sync of `main` into an integration line names the line's epic (see [a sync of main into a line](#a-sync-of-main-into-a-line)). A line that names more than one task, or another than the branch, is refused when `git.pr_one_task` is `block` (default in new projects) and warns when omitted in an existing project (`warn`), judging by the branch's task or the first one named. With tracking on, a pull request that names neither a task nor an epic on a branch carrying none, or names a nonexistent task or epic, is refused | `codeflow ci` |
| Criteria | The task may change its own criteria, and CI prints the change for the reviewer. Other records' criteria stay frozen except for completed standalone wording corrections (ADR-0080) and record-only redactions (ADR-0084). Both preserve every criterion and tag; see [acceptance waivers and redactions](#acceptance-waivers-and-redactions) | `codeflow ci` |
| Evidence | The builder cites targeted tests and the quick gate (`codeflow test --mode quick`) with revision and command. The pull request stays a draft until its evidence exists | The reviewer |
| Review | Every criterion not marked deferred has evidence on the reviewed revision or its decision, the required checks are green and every finding has a disposition | The other-lineage reviewer |
| Landing | Each completion is bound to its reviewed commit. A merge from the first-parent line of the target tip the run is judged against (CI's base, never a local branch), whose recorded result equals the conflict-free automatic merge of its parents, keeps the binding, so the builder can take a moved target without a new review; any other later change unbinds it. Predecessors are complete at the merge base | `codeflow ci`, `codeflow task status complete` |
| Batch landing | The candidate, the combined version itself, is checked before the line moves: `codeflow integrate` runs every target on it, and a pull request into the line runs its hosted checks. The members' targeted tests, quick gates and reviews do not replace that check; targeted tests and `codeflow test --mode quick` with those candidate checks are enough for an integration line, while every merge to `main` owes the full test on the exact version merged. A red gate is diagnosed before any member is dropped | The primary |
| Epic close | Every task terminal, every criterion verified, every consumed spec implemented or still consumed. One local full gate runs every target (`codeflow test --all`) on the line tip before the epic's pull request into `main`, and its result goes in that pull request's body with the decision on each failed test. The run counts only for that exact tip; a changed tip needs a new run. It is the full run every pull request into `main` owes. The nightly full run and the test a release owes are separate ([releasing](releasing.md)), and a pull request that holds records only runs the short checks | `codeflow epic status`, `codeflow ci` |
| Release impact | Required only on a pull request into a protected branch or one that carries a breaking commit; elsewhere optional and checked when present | `codeflow ci` |

Nothing polls by default: the builder's pull request carries its cited
evidence, and the primary reads hosted results once at batch assembly. The
full gate's run id and revision and the review verdict live on the pull
request, so the evidence survives worktree and build cleanup.

### Landing a task on its epic line without a pull request

A reviewed task lands on its epic's integration line with no pull request:
`codeflow integrate --merge` makes the landing merge locally, and one plain
push moves the line. Only the epic's pull request into `main` is a pull
request.

1. **Create the epic and its line.** For a new epic, create the record and
   its line in one step, on the planning branch:

   ```text
   codeflow epic new "<title>" --integration
   ```

   This allocates `EPC-NNN`, writes its record in the working tree, cuts
   `integration/EPC-NNN-<slug>` from `main` (or `master`) and pushes it when
   `origin` exists. Never run it for an existing epic: it would allocate a
   second one. For an existing epic, create the line from the
   fetched `main` and push it:

   ```text
   git branch integration/EPC-NNN-<slug> origin/main
   git push -u origin integration/EPC-NNN-<slug>
   ```

2. **Land the planning records before any task targets the line.** The
   planning pull request files the epic record and its task records, each
   with `epic_id: EPC-NNN`, and reaches `main` before any task is claimed,
   started or landed on the line. Until then `work claim`, `work start` and
   the line checks refuse the line. A task that lands on the line has
   `integration_target: integration/EPC-NNN-<slug>`. The worktree rules,
   "Where a branch starts", name two exceptions that target `main`.

   The binding is read from trusted records, never from the task branch
   alone. The records at the protected branch's tip, or at the pushed
   line's tip `origin/integration/EPC-NNN-<slug>`, must show both:
   - the epic record `EPC-NNN`, not `cancelled` or `archived`;
   - at least one task that targets this exact line: a task of `EPC-NNN`,
     or of another epic whose record declares this line as its
     `parent_line`.

   Both anchors are read where they exist; a refusal at either wins.
   A line that exists only locally never counts. The task record on the
   task's branch must name the line's epic or an epic that declares the
   line, or be standalone with a reason and this exact target. A refusal
   names what is missing, such as "names EPC-NNN, which has no epic record
   on the protected branch" or "is not the target of any task of EPC-NNN".

3. **Land each reviewed task by merge, then push the line once.** From a
   linked worktree (a root checkout is refused), with the task's reviewed
   and completed head on its branch:

   ```text
   codeflow integrate task/TSK-NNN-<slug> --into integration/EPC-NNN-<slug> --merge
   git push origin integration/EPC-NNN-<slug>
   ```

   `--merge` makes a no-fast-forward merge commit, first parent the old
   line tip and second parent the unchanged task head, gates that result
   and advances the local line only when the gate passes. The push that
   follows is an ordinary fast-forward, judged by the pre-push hook under
   `work.epic_line`.

   Never use the default mode: it rebases the task onto the line, so each
   task commit lands as a single-parent commit on the line's first-parent
   chain, which the line check refuses unless a landed `line_adoptions`
   entry names it. Rebasing also changes the reviewed commits and breaks
   the acceptance binding.

When every task has landed, send the final pull request to `main` as
[epic close](#technical) describes. An open upkeep epic sends each ready
batch from its line to `main` in a separate pull request. These checks live
in `crates/codeflow-core/src/workgraph/work_start.rs` (the line
binding) and `crates/codeflow-core/src/workgraph/line_adoption.rs` (the
direct-commit check).

### Completed work imported from another line

An ordinary merge can bring completed work from `main` or a verified epic
line. CI and pre-push bind an unchanged imported completion at its home,
so later receiving-line commits need no reopening of that source task.
A task branch can carry the same imports while delivering its own work.
A receiver's first push still proves its own task landings. What proves an
import, what still needs its own judgment, and how to clear a
`work.import_authority` refusal are in [completed work imported from
another line](policy-reference.md#completed-work-imported-from-another-line).

### A sync of main into a line

A line takes `main`'s landed work through a pull request into the line from
a branch that carries no task, such as `chore/sync-main-into-epc-022`, with
`Task: EPC-NNN` naming the line's epic. No task is filed for it. `codeflow
ci` admits it as a sync when its history proves one:

- the head contains the line's current tip, the base the run judges;
- every commit the head brings beyond the line and `main` is a merge with
  exactly two parents;
- each merge's second parent is on `main`'s commit that the run trusts: the
  commit `--policy-from` names, which the hosted policy check sets to the
  default branch's own commit, never a ref name;
- each merge's tree is the conflict-free automatic merge of its parents.

The net diff may then carry what `main` holds, release notes in
`changelog.d/` included. Every other check still judges the range: frozen
criteria and the record checks.

Each task or epic record has one home, where it changes:

- a task's home is the target it declares in `integration_target`;
- an epic's home is its own line, or the line its `parent_line` names.

A sync takes `main`'s version only of records whose home is not the line,
and never changes one whose home is the line: the epic's record, or that of
an epic that lands on the line or a task that targets the line. A task with
no declared target is judged by its epic, and stays frozen when the line
does not hold that epic's record. Removing or moving such a record is a
change too.
Since each record changes only at its home, this refusal means that rule
was broken. A records-only sync that already passes as a planning
amendment keeps that class.

Exception (operator ruling, 2026-11-20, for the `main_landing` field only):
the field is set and changed only on `main`, by a records pull request to
`main`; each line takes it through its next sync of `main`. A line-side edit
of it has no effect, and the marker gates refuse one. Reason: the gate on a
line's pull request to `main` reads `main`'s tip, where a marker only the
line holds is missing and a line change could drop it; the requester cannot
change the base branch's marker.

When `main` moved a task's home, the sync keeps that home only if every
move was a reviewed planning merge of records on `main`, and the line
already names the new home or kept its copy of a `todo` or `blocked` task
unchanged. See [home moves a sync of main
accepts](policy-reference.md#home-moves-a-sync-of-main-accepts).

Refused, naming the cause:

| What the range holds | Why |
|---|---|
| A merge of a commit that is not on `main`'s trusted commit, such as a local branch or a ref named like `origin/main` | The second parent is not reviewed default-branch history |
| A merge of `main` into an older line commit, or a sync left behind after the line moved | The head does not contain the line's tip, so it would drop the line's newer work; redo the sync from the line's current tip |
| A merge of the line into the sync branch, after the line moved | Its second parent is the line's, not `main`'s; redo the sync from the line's new tip |
| A run with no `--policy-from` | No default-branch commit to trust |
| A change to a record whose home is the line | It changes only on the line, through a planning amendment that names the epic |
| A task whose home `main` moved by a direct commit, a merge carrying more than records, or in a state the move does not permit | The line did not agree to that home; the import check names each such record |
| A commit that is not a merge, before or after the merge or as the whole range | The commit is work of its own; it lands through its task |
| A merge with a resolved conflict or a change of its own | Its tree differs from the clean merge of its parents; land it through a task, as below |
| A branch named like a sync whose history is not one | A name proves nothing |

When `main` conflicts with the line, an epic task [brings it
in](policy-reference.md#main-conflicts-with-a-line).

### Acceptance waivers and redactions

A completed task can have personal or customer names removed from its
criteria wording and acceptance evidence without losing its results.
`codeflow task redact TSK-NNN --replacement <file> --review <reference>`
reads an edited copy outside the repository and writes the record with its
original SHA-256 digest, source commit and separate redaction review.

- The pull request changes only that task record, on a `plan/` branch from
  its integration target, and names the task on its `Task:` line.
- Status, criterion identifiers and tags, every result, `reviewed`, original
  review provenance and verdict remain unchanged. Superseded blocks can be
  redacted too, and unrelated commits already on the line do not prevent it.
- A reviewer confirms unchanged meaning. The original text stays in Git
  history, removed from the current record only.

A waiver is different: `AC-N: waived | <full amendment commit SHA>` under
`acceptance.criteria` records a changed criterion result. The amendment
changes only that criterion and planning records, and the completion
contains it. A
planning record is a file under `project-management/` or `docs/plan/` that
is not hidden, not a harness instruction file and not an adopter-facing path
under the target's policy. The waiver accepts the commit for this criterion
only: its other changes stay under their own rules, so a task pull request
still changes no other task's criteria. A criterion the amendment removes
leaves the record, so the completion needs no row or waiver for it.
A task may name an amendment on its target. Before its first landing, its
own amendment, under the same test, may also be after the range's
merge-base and strictly before `reviewed` in ancestry, never equal to either
endpoint. In `codeflow task status`, a task whose declared integration line
is not recorded at the default target's tip has no own range unless `--base`
and `--into` pin that line. A range that reopens a completion that never landed keeps that
own-range allowance, whatever caused the reopen; one that reopens a
landed completion does not. A waiver refused as not on the target says what
that requires (a receiving line the run pins holds the commit: the pull
request's base in `codeflow ci`, `--base` in `task status`) and names the
route: amend the criterion through a planning pull request into the target,
merge the target into the branch before the review, and name that planning
commit.

The installed `cf-method/references/project-organization.md` section
"Acceptance waivers and redactions" owns the field definitions and workflow.

### When something changes midway

| Situation | What happens |
|---|---|
| It changes intent, behaviour, an interface or a safety boundary | Both seats weigh it and the operator decides the intent; the change rides in one epic amendment on a `plan/` branch |
| It is inside the open task's outcome | Handled in the same open pull request: a finding is fixed and its finder confirms; a sharper criterion is printed by CI and approved by the reviewer |
| It affects a task already landed | That task is reopened and fixed in one pull request, unless it qualifies for a wording correction or record-only redaction |
| It is a new or split outcome | One batched epic amendment with one other-lineage reviewer; nothing plans again per task |
| A predecessor changes after the task started from its landed work | Once that change has landed, merge the target's latest head into the task branch and recheck what it touches |
| A reviewer seat is unavailable | Bounded recovery first; then another model family's seat takes the review; only when none is available, recorded as reduced assurance naming the missing review, never faked or silently waived |

### Related guides

| Topic | Guide |
|---|---|
| Installing CodeFlow, the hooks that check each commit and push, and the daily loop | [adoption](adoption.md) |
| The record rules in full: readiness, pull request classes, completion binding, release branches | [duo model orchestration](capabilities/CAP-010-duo-model-orchestration.md) |
| What each of the four enforcement planes catches | [enforcement planes](architecture/enforcement-planes.md) |
| An umbrella repository that holds several projects | [workspace mode](workspace-mode.md) |
| The narrative agents follow, with the same figures in fenced form | `cf-method/references/delivery-process.md` in the installed skills |
