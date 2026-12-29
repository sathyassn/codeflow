# The board/v1 format

`codeflow board export` writes one `board/v1` JSON document for a repository.
It holds the repository stamp, the goal, the epics and the tasks, with the
state of each task calculated from Git, test runs and review records. The
rules behind the format are in ADR-NNNN (`docs/decisions/`). The Rust types
are in `crates/codeflow-core/src/board/doc.rs` and `board/model.rs`; where
this page and those types differ, the types are right and this page is
wrong.

An example is
`crates/codeflow-core/tests/fixtures/board/board-v1-example.json`. It shows
seven real tasks read offline at `e63d24f157b5`, the commit `main` and this
branch had on 25 December 2026. The repository has no goal record yet, so
its `goal` is `null`.

## Facts and results

Every value read from a source is a fact:

| Field | Meaning |
|---|---|
| `value` | The value, or `null` when it could not be read |
| `source` | Where it was read: `git`, `record:<path>@<commit>`, `host`, `gate-runs`, or `null` when this version has no source for it |
| `visibility` | `repository`, `host`, `this_machine`, or `null` with `source` |
| `missing` | A reason (`key` and `detail`) when `value` is `null`, else `null` |

Every calculated value is a result:

| Field | Meaning |
|---|---|
| `value` | One of the named values of that result |
| `reasons` | A list of reasons, each with `key` and `detail` |

A `key` is one of a fixed list, such as `no_record_priority`,
`host_not_read` or `shallow_history`, so a screen decides by the key and
shows the detail. The list is `ReasonKey` in `board/model.rs`. A new key is
a change of the format.

### Who can see a fact

| `visibility` | Where the fact lives | Seen by another machine |
|---|---|---|
| `repository` | Commits on `main`: records, merge commits, the `reviewed` commit of an acceptance block | Yes, after a fetch |
| `host` | The Git host: pushed branches, pull requests, reviews, check runs | Yes, after a fetch or an online read |
| `this_machine` | Local branches, uncommitted changes, full test runs under the CodeFlow home (`gate-runs/`) | No |

## Top level

| Field | Content |
|---|---|
| `schema` | Always `board/v1` |
| `repository` | The stamp (below) |
| `sources` | One entry per source: `id` (`gate-runs`, `git`, `host`, `records`), `read`, `visibility`, `missing` |
| `goal` | A fact whose value is the goal view, or `null` with `no_goal_record` or `goal_record_damaged` |
| `epics` | Epic objects, sorted by id |
| `tasks` | Task objects, sorted by id |
| `damaged_records` | Records that did not parse: `path` and `error` |
| `main_test` | Fact. Online: the newest hosted check result of the `main` commit read (`commit`, `result`, `url`). Offline: `null` with `host_not_read` |
| `pull_requests` | Fact. Online: the open pull requests (`number`, `head_branch`, `head_commit`, `draft`, `task`, `last_fix_at`, and `base_branch`, `mergeable`, `required_checks` and `approved_commit`, each `null` with `not_supported_by_version` until TSK-1831). Offline: `null` with `host_not_read` |
| `counts` | `tasks`, `done`, `not_proven` and `unknown`, counted from `tasks` |
| `digest` | `sha256:` and the hex SHA-256 of the canonical form without this field |

### The repository stamp

| Field | Content |
|---|---|
| `commit` | The commit read (full SHA): the checkout, or the commit `--at` names |
| `branch` | The branch checked out, or `null` when detached. With `--at`, the name of the ref read for `main`, such as `origin/main` |
| `commit_time` | Committer time of `commit`, UTC |
| `as_of` | The time staleness is judged against: `--as-of`, else `commit_time` offline. `--as-of` takes UTC in the form `YYYY-MM-DDTHH:MM:SSZ`, such as `2026-12-26T14:00:00Z`; any other form is refused |
| `uncommitted_changes` | `true` or `false`. Always `false` with `--at`, which does not read the working tree |
| `main` | Fact: `ref`, `commit` and `fetched_at` of the ref read for `main`. With `--at`, `commit` is the named commit, not the ref's tip |
| `shallow` | `true` when the clone is shallow |
| `codeflow_version` | The version of the binary that wrote the export |
| `codeflow_source` | The source commit embedded in that binary |
| `mode` | `offline` or `online` |
| `host` | `null` offline; online, `host`, `repository` and the `read_at` clock time |
| `people` | Fact: `names_allowed` and `visibility` (`public` or `private`) from the `[people]` settings; `null` with `not_supported_by_version` before TSK-1792 |

