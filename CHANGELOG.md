# Changelog

This file says what changes for the users of CodeFlow, newest version first. It
follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

Versions up to 4.3.0 are in the [archive](CHANGELOG-ARCHIVE.md), unchanged.

## Errata

- 2026-12-23, 4.2.0: two notes under "Fixed" promise more than the program
  does. The guards wait 8 seconds only for the Git calls that carry a reading
  deadline; every other Git call can run until the guard's own limit of 20
  seconds ends it. In a presentation, a note you have just sent stays gone
  after a reload only once the page has the answer to the submission and the
  browser can store the draft.

## [4.4.1] - 2027-01-02

The cf-ui web parts now require Node 26.15.1 instead of Node 26.4.0, twelve
managed agent texts are shorter without losing duties alongside repairs to
`cf-develop`, `cf-review` and `cf-ship`, and short workflow, gate, test and
helper time limits are raised so loaded machines do not time out healthy work.
Run `codeflow update` to pick up the updated managed texts and cf-ui package
files. The known limitations listed under 4.4.0 ("Known limits until 4.4.1"
and "Known in 4.4.0, planned for 4.4.1") still apply in 4.4.1 because those
fixes are not in this release.

### Security

<!-- codeflow:release-impact patch -->
- **The cf-ui web parts name Node 26.15.1 instead of 26.4.0, which has known
  flaws.** Existing adopters who took the `web` part receive the updated
  package files and manifest checksum on `codeflow update`.

### Changed

<!-- codeflow:release-impact patch -->
- **Twelve managed agent texts are shorter while keeping every duty, and
  `cf-develop`, `cf-review` and `cf-ship` repair probe reruns, review rounds
  and line-landing checks.** The managed templates, rules, skills, baselines
  and manifest are refreshed together for 4.4.1.

### Fixed

<!-- codeflow:release-impact patch -->
- **Short workflow, gate, test and helper time limits are raised so loaded
  machines do not time out healthy work.** GitHub workflow jobs use at least
  twice their longest measured run and three times the median, local test and
  helper waits sit at 60 seconds or higher while keeping written performance
  requirements and timeout-under-test checks intact, and `ui/skill/scripts/test_check.py`
  renames its temporary-file test variable so it does not trigger secret-file
  checks.

[4.4.1]: https://github.com/sathyassn/codeflow/compare/v4.4.0...v4.4.1

## [4.4.0] - 2026-12-31

CodeFlow closes a task once its reviewed work is on the default branch and
shows which checks stopped work and how often. A repository can choose the
shared design `cf-ui`, and `codeflow update --plan` shows what an update
would change before it does. An unsent review is kept, and `git.pr_one_task`
defaults to blocking in new projects while existing projects keep theirs.

### Added

<!-- codeflow:release-impact minor -->
- **`codeflow board export` writes the state of the work of a repository as
  one JSON document (`board/v1`).** The document holds the goal, the
  deliveries in order, the epics and the tasks. The state of each task is
  calculated from Git, the local test runs, the review records and, when
  online, the host's pull requests and checks. No field in the document is
  written by a person or an agent. A source that is missing or older than
  24 hours gives `unknown` with its reason. A task whose record is complete
  but whose work is not found on `main` is marked `not_proven`. The same
  repository at the same commit gives the same bytes with `--offline`, and
  the document carries a SHA-256 digest of its canonical form. See
  `docs/architecture/work-boards.md`.

<!-- codeflow:release-impact minor -->
- **Another program can ask `codeflow work start` whether a task may start,
  without a fetch or a write.** `--no-fetch` judges from what the clone
  holds and changes nothing: no fetch, claim, lock, cache, file or ref. It
  reports how old the copies of the target and `main` are. `--json` prints
  one `work-start/v1` document on stdout for every answer, a refusal
  included, answering three questions (delivery, place and proof) with yes,
  no or unknown, each with its reason and the next command. Exit codes: 0
  ready, 1 refused, 2 error, 3 unknown. Arguments the command cannot parse
  print its usage on stderr instead, with no document, and exit 2. Without
  either flag, `work start` behaves as before. See `docs/cli.md`, "Asking
  work start from another program".

<!-- codeflow:release-impact minor -->
- **A repository can choose the shared cf-ui design.** Set
  `parts = [...]` under `[ui]` in `.codeflow/project.toml` to any of
  `"skill"`, `"web"` and `"terminal"`. Any other value in that section gets a
  warning that lists the allowed names, and nothing of cf-ui is installed; the
  section stays as it is, so a project that used `[ui]` for something else goes
  on. Once parts are installed, a wrong value stops `init` and `update` instead,
  because taking it for "no part" would delete them. Without a `[ui]` section,
  or without its `parts` key, nothing of cf-ui is installed. `codeflow init` and
  `codeflow update` install the chosen parts:
  - `"skill"` installs the `cf-ui` skill at `.claude/skills/cf-ui/SKILL.md`
    and `.agents/skills/cf-ui/SKILL.md`, and its references, page templates
    and scripts (`check.py`, `new.py`, `look.py`, `bundle.py`,
    `theme_css.py`) under `.codeflow/ui/cf-ui/`;
  - `"web"` installs the board and parts sources under `.codeflow/ui/`
    (`board/`, `parts/`, `package.json`, `tsconfig.json`, `MANIFEST.json`);
  - `"skill"` or `"web"` installs the look under `.codeflow/ui/look/`: the
    style sheets, script, fonts, icons and example data;
  - any of the three installs the sign and state tables
    `.codeflow/ui/look/terminal.json` and `.codeflow/ui/look/states.json`.

  `codeflow update` keeps these files current. When you have changed one and
  the shipped version changed too, update keeps your file and writes the new
  version beside it as `<file>.new`; later updates stop until you resolve
  it. The two `cf-ui` skill files are merged instead, and get a `.new` only
  when the merge conflicts. Limit: at the
  minimal tier the `cf-ui` skill itself is not installed yet; `"skill"`
  there installs only the look and the two tables.

<!-- codeflow:release-impact minor -->
- **The session guidance names cf-ui only where the repository chose it.**
  The rules shown again after a compaction, a resume or a fork list the
  `cf-ui` skill only when `[ui] parts` in `.codeflow/project.toml` chose
  it. A wrong value there is reported first, and the usual guidance
  follows as if no part were chosen.

<!-- codeflow:release-impact minor -->
- **`codeflow report checks` shows which checks stopped work, how often, and
  what recorded test runs cost.** Over the last 14 days, or `--since` and
  `--until`, it counts the stops of each rule from the refusals ledger,
  whether a hook or a guard stopped the work, and repeats within ten
  minutes, and sums the local gate run records. Harm prevented, the last
  real find and whether a stop was right are shown as `not known`. `--json`
  prints the `checks/v1` document. The command only reads and always exits
  0 for what it finds.
  - `--json` is valid JSON for every value, also when a rule or plane holds
    a hidden character.
  - Only the marker that recording began dates the refusals log for this
    report; a log with refusals but no marker is `partial`, its start
    `not known`.
  - A refusal whose rules are missing or damaged counts under
    `rule not named`.
  - The day of a test run is the start time the run recorded, never the
    file's time; a record without one counts under `day_not_known`.
  - A run without target durations makes the time `not known`, never 0.
  - A date that is no calendar date is refused, naming it.

<!-- codeflow:release-impact minor -->
- **The edit guard warns when a session edits a file in another work folder.**
  An edit by a file tool in another worktree of the same repository, or in its
  main folder, is made and named, with the same file in the session's own
  folder, such as `.worktrees/w/src/new.rs` for an edit of `src/new.rs` in the
  main folder. A session in the main folder that edits a file in a linked
  worktree gets the warning too. To refuse such edits, set
  `git.other_checkout_writes` to `"block"` under `"git"` in
  `.codeflow/policy.json`, once every `codeflow` you run and pin is 4.4.0 or
  later: an older one refuses a policy file that names the key. The rule covers
  file tools only; a shell command that writes into another worktree is held
  only by a sandbox that confines writes to the session's folder. Repositories
  whose settings predate the edit guard's hook entry get it with
  `codeflow update`.

<!-- codeflow:release-impact minor -->
- **CodeFlow closes a finished task when its reviewed work is on the
  default branch.** `codeflow work settle --write` closes a task by itself
  only when its record has one filled acceptance block and no open line,
  the reviewed commit is on the default branch, and the reviewed change is
  still there. It writes status `complete` and a Closeout item
  `- landed: <commit> on <target>, <day>`. A complete task with an
  `Open: AC-n: <why>` line opens again, and an epic closes when its tasks
  are closed and `epic status` accepts the close. Every other task with
  work that names it gets one line: close it or write what is open.
  Nothing is refused for a wrong state: `codeflow validate` reports it as a
  note, and the landing hooks print one line for each named task that is
  open with no open line, and write no record. A task is named by
  `(TSK-NNN)` in a commit subject, a `Task:`, `Tasks:` or `Refs:` line, or
  a merged task branch; a plain mention names nothing. CodeFlow 4.3.0 and
  older write nothing: their `work next` shows
  such a task as "merged but not closed".

<!-- codeflow:release-impact minor -->
- **A task left open for lack of a current review says how to close it.**
  When no current review names the reviewed result, the reason CodeFlow
  gives for leaving the task open ends with "review the landed result
  again"; a new review of the landed result lets it close.

<!-- codeflow:release-impact minor -->
- **`codeflow update --plan` shows what an update would add, change, delete or
  keep in your project, and writes nothing.** Add `--json` for scripts; the plan
  is for the version of the binary you run, and for another version it names the
  binary to use.

<!-- codeflow:release-impact minor -->
- **`codeflow task close` closes open tasks whose Closeout acceptance block
  passes completion checks.** It checks the whole batch before writing any
  record, prints each refusal beside its task id, and exits 1 if any task is
  refused.

<!-- codeflow:release-impact minor -->
- **`codeflow status --closures` lists open tasks with landing evidence or an
  unresolvable integration line.** Using merge history and host checks, it
  shows which tasks can close, which landed on their line, and why any other
  listed task stays open.

### Changed

<!-- codeflow:release-impact minor -->
- **Work runs by its order and needs, not by a planned day.** The shipped templates, rules and skills say: ready work starts at once, an estimate is agent hours left, and a day stands only where the user or an outside party sets it, with who set it named. A deferred repair names an owner, a date and a follow-up task, and the epic estimate gives the remaining hours, the order and any outside dates in place of a milestone date.

