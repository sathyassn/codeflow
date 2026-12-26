---
id: ADR-NNNN
title: The board export calculates the state of work from its sources
date: 2026-12-25
status: proposed          # proposed | accepted | superseded
superseded_by: null       # ADR id, set on supersession; a dated Note may also be appended
architecture_impact: docs/architecture.md gains a Work boards entry that points to docs/architecture/work-boards.md
---

<!-- The number is not reserved yet. `codeflow adr new` reserves it with a
     push to the id registry, and this task may not push. The number is
     filled in when the reservation is made. -->

# ADR-NNNN: The board export calculates the state of work from its sources

## Context

The owner cannot tell from an agent's report what really happened to a task.
A task record can say `complete` when no merge on `main` carries the work:
604 finished tasks have no merge that names them today (count from the
order of 25 December, not rechecked here). Every screen that shows the
state of work needs one command that reads Git, test results and review
records and calculates the state, so that no person and no model types it.
EPC-064 plans that command as `codeflow board export` with the `board/v1`
format (TSK-1740, TSK-1741). This record fixes the rules and the format; the
field reference is `docs/architecture/work-boards.md`, and an example is
`crates/codeflow-core/tests/fixtures/board/board-v1-example.json`.

## Decision

1. **Every state in the export is calculated.** The export reads sources and
   derives states from them. The format has no field into which a person or
   a model writes a state. The only typed values it carries are the ones a
   record holds as text (title, status in the record, priority, people,
   target date, the goal and its conditions), and each is labelled as what
   the record says, with its file and the commit it was read from.

2. **A source that is missing or old gives `unknown`, with the reason.** Each
   fact carries `value`, `source`, `visibility` and `missing`. When the value
   cannot be read, `value` is `null` and `missing` says why, for example
   `shallow clone: history before 1a2b3c4 is not present`. A calculated
   result is one of its named values or `unknown`, and it carries the reasons
   it was derived from. A source is old when its last update is more than 24
   hours before the export's `as_of` time.

3. **A finished task without proof on `main` is `not_proven`.** A task whose
   record says `complete` gets the state `done` only when the export finds
   its merge on `main` by one of the rules in point 6. If the history was
   read in full and no rule finds a merge, the task carries `not_proven:
   true` and its state is `to_do`. If the history could not be read in full,
   the state is `unknown`.

4. **Each fact says who else can see it.** `visibility` is one of:
   - `repository`: in the commits of `main` that any clone holds (records,
     merge commits, the `reviewed` commit in an acceptance block);
   - `host`: on the Git host, seen by another machine after a fetch or an
     online read (pushed branches, pull requests, reviews, check runs);
   - `this_machine`: only on the machine that ran the export (local
     branches, uncommitted changes, full test runs under the CodeFlow home,
     review reports under `target/`).

5. **The facts of a task, and the two results calculated from them.**
   - `branch_head`: the newest commit of the task's branch, found by the
     task number in the branch name (`task/TSK-NNN-<slug>`), from the local
     branch or the remote-tracking branch. Two branches with different heads
     give `unknown`.
   - `merge_on_main`: the commit and time of the merge on `main`, and the
     rule that found it.
   - `approved_commit`: the commit a review approved. Offline it is the
     `reviewed` commit of the acceptance block, read from the record at the
     branch head when there is a branch, else from the record in the
     working tree. Online it is also the commit of the newest approving
     review on the task's pull request. For an open task, when both exist
     and neither covers the head, the value is `unknown` with
     `approval_disagrees`. For a task on `main` the record's value stands,
     because a closed record often binds a later records commit.
   - A commit covers the branch head when it is the head, or when the head
     differs from it only by single-parent commits that change nothing but
     the task's own record. The closeout that records a review is such a
     commit on top of the reviewed one, as the acceptance binding already
     requires.
   - `last_full_test`: the commit, kind (`local_full` or `hosted_ci`) and
     result of the newest full test run of a commit of the branch's own.
     Local runs are read from the CodeFlow home (`gate-runs/`), so this
     fact is `this_machine` unless it comes from the host.
   - `ready_to_merge` is `yes` when the branch head exists, has commits of
     its own, is not on `main`, the approved commit covers it, and a passed
     full test run covers it. It is `no` when any of these is known to
     fail, and `unknown` when one cannot be read.
   - `on_main` is `proven`, `not_found` or `unknown`, from `merge_on_main`.
   - The task `state` is one of `done`, `in_progress`, `needs_review`,
     `ready_to_merge`, `on_hold`, `to_do` or `unknown`. A task is
     `needs_review` when its record at the branch head says `complete` and
     that head has no recorded approval or no recorded full test. A task
     whose record says `complete` without a merge found on `main` also
     carries `not_proven: true`.
   - Every reason and every missing value carries a fixed key, such as
     `no_record_priority` or `host_not_read`, beside its sentence, so a
     screen never reads the sentence to decide.