## The goal

The goal record is `project-management/goal.md`, read from the commit of
`main`; its form is in ADR-NNNN. The view in the export:

| Field | Content |
|---|---|
| `statement` | The goal, one sentence |
| `approval` | Fact, always `null` with `no_approval`: a merge into `main` names no person's approval. The reason says how this version reached `main`: the ref, the time, and the merge, squash or direct commit, with its pull request number when the subject gives one |
| `decision` | Fact from the record: `question_event` and `answer_event`, each `<source>:<item>/<event>`, and `answered_at` in UTC as `YYYY-MM-DDTHH:MM:SSZ`. `null` with `not_checked` when the record names no question and answer. CodeFlow does not read the events; a reader such as Agent Fleet checks them. No device is named, because the repository can be public |
| `proposal` | One line naming what the working tree changes against `main`, or `null` |
| `finished_when` | Conditions: `id`, `text`, `proven_by` (each with `proof` and `state`) and `state` |
| `deliveries` | `id`, `outcome`, `priority`, `due` (`first`, `current`, `moves`, or `null`), `scope`, `proven_by`, `standing`, `counts` and `state` |
| `deliveries[].standing` | Boolean, always written. `true`: the delivery is ongoing, `due` is `null`, and `state` is `in_progress` with the reason `standing`; it is never `done` and never the next delivery |
| `deliveries[].counts` | The counts the delivery names, each with `name`, `wanted`, `file`, `max_age_hours` (24 when the record gives none), `trust` (`reported` for every number from a count file, or `unknown`; `measured` is kept for a number CodeFlow counts itself) and `now`. `now` is a fact with `value`, `at`, `by_command` and `by_file`, or `null` with a reason when `trust` is `unknown`. A count read more than `max_age_hours` before `as_of` is `unknown` with `source_old`. A count never makes a state |
| `next_delivery` | Result: the id of the first delivery not `done`, by priority, then dated before undated, then due date, then id; `null` when all are done |

## Epics and tasks

| Field | Epic | Task | Source |
|---|---|---|---|
| `id`, `title` | yes | yes | record |
| `epic` | no | yes | record (`epic_id`) |
| `tasks` | yes | no | the task records that name the epic |
| `record_status` | yes | yes | fact: what the record says, not a calculated state |
| `readiness` | no | yes | result from `workgraph::readiness`: `ready`, `active`, `landed`, `waiting`, `blocked`, `invalid`, or `null` for a closed task |
| `blockers` | yes | yes | fact: the `reason` of `## Blocker` |
| `depends_on` | no | yes | record |
| `people` | yes | yes | fact: record (`assignees`, TSK-1792); `null` with `not_supported_by_version` before it |
| `priority` | yes | yes | fact: record; `null` with `no_record_priority` when absent |
| `target_date` | yes | no | fact: epic record (`target_date`, TSK-1792) |
| `facts` | no | yes | the six task facts below |
| `on_main` | no | yes | result: `proven`, `not_found`, `unknown` |
| `ready_to_merge` | no | yes | result: `yes`, `no`, `unknown` |
| `not_proven` | no | yes | `true` when the record says `complete` and `on_main` is `not_found` |
| `state` | yes | yes | result, see the next section; `null` for a cancelled task |

### The facts of a task

| Fact | Value | Offline source | Online source |
|---|---|---|---|
| `branch_head` | `ref`, `commit` | local and remote-tracking branches named `<prefix>/TSK-NNN-...` | same |
| `subject` | the first line of the branch head commit's message; `null` with `no_branch` | the branch head commit | same |
| `closeout` | the text under the record's Closeout heading, without its comment; `null` with `no_closeout` | the record | same |
| `merge_on_main` | `commit`, `time`, `found_by`, `pr`, `witness` | the history of `main` | adds merged pull requests |
| `approved_commit` | `commit`, `by` (`record` or `host_review`), `time` | `reviewed` in the acceptance block, at the branch head when there is one | adds approving reviews on the pull request |
| `last_full_test` | `commit`, `kind` (`local_full` or `hosted_ci`), `result` (`passed`, `failed`, `incomplete`), `run`, `time` | full runs under the CodeFlow home | adds the check named by `[board] full_test_check` on the pull request head |