<!-- codeflow:release-impact minor -->
- **`codeflow validate --docs` warns when a new record plans by a day of its own.** An open task or epic created from 27 December 2026 whose `## Estimate` holds a milestone date, or a day that names nobody who set it, gets a warning with the form to use. Only a real calendar day counts, each day needs its own source, and the warning shows the line without its HTML comment. Older records give the same result as before.

<!-- codeflow:release-impact minor -->
- **`codeflow orient` names the oldest open task of a line instead of its age in days.** The note about a task record without a creation date is gone.

<!-- codeflow:release-impact minor -->
- **Integration-line landings use targeted and quick tests, while every merge
  to `main` owes the full test on the exact version merged.** The shipped
  rules, skills, rows and guides separate three runs: before a merge to `main`,
  run the full test locally or by manual start on exactly the version merged
  and name its result in the pull request (the shipped GitHub workflow
  `codeflow-ci.yml` runs `essential` on pull requests and `full` nightly or on
  manual dispatch); before a landing on an integration line, targeted tests and
  `codeflow test --mode quick` with the candidate's own checks (`codeflow
  integrate` or hosted line checks) are enough; and the long suites run at
  night. Evidence counts only for the exact version it ran on.

<!-- codeflow:release-impact minor -->
- **`codeflow work next` now lists ready tasks with the most waiting open work
  first, after a person's mark and the feature's place, breaking ties by task
  id.** Both text output and `--json` (`waiting_tasks`) show how many open
  tasks wait on each ready task directly or through others, while blocked,
  waiting and other states keep their order.

<!-- codeflow:release-impact minor -->
- **`codeflow work next` orders ready tasks by a person's mark and by the
  feature's place before waiting work.** An epic's `place` puts its tasks
  first, smaller first, and lifts the ready work an earlier feature waits on;
  `codeflow work first TSK-NNN --by <name> --reason <text>` marks one task to
  go before everything else in the repository and `--clear` takes the mark
  away. Text and `--json` name the place, the mark and what decided it, and
  any ignored mark. The name in a mark is what the caller gives and is shown
  as such; it is not checked. A
  record that already uses `place` or `first` for something else gets a warning
  from `codeflow validate`, and the value is not read.

<!-- codeflow:release-impact minor -->
- **`codeflow work next` no longer stops at a record it cannot read.** It
  leaves the record out, names its file and why, lists the rest and exits 1
  (`skipped` in `--json`). A task record larger than 4 MiB counts as one it
  cannot read. For a record in the working tree it says the list
  may be incomplete for a target only that record names; `codeflow status`
  and the session start count the records left out in one line. The
  exit is the one 4.3.1 gave, which printed no list, so a script that reads
  the list also reads the exit.

<!-- codeflow:release-impact minor -->
- **The old `priority` field of task and epic records does not set work
  order.** As in 4.3.1, `codeflow work next` does not read it; use an epic's
  `place` or the `first` mark instead. The field stays optional on records,
  and `codeflow validate` still checks its value when present, as in 4.3.1.

<!-- codeflow:release-impact minor -->
- **Command results now start with a sign and a word.** `codeflow ci`,
  `doctor`, `validate`, `test`, `pr`, `ids`, `policy`, `integrate` and
  `orient` print each verdict as a sign beside a fixed word, from the shared
  cf-ui sign table. In a terminal the sign is a symbol in colour (for
  example `✓ Passed`, `✕ Failed`); in a pipe or a file, or when `NO_COLOR`
  is set and not empty, it is plain text with no escape codes: `ok Passed`,
  `x Failed`, `! Warning`, `- Note`. Examples of the change:
  - `codeflow ci`: `clean — …` is now `ok Passed: … check(s) passed`;
    `FAILED — N blocking, M warning(s)` is now `x Failed: N blocking, M
    warning(s)`; `N warning(s) only; proceeding` is now `! Warning: N
    warning(s) only; proceeding`;
  - `codeflow doctor`: the badges `ok`, `warn`, `note` and `FAIL` are now
    `ok Passed`, `! Warning`, `- Note` and `x Failed`;
  - `codeflow test`: `target NAME: passed` and `FAILED` are now
    `ok Passed` and `x Failed`; `codeflow pr`: `PASS` is now `ok Passed`,
    `FAIL` is now `x Failed` and `SHADOW warning` is now `! Shadow warning`.

  Exit codes and `--json` output are unchanged. A script that searches the
  human output for the old words (`clean`, `FAILED`, `PASS`, `FAIL`,
  `warn`, `note`) must search for the new plain forms, or better, read the
  exit code or `--json`.

<!-- codeflow:release-impact patch -->
- **`codeflow test` writes the time each run started into `run.json`**, as
  `started_at` in UTC. The field is new; no other field changes.

<!-- codeflow:release-impact patch -->
- **The refusals ledger is read more strictly, and `codeflow report
  ceremony` reads it the same way.**
  - Each ledger file is read only when it is a regular file of at most
    64 MiB, never through a link at the file or its `refusals/` folder and
    never waiting on a pipe or device; otherwise the ledger counts as
    unreadable.
  - A line that is not valid UTF-8 counts as one broken line and the rest
    is read; before, it made the whole ledger unreadable.
  - A refusal whose rules are damaged now counts; before, it was skipped
    as a broken line.
  - `report ceremony` still dates the ledger from its earliest valid
    event, as before; only `report checks` requires the marker that
    recording began.

<!-- codeflow:release-impact minor -->
- **A task can complete when another task or epic record changed after
  its review.** In 4.3.1, completing a task was refused when any path
  besides the task's own record changed between the reviewed commit and the
  head. Now a change to another task or epic record at its usual place
  under `project-management/`, kept as an ordinary file, is accepted when
  its acceptance criteria read the same, when the whole record was added,
  or when a record that the branch itself added after its base with the
  target is removed again. A record that the target already holds counts
  as a change when it is removed, moved or renamed, even when it keeps its
  id and its text. The same holds for a record of the target that the
  branch moved or renamed before the review and removed after it, because
  a record is known by its file name, its id and its uid at any path on
  the target, and for a standalone task that nothing depends on. Once the
  epic line carries the completion, the line is read as it stood before
  that work landed on it, so the branch's own follow-up record can still
  be removed. After a squashed landing, an intervening merge or commit
  with a pull request number on the target line's trusted first-parent
  history is not judged there; untrusted merges, untrusted commits with a
  pull request number, commits without a pull request number, and the
  completing commit itself are all judged by the same path and record
  audit. A program, a link or any other
  file there still counts. Up to the landing, a change to code, or to
  another record's criteria, still refuses completion where
  `git.work_records` is `"block"`, and warns where it is `"warn"`; what is
  not judged
  after a landing stands under the known limits. A
  reviewed pin that a later task builds on still covers only changes to
  its own record's status and Closeout.

<!-- codeflow:release-impact patch -->
- **Known limits until 4.4.1.** Some later changes are judged too
  leniently. After a squashed landing, trusted intervening merges and
  trusted intervening commits with a pull request number on the target
  line are not judged for removed target records or changes to another
  task's criteria (untrusted intervening commits and the completing commit
  itself are judged).
  After a merge landing, later merges are not judged, and in later commits
  only changes outside the planning records are. A record that the target
  added after the branch began, kept by the squash and removed later, can
  be taken for the branch's own record. In four other cases completion asks for a new
  review: when a branch removes its own follow-up record after the review
  and is then squashed; when a record of the target cannot be read; when
  the work reached the line by a fast-forward and the branch removed its
  own follow-up record; and when, after a squash, a commit without a pull
  request number changes another task's criteria.
  `codeflow work settle --write` can end with exit 0 and print `wrote` when a
  record could not be written, because the disk is full, another process holds
  the lock or the record changed. The line then also says `not written`, and in
  `--json` the entry in `written` has `"path": null`. `codeflow work release`
  stops for a worktree on another file system than the repository's Git
  folder when it has files to move aside.

<!-- codeflow:release-impact patch -->
- **Known in 4.4.0, planned for 4.4.1.** `codeflow goal show --json` and
  `codeflow goal check --json` print invalid JSON when a text they show holds
  an invisible character, such as the joiner in some emoji. The board
  counts a complete, clean full run that recorded no result per target. When
  the task's own record holds an approving review of the newest commit, the
  board can still show the task as ready to merge although a reviewer on
  GitHub asks for changes; the request on GitHub is what counts. The
  board parts of cf-ui show Done or Merged for a merge whose commit or time is
  not valid, and do not check the source it names. A question of cf-ui on a
  live page shows Saved before the service has confirmed the answer. When a
  page made with cf-ui opens at an address with a broken fragment, such as
  `#50%`, its filters and buttons do not work. A review sent while any unsent
  draft of its page is saved can pass the storage limit of the project, also
  when that draft holds other words. In a review page, a text you deleted can
  come back when the save failed and you reload. Leaving a form field after
  typing starts a second save that is not needed; if the review closes at that
  moment, the page may say that the draft is not saved although the service
  has every word. A second window that opens while another one writes
  says so only when the notes are open, and a press on the document starts no
  note there and gives no reason.
  `bundle.py` and `theme_css.py --out` of cf-ui write over an existing output
  file, and `new.py` can overwrite a file that another program makes in the
  same moment. When two
  commands change the same record in the same moment, one change can be lost.
  A file saved in the last moment before `codeflow work release` or
  `codeflow integrate` resets a worktree can be overwritten, and
  `codeflow integrate` can overwrite an ignored file whose name begins with a
  line break. These last three are the same in 4.3.1.
  One squash commit that holds two tasks' files counts for the task it names
  last, so the board and closure check can show that task as landed from the
  other task's files; look at the task's own commits before closing.
  An earlier commit that names no task counts for the task whose branch it
  stands on, so the board, closure check and `work settle` can show that task
  as landed from those files; look at the task's own commits before closing.

<!-- codeflow:release-impact patch -->
- **Before changing a name, guide or skill, find the tests that refer to it.**
  Run them before merging the change into another branch. If a build is
  unavailable, list the tests in the handover and wait for them to pass.

