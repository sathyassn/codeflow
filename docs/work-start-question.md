# Asking work start from another program

<!-- Explanatory page, moved out of docs/cli.md (the section "Asking work
     start from another program") so that each Technical part stays under
     1500 words. The facts are the same; only their place changed. -->

## Concept

**A program can ask whether a task may start in a folder, and change
nothing by asking.**

A scheduler or another tool that hands tasks to agents needs to know, before
it starts one, whether the task may start there. It asks
`codeflow work start <TASK_ID> --no-fetch --json` in the task's work folder
(TSK-1796) and reads one answer.

The answer covers three questions:

- **delivery**: do the task's records let it start?
- **place**: is this folder where the task's work happens?
- **proof**: which line the work lands on, how that line reaches `main`, and
  who merges it?

Each answer is `yes`, `no` or `unknown`, and `unknown` never counts as yes.
The verdict is `ready` only when all three are yes.

## Architecture

**The question reads only what the clone already holds, and writes
nothing.**

```text
  program (scheduler)
      |  codeflow work start <TASK_ID> --no-fetch --json
      v
  work start, read-only path
      |  reads: the refs this clone holds, their reflogs and FETCH_HEAD,
      |         .codeflow/project.toml, the policy, the task records
      |  never: network, git process, claim, lock, cache, file or ref
      v
  one work-start/v1 document on stdout
      |  delivery, place, proof: yes | no | unknown
      v
  exit 0 ready | 1 refused | 2 error | 3 unknown
```

- With `--no-fetch` there is no network and no write, and no `git` process
  starts. A check that would need one makes its answer unknown.
- With `--no-fetch` the whole answer has a time limit of 20 seconds; past
  it, the answer is an error document.
- `--json` prints exactly one document on stdout in every case, a refusal
  and a usage error included.
- CodeFlow sets no age limit for the copies it reads; it reports how old
  they are, and the caller applies its own limit.

The command reference lists the flags of `work start` in
[the command line reference](cli.md#verify).

## Technical

`codeflow work start <TASK_ID> --no-fetch --json` lets a program such as a
scheduler ask whether a task may start in a folder, without changing
anything (TSK-1796). Run it in the task's work folder.

### The flags

- `--no-fetch` uses no network and writes nothing: no fetch, claim, lock,
  cache, file or ref. It judges from the refs this clone holds and reports
  how old they are. It refuses `--on`, whose review check needs the
  network.
- `--no-fetch` starts no `git` process. A check that would need one, such
  as the landing look of `git cherry` or `git rev-list`, makes `delivery`
  unknown (`needs_git_process`).
- `--no-fetch` opens the reflogs and `FETCH_HEAD` without following a link
  or blocking, and refuses anything but a regular file. Links in the
  folders above a reflog are followed: whoever can change the git folder
  can change every answer anyway.
- `--no-fetch` reads `.codeflow/project.toml`, the policy and the task
  records with the shared readers, which open them normally. The time
  limit covers those reads: when the whole answer takes longer than 20
  seconds, for example because one of them is a named pipe, it is an error
  document with exit 2. The scaffold-version advice on stderr is not given
  for `--no-fetch`, so `project.toml` is read only inside that limit.
- The time limit holds only for the question with `--no-fetch`; a fetch or
  a claim renewal without it is never cut.
- With `--no-fetch`, `wrote` is false because that path makes no call that
  writes. The tests prove it by comparing the whole git folder and the
  work folder before and after.
- A work folder with uncommitted changes, changed submodules included, is
  `place: no` with code `folder_dirty` and `clean: false`. A caller may
  accept that only for a person who starts the same entry again.
- `--json` prints exactly one JSON document on stdout in every case,
  a refusal and a usage error included. Nothing else goes to stdout.
- `--json` without `--no-fetch` fetches and records the claim base as the
  plain form does, then answers in the same document.
- Without either flag, `work start` behaves as before.

### The answer document

The document's `schema` is `work-start/v1`. It answers three questions,
each with `answer` (`yes`, `no` or `unknown`), `code`, `reason` and `next`
(the command that clears it, or null). `unknown` never counts as yes.

| Question | Asks | Codes that are not yes |
|---|---|---|
| `delivery` | Do the task's records let it start: present, valid, startable status, predecessors complete, specs in force? | `records_invalid`, `task_missing`, `task_closed`, `task_blocked`, `predecessors_open`, `spec_not_ready`, `task_not_startable`, `pin_unverified`; unknown: `predecessor_unknown`, `needs_git_process`, `tracking_unknown`, `policy_unreadable`, `not_judged` |
| `place` | Is this folder where the task's work happens: a clean linked worktree on the task's branch, never the main folder? | `no_repository`, `no_work_folder`, `main_folder`, `wrong_branch`, `no_branch`, `folder_dirty`, `claim_base`, `no_merge_base`; unknown: `repository_unreadable`, `branch_unreadable`, `status_unreadable`, `submodules_unreadable`, `claim_base_not_recorded`, `not_judged` |
| `proof` | Which line the work lands on, how that line reaches `main`, and who merges it? | `no_target`, `target_diverged`, `target_mismatch`, `no_way_to_main`; unknown: `main_unknown`, `target_missing`, `target_unknown`, `copy_unreadable`, `head_unreadable`, `line_unknown`, `fetch_failed`, `not_judged` |

Other fields:

- `ok` is true only when all three answers are yes; `verdict` is `ready`,
  `refused`, `unknown` or `error`; `message` states the answers in one line.
- `fetched` is true only when a fetch ran, and `wrote` is true when this
  run wrote: a fetch, or a renewed claim base. Both are false with
  `--no-fetch`. Either is null when a step failed part of the way, so what
  it did is not known.
- `task`: `id`, `found`, `status`, `epic`, `integration_target`,
  `criteria` (the count of acceptance criteria) and `predecessors`, each
  with `id`, `kind`, `status` and `complete`, read at `read_at` (the merge
  base of HEAD and the target when it is known, else the checkout).
- `folder`: `path`, `repository`, `main_folder`, `clean` and `changes`: uncommitted files plus changed submodules (new commits, changed or untracked files, whatever their `ignore` setting says). When either cannot be read, `clean` and `changes` are null and `place` is unknown, never yes.
- `branch`, `target_branch`, `way_to_main` (`pull_request` into `main`, or
  `epic_line` for a line bound by the records on `main`), `merge_role`
  (`operator` for `main`, `lead` for an epic line) and `main_merge_role`
  (`operator`).
- `target` and `main`: `known`, `ref`, `commit`, `remote`, `updated_at`
  (the time in the newest reflog entry), `last_fetch_at` (the time the
  `FETCH_HEAD` file was written), `last_fetch_named_it`, `age_seconds`,
  `age_basis`, `age_measured_from` and `age_problem`. CodeFlow sets no age
  limit; the caller applies its own.
  - `age_basis` is `last_fetch` only when `FETCH_HEAD` holds exactly one
    row for this branch, from the address of this remote, at the commit the
    tracking ref holds now, and no row of another remote. The age is then
    counted from the time of the `FETCH_HEAD` file, and
    `age_measured_from` is `fetch_head_file_time`.
  - Otherwise `age_basis` is `reflog` and the age counts from the time in
    the newest reflog entry (`reflog_entry_time`), which says when this
    clone last changed the ref, not when it last checked it. Without a
    reflog both are null.
  - When `FETCH_HEAD` names the branch more than once, holds rows of more
    than one remote, is cut short or is not text, the age is unknown:
    `age_seconds`, `age_basis` and `age_measured_from` are null and
    `age_problem` says why.
  - One limit remains: rows that `git fetch --append` added from the same
    remote cannot always be told from the last fetch, so the file time may
    be later than the fetch that brought this branch.
  - A local branch without a remote is dated only by its reflog.
- `planning_level` is the project's `git.work_planning`. The answers do not
  change with it: a finding the plain form only warns about is still `no`.

### Exit codes

| Exit | Meaning |
|---|---|
| 0 | `ready`: all three answers are yes |
| 1 | `refused`: at least one answer is no |
| 2 | `error`: the command could not judge, such as `--on` with `--no-fetch` |
| 3 | `unknown`: no answer is no and at least one is unknown |

A command line that clap itself refuses, such as an unknown flag given to
an older CodeFlow, exits 2 with clap's message on stderr and no document.