`facts.left_out` lists the text facts, `subject` and `closeout`, of which a
part was replaced by `[left out]`. The texts go out as they are written,
except for a word that is an absolute path in a person's folder (such as
`/Users/...`, `/home/...`, `C:\Users\...` or `~/...`) and a word or line
that the secret check refuses. A text that holds a private-key header is
left out whole.

The local full runs are read inside the CodeFlow home without following a
link, and no `run.json` is read past 4 MiB. A `run.json` that exists but
cannot be read, is a link, is not valid JSON, or names no mode or no
revision is a damaged run. It names no commit, so it may be the newest run
of any commit: when it is not older than the newest readable run of a
commit, that commit's test is unknown with the reason, and an older green
run does not stand. A damaged run whose own time cannot be read counts as
possibly the newest; its folder's time is not used.

On the host, the named check counts by its newest attempt, by start time.
When `[board] full_test_producer` names an app or account, only its checks
count. The result is unknown with the reason when the host lists only part
of the checks, when more than one producer gives the name and no producer
is set, when an attempt has no start time, or when two newest attempts
disagree. An older success never hides a failed or waiting repeat. A host
answer longer than 4 MiB is a failure.

A review or a full test run covers the branch head when it names the head,
or a commit from which the head differs only by commits that change nothing
but the task's own record, such as the closeout that records the review.
`ready_to_merge` is `yes` only when both an approval and a passed full test
run cover the head, and neither is more than 24 hours before `as_of`; an
older one gives `unknown` with `source_old`. A review or run dated after
`as_of`, or with no time, also gives `unknown` with `source_old`, green or
red, because evidence from after the board's time does not count: a failed
run or a review of another commit decides `no` only when it is known to be
from at or before `as_of`. A local run counts only when its
`run.json` was written at or before `as_of`. With an incomplete history of
`main`, a `yes` becomes `unknown` with `shallow_history`.

### Times of reviews, test runs and fixes

Each time is a fact in UTC, or `null` with the reason `no_time`. A time is
never put in place of another one.

| Time | Where it comes from |
|---|---|
| `approved_commit.time`, host review | The time the host gives for the review's submission |
| `approved_commit.time`, record | The committer time of the oldest commit on the task branch whose record names the reviewed commit, which is the commit that wrote the review. A review that only `main`'s record names has no time. When the record cannot be read at one of these commits, the time is `null`, so a later commit never stands for the first one |
| `last_full_test.time`, hosted checks | The completion time of the named full test check on the head |
| `last_full_test.time`, local run | The time `run.json` was written on this machine; the board does not read the `started_at` that records from 4.4.0 on hold; `null` with `no_time` when it cannot be read |
| `pull_requests[].last_fix_at` | The time of the oldest push to the head branch whose new tip is the newest commit of the pull request that is not a merge, or a later one. The time comes from the host's list of pushes, because a commit's own time can be older than its push. It is never before the pull request was opened. A pull request from a fork has no time, because the host lists pushes only for branches of this repository |

When a review or a test covers the head through records-only commits, its
own time stays.

`found_by` is one of `branch_tip`, `merge_subject`, `squash_subject`,
`line_merge`, `reviewed_commit` or `host_pr`; ADR-NNNN defines each rule.
`commit` is the commit on the first-parent history of `main` that brought
the work in. `witness` is the commit that matched, when it is not `commit`
itself. For `reviewed_commit`, `commit` is the merge that first brought
the reviewed commit to `main`. The reviewed commit is read only from the
record at the tip of `main`. When the work commit of a match changes only
files under `project-management/`, the match proves no work: the task is
`not_proven` with the reason `records_merge`. Online, a merged pull request
is checked the same way, by its merge commit on `main`. When the host
reports a merge that `main` here does not hold, the task is unknown until
it can be checked, even when another merge proves no work. A landing that a
later commit on `main` reverts proves nothing either (`no_merge`), until a
later merge or a revert of the revert brings the work back. When one merge
brings both a landing and its revert, they are read in the order of their
ancestry, so the order of the merge's parents does not decide. A task
number that a commit message only mentions does not count.

A damaged record is listed with its path in the repository and a reason in
fixed words. The parser's own message is never shown, because it can quote
a value from the record. The same holds for every reason in the document
that comes from Git, the file system or a parser: Git's message can hold a
path outside the repository, so only a shallow clone, a history overlay or
the error code is named.

### Mapping from records to the task state

The task and epic states are `done`, `in_progress`, `needs_review`,
`ready_to_merge`, `on_hold`, `to_do` and `unknown`. The rows are read from
the top; the first that matches decides.