<!-- codeflow:release-impact minor -->
- **`git.pr_one_task` defaults to `"block"` for new projects, and `block`
  rules now stop `pre-push` under `git.test_gate_on_push` at `"warn"`, `"off"`
  or `"allow"`.** New projects receive `"pr_one_task": "block"` in
  `.codeflow/policy.json`, while existing projects that omit the key keep
  `"warn"` as in 4.3.1. `pr_one_task` judges a pull request body, so it
  counts only where `codeflow ci` classifies a pull request: in the hosted
  check of a pull request, or when `codeflow ci` is given the body
  (`--pr-body`, `--pr-body-file` or `CODEFLOW_PR_BODY`). The commit hooks and
  the push do not judge it.
  In 4.3.1, at `git.test_gate_on_push = "warn"`, a rule the project had
  explicitly set to `"block"` already stopped the push, while a rule standing
  at `"block"` by the built-in default was lowered to `"warn"` and printed; at
  `"off"` or `"allow"`, neither `codeflow ci` nor the release preflight ran.
  From 4.4.0, rules standing at `"block"` by the built-in default stop the
  push at `"warn"` too; at `"off"` or `"allow"`, `codeflow ci` over the pushed
  range still runs and its rules at `"block"` refuse, while the release
  preflight does not run then. A range check that gives no verdict (it
  cannot start, a signal ends it, or it fails with another exit code) stops
  the push too, at every level of `git.test_gate_on_push`; in 4.3.1 it
  only warned at `"warn"`. A missing required footer
  (`git.commit_required_footers`) keeps its own level at a push, as in
  4.3.1. Unless `git.commit_body` is set to `"block"`, the footer finding is
  lowered to the level of `git.commit_body`, where set, and to that of
  `git.test_gate_on_push`. So at a push it can warn, or not show at all,
  while CI still refuses it. Projects that set `git.test_gate_on_push` to
  `"warn"`, `"off"` or `"allow"` while relying on default `"block"` rules (or
  `"block"` rules skipped at `"off"` or `"allow"`) will notice this change.
  Whoever wants such a finding only printed at push sets that rule itself to
  `"warn"` and keeps `git.test_gate_on_push` at `"warn"` or `"block"`. At
  `"off"` or `"allow"`, a finding at `"warn"` of a rule the policy can set
  is not printed at all; a warning without such a key is still printed.
  Setting a rule to `"warn"` lowers it everywhere (commit hook, `codeflow
  ci` and hosted check), not only at push. The range check runs where the
  pushed range can be resolved, and is judged by the policy on the
  destination's default branch. Whether the release preflight runs
  is read from the policy the hook starts with. The four commit and hygiene
  defaults (`git.root_checkout_commits`, `git.commit_format`,
  `git.ai_attribution` and `git.commit_emoji`), unreadable pull request
  bodies, unclassified pull requests, ledger citations, `validate --docs` and
  lifecycle checks keep 4.3.1's refusal behaviour.

<!-- codeflow:release-impact minor -->
- **Acceptance criteria can be marked `(must)`.** Taking an acceptance
  criterion out of a task still needs a reason in the pull request body, as in
  4.3.1. A task pull request that takes a `(must)` mark off, or removes its own
  task's record with such criteria, gets a warning, which 4.3.1 did not give.
  All criteria keep 4.3.1's waiver requirement (a planning amendment commit
  SHA, except `(after release)` which must be `deferred`) and journey
  requirement (`journey: verified` unless `(after release)`).

<!-- codeflow:release-impact minor -->
- **A non-exempt single-task pull request with non-record changes refuses
  completing a sibling task when it also completes its own task and
  `git.work_records` is `"block"`.** When its own task stays open or
  `git.work_records` is `"warn"`, only `work.one_task` warns. When the
  sibling's record already stands on the target, `work.criteria_frozen`
  still refuses the change to it on its own, as in 4.3.1.

<!-- codeflow:release-impact patch -->
- **Prose-only repairs to task records already completed on the default branch
  keep their published completion binding.** Editing body prose outside
  frontmatter and the `Acceptance Criteria`, `Outcome`, `Blocker`, `Closeout`
  and `Reviews` sections without reopening passes without a retired remote
  home line or re-binding across an older shared base.

### Fixed

<!-- codeflow:release-impact patch -->
- **`codeflow work start`'s question and `codeflow status` no longer write the Git
  index.** libgit2 2.0 updates the index on a status read by default; both reads now
  turn that off, so a read-only question leaves `.git` unchanged and a git command
  running beside it does not meet a held `index.lock`.

<!-- codeflow:release-impact patch -->
- **A file name that is not UTF-8 is shown as its bytes (`\xff`) in the refusal log
  and the readiness list.** The messages showed a replacement character before.

<!-- codeflow:release-impact patch -->
- **The cf-ui scripts run on Windows when their output is piped.** They printed a check
  mark that the Windows encoding for a pipe cannot hold, and stopped. Projects that use
  cf-ui get the four changed scripts at their next `codeflow update`.

<!-- codeflow:release-impact patch -->
- **A presentation lock held by another process on Windows counts as in use.**
  Such a lock no longer ends retention, clearing, the service lease or the clean-up
  of staged files in an error; retention keeps the draft.

<!-- codeflow:release-impact patch -->
- **A task whose request was squashed can be closed.** The acceptance
  binding also holds when a single commit on the target's first-parent line
  names the request, changes only what the reviewed branch changed, and has
  the reviewed content in every one of those files, or when the review was
  made on the landed commit itself. Later changes by other work do not undo
  it. A squashed landing that names the task but holds other content is
  refused, naming the first file that differs, where `git.work_records` is
  `"block"`. A later commit that changes only planning records no longer
  counts against it, as long as each other task's or epic's record keeps
  its acceptance criteria the same or is added whole, and only a record
  the branch added itself is removed.

<!-- codeflow:release-impact patch -->
- **`codeflow integrate` and `codeflow init --workspace` no longer write over
  ignored files.** Git deletes an ignored file or folder when the branch it
  checks out has an entry at that place, and it keeps no copy. Both commands
  now compare the ignored files with every state they will write, before they
  change anything, and stop with the name of each one in the way, in the
  first worktree that has any. That covers
  an ignored folder where a file goes, an ignored file where a folder goes,
  an ignored link, and a name that differs only in case when `core.ignoreCase`
  is true or the file system ignores case; on macOS also a name that differs
  only in its Unicode form. Move the named files out of the working tree, or
  commit them, and run the command again.

<!-- codeflow:release-impact patch -->
- **`codeflow work release` saves patches that Git can apply, whatever your
  Git settings, and checks before the reset that it can save the work.** An
  external diff program, a text conversion, forced colour or another prefix no
  longer changes the saved patches. Before the reset, release applies both
  patches to a scratch copy and checks that they give back the staged and the
  working content exactly. It stops, with the name of each file, when ignored
  content is where the reset writes, or, on macOS and Linux, when a file the
  reset rewrites or removes carries an extended attribute, which the bundle
  does not save. Copy
  such a file out or commit the work, and run the command again. Four marks the
  system sets itself do not stop it, and the bundle does not save them either:
  the quarantine, provenance and last-used marks on macOS and the SELinux label
  on Linux. Release names each file that carries one, with its marks: as a
  warning before the reset, and in its output beside the recovery bundle. It
  cannot tell an SELinux label you gave a file from the system's default, so it
  names every label and stops for none. Before the reset, release moves every
  file the reset would rewrite and every new file it saved into a folder beside
  the recovery bundle. A file you saved again in the meantime keeps its new
  content there and is named in the output. Anything else untracked, such as an
  empty folder, stays where it is and is named too.

<!-- codeflow:release-impact patch -->
- **A spike branch outside its scope is named even when the tracking
  state cannot be read.** Before, `codeflow ci` blocked on the unreadable
  tracking state without judging the paths of a `spike/` branch. Now, when
  it can list the range, it also blocks with the spike finding, which names
  the first path outside the spike's scope. Because the task record
  cannot be read then, only findings under `docs/research/` count as
  inside the scope.

<!-- codeflow:release-impact minor -->
- **A review you have not sent is kept when the window closes, when the agent
  runs `codeflow present close`, when the agent's process ends, and when the
  computer sleeps.** The service saves your notes with their pictures, the
  verdict and the summary with the session, readable only by you, and
  `codeflow present show <session-id>` brings them back. A closed review that
  holds such a draft opens again, and the agent sees a `session_reopened`
  event in `codeflow present responses list`. The page asks before the window
  closes only while something is not saved yet, and says so when a save
  fails. A review with a saved draft is not closed for being idle. One window at
  a time saves the draft and can send or end the review; a second window
  opened only to look does not take the writing while the first one is still
  heard from. A form answer is not limited to the writing window. Once the
  writing window leaves, an unchanged read-only window refreshes from the
  saved draft and becomes editable on its own. A read-only window with
  diverging edits of its own
  keeps what it shows and waits for **Edit here**, which loads the saved
  draft and keeps the words it had not saved in a block "Not saved from this
  window" with a Copy button. When the saved draft names the review being
  sent, the service stores the review and then takes it out of the draft,
  two writes under one lock. If taking it out fails, the stored review
  stays. Sending the same review again does not store it twice, and tries
  once more to take out what is left of it in the draft.
  The raw service bundle limit is 1,150,000 bytes to accommodate draft recovery.

<!-- codeflow:release-impact patch -->
- **End review and Submit review name what would not be sent, and wait for
  your answer.** End review now sends a verdict you chose without notes, when
  that verdict needs none, where it used to drop it. Both name each form
  answer you entered and did not send; End review also waits for an answer
  on its way and names one kept for a question that changed. An open note
  with unsaved changes still holds both, as before.

<!-- codeflow:release-impact patch -->
- **A reload keeps a form answer you have not sent, and the pictures of your
  draft notes.** The answer is saved with the review draft and comes back in
  its form. When the question changed in a newer version, the page names
  your answer with its text instead of dropping it.

<!-- codeflow:release-impact patch -->
- **A closed review is no longer deleted by itself while it holds a review or
  an answer the agent has not fetched, or a draft you have not sent.** When
  the limits under `[retention]` in `.codeflow/present/config.toml` are
  passed all the same, CodeFlow keeps these reviews, and names each one it
  keeps and why when the size or count limit is passed. A review that
  another operation holds at that moment is kept too, but not named.
  `codeflow present clear` still removes what you select.

<!-- codeflow:release-impact patch -->
- **Every draft note you removed can be brought back until you send the
  review, also after a reload.** Undo brings back the last removed note each
  time you press it; before, it held only the last one, and a reload ended it.

<!-- codeflow:release-impact patch -->
- **`codeflow update` keeps files that were in place before it recorded
  them.** A file that was already in place with the shipped content when
  update or init 4.4.0 or later first recorded it now stays when it is no
  longer shipped or its `[ui]` part is dropped, and update names it once in its
  output. A file recorded by an older codeflow counts as written by
  codeflow. An update that was cut off
  before it saved its record no longer leaves files behind that a later run
  cannot remove, and dropping a file whose `.new` proposal is still open keeps
  your file and the proposal, named in the output, instead of stopping the
  update.

