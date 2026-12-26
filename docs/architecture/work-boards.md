# The board/v1 format

`codeflow board export` writes one `board/v1` JSON document for a repository.
It holds the repository stamp, the goal, the epics and the tasks, with the
state of each task calculated from Git, test runs and review records. The
rules behind the format are in ADR-NNNN (`docs/decisions/`). An example is
`crates/codeflow-core/tests/fixtures/board/board-v1-example.json`. It shows
four real tasks read offline at `e63d24f157b5`; its goal record is an
illustration, since the repository has no `project-management/goal.md` yet.

## Facts and results

Every value read from a source is a fact:

| Field | Meaning |
|---|---|
| `value` | The value, or `null` when it could not be read |
| `source` | Where it was read: `git`, `record:<path>@<commit>`, `host`, `gate-runs` or `codeflow` |
| `visibility` | `repository`, `host` or `this_machine` (see below) |
| `missing` | Why `value` is `null`, else `null` |

Every calculated value is a result:

| Field | Meaning |
|---|---|
| `value` | One of the named values of that result, or `unknown` |
| `reasons` | The facts and rules the value was derived from, as sentences |

### Who can see a fact

| `visibility` | Where the fact lives | Seen by another machine |
|---|---|---|
| `repository` | Commits on `main`: records, merge commits, the `reviewed` commit of an acceptance block | Yes, after a fetch |
| `host` | The Git host: pushed branches, pull requests, reviews, check runs | Yes, after a fetch or an online read |
| `this_machine` | Local branches, uncommitted changes, full test runs under the CodeFlow home (`gate-runs/`), review reports under `target/` | No |

## Top level

| Field | Content |
|---|---|
| `schema` | Always `board/v1` |
| `repository` | The stamp (below) |
| `sources` | One entry per source: `id`, `read` (`true` or `false`), `missing`, `visibility` |
| `goal` | A fact whose value is the goal object, or `null` with `missing` |
| `epics` | Epic objects, sorted by id |
| `tasks` | Task objects, sorted by id |
| `damaged_records` | Records that did not parse: `path` and `error` |
| `digest` | `sha256:` and the hex SHA-256 of the canonical form without this field |

### The repository stamp

| Field | Content |
|---|---|
| `commit` | The commit read (full SHA) |
| `branch` | The branch checked out, or `null` when detached |
| `commit_time` | Committer time of `commit`, UTC |
| `as_of` | The time staleness is judged against: `--as-of`, else `commit_time` offline |
| `uncommitted_changes` | `true` or `false` |
| `main` | Fact: the ref read for `main`, its commit and when it was last fetched |
| `shallow` | `true` when the clone is shallow |
| `codeflow_version` | The version of the binary that wrote the export |
| `codeflow_source` | The source commit embedded in that binary |
| `mode` | `offline` or `online` |
| `host` | `null` offline; online, the host read and its `read_at` clock time |

## The goal

Read from `project-management/goal.md`. Its front matter:

```yaml
goal: "One sentence that names the result."
finished_when:
  - id: FW-1
    text: "The condition, in one sentence."
    proven_by: [TSK-1741, EPC-064, "test:docs-portal"]
deliveries: [EPC-064, EPC-063]   # epic ids, in delivery order
```

The export turns it into:

| Field | Content |
|---|---|
| `goal` | The sentence from the record |
| `finished_when` | Each condition with `id`, `text`, `proven_by` (each item with its own result) and `result`: `proven`, `not_proven` or `unknown` |
| `deliveries` | In record order: `epic`, `title`, `outcome`, `priority`, `target_date` (facts from the epic record) and `result`: `finished`, `not_finished` or `unknown` |
| `next_delivery` | Result: the first delivery whose result is not `finished`, or `null` when all are |

A delivery is `finished` when every task of the epic that is not cancelled is
`on_main`. It is `not_finished` when any such task is known not to be on
`main`, and `unknown` otherwise.

## Epics and tasks

| Field | Epic | Task | Source |
|---|---|---|---|
| `id`, `title` | yes | yes | record |
| `epic` | no | yes | record (`epic_id`) |
| `record_status` | yes | yes | record: what the record says, not a calculated state |
| `readiness` | no | yes | `workgraph::readiness`: `ready`, `active`, `landed`, `waiting`, `blocked`, `invalid`, or `null` for a closed task |
| `blockers` | yes | yes | record (`## Blocker`) and readiness reasons |
| `depends_on` | no | yes | record |
| `people` | yes | yes | record (`assignees`, TSK-1792); `null` and "not supported by this version" before it |
| `priority` | yes | yes | record; `null` and "no priority in the record" when absent |
| `target_date` | yes | no | epic record (`target_date`, TSK-1792) |
| `facts` | no | yes | the four task facts below |
| `on_main` | no | yes | result: `proven`, `not_found`, `unknown` |
| `ready_to_merge` | no | yes | result: `yes`, `no`, `unknown` |
| `state` | yes | yes | result, see the next section |

### The facts of a task

| Fact | Value | Offline source | Online source |
|---|---|---|---|
| `branch_head` | `ref`, `commit` | local and remote-tracking branches named `task/TSK-NNN-...` | same |
| `merge_on_main` | `commit`, `time`, `found_by`, `pr` | first-parent history of `main` | adds merged pull requests |
| `approved_commit` | `commit`, `by` (`record` or `host_review`) | `reviewed` in the acceptance block on `main` | adds approving reviews on the pull request |
| `last_full_test` | `commit`, `kind` (`local_full` or `hosted_ci`), `result`, `run` | full runs under the CodeFlow home | adds check runs on the pull request head |

`found_by` is one of `branch_tip`, `merge_subject`, `squash_subject`,
`line_merge` or `host_pr`. The ADR defines each rule. A task number that a
commit message only mentions does not count.

### Mapping from records to the task state

| Record status | Facts | `state` |
|---|---|---|
| `cancelled` | any | `cancelled` |
| `complete` | `on_main` is `proven` | `on_main` |
| `complete` | `on_main` is `not_found` | `not_proven` |
| `complete` | `on_main` is `unknown` | `unknown` |
| `todo`, `blocked` | `on_main` is `proven` | `on_main` (the record lags behind) |
| `todo`, `blocked` | `ready_to_merge` is `yes` | `ready_to_merge` |
| `todo`, `blocked` | a branch head exists | `in_progress` |
| `todo` | no branch, readiness `waiting` or `blocked` | `waiting` |
| `todo`, `blocked` | no branch, any other readiness | `not_started` |

An epic's `state` is its delivery result: `finished`, `not_finished` or
`unknown`. The epic statuses in the record (`draft`, `planning`,
`in_progress`, `blocked`, `complete`, `cancelled`, `archived`) appear only as
`record_status`.

## Order and bytes

`--offline` starts no network or host process and gives the same bytes for
the same repository. Keys are sorted, lists are sorted by id except
`deliveries`, and the file is pretty-printed with a final newline. `codeflow
board check` refuses a document with a duplicate key, an unknown field, a
missing stamp field or a digest that does not match.