| Record status | Facts | `state` |
|---|---|---|
| `cancelled` | any | `null`; the task is left out of every result |
| any | `on_main` is `proven` | `done` |
| any | history not read in full | `unknown` |
| `complete` | `on_main` is `not_found` | `to_do`, with `not_proven: true` |
| `blocked` | not on `main` | `on_hold` |
| `todo` | `ready_to_merge` is `yes` | `ready_to_merge` |
| `todo` | the record at the branch head says `complete`, and that head has no recorded approval or no recorded full test | `needs_review` |
| `todo` | the branch has commits of its own | `in_progress` |
| `todo` | readiness `waiting` or `blocked` | `on_hold` |
| `todo` | otherwise | `to_do` |

An epic's `state` combines the states of its tasks that are not cancelled:
`done` when all are `done`, else the least advanced known state, else
`unknown`.

## A named commit of main

`codeflow board export --at <commit>` describes that commit of `main`
instead of the checkout. The commit must be on the first-parent history of
the ref read for `main`; any other commit is refused, including one that a
merge brought in through its second parent. The task and epic records, the
goal, the merge search, the main tests and the release tags are read at
the named commit. A records folder there that is a link, a submodule or a
file, or that cannot be read, is listed as a damaged record, so it never
reads as an empty folder; it counts as an unread task of every epic, so no
epic is `done` while it may hide a task. Task branches, local test runs and
the host are read as they are now. Readiness reads the working tree, so it is read only when the
checkout is the named commit with no changes. Otherwise each open task's
`readiness` is `null` with the reason `source_old`, and an open task
without a branch is `unknown`, because `on_hold` and `to_do` cannot be told
apart without readiness. Without `--at` the export describes the checkout.

## Adding fields after the first release

The `schema` value names the version of the format as `board/v<major>` or
`board/v<major>.<minor>`. `board/v1` is version 1.0. Version 1.0 is written
only as `board/v1`, and `codeflow board check` refuses `board/v1.0`.
Nothing in a released version changes.

- A minor version only adds. It may add a field, an enum value or a reason
  key. It never removes a field, renames one, changes a field's type or
  changes what an existing value means.
- A major version is needed for any other change.
- The export writes the newest version it knows. `codeflow board check`
  checks a document exactly against the version it declares, and refuses a
  version newer than the CodeFlow that runs it.

A reader that knows version `N.m` does this with a document:

| Document version | What the reader does |
|---|---|
| Major `N`, minor `m` or older | Reads it strictly: an unknown field is an error |
| Major `N`, a newer minor | Reads the fields it knows and ignores fields it does not know. Shows an enum value it does not know as `unknown`, and a reason key it does not know by its `detail` text |
| Another major | Refuses the document and names both versions |

A reader never takes a state from a field it does not know. Agent Fleet
follows the same rule.

## Order and bytes

`--offline` starts no network or host process and gives the same bytes for
the same repository. Keys are sorted by byte order. Lists are sorted by id,
with three exceptions:

- `deliveries`, `finished_when` and every list inside `goal` keep the
  record's order;
- `damaged_records` is sorted by path;
- `pull_requests` is sorted by number.

The file is pretty-printed with a final newline. `codeflow board check`
refuses a document with a duplicate key, an unknown field, a missing stamp
field, counts that do not match its tasks, or a digest that does not match.

## The commands

`codeflow board export` writes the `board/v1` document this page describes.

- Without `--offline` it also asks the Git host through `gh` for pull
  requests, approving reviews and checks. When `gh` cannot answer, the
  export still succeeds: the host facts are `null` with the reason
  `host_failed`, and nothing read from Git changes.
- With `--offline` it starts no network or host process. Two runs on the
  same repository give the same bytes, because the document holds no clock
  time and its `as_of` is the committer time of the commit read.
- With `--at <commit>` it describes that commit of `main` instead of the
  checkout: the records, `main`, the goal and the stamp are read at that
  commit, so a board matches a fetched `main` when the checkout is behind.
  The export refuses a commit that is not on the first-parent history of
  `main`. When the checkout is not that commit, readiness cannot be read,
  and an open task without a branch is `unknown` with the reason
  `source_old`.
- It writes nothing to the repository. Local full test runs are read from
  the CodeFlow home, so another machine sees them as `unknown`.
- `codeflow board check <file>` exits 0 for a valid document, and 1 with
  the name of the first failing check for an unknown field, a missing stamp
  field, counts that do not match the tasks, or a digest that does not
  match.