<!-- codeflow:release-impact patch -->
- **Last repairs before 4.4.0.** From the records and local test runs, the
  board counts only an approving review and a full test of a clean folder; a
  rejected review or a test with uncommitted changes no longer leads to
  `ready_to_merge: yes`. An approval on GitHub does not count while another
  reviewer still asks for changes, or when GitHub's list of reviews was not
  read in full. A task stays open when GitHub gives no answer about
  its pull request. `codeflow ci` without a range keeps a declared line as its
  base while that line has commits that the default branch does not hold. In
  a review page, form answers are kept only in the private draft of the review
  and not in the storage of the browser; an answer that is being sent stays in
  the draft until its own receipt arrives; what you type in a form while the
  saved draft is loading is kept, but a field that you typed in and then
  emptied again can be filled with the older saved value. When a review turns out to be stored
  already, only the words that were sent and the notes that stood in Undo with
  them are cleared; a summary or note written since then stays. `Edit here`
  keeps every unsaved note with its place, and with its picture while the
  window still holds it, also when another note has the same text; Undo brings
  it back. A summary you wrote in this window stays in the copy the tab keeps
  after `Edit here`, also when the saved draft holds a form answer. After a reload the page says that your draft was restored also when
  it holds only form answers, and names an answer whose question has changed.
  The page check of cf-ui also looks at style attributes, and
  `bundle.py` refuses a file from outside the folder of the page and the look
  folder. The look folder is the one the script finds itself or the one you
  give with `--look`, never one that only the page names.

### Security

<!-- codeflow:release-impact patch -->
- **The shell guard warns about the command forms it recognizes that end other
  sessions' programs by name.** They are `pkill`, `killall`, and a `kill`
  whose process numbers come from `pgrep`, `pidof`, `xargs` or a variable. The
  command runs and the warning names a safer form: `kill <pid>` with the number
  of a process you started written literally. That form gives no warning,
  and neither does `kill -0`, which only checks whether a process exists,
  with literal numbers or with stored ones such as `$pid` after `--`. Nor
  does `pkill -P <pid>` for the children of one process, with the number
  written literally, without `-v`, and not for `0` or `1`. To refuse these commands, set
  `security.process_kill` to `"block"` under `"security"` in
  `.codeflow/policy.json`, once every `codeflow` you run and pin is 4.4.0 or
  later: an older one refuses a policy file that names the key. The rule looks
  at the command line, not into a script file, and does not cover service
  managers such as `launchctl` or `systemctl`.

<!-- codeflow:release-impact patch -->
- **The browser checks of the docs portal start Chromium with its sandbox.**
  An adopted portal gets this at its next `codeflow update`; on a machine that
  does not let Chromium start that way, such as some Linux systems,
  `npm run browser:verify` counts that part as not run and ends with exit
  code 3.

<!-- codeflow:release-impact patch -->
- **The docs portal and its starter use js-yaml 4.3.3.** The older 4.3.2
  could use up all memory on a small YAML file (GHSA-2xrw-5p2q-h55j). Run
  `codeflow update` and then `npm run deps:install` in the portal folder; if
  you took the portal over with `codeflow portal transfer`, you update its
  packages yourself, then run
  `npm run build && node scripts/runtime-scripts.mjs dist` there.

[4.4.0]: https://github.com/sathyassn/codeflow/compare/v4.3.1...v4.4.0

## [4.3.1] - 2026-12-29

The in-session guards stop refusing three kinds of harmless commands: the text
of a message, a plain `echo $?`, and `git archive` of the local repository. A script
they read may now be up to 1 MiB large. Reading a secret file, changing a hook,
the policy or the guard, and pushing to a protected branch or another remote are
refused as before.

### Fixed

<!-- codeflow:release-impact patch -->
- **The in-session guards stop refusing some harmless commands, and allow nothing new that reads a secret, changes a hook or pushes elsewhere.** These now pass: the text of a message option such as `orca orchestration send --body` or `gh pr comment --body` when every option and positional before it is literal and listed; and plain standalone `echo $?` or `echo "$?"` with no other operand. Reading a secret file, changing a hook, the policy or the guard, pushing to a protected branch or another remote, and using another credential helper are refused as before.

<!-- codeflow:release-impact patch -->
- **`git archive` of the local repository passes, into a file or to standard output.** An archive without `--remote`, `--exec` or an unresolved option no longer draws the credential helper's refusal; `--remote`, unresolved options and `gh repo archive` are refused as before.

<!-- codeflow:release-impact patch -->
- **The size limit for a script the guard reads goes from 256 KiB to 1 MiB.** Scripts up to 1 MiB go through the same full inspection as before; a larger script is refused.

<!-- codeflow:release-impact patch -->
- **Some harmless commands remain refused in this version.** Some `sed` replacement texts that name an interpreter or look like a command, oversized recursive globs under `security.shell_startup`, `opa test -r` with a folder named `test` or a pattern matching a directory holding a secret, piped filters on an admitted push or fetch (`2>&1 | grep ... | tail -15`), dotted field accesses in inline program text (`theme.key`), `echo exit=$?` or `printf` exit-status lines outside the existing certified read-only checks, `cd ui && git apply`, a script that sets `GIT_CONFIG_GLOBAL` or `GIT_CONFIG_SYSTEM` to `/dev/null`, a `GIT_CONFIG` name that an inline program only writes as text or keeps in a comment, and a `GIT_CONFIG_COUNT` list of harmless keys remain refused as before.

[4.3.1]: https://github.com/sathyassn/codeflow/compare/v4.3.0...v4.3.1

## [4.3.0] - 2026-12-29

New projects start with a changelog, and their rules of form warn. The managed
GitHub check runs the full test at night, and mostly the short tests on pull
requests. The review page keeps notes and drafts through reloads and lost
answers. You may need to act on a missing commit footer, an `exit` in the CI
setup script, scripts that read status words, and your own audit date checks.

### Added

<!-- codeflow:release-impact minor -->
- **`codeflow update --lighter-rules` moves the rules of form your policy sets
  to `block` down to `warn`, except one it must keep, and changes nothing
  else; a plain `codeflow update` only names the rules and the command.** It
  prints one line for each rule it moves and leaves `git.commit_body` at
  `block` when a commit without a footer your project requires would otherwise
  only warn; commit the changed `.codeflow/policy.json`, which counts for CI
  once it is on a pull request's target branch and for the hooks once it is on
  the repository's default branch.

<!-- codeflow:release-impact minor -->
- **A new project starts with a changelog.** The first `codeflow init` writes an
  empty `CHANGELOG.md` and a `changelog.d/` folder, and leaves a project that
  already has release notes as it is.

<!-- codeflow:release-impact minor -->
- **`codeflow test --would-run` lists the targets a run would execute, without
  running them.** It ends with exit code 3 when there is none.

<!-- codeflow:release-impact minor -->
- **`codeflow test` warns when a target used more than half its time limit.**
  The warning names the measured time and the `timeout_seconds` to set, and the
  result of the run stays the same.

### Changed

<!-- codeflow:release-impact minor -->
- **In a new project, and in an existing project for each key its policy file
  does not set, the rules of form warn instead of refusing.** A rule set to
  `block` stays, and the commit type, AI attribution, emoji, secrets, protected
  branches and the test gate still refuse. Two keys are new,
  `git.commit_length` and `git.pr_one_task`: add them to your policy file only
  when every binary you run and pin is 4.3.0 or later.

<!-- codeflow:release-impact patch -->
- **A warning or refusal about the planning order names the record behind it.**
  It gives the record's state, the record that lists it and what to do next.

<!-- codeflow:release-impact minor -->
- **A missing required commit footer now takes the stricter level of
  `git.commit_body` and `git.commit_format`.** If your policy has `commit_body`
  at `warn` and `commit_format` at `block`, the commit and `codeflow ci` now
  refuse it; set `commit_format` to `warn` to keep the warning, which also lets
  a wrong commit type pass with a warning.

<!-- codeflow:release-impact minor -->
- **The managed GitHub check runs the full test every night, and on pull
  requests and pushes to `main` or `master` the short tests, the `essential`
  mode of your test targets.** The full test runs in their place when none of
  them would run or the pinned `codeflow` is older than 4.3.0, and a newer
  `codeflow` that cannot tell which would run fails the check. Look at the
  nightly run in the Actions tab, because a fault that only the long tests
  find shows up there.

<!-- codeflow:release-impact patch -->
- **The managed GitHub check passes only when `codeflow test` ran to its end
  and passed.** If `.codeflow/ci-setup.sh` ends with `exit`, remove it, and
  remove an `EXIT` trap in it that stops a service the tests need, because the
  trap now runs before the tests start. Only the variables the script exports
  reach the tests, and a `umask` or `ulimit` it sets no longer does.

<!-- codeflow:release-impact minor -->
- **`codeflow status`, `work next`, `orient` and `estimate outcomes` show each
  state with the same words: "In progress", "Merged, not closed", "Done" and
  "Record error".** `work next` now writes `Ready: TSK-001`, and the keys in
  `--json` stay as they were, so change a script that reads the text output to
  these words.

<!-- codeflow:release-impact minor -->
- **A passed `ignoreUntil` date in `osv-scanner.toml` no longer fails the
  managed dependency audit, and a new advisory or a failed scan fails it only
  where `git.dep_audit` or `git.security_review` is `block`; both ship as
  `warn`.** The entry still applies and the job prints a
  warning; if `.codeflow/audit-exceptions.sh` checks dates in a register of your
  own, change it as the CI guide shows.

<!-- codeflow:release-impact minor -->
- **The shipped settings presets set `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE` to 50,
  so a session compacts at half of its 1M-token window.** `codeflow update`
  moves a value still equal to the last shipped default and keeps a value your
  project set.

<!-- codeflow:release-impact patch -->
- **The guard also refuses a protected file whose path a program joins from
  several texts.** It does not join the pattern of a substitution, such as
  `replace` or `re.sub`, to its replacement.

<!-- codeflow:release-impact patch -->
- **`codeflow update` stops with an error when `.codeflow/policy.json` is a
  symbolic link and the update would add keys to it.** It used to replace the
  link with a file.

<!-- codeflow:release-impact minor -->
- **`codeflow reserve` leaves room for other work.** By default it gives the
  programs it starts, Go included, a quarter of the processors as their number
  of jobs, at least one, and `--jobs` sets another number. A smaller number in
  your environment stays, and a program's own option, such as `cargo --jobs`,
  and the settings of `codeflow test` go before it.

<!-- codeflow:release-impact minor -->
- **The shipped rules say where a branch starts and how a unit of work is
  reviewed.** A branch starts from the latest `main`, the branch that
  `git.root_branch` names, or the latest head of its epic's line; a unit of
  work gets one review, one repair and one check of the repair, faults in
  privacy or security and loss of data still hold the merge, and the unattended
  pipeline builds at most twice unless `maxRework` sets another number.

