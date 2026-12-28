---
id: TSK-XXXX
epic_id: null              # EPC-NNN, or null for a justified standalone task
standalone_reason: "first in line for the next version; the owner assigns its number and epic" # required exactly when epic_id is null
title: "A task's record follows its work, written by CodeFlow"
status: todo             # todo | blocked | complete | cancelled; change it with `codeflow task status`
work_type: feat          # feat | fix | docs | refactor | test | chore | ci | hotfix | plan | spike | experiment
specs: []                # task-specific SPC-### inputs; epic specs are inherited
depends_on: []           # every direct structural predecessor; [] only for a true root
integration_target: "main" # main/master or integration/EPC-NNN-<slug>
external_refs: []        # opaque links/ids only; never mirror external status
created: 2026-12-27
---

# TSK-XXXX: A task's record follows its work, written by CodeFlow

The number is a placeholder. The owner gives the real number; the file name
and every `TSK-XXXX` in this record change with it.

## Description

On 27 December 2026 CodeFlow's own `main` held 60 tasks whose work was merged
while their records still said `todo`. CodeFlow 4.3.0 can see such a record
(`work next` shows it as "merged but not closed", TSK-1038), but nothing
writes it. This task makes CodeFlow close a task by itself when its record
says it is finished and its reviewed work is on the default branch, open a
complete task again when its record says work goes on, and close an epic
whose tasks are closed. Every other task with work that names it gets one
line: close it or write what is open. Nothing is ever refused for a wrong
state (owner's order of 28 December 2026: checks that only cost time go).

History of the approach: the first version refused merges; the owner
turned it round on 28 December 2026. The outside read of the second version
found six ways it could close a task wrongly, lose a text or carry a
secret; the coordinator decided on 28 December 2026 that CodeFlow closes a
task by itself only when its record says it is finished. The landing hooks
now only name records.

## Outcome

After this merges, the owner and Agent Fleet can trust that a finished task
whose reviewed work is on `main` is closed there without anyone closing it
by hand, and can see every other record that is not right with one command.

## Deliverables

- The reading, the decision and the writer: `crates/codeflow-core/src/workgraph/record_match.rs`
- Its tests: `crates/codeflow-core/src/workgraph/record_match_tests.rs`
- The compare directly before the rename: `crates/codeflow-core/src/contained.rs` (`write_checked`) and `crates/codeflow-core/src/workgraph/status_verb.rs` (`replace_if_unchanged`)
- A landing mark is never proof: `crates/codeflow-core/src/workgraph/lifecycle_tests.rs`
- The landing lines in `pre-merge-commit` and `pre-commit`: `crates/codeflow-cli/src/cmd/git_hook.rs`
- `codeflow work settle`, the `validate` note and the hook lines: `crates/codeflow-cli/src/cmd/work_settle.rs`
- The changelog line: `CHANGELOG.md`
- The written rule and its limits: `docs/capabilities.md`, `docs/cli.md`

## Estimate

- About 7 hours of agent work for the first version, about 4 for the turn,
  about 2.5 for the six repairs after the outside read, and about 1 for
  the last round.

## The rule

On the default branch, found the way `codeflow work` finds it
(`origin/main`, `origin/master`, `main`, `master`), `codeflow work settle
--write`:

1. closes an open task when its record says it is finished: one active
   acceptance block that is complete against its criteria, and no open
   line; the reviewed commit the block names exists and is an ancestor of
   the branch tip; the commit is the task's own work: it changes a file
   outside `project-management/`, and a commit message names the task as
   the work it lands (the landing commit, which is the squash text of a
   squash merge, or a commit of the task's branch) or it changes a file the
   record names in backquotes under `## Deliverables`; and every file
   outside `project-management/` that the task changed (between the commit
   its work started from and the reviewed commit) holds on the tip the
   reviewed content or a newer one, never the content from before the task
   and never no file at all, unless the reviewed change itself deleted it.
   It writes status `complete` and, at the
   end of the Closeout, `- landed: <commit> on <target>, <day>`, where the
   commit is the one on the branch's first-parent line that brought the
   reviewed commit;
2. leaves every other open task as it is; one whose work is named on the
   branch, or whose finished record cannot close, gets one line saying why
   and "close it or write what is open";
3. opens a `complete` task with valid open lines again through
   `codeflow task status`, which writes the reopened line and keeps its old
   acceptance block superseded;
4. closes an open epic whose tasks are all closed, through
   `codeflow epic status`, which judges the close as a hand edit is judged.
   On an `integration/*` line nothing closes: more tasks may still be filed
   there (ADR-0102).

A `- landed:` item is information only. A complete record still needs its
acceptance block, whatever the item says.

A task is named by exactly these, and by nothing else:

- `(TSK-12)` in a commit subject, in brackets;
- a `Task:`, `Tasks:` or `Refs:` line in a commit body;
- a task branch merged into the line: the name the merge was given, or the
  merge commit's subject.

A plain mention of an id in a subject or in text names nothing. A naming
counts only when the commit that carries it, or the merge, changes a file
outside `project-management/`. A commit already on `main` is not a line's
work, so a main sync landed on a line names nothing of main's. A revert
commit takes back the commit it names, and a revert of that revert brings
it back.

## How a record is written

- One lock (`codeflow-records.lock` in the repository's git folder) is held
  while the records are read, decided and written.
- Each record is read again and decided again from what was read. Before
  anything is written, its id and its `uid` must be those the listing read.
  A task opens again by the criteria and the reason its file gives as read
  under the lock; when they differ from the listing's, the line says so.
- The new text is written to a temporary file, the record is compared with
  what was read directly before the rename, and on a difference it is read
  and decided again, at most three times; then one line says it kept
  changing. `task status` and `epic status` write only when the record they
  read is the file read here.
- A named limit: an edit made in the instant between that last comparison
  and the rename is replaced.
- Tasks are written first. An epic is written only after each of its tasks
  reads back closed from the file.

## Where it runs

- `codeflow work settle [--json] [--on <ref>]` shows the states; `--write`
  writes them into the checkout. It closes only on the default branch.
- `codeflow validate` prints each wrong state as a note and names
  `codeflow work settle --write`. It never fails for it.
- `pre-merge-commit`, and `pre-commit` when `git commit` concludes a merge,
  print one line per open task the merge names whose record keeps nothing
  open. They write and stage nothing. Git writes `MERGE_HEAD` only after
  `pre-merge-commit`, so the merged names come from `GIT_REFLOG_ACTION`
  (`merge <names>`).

## The form for a part of a task

A task that lands in more than one merge says what stays open with open
lines in its `## Closeout` section, the form Operations already reads:

    Open: AC-3: the Windows run follows in the next request
    - open: AC-3, AC-5: the Windows run follows in the next request

The word may be upper or lower case, and the list mark may be left out. One
line may list several criteria, or the record may give one line per
criterion; the lines join. Every listed id must be a criterion in the
record's `## Acceptance Criteria`, each line needs at least one id, and a
reason after the second colon is required. An open line that breaks these
rules leaves the record undecided, with one line naming the problem.

## Work on a line that has not reached main

Task branches merged into an `integration/*` line that never reached `main`
are a group of their own in `work settle`: "merged into <line>, not on
main". They are right until the line lands.

## What the program cannot see

- Work whose bracketed subject ids, `Task:`, `Tasks:` or `Refs:` lines and
  merged branch names never name its task.
- A task mentioned only in plain text, by design.
- Whether the criteria are met beyond what the acceptance block records.
- A squashed landing: the reviewed commit is not on the branch, so the task
  gets the line, not a close.
- A shallow clone: `work settle` says "not known" and writes nothing.

## Older CodeFlow in the meantime

A repository on CodeFlow 4.3.0 or older writes nothing. Its `work next`
shows such a task as "merged but not closed", and the records stay as they
are until someone closes them by hand or runs the new version.

## Failure boundaries

- Nothing here refuses a commit, a push, a pull request or a merge. An error
  in the landing lines is one status line, and the merge goes on.
- What may still stop a change is unchanged and outside this task: a record
  that cannot be read at all, and two records with one number.
- A record that cannot be written gives one line; the others go on.

## Edge cases

- A finished record whose reviewed commit is on the default branch: closed.
- Named work without a finished record: one line, no change.
- A finished record read off the default branch: one line, no change.
- A reviewed commit that is not on the default branch, or does not exist:
  one line, no change.
- A change taken back under an ordinary title: one line, no change; a newer
  version of the reviewed change still counts.
- A file the task changed that is deleted on the default branch: one line,
  no change; a file the reviewed change deleted counts while it stays gone.
- A finished record that points at an unrelated commit, or at a commit that
  changes only records: one line, no change.
- A record whose `uid` differs from the one the listing read: not written.
- A complete task whose open lines changed after the listing: opens again
  by the lines as they read now.
- A record changed after the listing: decided again from the new file.
- A record changed directly before the rename: not replaced.
- An epic whose last task failed to write: not written.
- A complete task with an open line: opens again.
- A squash merge or a merge commit that names the task: named.
- A reverted commit: no longer counts; a revert of the revert counts again.
- A cancelled task with merged work: left as it is.
- A renamed record file: found by the id in its front matter.
- A merge into a task branch: names nothing.
- A main sync landed on a line: names nothing of main's.
- A landing on the real default branch: named in one line, nothing written
  or staged.

## Acceptance Criteria

- AC-1 (must) On the default branch, `codeflow work settle --write` closes an open task only when its record has one complete active acceptance block and no open line and its reviewed commit is on the branch, and is the task's own work (a message names the task or it changes a named deliverable, and never only records), writing status `complete` and `- landed: <commit> on <target>, <day>`; every other task with named work gets one line and no change. Evidence: `a_finished_record_whose_reviewed_work_is_on_main_closes`, `named_work_without_a_finished_record_changes_no_state`, `a_finished_record_off_the_default_branch_does_not_close`, `a_finished_record_whose_reviewed_commit_is_not_on_main_does_not_close`, `a_finished_record_pointing_at_an_unrelated_commit_does_not_close`, `a_commit_that_changes_only_records_is_never_the_work` and `a_commit_that_changes_a_named_deliverable_is_the_work`.
- AC-2 (must) A task whose reviewed change was taken back under an ordinary title, or whose changed file is deleted on the branch, does not close; a newer version of the change, and a file the reviewed change deleted, still count. Evidence: `a_change_taken_back_under_an_ordinary_title_is_only_a_line`, `a_newer_version_of_the_reviewed_change_still_counts`, `a_file_the_task_changed_that_is_gone_from_main_is_only_a_line` and `a_file_the_reviewed_change_deleted_still_counts_while_it_is_gone`.
- AC-3 (must) A landing mark is never proof: a complete record with only a `- landed:` item still needs its acceptance block, and a reviewed commit that does not exist never closes a task. Evidence: `a_landing_mark_alone_does_not_complete_a_task` in `lifecycle_tests.rs` and `a_reviewed_commit_that_does_not_exist_does_not_close`.
- AC-4 (must) The writer reads, decides and writes under one lock, decides again from a record that changed after the listing (a reopen by its whole decision, criteria and reason), writes nothing into a record whose `uid` differs from the listing's or that `task status` reads differently, and never replaces a file that changed before the rename. Evidence: `a_record_changed_after_the_listing_is_decided_again`, `a_reopen_takes_its_whole_decision_from_the_file_it_writes`, `a_status_verb_with_an_older_read_writes_nothing`, `a_record_with_another_uid_than_the_listing_read_is_not_written` and `a_file_changed_before_the_rename_is_not_replaced`.
- AC-5 (must) An epic is written only after each of its tasks reads back closed, through `epic status`. Evidence: `an_epic_is_not_written_when_its_last_task_was_not`.
- AC-6 (must) The landing hooks write and stage nothing; on the real default branch they name each open task the merge names in one line. Evidence: `a_landing_on_the_real_main_names_its_task_and_writes_nothing` and `work_settle_closes_only_on_the_real_default_branch`.
- AC-7 (must) The listing reads git history once, reads no network, and adds under one second on a generated repository of 1,000 records. Evidence: the measurement in this record's Closeout.
- AC-8 (must) A complete task with a valid open line opens again, and `codeflow validate` reports each wrong state as a note and never fails for it. Evidence: `a_complete_task_whose_work_goes_on_opens_again` and the command tests.
- AC-9 (must) When a task's request was merged as one squashed commit on the target's first-parent line that names the request, changes only what the reviewed branch changed and has the reviewed content in each of those files, the acceptance binding holds; a squash of other content is refused naming the first file that differs or was not reviewed. Evidence: `squash_landing_tests.rs`.
- AC-10 (must) When the review was made on the landed commit itself, the binding holds, and a later change by other work after the landed commit does not undo it; a direct change after it that names no request is refused. Evidence: `squash_landing_tests.rs`.
- AC-11 (must) A change only to other planning records under `project-management/` after the review does not count against the binding; a changed program file still does. Evidence: `squash_landing_tests.rs`.

Criteria changed on 28 December 2026: first by the owner's order (nothing
is refused for a wrong state), then by the coordinator's decision after the
outside read (CodeFlow closes a task by itself only when its record says it
is finished, and the hooks only name records). The criteria on closing
without an acceptance block, on writing in the hook and on the
after-release line are replaced for that reason.

## Closeout

Open: AC-1: the tests have not run since the repairs; the coordinator's word starts them
Open: AC-2: the tests have not run since the repairs; the coordinator's word starts them
Open: AC-3: the tests have not run since the repairs; the coordinator's word starts them
Open: AC-4: the tests have not run since the repairs; the coordinator's word starts them
Open: AC-5: the tests have not run since the repairs; the coordinator's word starts them
Open: AC-6: the tests have not run since the repairs; the coordinator's word starts them
Open: AC-7: the release-build timing on 1,000 records has not run yet
Open: AC-8: the tests have not run since the repairs; the coordinator's word starts them
Open: AC-9: the cross-family review of the squash binding has not run yet
Open: AC-10: the cross-family review of the squash binding has not run yet
Open: AC-11: the cross-family review of the squash binding has not run yet