6. **How the export finds a task's merge on `main`.** It walks the
   first-parent history of `main` once and builds one index for all tasks.
   A commit counts for a task only by one of these rules:
   - `branch_tip`: the task branch's head is reachable from `main` through
     the second parent of a merge on the first-parent history. A head that
     sits on the first-parent history itself, such as a new branch with no
     commits of its own, does not count;
   - `merge_subject`: a merge commit's subject names a branch whose name
     carries the task number, as in `Merge pull request #1059 from
     owner/task/TSK-1774-time-limits`;
   - `squash_subject`: a commit subject ends with the task number in
     parentheses before the pull request number, as in `fix(guard): ...
     (TSK-1749) (#1030)`;
   - `line_merge`: the task merged into its epic's integration line by one
     of the rules above, and that line's merge commit is on `main`;
   - `reviewed_commit`: the record on `main` names a `reviewed` commit in
     its acceptance block, and that commit is reachable from `main` through
     the second parent of a merge on the first-parent history. The export
     names the merge that first brought that commit to `main`. When that
     merge changes only files under `project-management/`, the task stays
     `done` and its state carries a second reason, `records_merge`, saying
     the work itself reached `main` by a merge that names no task;
   - `host_pr` (online only): a merged pull request whose head branch
     carries the task number and whose merge commit is on `main`.
   A task number anywhere else in a commit message, such as `tracked
   separately under TSK-1750`, does not count. A walk that reaches a shallow
   boundary without a match gives `unknown`.

7. **The goal record.** A new file, `project-management/goal.md`, holds the
   goal in its YAML front matter: `goal` (one sentence), `finished_when` (a
   list of conditions, each with `id`, `text` and `proven_by`, a list of task
   ids, epic ids or `test:<target>` names) and `deliveries` (a list of epic
   ids in delivery order). The outcome, priority and target date of a
   delivery come from the epic record, so the goal record repeats nothing.
   The result of a condition is `proven` when every item in `proven_by` is
   proven, `not_proven` when any item is known not to be, and `unknown`
   otherwise; an empty `proven_by` gives `unknown`. `next_delivery` is the
   first delivery in the order whose result is not `finished`. Without the
   file, `goal` is `null` with `missing: "no goal record"`. A damaged file,
   or an epic listed twice, gives `null` with the parse error or the
   duplicate named. The commands that write and check this file are later
   work, built from this record.

8. **People, priority and target date.** People and an epic's target date
   come from the fields that TSK-1792 adds. Until a version with TSK-1792 is
   on `main`, both are `null` with `missing: "not supported by this
   version"`. A record without `priority` gives `null` with `missing: "no
   priority in the record"`; the export never supplies a default.
   `repository.people` says whether the repository allows names
   (`names_allowed`) and whether it counts as `public` or `private` under
   the TSK-1792 rule. In a public repository a name is the public GitHub
   user name only.

9. **The same repository read twice gives the same bytes.** `--offline`
   starts no network or host process. Its `as_of` time is the committer
   time of the commit read unless `--as-of` is given, so the clock does not
   enter the output. Objects have sorted keys; lists are sorted by id, or
   kept in the goal record's order for deliveries. `digest` is the SHA-256
   of the canonical form: the document without `digest`, serialized with
   sorted keys and no insignificant white space by `serde_json`. The file
   is the same document, pretty-printed, with a final newline. The online
   export adds `host.read_at`, which is the clock time; it is excluded from
   the determinism claim. `--at <commit>` describes a named commit of
   `main` instead of the checkout, so a board can match a `main` fetched
   while the checkout is behind. The records, the goal, the merge search,
   the main tests, the release tags and the stamp are read at that commit.
   A commit that is not on the first-parent history of `main` is refused.
   Readiness reads the working tree; when the checkout is not the named
   commit, readiness is `null` with `source_old`, and an open task without
   a branch is `unknown`.

   Times of reviews, full test runs and the last fix of a pull request are
   facts in UTC, or `null` with `no_time`; no other time stands in for a
   missing one. After the first release the format changes only by
   version: a minor version (`board/v1.1`) only adds fields, enum values
   or reason keys, and a reader of an older minor ignores what it does not
   know; anything else needs a new major version, which an older reader
   refuses. `docs/architecture/work-boards.md` holds the reader rules.

10. **The export reuses the existing readers and adds no dependency.**
    Records load through `workgraph::store`; readiness comes from
    `workgraph::readiness`; history reads go through the guarded walks in
    `workgraph::history`, which refuse grafts and replace refs; the online
    read uses the existing bounded `gh` route in
    `crates/codeflow-core/src/ceremony/host.rs`. `board check` parses with
    the strict JSON reader (`strict_json`), which refuses duplicate keys,
    then deserializes into types that refuse unknown fields, then
    recomputes the digest. No JSON Schema crate is added; the JSON Schema
    file is published for other tools and tested against the example.

11. **Scope of `board/v1`.** `board/v1` is new and has never been released,
    so this first format holds everything listed above. `board-change-set/v1`
    is left out because the export does not need it; it stays with `board
    apply` (TSK-1744).

12. **What the online export adds.** Online, the export also reads the
    newest hosted check result of the `main` commit read (`main_test`) and
    the open pull requests with their head branch, head commit, draft flag
    and the task the branch names (`pull_requests`). Offline both are
    `null` with the key `host_not_read`.

## Consequences

- A screen built on the export can show a task as finished only when Git or
  the host proves it. The tasks that are complete in their records without a
  merge that names them show as `not_proven` until someone links each one to
  its merge, by record repair or by the online read.
- Several facts are `this_machine` today: local test runs and review reports.
  Another machine sees them as `unknown`. Making them visible means keeping
  them in the repository or on the host, which is later work.
- `approved_commit` read offline comes from the acceptance block, which the
  closing session writes. The export labels it with its source. The online
  read can check it against the host's review.
- The goal record is one more file to keep current. It is small and holds
  only ids and sentences, so the review of a planning change covers it.
- The export cannot be correct for a squash merge whose subject lacks the
  task number. Offline it shows `not_proven`; online the host pull request
  can prove it.

## Architecture impact

`docs/architecture.md` gains a short Work boards entry that points to
`docs/architecture/work-boards.md`, the field reference and ontology table.
That entry is written with the export code, in the same change.