<!-- codeflow:release-impact patch -->
- **The planning and test guidance gives size rules and test rules.** An epic
  is usually 3 to 8 tasks, a target date is an estimate, long tests run at
  night, and a time limit is at least twice the longest measured time.

### Deprecated

<!-- codeflow:release-impact minor -->
- **Starting a task with `codeflow work claim --on`, or on another line's head,
  still works but is no longer advised.** A later release warns about both and
  the one after it refuses them; start from the latest `main` or your epic's
  line instead.

### Fixed

<!-- codeflow:release-impact patch -->
- **The review page keeps your work through a reload.** A verdict, a summary,
  an open note and a note whose picture is still being made come back.

<!-- codeflow:release-impact patch -->
- **A review sent again after a lost answer is recorded once, unless the
  revision is newer or you withdrew a note of that review; then the draft is
  sent as a new review.** A lost answer is no longer called "Review was not
  submitted", and the page keeps your draft.

<!-- codeflow:release-impact patch -->
- **Withdrawing a note no longer takes your unsent draft with it.** A
  withdrawal, Submit review and End review now each wait until the one before
  them is answered.

<!-- codeflow:release-impact patch -->
- **End review and Submit review no longer leave out a note that is still being
  saved or written.** They wait for the save, keep an open editor and ask about
  a note you emptied.

<!-- codeflow:release-impact patch -->
- **End review sends a verdict you chose without a note, and ends the session
  only once the service has it.** If sending fails while the session is still
  open, the session and your draft stay and the page says so. The question
  before the end names what is sent, a verdict can be taken back, and "Approve
  with notes" without a note is refused as at Submit review. After a reload on
  a newer document, the page says at once, and again after later reloads, that
  your verdict for the earlier version does not count for this one, and you
  choose it again.

<!-- codeflow:release-impact patch -->
- **Notes on the review page no longer lose their text when you start another
  note, turn Comment off or remove one.** Undo brings a removed note back with
  the text that was in its editor.

<!-- codeflow:release-impact patch -->
- **A guard that has begun to refuse at its time limit no longer lets the
  command through.** One harmless command that opens a file outside the project
  is no longer refused.

<!-- codeflow:release-impact patch -->
- **When the guard refuses a script it cannot read, the message now points to
  the file-edit tool for ordinary files.** Hooks, policy and other enforcement
  files still never change that way.

<!-- codeflow:release-impact patch -->
- **The docs portal builds in a Windows folder opened by its short name, and
  with search on, its build fails when a search finds nothing on the portal's
  own pages.**

<!-- codeflow:release-impact patch -->
- **The session start, `codeflow orient`, `work next` and `status` are fast in
  a repository with many branches.** Within one run the task branches share
  one read of the history and the integration lines share another, the answers
  stay the same, and a shallow clone is as slow as before.

<!-- codeflow:release-impact minor -->
- **A target whose test passed is no longer failed because the run's lock
  records were written slowly.** The record writing has its own limit,
  `cleanup_records_seconds`, 60 seconds by default, which is the setting to
  raise on a slow disk. Past that limit the target shows "ok, clean-up not
  complete", and `cleanup_incomplete` set to `block` fails it instead.

<!-- codeflow:release-impact patch -->
- **With `fail_fast`, a run of targets one after another now stops at a target
  that exited 0 but failed its clean-up check.**

<!-- codeflow:release-impact patch -->
- **The interrupted-workflow test of the docs portal no longer fails by
  chance.** A portal you adopted gets the corrected test at its next `codeflow
  update`.

### Security

<!-- codeflow:release-impact patch -->
- **The pinned Node versions are raised to 24.24.0 and 26.15.1.**

[4.3.0]: https://github.com/sathyassn/codeflow/compare/v4.2.0...v4.3.0

## [4.2.0] - 2026-12-23

The guards now allow several harmless commands they used to refuse, and refuse
more commands whose program text names a protected file. Two steps of `codeflow
ci` are much faster on large merges. If you use the docs portal, follow the
steps under Security to replace packages with known vulnerabilities.

### Added

<!-- codeflow:release-impact minor -->
- **You can check a review receipt offline.** Run
  `codeflow review receipt-check receipt.json --head <head-sha> --base <base-sha>`
  with full commit ids; add `--strict` to make it fail when the receipt has an
  error or is for another revision.

<!-- codeflow:release-impact minor -->
- **The planning templates ask for the result a user sees, for failure cases
  and for edge cases.** You can mark each acceptance criterion `(must)` or `(can
  follow)`, and one without a mark counts as "must".

<!-- codeflow:release-impact patch -->
- **`codeflow doctor` warns when the Claude sandbox settings list Git lock
  files, which can make parallel sessions on Linux fail.** The warning says how
  to avoid this while you keep the protection.

<!-- codeflow:release-impact none -->
- **The adoption guide says how to go back to the earlier version after an
  update.**

### Changed

<!-- codeflow:release-impact minor -->
- **One guide says what to do when a check fails or an issue turns up.** Small
  faults may ship with a task, an owner and a date, while security faults and
  data loss still block.

<!-- codeflow:release-impact patch -->
- **The guard refuses more commands whose program text names a protected file,
  and this can include a harmless one.** The message says how to write a path
  outside the project so that this check accepts it.

<!-- codeflow:release-impact minor -->
- **`git apply` and `git am` accept patch files of up to 512 MiB in a guarded
  session.** The limit was 64 MiB, and a refusal now states the file's size and
  the limit.

<!-- codeflow:release-impact patch -->
- **Presentations and the docs portal have slightly different default colors.**
  This affects borders, figure lines, status colors and the dark green accent.

<!-- codeflow:release-impact none -->
- **On a private GitHub repository, `codeflow ci` needs `CODEFLOW_CI_TOKEN`, as
  it has since 4.0.0.** If you wrote or edited the workflow yourself, add it as
  "Read token for `codeflow ci`" in `docs/adoption.md` shows.

### Fixed

<!-- codeflow:release-impact patch -->
- **Several commands that only mention a protected file in a `sed` pattern or
  in printed text are no longer refused.** Commands that would change such a
  file are still refused.

<!-- codeflow:release-impact patch -->
- **You can quote file names with characters such as `#`, `*` or `[` in
  commands such as `rm`, `mv` and `cp`.** The guard used to refuse them.

<!-- codeflow:release-impact patch -->
- **`chmod -R` with redirected output is no longer mistaken for a change to a
  system folder.**

<!-- codeflow:release-impact patch -->
- **Searching a large data file with `grep` or `rg` is no longer mistaken for
  running it.**

<!-- codeflow:release-impact patch -->
- **`git grep` accepts a quoted pattern such as `'foo|suite'`.** The guard used
  to read the text after the bar as the command `su`.

<!-- codeflow:release-impact patch -->
- **For some refused searches, the guard now says how to narrow the search or
  use the search tool.** `flock --version` and `flock --help` are no longer
  refused.

<!-- codeflow:release-impact patch -->
- **The guard no longer refuses a command because another session removes its
  Git worktree at that moment.** It now skips a worktree whose `gitdir` file
  disappears while the guard reads the list.

<!-- codeflow:release-impact patch -->
- **The `work-records` and `work-checks` steps of `codeflow ci` are much faster
  on large merges.** In three tests with 20 or 100 commits and 55 new records,
  the whole command took 1 to 3 seconds instead of 10 to 50.

<!-- codeflow:release-impact patch -->
- **On Windows, an older CodeFlow version can no longer start a full test run
  before a stopped one has ended.**

<!-- codeflow:release-impact patch -->
- **`codeflow update` no longer removes the last line break of
  `.codeflow/docs-portal.json`.**

<!-- codeflow:release-impact patch -->
- **The docs portal build now fails when its search index is missing, empty or
  incomplete.** If your portal sets `pagefind: false` in `astro.config.mjs`,
  also set `SITE_SEARCH = false` in its `scripts/lib.mjs`, or its build stops.

### Security

<!-- codeflow:release-impact patch -->
- **The docs portal gets versions of `parse5`, `domutils` and
  `postcss-selector-parser` without the known vulnerabilities.** Run `codeflow
  update` and then `npm run deps:install` in the portal folder; if you took the
  portal over with `codeflow portal transfer`, you update its packages yourself.

<!-- codeflow:release-impact patch -->
- **The `codeflow` program no longer contains a `git2` version with a known
  vulnerability.** CodeFlow does not use the affected function.

[4.2.0]: https://github.com/sathyassn/codeflow/compare/v4.1.0...v4.2.0

## [4.1.0] - 2026-12-20

Reviews, tests and pull requests get new helpers: two skills and two commands
that show gaps before you ask for a review. Agents start with much shorter
instructions, the guards refuse fewer harmless commands, and long checks stop
with a message instead of hanging. One entry is marked Breaking: the agent
`cf-security-reviewer` is gone.

### Added

- **The `/cf-review` skill gives every review the same steps.** It has
  checklists for security, user interfaces, backend and data, infrastructure
  and scripts, and documents, and it also reads your project's own checks in
  `.codeflow/review-notes.md`, which updates never overwrite.

- **`codeflow test surface` shows which kinds of tests may be missing for
  changes that you have not committed.** It goes by file names and runs no
  test; the new `/cf-test` skill helps an agent choose and check the right
  ones.

- **`codeflow pr preflight` shows what is missing before you open a pull
  request.** It looks at uncommitted files, branch and commit names and the
  size of the change, with `--spec <file>` also at the task description, and
  only warns unless you add `--strict`.

- **`codeflow ids seed --keep <ID>=<commit>` decides which of two unrelated
  records keeps an id that both use.** You need it only when you register the
  ids of an existing repository for the first time.

### Changed

- **A step of `codeflow ci` that runs longer than 300 seconds now fails with a
  message instead of hanging.** Set another limit with `--step-timeout-seconds`
  or `CODEFLOW_CI_STEP_TIMEOUT_SECONDS`; the command and the push check also
  show their progress.

- **The instructions an agent loads at the start of a session are more than 40%
  shorter.** Details moved to files that the agent opens when it needs them.

### Removed

- **Breaking: the separate agent `cf-security-reviewer` is gone.** Use the
  `/cf-review` skill or the `cf-reviewer` agent, which now make its checks.

### Fixed

- **You can bring an outdated epic branch up to date with the default branch
  again, as long as it is not protected.** A push that only moves it forward to
  a commit of the default branch is no longer refused.

- **A planning branch that targets `main` is checked against `main`.** Before,
  an epic branch with the same number could be chosen instead.

- **The guards check commands with a large single-quoted text block (heredoc)
  fast enough.** The Git guard no longer takes a `>` inside a quoted and closed
  text block for writing to a file.

- **Read-only Git commands in a loop over commit ids, and checks followed by `;
  echo $?`, are no longer refused.**

- **Syntax checks such as `bash -n script.sh`, and text that only mentions a
  `GIT_CONFIG` variable, are no longer refused.** A test file under 256 KiB may
  also set `GIT_CONFIG_GLOBAL`, if the guard can see that the path lies in a
  temporary folder which the test creates and that its Git commands work only
  in a temporary repository there.

- **`git grep` accepts a search text that starts with `:(`.** The guard used to
  read it as a special file pattern.

- **You can edit a scratch file with `sed -i` when the script or the file name
  contains `{...}` or `${...}`.**

- **A `curl` command that only reads is no longer refused because its line uses
  `${#name}` or `${name%...}`.**

- **The guard no longer misreads read-only Go commands such as `go test -json
  ./...`.**

- **Git aliases inside commands such as `git submodule foreach` and `git bisect
  run` are read correctly.** Special characters in an alias no longer hide an
  option from the guard or cause a wrong refusal.

### Security

- **The guard now refuses a write to a protected file whose name is hidden by a
  line break and `$'...'` quoting.** Such a command could get past it before.

[4.1.0]: https://github.com/sathyassn/codeflow/compare/v4.0.0...v4.1.0

## [4.0.0] - 2026-12-17

The guards read an agent's commands much more strictly, and the rules on your
default branch now decide everywhere. Read the entries marked Breaking before
you update. Several test runs can share one computer, and agents can fetch and
push their own branches. This is a selection; the
[archive](CHANGELOG-ARCHIVE.md#400) has every change.

### Added

- **Agents can fetch from `origin` and push their own work branches.** First
  list the address of `origin` under `git.agent_remote_urls` on your default
  branch.

- **CodeFlow reports files that your `.gitignore` excludes and files over 1
  MiB.** A new project also refuses files over 10 MiB; an existing project can
  turn that on with `git.max_file_bytes`.

- **The secret scan before each commit can use the same gitleaks rules as CI.**
  Set `git.secret_scan_engine` to `gitleaks` and install the version that
  CodeFlow names.

- **`codeflow integrate --merge` lands a reviewed branch with a merge commit.**
  The reviewed commits stay as they are.

- **`codeflow follow` keeps a list of open promises between sessions, and
  `codeflow work status` finds work that was not saved.**

- **CI keeps the result of every test target for 7 days as a download.**
  Everyone who can read the repository's Actions runs can open it, so mark
  secret variables as `sensitive`.

- **`codeflow update --portal-only` updates only the documentation portal.**

- **In a review page, you can select words inside a figure, restore a removed
  note and end the review yourself.**

### Changed

- **Breaking: the guard refuses many commands that contain a variable, such as
  `echo "$HOME"`.** Write the value itself, or set `"text_guard": "relaxed"`
  under `security` in the policy of the default branch and fetch that branch,
  and for Claude also in the policy of the session's project; native Windows
  and retries marked as unsandboxed stay strict.

- **Breaking: a command whose program name is a variable, such as `$TOOL run`,
  can be refused even if you relaxed the guards.** Write the program name
  itself.

- **Breaking: agents can no longer start commands through `parallel`, `watch`,
  `flock` and similar programs, nor Git, `sed -i`, `rg` or `sort` through
  `xargs`, nor `sed`, `rg` or Git with `{}` through `find -exec`.** Run the
  command directly, with its files on the line.

- **Breaking: a Git command can be refused when a variable or program in front
  of it changes its settings.** Run Git without such changes, and repair Git
  configuration files that cannot be read.

- **Breaking: a command is refused when a very long or deeply nested `{...}`
  list stands in front of it.** Use an ordinary assignment such as `NAME=value`
  there.

- **Breaking: agents can no longer push to `integration` branches, `main`,
  `master` or your default branch.** A person pushes them; with
  `git.agent_push_refused_branches` you can allow agents only the `integration`
  branches.

- **Breaking: only the policy on your default branch counts, for local checks
  and for the check `commit standards` on every pull request.** Move exceptions
  there, run `git remote set-head origin -a` where a refusal asks for it, and
  give a manual `codeflow ci` another policy than that of its base with
  `--policy-from`.

- **Breaking: `codeflow ci` needs a token to check a pull request in a private
  GitHub repository.** `codeflow update` brings the workflow that passes it; in
  a workflow of your own, set `CODEFLOW_CI_TOKEN`.

- **Breaking: `codeflow ci` and the push check refuse a clone without its full
  history.** Run `git fetch --unshallow`, or set `fetch-depth: 0` in CI.

- **Breaking: `codeflow ci` can ask whether you check a pull request or a
  landing.** Add `--into <branch>` for a pull request or `--line-tip <branch>`
  for a landing on an epic branch, and set `CODEFLOW_PR_BODY` for
  `ci-generic.sh` outside a pull request.

- **Breaking: a pull request is refused when it removes a criterion without a
  reason or names a task that has no record.** Give the reason in its text, and
  land the record first or name the task in the branch.

- **Breaking: a documentation portal that you took over yourself needs the new
  script list.** Copy `scripts/runtime-scripts.mjs` from the starter, then run
  `npm run build && node scripts/runtime-scripts.mjs dist`.

- **Breaking: a push no longer runs your tests or `codeflow validate --docs`.**
  Run `codeflow test --mode quick` yourself before you ask for a review.

- **Test runs in several folders and projects now run at the same time.** They
  share the processor and memory; a target with `host_exclusive: true` still
  runs alone.

- **A heavy test target can stop after 300 seconds without progress, and the CI
  jobs that run tests stop after 45 minutes.** Change this with
  `stall_timeout_seconds` and `timeout-minutes`.

- **In CI, a pull request runs the shorter `essential` tests when you defined
  them.** Other runs still use all tests.

- **A new task or epic must say in one line what someone can do once it is
  done.** `codeflow validate --docs` refuses an open one without this Outcome;
  older records only get a warning.

- **`codeflow task status` can ask for `--base` and `--into` when it completes
  a task.** They name the branch that proves that the work or its exception has
  landed.

- **The Claude status line shows the model, branch and used context.** CodeFlow
  no longer sets how much effort a model uses; your own setting counts.

- **Claude sessions shorten their history at 40 percent of the context
  window.** The update also changes a value of 50, so set it again if you want
  to keep it.

- **A review by any other model family counts as independent, not only one by
  Codex.** `codeflow models resolve` now needs `--author` for reviews.

- **Codex agents can only read `/tmp`.** They write temporary files to the
  folder in `TMPDIR`; set it yourself when you start such an agent by hand.

- **`codeflow remote protect` now writes its own GitHub rulesets instead of the
  older branch protection.** It never weakens a rule that exists.

### Fixed

- **The guards, Git hooks and record checks are much faster in large
  repositories.** With 175 worktrees, a guard call took about 60 instead of 250
  milliseconds.

- **A slow Git server no longer causes a refused push.** You can set the
  waiting time with `git.remote_query_timeout_seconds`.

- **`codeflow ci` no longer runs out of memory when a pull request changes
  hundreds of records.**

- **Commands are no longer all refused when the default branch cannot be
  read.** Commands that only read, such as `git status`, work, and the message
  says how to repair the rest.

- **The guard no longer refuses several harmless commands.** Examples are `git
  branch --list` with a pattern, a search for text that looks like a path, and
  test scripts that use a temporary repository.

- **You can add CodeFlow to an existing repository in one pull request.** The
  push check no longer refuses it.

- **From this version on, `codeflow update` refuses to overwrite a project that
  a newer version set up.**

- **`codeflow update` accepts a conflict that you resolved.** Run it once more
  after you replaced the file.

- **A stopped portal build no longer blocks the next one.**

### Security

- **Breaking: files with names such as `.env`, `*.pem`, `id_rsa` or
  `credentials.json` are refused at commit and in CI.** If you need one, land
  an entry with `pattern`, `except_under` and `reason` under
  `git.blocked_names` on your default branch.

- **Breaking: a submodule or an unsafe link in place of a file that steers
  CodeFlow, such as `.gitignore` or the policy, is refused.** Put a real file
  there.

- **Breaking: tests refuse to run when `target` or the CodeFlow folder is a
  link.** Set `CARGO_TARGET_DIR` or `CODEFLOW_HOME` to the real folder.

- **Breaking: an agent's `git fetch` or `git pull` is refused when it starts
  another program or changes tags or submodules.** Only the sign-in helper of
  the GitHub CLI is allowed for `origin`; remove other such settings, or run
  the fetch yourself.

- **Breaking: the guard now also checks what you pass to `python`, `node`,
  `perl` and `ruby`.** To read a protected file, use `cat`, `jq` or `grep`.

- **Breaking: Codex agents that build can no longer open a local port or reach
  private network addresses.** Run tests that start a local server in the main
  session.

- **Every test run now runs all tests of its mode, and `--since` no longer
  shortens it.** Records of earlier runs no longer let CodeFlow skip a test.

- **A guard that finds no answer within 20 seconds now blocks the command; in
  Codex and Grok, a guard that does not start or is ended first still lets it
  through.** Claude blocks then too, with the setting `onFailure: block` that
  `codeflow update` adds and Claude Code 2.1.295 or later; Codex treats the
  changed hooks as new, so approve them again in `/hooks`.

- **The guards close several ways to change protected files or read secrets.**
  They also protect the files in which an agent program keeps its shell state,
  temporary writes refuse planted links, base branches are read by their exact
  ref, and remote branch names are printed escaped; some lines of output for
  people gained labels, so a script that reads them should use `--json` where
  the command has it.

- **An `except_under` entry of `git.blocked_names` and an `allow` entry of
  `git.protected_paths` now match only their exact spelling, case included.**
  Correct an entry that relied on another case or form.

- **A GitHub App can be the only producer whose check satisfies a required
  verdict.** Set up the App in the `codeflow-authority` environment and run
  `codeflow remote protect --check-app <id>`; with GitHub Actions alone, a
  later workflow can still satisfy a `trusted:` check.

- **The guard also protects files such as `id_rsa` in the main folder of a
  repository, and the secret scan also reads merges that Git concludes by
  itself.**

- **An agent in the Claude sandbox can no longer change the records of test
  runs.** Full test runs now need a normal terminal; remove
  `~/.codeflow/gate-runs` from your own settings if it is still there.

- **You can forbid `gitleaks:allow` comments with
  `git.secret_scan_inline_allow: never`.** First update the program and the
  version that CI uses.

- **Update reports no longer show values from your project, and messages hide
  passwords in Git addresses.**

- **The documentation portal gets fixed versions of `astro`, `vite`,
  `fast-uri`, `undici` and `css-what`.** `codeflow update` installs them.

- **The `codeflow` program contains fixed versions of its libraries, including
  SQLite, `zstd` and `tokio`.**

[4.0.0]: https://github.com/sathyassn/codeflow/compare/v3.1.1...v4.0.0

## [3.1.1] - 2026-10-13

This version removes two wrong refusals of 3.1.0. On macOS, copy the new
`codeflow` to a new file beside the old one and move it into place with `mv`;
otherwise macOS stops it, and the guards then block every command of an agent.
The [archive](CHANGELOG-ARCHIVE.md#311) has the steps for a manual `codeflow
ci`, for bots and for `.gitleaksignore`.

### Fixed

- **The guard no longer mistakes the letter `w` in a `sed` script for a command
  that writes a file.** Commands that only read or edit an ordinary file work
  again; a real write to a protected file is still refused.

- **You can complete a task again when its epic branch has moved away from
  `main`.** The push check used to stop with `work.criteria_frozen` when `main`
  did not have the task's record.

### Security

- **The workflows that CodeFlow installs now name each GitHub action by its
  exact commit, so nobody can change it by moving a tag.** Run `codeflow
  update`, resolve conflicts in the workflows, and land them.

[3.1.1]: https://github.com/sathyassn/codeflow/compare/v3.1.0...v3.1.1

## [3.1.0] - 2026-10-12

CodeFlow now runs on Windows, and its guards now really run in Grok sessions.
Pull requests are checked more strictly, so read the entries marked Breaking
before you update. Install 3.1.0 on every computer and in CI before you set one
of the new policy keys, because an older version refuses the whole policy file.

### Added

- **CodeFlow now runs on Windows.** The release has a Windows archive and a
  PowerShell installer, which 3.0.0 did not have.

- **`codeflow update --pin <version>` records the checksums of a release, and
  CI then installs only archives that match them.** Install that version
  yourself first, land the change, and then run `codeflow update` on a new
  branch.

- **CI runs your own `.codeflow/ci-setup.sh` before the tests.** Use it to
  install the tools your project needs; updates never write this file.

- **`codeflow test --only <targets>` runs only the named tests and what they
  need.** You can split one test run over several CI jobs this way.

- **`codeflow doctor --check grok` shows whether Grok can run the CodeFlow
  guards.** It names each file that needs a fix, and the fix.

- **`codeflow feedback` keeps the feedback of a project's owner in one place.**
  It is part of the full tier and writes one record per item.

- **`codeflow estimate outcomes` compares how long finished tasks took with
  their estimates.** It reads the times from Git and changes nothing.

- **A project can name who approves design work, and which model reviews an
  area every time.** Both are optional settings in
  `.codeflow/model-selection.json`.

- **The task template asks which files or documents a task delivers and where
  they go.** `codeflow validate --docs` warns about an open task that does not
  say it.

- **New guidance says how to handle a reported defect.** It covers finding the
  cause, looking for the same mistake elsewhere, and what to do when the defect
  is critical.

- **You can correct the wording of a criterion in a completed task that belongs
  to no epic, in a pull request that changes only records.** Name the task or
  its follow-up on the `Task:` line, and keep the meaning, number and order of
  the criteria.

### Changed

- **Breaking: a pull request is refused when its Summary does not start with a
  paragraph followed by a list or table.** Write it in that form, or set
  `git.pr_summary` to `warn` or `off`.

- **Breaking: a planning pull request that changes the records of several epics
  is refused until it names them all.** Write them on one line, such as `Task:
  EPC-NNN, EPC-NNN`.

- **Breaking: a pull request that completes a task needs a review row for the
  commit that the record names as `reviewed`.** Write it as `reviewer | whole
  unit at <40-character commit> | approved`; a light change may leave it out.

- **Breaking: a push is checked against the rules on the default branch, not
  the ones in your own branch.** If you change `.codeflow/policy.json`, land
  that change before the commits that need it.

- **Breaking: a push that adds a commit directly to an epic branch is
  refused.** Put the work on a task branch; the message names the command for
  it.

- **Breaking: commands that write records refuse a path that goes through a
  link.** Move the records into real folders of the repository.

- **`codeflow ci` warns when a pull request text has more than 1,000 words.**
  Change the limit with `git.pr_body_max_words`; `0` turns the warning off.

- **`codeflow remote protect` now also requires that a branch is up to date
  with its target before a merge.** Nothing changes on GitHub until you run the
  command.

- **Claude sessions shorten their history at half the context window.** To undo
  this, delete `CLAUDE_CODE_AUTO_COMPACT_WINDOW` and
  `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE` from `.claude/settings.json`.

- **Agents of different vendors now work together through Herdr by default.**
  Install Herdr to use this; the Codex plugin and tmux remain as fallbacks.

- **The model list adds Claude Sonnet 5.5 and GPT-6.1 Sol.** The main models
  stay the same.

- **In a presentation, a reviewer can comment on a named part of a figure.**
  `codeflow present check` warns about parts that have no name.

- **The guidance for agents says more about judgment.** It covers work while a
  question is open, how a reader could misunderstand a text, and whether a
  change fits the project.

- **The size guidelines for instructions and skills are now only notes.** You
  can set your own numbers in the `[reading]` section of
  `.codeflow/project.toml`.

### Fixed

- **`codeflow init` no longer hangs in a repository with many folders.**

- **A full test run works inside the Claude sandbox.** `codeflow update` adds
  the two folders it writes to.

- **A secret found on another branch no longer fails every pull request,
  because a pull request scans only its own commits.** Run `codeflow update`
  and land the workflow on your default branch; the weekly scan of the full
  history runs only from there.

- **The secret scan in CI no longer fails because of a sentence in CodeFlow's
  own files.**

- **A CI job that hangs stops after 20 or 30 minutes instead of six hours.**
  The job that runs your own tests keeps no limit.

- **The dependency check names the right file for exceptions,
  `osv-scanner.toml`.** It used to name a file that the scanner never reads.

- **`CODEFLOW_HUMAN_OVERRIDE=1` now also works for a person's commits and
  pushes to a protected branch.** The first push of `main` no longer needs
  `--no-verify`.

- **The Git guard no longer refuses `sed -i ''` on macOS or a quoted Windows
  path.**

- **Text that only contains words such as "; su" is no longer refused in simple
  `echo`, `printf`, `grep` and `cat` commands.** For other commands, the
  message says to put the text in a file and pass that file.

- **File names that are not valid UTF-8 no longer stop `codeflow test` and
  `codeflow present`.**

- **`codeflow present show` and `close` no longer fail because of another
  program or a browser that has just closed.** When the browser is still open,
  `show` says so.

- **Unrelated branches on other remotes no longer stop you from claiming a
  task.** Local branches, `origin` and the remote of the target still count,
  and `git.claim_remotes` adds others.

- **An epic branch with a commit made directly on it can land again.** First
  land an entry under `line_adoptions` in the epic record with the full commit
  id, the reason and the review.

- **A reviewed task keeps its review when you only merge the current target
  into it or complete its record.** The same holds for a branch that builds on
  a reviewed task.

- **You can complete a reopened task whose criteria changed, if it never landed
  before.**

- **Follow-up work of a task without an epic can land, together with its
  record.** Create the follow-up on a task branch.

- **An epic can be closed when a criterion was served only by cancelled tasks
  or can be checked only after the release.** Prove or waive the first in the
  acceptance block of the epic; defer the second to an open task that serves it
  and that the block lists.

- **The push check now finds a missing journey criterion.** Before, only CI
  found it, after the pull request was open.

- **`codeflow validate --docs` no longer counts merges of the target as extra
  pull requests of a task.**

- **Model evaluations start Codex and Grok 1.0.46 again.** Run `eval_kit.py
  prepare-eval-homes` from the evaluation skill once after the update.

- **`codeflow --version` no longer reports `dirty=true` for a released
  program.**

### Security

- **Breaking: the security review in CI fails when `git.security_review` or
  `git.dep_audit` is missing on the target branch.** Add both keys yourself
  (`block`, `warn` or `off`) and land them before the 3.1.0 workflow; a pull
  request can no longer lower its own check, the exceptions in
  `osv-scanner.toml` count once they have landed, and a `.gitignore` change
  cannot hide a lockfile.

- **Breaking: an exception for the secret scan counts only after it has landed
  on the target branch.** Land `.gitleaksignore` changes first, and move your
  own steps in that job after the scan.

- **Breaking: the secret scan refuses a merge of several branches at once, and
  file names that it cannot read.** Merge one branch at a time, and rewrite
  commits with names that hold a backslash, a double quote or a control
  character.

- **Breaking: an unreadable or malformed `.codeflow/policy.json` now blocks the
  hooks.** Repair or restore the file; before, the hooks used the built-in
  defaults.

- **The guards now run in Grok sessions; in 3.0.0 Grok skipped them.** Run
  `codeflow update`, then `codeflow doctor --check grok`.

- **The guards and sandboxes refuse changes to shell startup files such as
  `~/.zshrc`.** A function placed there could change what later commands do.

- **The guard now checks what `find`, `xargs` and `parallel` would change or
  delete.** It also refuses to delete a folder that holds a Git worktree; use
  `git worktree remove`.

- **The guard refuses commands such as `git branch -f main` that move a
  protected branch.**

- **The docs portal gets fixed versions of `sharp`, `postcss-selector-parser`,
  `smol-toml`, `source-map-js` and `http-cache-semantics`.** `codeflow update`
  installs them.

[3.1.0]: https://github.com/sathyassn/codeflow/compare/v3.0.0...v3.1.0

## [3.0.0] - 2026-10-02

CodeFlow now checks agents, commits and pull requests much more strictly. Work
through the entries marked Breaking first; some need repairs before you update.
New are review pages in the browser, a documentation portal and support for
Grok Build. This is a selection; the [archive](CHANGELOG-ARCHIVE.md#300) has
every change.

### Added

- **An agent can show you a plan or a comparison as a page in your browser.**
  You comment on words or on parts of a figure, and `codeflow present` brings
  your answers back to the agent.

- **`codeflow portal setup --path <dir>` adds a documentation website to your
  project.** It is optional, and `codeflow validate --portal <dir>` checks it
  against your files.

- **Grok Build gets its own settings, next to Claude Code and Codex.** Its
  guards work only from 3.1.0 on, so update to that version if you use Grok.

- **`codeflow work next` lists the tasks that are ready, and `codeflow work
  claim` reserves one.** The reservation is a branch on the server, so others
  can see it.

- **Two people can no longer give the same number to two tasks, epics or
  specs.** If your project has a server and records already, run `codeflow ids
  seed` once.

- **CI installs exactly the CodeFlow version that your project names, and
  checks the download.** There are templates for GitHub, GitLab, Bitbucket and
  other CI systems.

- **Bots such as dependency updaters can have their own rules for pull
  requests.** Describe the bot under `git.automation_profiles`.

- **`codeflow init --workspace` sets up a folder that holds several projects.**
  Each project stays a repository of its own.

- **`codeflow policy explain` describes every setting, and `codeflow policy
  show` prints the values in use.**

- **A commit message can carry a sign-off or a ticket number when you allow
  it.** Name the allowed lines in `git.commit_footer_tokens` or
  `git.commit_ticket_keys`.

- **New skills help agents to design a user interface, estimate work, edit
  texts and compare models.** They come with the standard and full setup.

- **CodeFlow warns about long dashes in new texts.** Set
  `git.policy_characters` to `block` or `off` to change that.

### Changed

- **Breaking: an older `codeflow` program refuses the new settings file and
  blocks every commit.** First land the repairs the entries below name, then
  install 3.0.0, land a pull request that only
  raises `scaffold_version` in `.codeflow/project.toml`, and then run `codeflow
  update` on a new branch.

- **Breaking: a mistake in `.codeflow/policy.json` now stops commits and CI.**
  Run `codeflow validate` and correct what it names; before, CodeFlow silently
  used its own defaults.

- **Breaking: the protection against destructive commands can no longer be
  turned off.** Set `security.dangerous_commands` to `block` or remove the key
  before you update.

- **Breaking: test settings with the coverage scope `changed_files` or with
  modes of your own are refused.** Before you update, use `per_file`,
  `per_package`, `per_module` or `global`, and in every target one or more of
  the modes `quick`, `essential` and `full`.

- **Breaking: task, epic and spec records are checked more strictly.** Before
  you update, repair what `codeflow validate --docs` reports, such as wrong
  links and finished tasks with open criteria.

- **Breaking: every pull request must name its work on a `Task:` line.** Write
  `Task: TSK-NNN` or `Task: EPC-NNN`, or any clear name if you keep no task
  records; there, a bot gets it from `task` in its profile.

- **Breaking: `codeflow ci` refuses a pull request without the required
  sections.** Fill in Summary, Changes and what `git.pr_required_sections`
  lists, Testing when you change code, and Release impact when the target is
  protected or a commit is breaking.

- **Breaking: long commit messages and messages with running text are
  refused.** Use at most 50 characters for the description, 72 for the first
  line, then an empty line and at most three `-` points of 72 characters.

- **Breaking: a commit with a forgotten conflict marker is refused.** Remove
  the marker, or give a file that needs such lines a `conflict-marker-size` in
  `.gitattributes`.

- **Breaking: a push is refused when the server does not answer or its default
  branch has no readable CodeFlow settings.** Land `.codeflow/policy.json` and
  `.codeflow/project.toml` there, and push again when the server answers.

- **Breaking: a push is now checked like a pull request and can be refused.**
  Correct what the message names; your whole test suite no longer runs at a
  push, only the targets with a `quick` mode.

- **Breaking: agents follow the settings on your default branch, not local
  edits.** Land a change of `.codeflow/policy.json` there, and run `git remote
  set-head origin --auto` if the guard cannot find that branch or uses stricter
  rules from `main` or `master`.

- **Breaking: agents can no longer use `sudo`, publish packages, push tags or
  change releases and accounts.** Do this yourself, or allow it under
  `security` in the policy and remove the matching deny rule in
  `.claude/settings.json`.

- **Breaking: an agent can no longer start another agent without a visible
  session, such as `claude -p` or `codex exec`.** Use an interactive session,
  or change `security.headless_peer_runs`.

- **Breaking: agents can no longer discard work that exists only on your
  computer or write to your global Git settings file.** Do this yourself;
  `git.discard_uncommitted` sets the rule for discarded work.

- **Breaking: agents can no longer commit on a side branch in the main folder
  of a repository.** Let them work in a separate worktree, or set
  `git.root_checkout_commits` to `warn`.

- **Breaking: agents can no longer run a deletion when the guard cannot tell
  what it deletes.** Write the path inside your project literally.

- **Breaking: agents can no longer run a changing Git command when the guard
  cannot tell which repository it changes.** Write the path literally, or start
  with `cd <path> &&`.

- **Breaking: commands that Claude runs no longer see passwords and keys, such
  as those in `~/.ssh` and `~/.aws`.** Run a command that needs them yourself.

- **Breaking: Claude Code and Codex now start with high reasoning effort.** For
  less, set `effortLevel` in `.claude/settings.json` and
  `model_reasoning_effort` in `.codex/config.toml` after the update.

- **Breaking: with task records, CI refuses a branch whose task has no valid
  record on the branch it goes into.** Land the record first; a task without an
  epic can land it together with its code, and `git.work_planning` can be set
  to `warn`.

- **Breaking: with task records, a change to your product needs a task with a
  criterion marked `(journey)`.** Add one that says what a user can do, or set
  `git.work_records` to `warn`.

- **Breaking: with task records, a pull request from an `integration/` branch
  is refused unless the branch belongs to an epic or a release, or is the root
  branch of a workspace.** Create the branch of an epic with `codeflow epic new
  --integration`.

- **Breaking: a spec can only be approved when it says that no question is
  open.** Add `open_questions: []` to its header as soon as nothing is open.

- **Breaking: the text of a finished spec can no longer be changed.** Write a
  new spec for the change.

- **Breaking: too little test coverage now fails the full test run.** Add tests
  or correct the threshold in `.codeflow/test-config.json`.

- **Breaking: only one full test run can run on a computer at a time.** Wait
  for the first one; runs with `--mode quick` or `--mode essential` are not
  affected.

- **Breaking: `codeflow ci` needs Git 2.40 or later.** Update Git where it is
  older.

- **Breaking: the GitHub workflow needs Actions runner 2.327.1 or later on your
  own runners.** Update the runner before you take over the new workflow.

- **Breaking: a portal from a test version of 3.0.0 is no longer updated when
  you changed its program files.** Before its next update, read the
  [ownership table](docs/releasing.md#portal-ownership-migration), then restore
  them or keep them with `codeflow portal transfer --confirm`.

- **The CodeFlow part of `AGENTS.md` is now a short map, and the details are in
  `.codeflow/rules/`.** If your own text names an old section such as "Git
  rules", point it to the new file.

- **A project with the `--minimal` setup now gets all hooks, the CI check and
  the guards for agents.** `codeflow update` adds them.

### Deprecated

- **The setting `human_authorization` is ignored.** It never had an effect, and
  `codeflow update` removes it.

### Fixed

- **CodeFlow tells you when it switches off hooks that you already had in
  `.git/hooks`.** It names each one and two ways to keep it.

- **A `.new` file from `codeflow update` now contains your changes too.**
  Conflict markers show where you must decide.

- **The guard no longer takes text for a command, for example in a commit
  message.** Reading the Git setting for hooks is also allowed now.

- **`git gc` works again in a project with CodeFlow hooks.**

- **`codeflow init` no longer adds an example decision to a project that has
  its own.**

### Security

- **Several gaps in the protections are closed.** `rm -r -f /` was not blocked,
  a changed file list could make `codeflow update` delete files outside the
  project, and the secret scan could miss a password next to a comment.

- **The secret scan before a commit now reads the index that `git commit -a`
  and `git commit <path>` record, and refuses the commit when it cannot read
  that index.**

- **A commit whose message only begins with `Merge` is now checked like every
  other commit.**

- **The documentation portal uses corrected versions of its libraries and needs
  Node 22.19.0 or later.** If you have a portal from a test version, run
  `codeflow update`, install its packages again from the lock file and run its
  checks.

- **CI checks the security tools it downloads before it runs them.**

- **The `codeflow` program contains corrected versions of libraries with known
  security problems.**

[3.0.0]: https://github.com/sathyassn/codeflow/compare/v2.1.0...v3.0.0

## [2.1.0] - 2026-07-12

Codex can now use the same CodeFlow skills as Claude Code. `codeflow update` no
longer loses your changes to its files, and it cleans up files that CodeFlow no
longer ships. The `v2.1.0` tag and the published source differ; the
[erratum in the archive](CHANGELOG-ARCHIVE.md#errata) says which one counts.

### Added

- **CodeFlow's skills now also work in Codex.** They are installed in
  `.agents/skills/` as well as `.claude/skills/`, and the former commands are
  now skills too.

- **The commit check points out a `BREAKING CHANGE:` or `BREAKING-CHANGE:` line
  with wrong capital letters.** Without it, a breaking change could be released
  as a minor version.

### Fixed

- **`codeflow update` keeps your changes to its files on every update.**
  Before, the second update after a merge could overwrite them without a
  message.

- **`codeflow update` removes files that CodeFlow no longer ships.** It never
  deletes a file that you changed or that belongs to you.

[2.1.0]: https://github.com/sathyassn/codeflow/compare/v2.0.0...v2.1.0

## [2.0.0] - 2026-07-03

CodeFlow 2.0.0 is a complete rewrite as one program, `codeflow`, that you
install into any repository. It shares no code with the 1.x tools, which remain
available at the tag `v1-final`. One entry is marked Breaking: `codeflow test`
has fewer options than in 1.x.

### Added

- **`codeflow init` sets up CodeFlow in any repository.** The same program also
  updates the setup, runs the tests, checks the records and finds problems.

- **One file, `.codeflow/policy.json`, holds the rules for working with Git.**
  They are checked in Git hooks, in the agent's session, in CI and by branch
  protection on the server.

- **`codeflow update` brings new versions of CodeFlow's files and merges them
  with your changes.** Files that belong to you are not touched.

- **Decisions, plans and finished work are kept as records in the repository.**
  `codeflow recall` searches them.

- **Agents can work in fixed steps: build, independent review, verify.** The
  skills `cf-delegate` and `cf-consult` pass work or a question to a model of
  another vendor.

- **There are ready programs for macOS (arm64 and x64) and Linux (x64).** A
  shell script installs them.

### Removed

- **Breaking: `codeflow test` no longer has `structural-check` and `report`,
  nor the options `--only` and `--only-tag` of 1.x.** Name your tests in
  `.codeflow/test-config.json` and choose them with `codeflow test --mode
  <mode>`.

[2.0.0]: https://github.com/sathyassn/codeflow/releases/tag/v2.0.0
