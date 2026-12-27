# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project
adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

An undated version section above the latest verified public release is pending
source state, not a claim that the version is available. The public release
records the actual publication date; published sections and their impact
annotations are frozen. A correction to a published section is a dated
erratum below, never an edit of the section.

## Errata

- 2026-12-23, 4.2.0: two notes under "Fixed" promise more than the program
  does. The guards wait 8 seconds only for the Git calls that carry a reading
  deadline; every other Git call can run until the guard's own limit of 20
  seconds ends it. In a presentation, a note you have just sent stays gone
  after a reload only once the page has the answer to the submission and the
  browser can store the draft.
- 2026-09-27, 2.1.0: the `v2.1.0` tag and the published `source.tar.gz`
  identify different commits. The published archive is the release's source;
  the tag stays where it is. See "Public version baseline" in
  `docs/releasing.md`.

## [4.3.0]

### Added

<!-- codeflow:release-impact minor -->
- **`codeflow update --lighter-rules` moves the rules of form your project has
  at `block` to `warn`.** It prints a line for each key it moves and changes
  nothing else. It says so when there is nothing to move. It leaves
  `git.commit_body` at `block` when a commit without a footer that your project
  requires would otherwise only warn, and says why. If somebody saves
  the policy file while it runs, it changes nothing and asks you to run it
  again. A person starts it;
  a plain `codeflow update` only names the rules and the command (TSK-1786).

<!-- codeflow:release-impact minor -->
- **A new project starts with a changelog.** The first `codeflow init` writes an
  empty `CHANGELOG.md` and a `changelog.d/` folder for notes that wait for the
  next version; a project that already has release notes, or was set up earlier,
  stays as it is. When an earlier `init` stopped while it wrote `CHANGELOG.md`,
  the next one completes the file. A repository still has one version and one
  changelog: a version and a changelog for each of its parts are not in this
  release.

### Changed

<!-- codeflow:release-impact minor -->
- **Claude sessions compact at 50 percent of the 1M window.** The three
  settings presets set `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE` to 50, beside
  `CLAUDE_CODE_AUTO_COMPACT_WINDOW` at 1000000, so a session on a 1M-window
  model compacts near 500K tokens. `codeflow update` moves a shared value
  still equal to the last shipped default to 50. A value your project set
  stays.

<!-- codeflow:release-impact patch -->
- **A target date in a plan is an estimate of when work ends.** The
  `cf-method`, `cf-plan` and `cf-estimate` skills and the epic and task
  templates say that ready work starts as soon as a place is free and goes
  to main when it is ready. Only another task, a taken machine or a
  person's step holds it.

<!-- codeflow:release-impact patch -->
- **`cf-plan` and the epic template give size rules for epics and tasks.**
  An epic is one outcome a named person can walk from start to end on main,
  usually 3 to 8 tasks. The first task is the thinnest path through all
  layers, and each later task adds one thing a person notices. A task never
  covers one layer only, except an interface that several tasks need first.

<!-- codeflow:release-impact patch -->
- **`codeflow update` stops with an error when `.codeflow/policy.json` is a
  symbolic link and the update would add keys to it, where it used to replace
  the link with a file.**

<!-- codeflow:release-impact patch -->
- **The guard also refuses a protected file whose path a program joins from
  several texts.** It reads joined and appended texts, the arguments of one call
  and format fields. It does not join the pattern of a substitution method,
  such as `replace`, `re.sub` or `gsub`, to its replacement. A guard does not
  replace reading a command.

<!-- codeflow:release-impact minor -->
- **A unit of work gets one review, one repair and one check of the repair.** If
  the check still finds a material fault, the work is cut smaller, or it goes
  out with an owner and a date for the repair. Faults in privacy or security
  and loss of data still hold the merge. The unattended pipeline now builds at
  most twice by default; `maxRework` sets another number.

<!-- codeflow:release-impact minor -->
- **A passed `ignoreUntil` date in `osv-scanner.toml` no longer fails the
  managed GitHub dependency audit.** The entry still applies, and the job
  prints a warning with the command that opens a task to review it. A person
  runs that command. The job reads the file as TOML and leaves anything it
  cannot read that way to the scanner. A new advisory or a failed scan fails
  the job only where `git.dep_audit` or `git.security_review` is `block`; both
  ship as `warn`, which reports them. If `.codeflow/audit-exceptions.sh`
  checks dates in a register of your own, change it as the example in the CI
  guide (`assets/base/ci/README.md`) shows. The example compares the id,
  package and version of a finding.

<!-- codeflow:release-impact minor -->
- **Rules of form warn in a new project, and the work goes on.** This covers the
  length of a commit title and body, the branch name, the sections and Summary
  of a pull request, the planning order, and one task for each pull request.
  The commit type, AI attribution, emoji, secrets, protected branches and the
  test gate still refuse. A project that has a rule at `block` keeps it, and a
  key that is missing in your policy file follows the new default. `codeflow
  update` names both cases. Two keys are new: `git.commit_length` and
  `git.pr_one_task`. Add them to your policy file only when every binary you
  run and pin is 4.3.0 or later (TSK-1786).

<!-- codeflow:release-impact minor -->
- **A missing footer from `git.commit_required_footers` has the stricter level
  of `git.commit_body` and `git.commit_format`.** A project that refused it
  still refuses it after the update. If your policy has `commit_body` at `warn`
  and `commit_format` at `block`, a missing footer is now refused at the commit
  and in `codeflow ci`, where it printed a warning before. The check before a
  push treats it as before, also for older commits. To keep the warning, set `commit_format` to `warn`,
  which also lets a wrong commit type pass with a warning (TSK-1786).

<!-- codeflow:release-impact patch -->
- **A note or refusal about the planning order names the record behind it.** It
  gives the record's state, the record that lists it, and what to do next. For
  example, it names a draft spec that an epic lists as finished input
  (TSK-1786).

<!-- codeflow:release-impact minor -->
- **`codeflow status`, `work next`, `orient` and `estimate outcomes` show each
  state with the same words.** A claimed task is "In progress", a merged one
  with an open record is "Merged, not closed", a finished one is "Done", and a
  faulty record is "Record error". `work next` now writes `Ready: TSK-001`. The
  keys in `--json`, in record files and in arguments stay as they were; a
  script that reads the text output needs the new words.

<!-- codeflow:release-impact minor -->
- **The rules now say where every branch starts: the latest `main`, or for an
  epic's task the latest head of that epic's integration line.** They no longer
  tell an agent to build on another task's reviewed branch before it lands.
  A repository whose `git.root_branch` names another branch starts from that
  branch, and an epic's task goes straight to `main` in two named cases only.
  They also say how a conflict is resolved before a task lands.
  `codeflow work claim` still allows two old starts in this version, `--on` and
  another line's head. The rules say to use neither: the release planned for
  8 January 2027 warns about both, and the release after it refuses both.

<!-- codeflow:release-impact minor -->
- **The managed GitHub check runs the full test every night, and no longer
  after every merge.** A pull request and a push to `main` or `master` run the
  short tests, the `essential` mode of your test targets. When none of them
  would run in CI, the full test still runs each time. While the pinned
  `codeflow` is older than 4.3.0, as on the pull request that raises the pin,
  the full test runs. When a newer `codeflow` cannot tell which would run, the
  check fails with the reason. The names of the checks
  stay the same. Look at the nightly run in the Actions tab, because a fault
  that only the long tests find now shows up there.

<!-- codeflow:release-impact patch -->
- **The managed GitHub check passes only after `codeflow test` ran to its end
  and passed.** If your setup script `.codeflow/ci-setup.sh` ends with `exit`,
  the check fails and says so; remove the `exit`. The script now hands only its
  exported variables to the test. An `EXIT` trap in it runs before the test, so
  a trap that stops a service the test needs has to go, and a `umask` or
  `ulimit` it sets does not reach the test.

<!-- codeflow:release-impact minor -->
- **`codeflow test --would-run` names the targets a run would execute, without
  running them.** It ends with exit code 3 when there is none.

<!-- codeflow:release-impact minor -->
- **`codeflow test` warns when a target used more than half its time limit.**
  The line names the target, the measured time and the `timeout_seconds` to
  set. The result of the run and the exit code do not change.

<!-- codeflow:release-impact patch -->
- **Three common rules for tests stand in the shipped rules.** Long tests run
  at night, a time limit is at least twice the longest measured time, and no
  test judges by the stopwatch. The shipped skills and the test settings schema
  now say that a push runs no test. Three documents and four CI templates still
  carry the old wording about pushes or the weekly run; they follow in a later
  version.

<!-- codeflow:release-impact minor -->
- **`codeflow reserve` leaves room for other work.** It hands the programs it
  starts a quarter of the processors as their number of jobs, at least one, and
  says so before the start. Give another number with `--jobs`. Go now gets the
  number too, and a smaller one in your environment stays. A program's own
  option, such as `cargo --jobs`, and the settings of `codeflow test` go before
  it.

### Fixed

<!-- codeflow:release-impact patch -->
- **A refused edit script now names the edit tool.** When `exec-guard`
  refuses a program it cannot read, such as a script whose path the shell
  fills in or one written earlier on the same line, the message says to change
  an ordinary source file with the file-edit tool. It also says that hooks,
  policy and other enforcement files never change that way. It says so first,
  before the ordinary fetch, when a script is refused because a file name could
  mean Git's own records. When several rules refuse a line that copies files
  and then runs something from the copy, both guards now name one way: run the
  commands separately. The message names the Write or Edit tool for one kind of
  refused write: the whole command is `cat` with one heredoc whose delimiter is
  quoted and one `>` to a literal path, the path names an ordinary file, and
  only the text is refused. It then lists what the session must check itself.
  An append with `>>`, a write that another command carries, and every other
  write keep their old message. The guard refuses the same commands as before.

<!-- codeflow:release-impact patch -->
- **One harmless command that opens a file outside the project is no longer
  refused by mistake.**

<!-- codeflow:release-impact patch -->
- **The docs portal builds in a Windows folder opened by its short name.** It no
  longer refuses the project's own files as uncommitted when the project is
  opened through a name such as `MYPROJ~1`.

<!-- codeflow:release-impact patch -->
- **A guard that has begun to refuse at its time limit no longer lets the
  command through.** Its check could finish while the refusal was being written
  and then end the guard with "allowed". The first answer now counts, and a
  refusal that has begun stays a refusal.

<!-- codeflow:release-impact patch -->
- **The docs portal build now also fails when all search files are there but a
  search finds nothing.** With search on, the build looks for words of the
  portal's own pages in each language, with the script the search box loads.

<!-- codeflow:release-impact patch -->
- **The review page keeps a verdict and a summary when you reload it.** They
  used to come back only if you had also saved a note.

<!-- codeflow:release-impact patch -->
- **End review and Submit review no longer leave out a note that is still being
  saved.** They now wait until the note is saved. If its picture cannot be made,
  the note is sent without it.

<!-- codeflow:release-impact patch -->
- **End review and Submit review no longer pass over a note you are still
  writing.** They now keep the editor open and say that the note is not saved
  yet.

<!-- codeflow:release-impact patch -->
- **Starting a second note while the first is being saved no longer loses the
  second one's text.** The end of a save now closes only its own editor.

<!-- codeflow:release-impact patch -->
- **The review page no longer drops the text of an open note without asking.**
  Turning Comment off or opening another note now says that the note is not
  saved yet. Text you add while the note is being saved stays in the editor, and
  a reload brings the open editor back.

<!-- codeflow:release-impact patch -->
- **A note you emptied is no longer sent with its old text.** End review and
  Submit review now ask about it first, as about any other unsaved edit.

<!-- codeflow:release-impact patch -->
- **Remove now also closes the open editor of that note.** Undo brings the note
  back with the text that was in the editor.

<!-- codeflow:release-impact patch -->
- **Sending a review again after a lost answer and a reload no longer records it
  twice.** The page keeps the number of the review with your draft. On a newer
  revision, or after you withdrew a note of that review, the draft is sent as a
  new review. If the service may lack a picture of the draft, the page keeps the
  draft and says so.

<!-- codeflow:release-impact patch -->
- **A withdrawal, Submit review and End review no longer overlap.** Each waits
  until the one before it is answered, so a note you withdraw no longer takes
  your unsent draft with it.

<!-- codeflow:release-impact patch -->
- **A lost answer is no longer called "Review was not submitted".** The page now
  says that receipt could not be confirmed and keeps your draft. A refusal still
  names its reason.

<!-- codeflow:release-impact patch -->
- **A reload no longer loses a note whose picture is still being made.** The note
  comes back without its picture.

<!-- codeflow:release-impact patch -->
- **The session start is fast in a repository with many branches.** The
  session start text, `codeflow orient`, `codeflow work next` and
  `codeflow status` walked the history of `main` again for every task branch,
  and read every work record again for each integration line and each
  dependency on another line. The branches now share one read of the history,
  the integration lines share another, and one Git process names the changed
  paths for each target. Within one such view, a record that many lines hold
  unchanged is opened, checked and parsed once; claiming and starting work
  and the `codeflow follow` commands still read every record themselves. The
  answers are the same: a shallow clone, a missing commit and anything else
  the shared read cannot settle go to the earlier check for that branch or
  line. Nothing is kept between runs. A branch that landed as a squash or a
  rebase still takes one `git cherry` process each, and a shallow clone is as
  slow as before.

<!-- codeflow:release-impact minor -->
- **A target whose test passed is no longer failed because the run's lock
  records were written slowly.** On a busy disk `codeflow test` reported
  "cleanup incomplete (exit -1)" for such a target. The record update now has
  its own limit, `cleanup_records_seconds`, 60 seconds by default, counted
  from its own start. Past that limit the target stays passed and shows "ok,
  clean-up not complete" with the process group that is left, in the summary
  and in `result.json`. Set `cleanup_incomplete` to `block` to fail it
  instead. The real exit code is reported, a failed test stays failed, and a
  target whose exit status could not be read is "not confirmed" (TSK-1812).

<!-- codeflow:release-impact patch -->
- **With `fail_fast`, a run of targets one after another now stops at a
  target that exited 0 but failed its clean-up check.** It used to look
  only at the exit code and start the next target.

<!-- codeflow:release-impact patch -->
- **Fixes a race in the interrupted-workflow test of the docs portal.** In
  `tests/adapter.test.mjs`, the stand-in child program wrote its
  ready file before it set its handler for the stop signal. When the signal
  came between the two, the child ended without its handler and the test
  failed. The child now sets the handler first. A portal you adopted gets the
  corrected test at its next `codeflow update`.

### Security

<!-- codeflow:release-impact patch -->
- **The pinned Node versions are raised.** They are now 24.24.0 and 26.15.1.

## [4.2.0]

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
- **A refused search now tells you how to write it so that it is accepted.**
  `flock --version` and `flock --help` are no longer refused.

<!-- codeflow:release-impact patch -->
- **The guard no longer refuses a command because another session removes its
  Git worktree at that moment.** It now skips a worktree whose `gitdir` file
  disappears while the guard reads the list.

<!-- codeflow:release-impact patch -->
- **On a slow or busy machine the guards refuse fewer harmless Git commands.**
  They now wait 8 seconds instead of 3 for an answer from Git, and still refuse
  the command when none comes. A guard that gives up after 20 seconds now
  first ends the Git processes it waits for. While another one is being started
  it can wait only about a tenth of a second, because the refusal must come in
  time. If that start takes longer, such as on a disk that does not answer,
  these Git processes can stay.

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
  incomplete.** It used to report success, and the published search box then
  found nothing. If your portal has its own `pagefind: false` in
  `astro.config.mjs`, its build stops after the update until you also change
  `export const SITE_SEARCH = true;` to `export const SITE_SEARCH = false;` in
  the portal's `scripts/lib.mjs`.

<!-- codeflow:release-impact patch -->
- **The docs portal's browser checks can start Firefox on macOS 27.** The
  system protects the folder of an installed Firefox, and the check's own
  Firefox waited there without end. It now gets a folder of its own.

<!-- codeflow:release-impact patch -->
- **In a presentation, a note you have just sent can no longer come back as a
  draft when you reload the page at that moment.**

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

## [4.1.0]

### Added

<!-- codeflow:release-impact minor -->
- **Unified pre-PR/MR review standard (`cf-review` / `cf-reviewer`).** Added
  the cross-family `cf-review` skill with an always-on security floor, three
  mandatory core review lenses (red-team break-it interrogation, maintainer
  perspective, and intentional development), a stack-neutral adversarial
  test-quality bar with mandatory verdict disclosure, and five trigger-loaded
  domain checklists (`security`, `frontend-ui` including the 4-lens adversarial
  domain-logic and break-it interrogation, `backend-api-data`,
  `infra-ci-scripts`, and `docs-artifacts`). Folded the former standalone
  `cf-security-reviewer` agent into `cf-review/references/security.md` and
  `cf-reviewer` so security review runs inside the single unified review pass
  with zero duplicate drift.

<!-- codeflow:release-impact minor -->
- **`codeflow ids seed --keep <ID>=<sha>` resolves conflicting unrelated records.**
  When seeding a repository without `codeflow/registry` and two unrelated
  records share an id across refs, maintainers can pass repeatable
  `--keep <ID>=<sha>` flags (full 40-hex SHA or unambiguous prefix) to record
  which introducing commit keeps the id. Locally invalid entries (unknown,
  non-conflicting, ambiguous, duplicate-conflicting, or `--map`-conflicting)
  fail closed before fetching without writing local Git state or the
  authoritative registry; refusals discovered against remote registry state
  (such as already-registered ids) leave the authoritative registry untouched
  while an online fetch may refresh local tracking state. Accepted decisions
  record manager provenance in `mapped_by` and the seed commit message, and
  leave competing records unmapped so `codeflow ids check` flags them for
  `codeflow ids retarget`.

<!-- codeflow:release-impact minor -->
- **Local PR preflight (`codeflow pr preflight`) and `cf-develop` updates.**
  Added `codeflow pr preflight` (`--strict`, `--base`, `--spec`) to report
  local pull request readiness (worktree cleanliness, branch and commit
  hygiene, diff size thresholds, optional `.codeflow/review-notes.md` line
  limits, and Markdown outcome and failure-boundary checks) as advisory
  `SHADOW` warnings by default. Updated `cf-develop` to record read specs,
  tests, call sites, and optional review-notes invariants before editing,
  verify observable outcomes and failure boundaries up front, and apply the
  workspace `hill-climbing` skill when installed.

<!-- codeflow:release-impact minor -->
- **Test surface gap reporting (`codeflow test surface`) and `cf-test` skill.**
  Added the `codeflow test surface` subcommand (with opt-in `--strict` mode) to
  scan staged, unstaged, and untracked paths, classify changed surfaces, and
  report missing test classes as JSON without running the gate. Shipped the
  `cf-test` skill across the managed scaffold and mirrors with guidance for
  fail-before/pass-after regression receipts, surface-to-test mapping,
  mock/fake fidelity checks, and local vs. CI verification boundaries.

### Changed

<!-- codeflow:release-impact minor -->
- **Tightened the `cf-review` standard into five layers and reduced
  `cf-reviewer` to a fail-closed pointer.** Reorganized `cf-review` around
  five explicit layers (mechanical and deterministic gates, goal, outcome, and
  contract, cross-cutting review and call-site tracing, adversarial review,
  and project-specific checks), adding tracker verification for every work-item
  reference and a `Ticket-check` verdict section, requiring a dedicated
  single-PR/MR deep review at each newly raised feature branch head against its
  actual target tip, and loading user-owned `.codeflow/review-notes.md` checks
  from the trusted target branch tip as add-only guidance that `codeflow
  update` preserves. Simplified `cf-reviewer` into a read-only pointer to the
  installed `cf-review/SKILL.md` standard so review rules stay in one place.

<!-- codeflow:release-impact minor -->
- **Trimmed always-loaded startup context and added tier ceilings.** Reduced
  the combined `CLAUDE.md` and `AGENTS.md` startup templates by more than 40%
  across all three tiers (Full: 20,927 to 12,534 bytes, Standard: 20,780 to
  12,386 bytes, Minimal: 15,613 to 9,027 bytes) by moving bulky procedural
  detail into on-demand references and rendering `.codeflow/rules/` moment
  pointers as bare filenames while preserving all security floors,
  tracked-work ownership and independent-review invariants. Amended ADR-0083
  and added startup byte-ceiling checks in `artifact_budget_contract` so
  shipped startup context stays within each tier budget.

### Fixed

<!-- codeflow:release-impact patch -->
- **Windows release-candidate guard and test portability (`TSK-1749`).**
  Excluded read-only Go subcommands (`list`, `test`, `vet`, `env`, `version`)
  from `conservative_read_roots` in `security/interpreter` so Go single-dash
  flags (`-json`) are not misread as POSIX archive flags containing `o` and
  `./...` is not probed as a recursive filesystem glob on Windows. Quoted
  temporary scratch paths with `shell_quote_path` and portable slashed paths
  in `git_guard` `sed_grammar_tests` so POSIX shell lexing does not strip
  Windows backslashes, and calibrated the wall-clock ceiling of
  `test_large_single_quoted_python_heredoc_evaluates_fast` to 15 seconds under
  debug, Windows, and `LLVM_PROFILE_FILE` runs while keeping the 2-second
  ceiling for release builds.

<!-- codeflow:release-impact patch -->
- **Nested Git runner bodies keep per-word quoting provenance across alias
  expansion.** When `git for-each-repo`, `git bisect run`, multi-word
  `git submodule foreach`, external `git-<name>` programs, or nested runner
  bodies (`git rebase --exec` and similar) expand a non-shell Git alias, each
  alias-expanded word is now marked literal and re-quoted through
  `requote_words` while caller arguments keep their original shell quoting
  provenance. Metacharacters in alias arguments can no longer swallow
  subsequent flags inside double quotes or falsely trigger shell command
  substitutions in `git-guard` or `exec-guard`, and live caller expansions
  stay live.

<!-- codeflow:release-impact patch -->
- **Authoritative `main` target selection for records-only `plan/EPC-NNN-*` branches.**
  When a records-only `plan/EPC-NNN-*` branch targets `main` (either based on
  `main` ahead of a competing diverged `integration/EPC-NNN-*` line or declaring
  `integration_target: "main"` on changed own-epic task records), `codeflow ci`
  (`declared_target`) and `codeflow git-hook pre-push` (`default_supersedes_base`)
  now select `main` instead of auto-binding to the diverged epic line. Ambiguous
  or conflicting own-epic task targets, mismatched non-default targets, and
  planning branches merging commits from a diverged line outside `main` fail
  closed.

<!-- codeflow:release-impact patch -->
- **Allow pure `origin/main` fast-forward sync of stale `integration/EPC-*` lines.**
  Updated `line_adoption::check_range` and `push_set` so fast-forwarding a
  stale unprotected epic integration line along `origin/<default>` passes
  `work.epic_line` and `git.test_gate_on_push` (with `--baseline-from` omitted
  when `base == head`), while direct commits outside `origin/<default>`,
  diverged lines, and real CI/record failures remain blocked (TSK-1721).

<!-- codeflow:release-impact patch -->
- **POSIX parameter expansions in `git.hook_integrity` `curl` checks.**
  Stop treating exact POSIX length (`${#var}`) and strip (`#`, `##`, `%`, `%%`)
  parameter expansions as filesystem glob write targets when used in shell loops
  with read-only `curl` commands, and scope `curl`'s current-directory write
  fallback to remote-name flags (`-O`, `--remote-name`, `--remote-name-all`)
  while keeping non-POSIX expansions and enforcement-path writes refused.

<!-- codeflow:release-impact patch -->
- **Git guard allows in-place `sed` edits on scratch files with quoted template braces.**
  `git.hook_integrity` now inspects quoted, non-splitting `sed` file operands without
  running brace, tilde, or pathname expansion, and requires 1-to-1 alignment between
  parsed shell words and `sed` arguments before relying on quote provenance (failing
  closed otherwise). This prevents false refusals on in-place `sed` edits of scratch
  files whose scripts or quoted paths contain `${...}` or `{...}` template braces,
  while continuing to refuse enforcement-path edits, script writes, backup targets,
  and shell expansions targeting repository enforcement files.

<!-- codeflow:release-impact patch -->
- **Docs-portal state trailing newline.** Restored the missing trailing EOF
  newline in `.codeflow/docs-portal.json` so
  `node scripts/design-tokens-sync.ts --check` and
  `codeflow test --only docs-portal` pass without token consumer drift
  (TSK-1725).

<!-- codeflow:release-impact patch -->
- **Heredoc guard latency and quoted-body redirect parsing (`exec-guard` and `git-guard`).**
  Indexed protected-path lookups, deduplicated literal code words, reused a
  single repository facts scope, and replaced quadratic embedded-code scanning
  in `exec-guard` so large single-quoted inline heredocs evaluate well within
  the 20-second guard deadline while still blocking protected-path references.
  Updated `git-guard` redirect scanning to skip terminated quoted heredoc
  bodies so `>` characters inside quoted data (such as HTML tags) are no
  longer misread as enforcement-file redirections, while real redirects outside
  quoted bodies, unterminated heredocs, unquoted substitutions, and shell
  heredocs remain blocked.

<!-- codeflow:release-impact patch -->
- **git-guard eliminates three `git.policy_authority` false-positive classes in executed script inspection (item 2457).**
  Plain read-only shell syntax checks (`bash -n <file>`, `sh -n <file>`, and
  `-o noexec` on POSIX/Bourne shells without `-i`, `-c`, `-l`, `+` options,
  `--rcfile`/`--init-file`, or `BASH_ENV`/`ENV` overrides) no longer trip
  `git.policy_authority`, while execution and code-running flags stay refused.
  Non-shell script inspection (`python`, `perl`, `ruby`, `node`) now tokenizes
  script bodies to distinguish actual `GIT_CONFIG*` environment writes,
  exports, shell-execution forms, and `env`/inline-code argument vectors from
  literal string mentions in comments, docstrings, assertions, denylists,
  reads, deletions, or direct argument vectors with shell execution disabled.
  Genuine test files read completely within the 256 KiB cap whose temporary
  paths have proven constructor or `test_*` fixture provenance
  (`TemporaryDirectory`, `mkdtemp`, `tmp_path`/`tmpdir`, or `mktemp` without
  untrusted parent overrides or reassignment) and whose overrides are bound to
  isolated temporary-repository `git` operations (`git init`/`git clone` and
  every receiving `git` call targeting a proven temporary directory) may set
  `GIT_CONFIG_GLOBAL` (alongside `GIT_CONFIG_NOSYSTEM`) when every override
  value is provably null (`os.devnull`, the system null device, `NUL`, or empty) or
  derived directly from a test-created temporary directory with no `..`
  traversal; oversized tests, ambiguous values, unbound `git` calls, overrides
  targeting real, home, repository, shared system temporary, or opaque paths, other
  `GIT_CONFIG*` variables, and non-test scripts borrowing test-like paths
  remain refused.

<!-- codeflow:release-impact patch -->
- **False positives in `git.hook_integrity`, `git.policy_authority`, `security.secret_reads`, and `security.text_guard` (guard batch Part 2).**
  - Proven literal `git grep` search patterns starting with `":("` (such as
    `git grep -n ":(foo)" src/`) are cleared as search text rather than
    pathspec magic, while pathspec operands after the pattern or `--` and
    unsafe pager or secret-read invocations stay blocked.
  - Multi-word prose arguments mentioning `GIT_CONFIG*` variable names without
    assignments, expansions, declarers, standalone tokens, or a shell or
    interpreter on the line, direct non-variable-setting read/print segments
    naming `HOME` or `GIT_CONFIG*` in data, and static quoted heredoc commit
    messages (`git commit -m "$(cat <<'EOF' ...)"`) no longer trip false
    guard refusals, while real writes, redirects, exports, and config
    mutations remain blocked.
  - Certified metadata-only `$(go env <KEY>)` cache and toolchain probes
    (limited to checks that cannot read file contents, with allowlisted flags,
    traversal-free non-secret literal suffixes, zero unquoted globs or tildes,
    and no environment overrides) and allowlisted check or read-only commands
    with strictly literal arguments followed by a final `; echo $?` or
    `; echo exit=$?` pass `security.text_guard` (and metadata-only probes pass
    `security.secret_reads`) without certifying content readers on unresolved
    `$(go env ...)` targets or weakening secret-path or mutation enforcement.

<!-- codeflow:release-impact patch -->
- **Contract-scan compliance in `git-guard` and `exec-guard`.**
  Resolve `curl` remote-name fallback targets in `GitWriter::places` using `"."`
  against `self.cwd` without lossy UTF-8 decoding, and route `git` spawns in
  the heredoc guard tests through `crate::git::command()` so
  `name_decode_scan` and `git_spawn_contract` pass.

<!-- codeflow:release-impact patch -->
- **Unbounded commit-range path-policy scans and silent pre-push hangs (`codeflow ci`, `pre-push`, TSK-1733 / WQ-1398).**
  Added flushed stderr step progress (`start` and elapsed completion) to
  `codeflow ci`, periodic per-commit progress during `path_policy::range_with`,
  and live stderr progress relay in the `pre-push` push-set runner so non-TTY
  pushes report progress immediately. Enforced a configurable, fail-closed
  per-step wall-clock timeout (`--step-timeout-seconds` or
  `CODEFLOW_CI_STEP_TIMEOUT_SECONDS`, default 300 seconds) across all
  verification steps and blocking input reads (`--pr-body-file`,
  `--advertisement-stdin`, `--read-release-impact`) that exits non-zero with
  step name, commits processed/total, elapsed vs limit, and remediation instead
  of hanging silently. Reduced per-commit cost in `path_policy::range_with` and
  `acceptance::read_merge` via disjoint-merge and identical/ancestor-parent
  fast paths with descendant subtree verification, direct O(depth) tree lookups
  without full-tree `index.read_tree` rebuilds, pre-compiled glob rules, and
  deterministic parallel commit scanning while preserving identical fail-closed
  path, merge, and content-rule semantics.

<!-- codeflow:release-impact patch -->
- **git-guard closes a fail-open bypass for line-continuation ANSI-C dollar-quoted redirects under `git.hook_integrity`.** Redirect target inspection now normalizes shell line continuations alongside ANSI-C and locale dollar-quoting before checking protected paths, ensuring obfuscated writes to repository enforcement files are refused. Added unit and hook-binary regression coverage for this fix alongside the already-shipped `#960` and `#953` redirect-parsing and `sed` backup-suffix behaviors.

<!-- codeflow:release-impact patch -->
- **Strict `security.text_guard` allows certified read-only Git inspection loops and exit-status checks.**
  Under `security.text_guard: strict`, compound read-only Git inspection lines
  that iterate a `for` variable over literal hexadecimal commit SHAs (such as
  `for c in <SHAs>; do git merge-base --is-ancestor $c HEAD; done` combined
  with `git diff --stat ... -- .github/workflows/`) and read-only check
  commands followed by bare `echo $?` were refused as unverified run-time
  arguments. A closed-world raw-text certifier (`strict_readonly`) now clears
  only that strict run-time-argument check when the entire line has no
  redirections, interpreters, shells, directory changes, assignments,
  substitutions, or uncertified expansions, and runs only certified read-only
  Git inspection, read-only check utilities, or bare `echo` of literal text,
  active hex-SHA loop variables, and `$?`. All write, redirect, mutating Git,
  dangerous Git option (`--output`, `--ext-diff`, `--textconv`, `--no-index`,
  `-O`, `-c`, `-C`), interpreter, directory-change, untrusted-variable, and
  secret-read protections remain strictly blocked (item 2596).

<!-- codeflow:release-impact patch -->
- **Windows build portability, guard regressions, and main-push full-gate enforcement (`TSK-1738`).**
  Resolved Windows `cfg(unix)` helper and CI step-timeout test portability
  errors, restored runner directory-change wrapping and unbraced zsh length
  expansion handling in the composed security guard, drained child pipes and
  aligned CLI documentation and contract test pins, and updated the repository
  CI workflow to run full Linux, Windows, coverage, and release gates on every
  push to `main` under unique per-push concurrency groups.

## [4.0.0]

### Added

<!-- codeflow:release-impact minor -->
- **An optional time-box profile gives each planned task a band.**
  `cf-estimate` describes the profile beside the scenario forecast: one
  clock from the claim to the later of the bound approval and the end of
  verification,
  bands by rubric grade (Easy 1 to 2 hours, Medium 2 to 4, Hard 4 to 6, Very
  Hard 6 to 8 and split before claim), and a stop rule at the band's top
  that is never a gate. The task, epic and spec templates carry optional,
  commented Estimate and Delivery size blocks; a project that leaves them
  out validates as before. `cf-plan` offers the profile once at the first
  breakdown and records a decline, and the epic close in `cf-method` writes
  the epic's outcome record on the line before its PR to main.

<!-- codeflow:release-impact minor -->
- **Planning sizes tasks by one outcome with its own proof.** `cf-plan`,
  `cf-method` and `cf-estimate` state the sizing test as guidance: siblings
  that share a cause, a code path or a proof merge, and no number caps a
  task's size or a plan's task count.

<!-- codeflow:release-impact minor -->
- **`codeflow test --config <path>` runs the gate from a named test config.**
  The run reads its targets from that file only, never from
  `.codeflow/test-config.json` or stack detection, and binds its evidence to
  that file. A missing path, a symbolic link, or a file that is not regular
  or readable is refused before any target starts. CI can run a trusted
  copy of the config against a candidate checkout this way.

<!-- codeflow:release-impact minor -->
- **Shared presentation tokens.** The presentation runtime and documentation
  portal draw themes, modes, accents, type, spacing, radii, elevation and motion
  from one generated token source. Graphite stays neutral, with deep green as
  the default accent and plum for Graphite and Sage or violet for Slate as the
  alternate accent. Token builds enforce contrast and colour separation.
  Project palette imports warn about close figure inks and recommend a shape,
  pattern or label as a second channel. The kits include shared bar and ring
  geometry that keeps small positive counts visible without changing labels.

<!-- codeflow:release-impact minor -->
- **The policy workflow can name an App as the only producer of a
  verdict.** The `codeflow-policy` workflow gains an `authority` job for
  pull requests into the default branch. It is the only job that
  references the environment `codeflow-authority`, checks out nothing and
  runs no action. When that environment holds a GitHub App (the variable
  `CODEFLOW_AUTHORITY_APP_ID` and the secret `CODEFLOW_AUTHORITY_APP_KEY`),
  one step mints the App's installation token, masked, scoped to Checks
  write on the repository and revoked when the step ends, and creates an
  `authority:` check for each verdict job on the head commit, concluded
  from that job's result. With ruleset B pinning those names to the App
  (`codeflow remote protect --check-app <id>`), this is Mode A, the only
  mode that closes forgery of a verdict check. Without the App the job
  creates no check, and the repository is in Mode B, a lower tier: every
  verdict job, and the `authority` job before it creates anything, refuses
  another producer of a trusted name that is on the head when it runs (a
  check run of that name from another workflow, event or app, a commit
  status of a `trusted:` or `authority:` name, or an API error). Mode B
  does not close forgery by a later producer: GitHub takes the newest
  check run of a name, so a workflow that runs after the verdict job can
  still satisfy a `trusted:` name pinned to GitHub Actions. `codeflow
  remote protect`, `codeflow doctor --check remote-perimeter` and the
  report line say so whenever Mode B is in force. The verdict jobs'
  read-only token gains read access to actions, checks and statuses for
  the refusal. The hosted `codeflow ci` report adds one line after the
  verdict naming the commit that judged, the check identity (the App, or
  GitHub Actions with the Mode B limit) and the default branch's host
  rules; it never changes the verdict. Migration: none for Mode B; for
  Mode A, install the App and set up the environment, then run `codeflow
  remote protect --check-app <id>`.

<!-- codeflow:release-impact minor -->
- **An epic can declare the integration line it lands on.** An epic record
  may set `parent_line: integration/EPC-NNN-<slug>`, the exact name of
  another epic's line. A task of that epic then targets the line as a task
  of the line's own epic does, in `codeflow ci`, pre-push and
  `codeflow work start`, and the line stays bound when every task on it
  belongs to a declaring epic. The declaration counts only from the
  trusted records the binding already reads (the protected branch or the
  line's `origin/<line>` tip): a `parent_line` added in the head binds
  nothing, and a head whose copy of the epic changes or removes it is
  refused, so the field is changed through a planning pull request into
  the line. A declaration that names a missing epic, another line, or a
  cancelled or archived epic binds nothing, and a task record that carries
  the field is refused. One level only: when the line's own epic itself
  declares a `parent_line`, a declaring epic's task is refused, and once
  the line's trusted records hold such a task the whole line refuses, its
  own epic's tasks and its landing included, naming the cause.
  `codeflow validate --docs` checks that the field is
  an exact epic line name, not the epic's own line, naming an epic that
  exists, and that no task record carries it.

<!-- codeflow:release-impact minor -->
- **A hosted gate run keeps each target's result where the GitHub API can
  read it.** The run record `codeflow test` writes,
  `target/codeflow-gate/<run id>/run.json`, has a new `outcomes` list: one
  entry per target the run was given, with its `name`, `state`
  (`passed`, `failed`, `stalled`, `timed_out`, `cleanup_incomplete`,
  `not_run`, `skipped_in_ci` or `skipped`) and `duration_ms`, plus the exit
  code of a target that ran and the reason for a skip. Failed, unrun and
  skipped targets are listed beside the passing ones. The record still
  holds each target's captured output, which the job log shows only for a
  failed target. The `codeflow-ci.yml` workflow CodeFlow ships now uploads
  that record after `codeflow test`, whether the gate passed or failed,
  as the artifact `codeflow-gate-<job>-attempt-<n>`, kept for 7 days. The
  upload never changes the job's result, and a gate that wrote no record
  only warns. A passing target's output, which the job log never showed,
  can now be downloaded by anyone who can read the repository's Actions
  runs, and GitHub does not mask secrets in an artifact; classify such a
  variable as `sensitive` in the target's `evidence.environment` so the
  gate redacts it. `codeflow update` merges the step into an adopter's
  edited copy of the workflow too. A gate that fails before a target runs
  lists each scheduled target as `not_run` with its error. List a run's
  artifacts with
  `gh api repos/<owner>/<repo>/actions/runs/<run id>/artifacts` and fetch
  one with `gh run download <run id> -n <name>` (issue 546).

<!-- codeflow:release-impact minor -->
- **A sync of `main` into an integration line lands without a task of its
  own.** A pull request into a line that names the line's epic
  (`Task: EPC-NNN`) is admitted as a sync when every commit it brings
  beyond the line and `main` is a two-parent merge of a commit on `main`
  whose tree is the conflict-free merge of its parents, so its net diff may
  carry `main`'s release notes. `main`'s commit is the one `--policy-from`
  names, never a ref name. A head that does not contain the line's current
  tip, a commit of its own, a resolved conflict, a merge of anything not on
  `main` or a run with no `--policy-from` is refused,
  naming the cause. The frozen-criteria and record checks still apply. A
  sync takes `main`'s version of records whose home is not the line, such
  as a task of the line's epic that targets `main`, and never changes a
  record whose home is the line.

<!-- codeflow:release-impact minor -->
- **Agents can fetch from `origin` and push their own work branches.**
  exec-guard no longer refuses the GitHub CLI credential helper
  (`gh auth git-credential`) that Git starts on `git fetch` from `origin`
  and on a push of a work branch, in closed command forms only. The
  repository must have one remote, `origin`, with an unrewritten
  `https://` URL or local path that the landed policy lists in the new key
  `git.agent_remote_urls`, and no setting that widens the call, and the
  pushed name must sit under a `git.branch_prefixes` entry and not be
  protected, the default branch, an
  integration line, a release branch or the ID registry. The guard reads
  which credential helpers Git selects for `origin`, including the empty
  `helper =` that clears earlier helpers, so a host whose system
  configuration names `osxkeychain` is admitted once `gh auth setup-git` has
  cleared it. Every other push, tag, release and account action keeps its
  refusal. See "Agent fetch and push" in `docs/policy-reference.md`.

<!-- codeflow:release-impact minor -->
- **Agent fetch and push need `git.agent_remote_urls` set.** The key is
  empty by default, which admits no remote, so a project lists its
  `origin` URL, exactly as `git remote get-url origin` prints it, in a
  reviewed policy change on its default branch before agents can fetch or
  push through the GitHub CLI helper.

<!-- codeflow:release-impact minor -->
- **Planning amendment document indexes.** Projects can declare exact document
  index files (.md, .mdx, .rst or .adoc) with `git.document_indexes`
  in policy on the target branch, enforced by the hosted check, so a planning
  amendment can register the planning home it adds. The default
  is empty; product and watched paths and existing safety exclusions still
  apply. A classification refusal names the excluded path, the admitted set
  and the declared indexes. Upgrade the pinned binary before declaring the
  new key; it is absent from the shipped policy file.

<!-- codeflow:release-impact minor -->
- **Secret-scan exemptions can land before their integration line.**
  `codeflow ci` gives a pull request changing only `.gitleaksignore` a named
  secret-scan exemption class with either `Task: EPC-NNN` or `Task: TSK-NNN`.
  An incomplete predecessor at the planning anchor no longer blocks this
  range, allowing a reviewed false-positive fingerprint to reach the trusted
  base before the line whose scan needs it (sathyassn/codeflow#139). Mixed
  ranges keep their usual classification. Deletions, type changes and mode
  changes do not qualify; the head entry must be a regular file. Such a
  range naming a task stays ordinary tracked work, and one naming an epic is
  refused. Commit, record and PR-body checks, secret scanning, security review and configured repository approvals still
  apply. The class does not change the scanner's trusted-base rule.

<!-- codeflow:release-impact minor -->
- **Closed-record redaction.** `codeflow task redact` replaces criteria and
  acceptance wording in a record-only change while preserving results and
  review provenance. It records the original record digest and a separate
  redaction review, supports superseded blocks, and works after direct
  commits on the target. The acceptance-binding remedy links to the waiver
  field and format. Earlier Git history retains the original text.

<!-- codeflow:release-impact minor -->
- **Merge reviewed heads without rebasing.** `codeflow integrate <head>
  --into <line> --merge` gates a no-fast-forward merge commit, then advances
  the local line while keeping the reviewed head and its acceptance binding
  unchanged. Merge mode runs from a linked worktree and names both branches
  in the merge subject. Rebase and fast-forward remain the default. A merge
  conflict or failed gate leaves the line unchanged. Neither mode pushes
  (TSK-293, issue 150).

<!-- codeflow:release-impact minor -->
- **A project can route dependency-audit exceptions through its own reviewed
  check.** A project that records audit exceptions in a register of its own,
  such as one with an owner, an expiry and a reason per row, commits
  `.codeflow/audit-exceptions.sh` instead of editing the managed audit step.
  When the trusted commit (the pull request's base, or the pushed commit)
  holds the hook and the audit finds advisories, the step exports that
  commit's files, runs the hook there and passes when the hook accepts every
  finding, listing each one. A pull request that adds or changes the hook or
  its register is judged by the base, so it cannot accept its own findings.
  The failure advice names the hook when it exists; without it, the advice
  and the `osv-scanner.toml` route are unchanged. Run `codeflow update` to
  receive the workflow. See `assets/base/ci/README.md`, "Project exception
  hook" (issue 149).

<!-- codeflow:release-impact minor -->
- **Ignored and large files are judged by the default branch's rules, on
  by default.** This is a public behaviour change of 4.0.0. Pre-commit
  and `codeflow ci` now judge every new or changed file with two more
  rules, read with the policy, the project settings and the `.gitignore`
  files of the policy authority, never the working tree or the change, so
  a `.gitignore` or policy edit in a change admits nothing until it lands:
  - `git.ignored_files` (default `warn`): a file the authority's ignore
    rules exclude is reported, and refused at `block`. A tracked file is
    still judged. `allow: [{path, reason}]` admits a prefix.
  - `git.max_file_bytes`: in a project a fresh `codeflow init` creates,
    which writes `file_size_rule = "refuse"` to `.codeflow/project.toml`,
    a file over 1 MiB warns and one over 10 MiB is refused. In a project
    `codeflow update` brings forward, both are report lines and nothing is
    refused; the update report says how to opt in. Setting `limit` or
    `except_under` on the default branch opts in and replaces that part of
    the default; `except_under` names directories, never a single file.

  Sizes are of the blob git records, so a Git LFS path passes by its
  pointer. A merge is judged on every file it records that no parent
  holds. A size refusal names the admission routes: Git LFS, a `limit`
  or `except_under` change on the default branch through a reviewed pull
  request, and from 4.2.0 a per-path admitted row in the exemption
  register. Neither rule judges the gate's own inputs. Set either key only
  once every binary that judges the repository, the CI pin included, is
  4.0.0 or later. The matcher is the `ignore` crate (ADR-0092).

<!-- codeflow:release-impact minor -->
- **Test gates compare against the task's declared line.** `codeflow test`
  and the pre-push quick gate can skip unchanged content checks only when a
  clean full candidate run proves the same command, mode and declared
  dependencies. Evidence includes the Git tree ID, tools, environment
  fingerprints, test membership and producer outputs. Unknown evidence
  continues to run the check and names the reason. Existing configurations
  remain valid and execute their targets until their input and dependency
  audits are declared; `--all` continues to execute every target.

<!-- codeflow:release-impact minor -->
- **The commit-time secret scan can run the pinned gitleaks rules.** With
  `git.secret_scan_engine: gitleaks`, the pre-commit hook runs the gitleaks
  release the managed CI scan pins (8.30.1) over the staged diff after the
  built-in patterns, reading the working tree's `.gitleaksignore` and
  `.gitleaks.toml`, so a match only the CI rules see is refused while the
  commit can still be reworded. The hook runs the binary only when its
  SHA-256 is the official release binary for the platform and it reports
  the pinned version; a missing, mismatched or unpinned binary refuses the
  commit at `block` and warns at `warn`. The hook never downloads it.
  `codeflow doctor --check secret-engine` reports the folders searched, the
  checksum and version found and the pin. The default, `builtin`, is
  unchanged. A staged finding's fingerprint names no commit, so a CI
  fingerprint never covers it; allowlist a known false-positive file by path
  in `.gitleaks.toml`.

<!-- codeflow:release-impact minor -->
- **Session orientation shows integration-line drift and open epics.**
  `codeflow orient` and the SessionStart digest list each line's commits
  behind the target, latest own sync or creation state, and oldest
  unlanded task age, from the refs as last fetched; orient never fetches.
  Without fetched remote lines, rows use local refs and say so. Creation stays
  unknown without ref-creation evidence; inherited history never supplies
  a sync date. `git.line_sync_interval` optionally enables reminders in
  days, default off, naming the sync route pending TSK-421. Open epics show
  how many distinct tasks have visible unlanded branch claims.

<!-- codeflow:release-impact minor -->
- **Coordination ledger and follow-ups.** `codeflow follow` keeps an
  orchestrating session's open commitments as follow-ups (`FU-NNN`) in the
  clone's common git directory (`codeflow/coord/`), shared by every worktree
  and never committed. Each follow-up is a full record with typed links, a
  stream, a holder and a next check. It closes on its own only when a
  `fulfils` link is done on its target branch, never on a feature branch.
  One append-only log takes one sequence under a lock, syncs before it
  reports success, repairs a torn tail, and turns read-only with a
  diagnostic on damage. `follow list` reads only. Free text is size-bounded
  and scanned for secrets, and no refusal echoes a secret-shaped value.
  Closing needs the task accepted on its landing line; a later check
  reopens a closure whose proof is invalidated. `follow purge` removes an
  item's text and records who purged it. Role binding is cooperative
  ownership, not authentication, and the operator role needs an
  interactive terminal. The schema is in `docs/coordination-ledger.md`.

<!-- codeflow:release-impact minor -->
- **Recovery inventory.** `codeflow work status` lists, per task, each
  worktree with uncommitted changes, unpushed commits or commits on no
  branch, and names lost work as not recoverable.

<!-- codeflow:release-impact minor -->
- **Ledger ids stay out of records.** `codeflow validate --docs` flags a
  task, epic or ADR record that cites an `FU`, `LN` or `WS` id, and
  `codeflow ci` blocks a pull request body that does. The guards refuse an
  agent's direct edit under the ledger directory.

<!-- codeflow:release-impact minor -->
- **Records state their Outcome, and epics their Deliverables.** The task
  and epic templates gain an `## Outcome` section for one line saying what
  someone can do once the work lands ("after this merges, <who> can <do
  what>"), and the epic template gains `## Deliverables`. `codeflow update`
  writes an adoption marker, `outcome_present_uids` in
  `.codeflow/project.toml`, once, listing the uid of every task and epic
  record present then; a fresh `codeflow init` writes it empty. From then
  `codeflow validate --docs` refuses an open task or epic created later
  without a filled Outcome, and warns for a listed record, which gains the
  section when next amended. A filled line has a word beyond the
  template's tokens and words in its visible text, and a template token in
  it must be in a code span: a raw `<who>` or `<do what>`, including an
  escaped, entity-encoded or respaced one, is refused. Complete, cancelled and archived records are
  never flagged, and no existing record is edited. `codeflow ci` judges the
  list against the target branch's file in every tier, so a pull request may drop listed
  uids but cannot add its own record to it or remove the marker. Without the marker every
  missing section only warns, and `codeflow doctor --check config` says
  `codeflow update` writes it. An open epic created after adoption warns
  when its Deliverables name nothing.

<!-- codeflow:release-impact minor -->
- **Selectable figure words.** Dragging across a figure label, axis name or
  legend entry creates a text note with the same quote and re-anchoring rules
  as prose. Clicking still pins the part, hovering highlights one part, and
  dragging from empty drawing space still marks an area. Offline exports keep
  native text selection and can include the stored notes.

<!-- codeflow:release-impact patch -->
- **Clearer review controls.** Captured words stay marked while a note is written and after it is saved, and note markers read as note numbers. Whole-document notes are one click away. A removed note can be restored, and Escape asks before discarding a typed note. The verdict starts unchosen and a missing verdict or required change is named at its field. A sent review stays listed, newest first, under Earlier feedback, and the header says a review was sent. Drafts and Earlier feedback share one scroll area. Phone sheets keep the captured words and the Submit button in view. Portal build tests cover the shared figure refusals and working tabs and headings.

### Changed

<!-- codeflow:release-impact minor -->
- **The per-hour pace rule is replaced by the task's band.** Where the
  time-box profile is adopted, the build row and "Planned work keeps to its
  band" in the `cf-method` lifecycle reference hold each task to its frozen
  band; in every project, a claim means work begins now.

<!-- codeflow:release-impact patch -->
- **The estimation rubric is version `codeflow-agentic-2`.** It gains
  boundary clarifications and a never-counts list; points and cuts are
  unchanged, so grades recorded under `codeflow-agentic-1` stand. A
  forecast that pins the old `rubric.md` digest reports `stale_pin` in
  `codeflow estimate check` after `codeflow update`; re-pin it to the new
  digest.

<!-- codeflow:release-impact minor -->
- **The scaffold ships a useful status line and leaves effort to each
  person (issue 351).** The shipped Claude Code status line now shows the
  model name and id, the Claude Code version, the output style, the folder,
  the git branch and the context used out of the window, with the
  percentage green below 50, yellow below 80 and red from 80. It reads the
  status JSON with `jq`; without `jq` it prints the folder and branch.
  `.claude/settings.json` no longer sets `effortLevel` and
  `.codex/config.toml` no longer sets `model_reasoning_effort`, so a
  contributor's own effort applies again (ADR-0087 supersedes ADR-0056's
  settings pin). Seat launches still pass their effort. `codeflow update`
  moves a status line still at the line CodeFlow last shipped to the new one,
  removes an effort pin still at the shipped value, keeps and reports a
  value the project changed, and no longer adds back a status line the
  project deleted. The attribution controls are still restored whenever a
  project lacks them; `hooks`, `permissions`, `sandbox` and `env` keep
  their existing merge rules. `cf-customize` says where a person sets their own line
  and effort, and how a project opts in to a shared effort.

<!-- codeflow:release-impact minor -->
- **Claude sessions compact at 35 percent of the 1M window (issue 358).**
  The shared `.claude/settings.json` now sets
  `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE` to 35 in place of 50, so a session on a
  1M-window model compacts near 350K tokens and a session limited to 200K
  near 70K. `codeflow update` moves a shared value equal to the recorded
  shipped 50 to 35, whether or not the project chose 50 on purpose; a
  project that wants 50 sets it again after the update, or a person sets it
  in `.claude/settings.local.json`, which update never touches. A value
  that differs from the shipped one stays, and the report names its key.
  The `cf-customize` context policy now states the tradeoff: per-turn input
  grows with the context carried, a lower point compacts more often, the
  point matters most for long orchestrator sessions, and detail kept only
  in the conversation may be lost, while durable records let a session
  recover when it rereads them. The value is revisited once the adopter's
  measurement is posted on issue 358.

<!-- codeflow:release-impact patch -->
- **Windows test partitions in CodeFlow's own CI.** CodeFlow's own Windows CI
  now spreads tests evenly across its 12 partitions, from refreshed
  measurements, so no partition nears its 30 minute limit. Tests the
  measurements do not cover are spread over the partitions, a check fails
  before the partitions run when the measurements have drifted from the
  suite, and a partition that ends without its report is named as not
  finished instead of reported as failing tests. This repository's CI scripts
  and data only; the `codeflow` binary and the shipped scaffold are unchanged.

<!-- codeflow:release-impact major -->
- **The default branch is the only local policy authority (4.0.0).** The
  guards and pre-commit's path checks read policy at the commit
  `refs/remotes/<remote>/HEAD` names; pre-push judges with the default
  branch the destination advertises; `codeflow ci` judges with the commit
  it is given (`--policy-from`, else `--base`), which the hosted jobs set to
  the pull request's target. An integration line, a task record or
  `git.root_branch` no longer adds path exceptions, denials or levels, and
  two task records that disagree on their `integration_target` no longer
  stop every git command. Nothing is guessed: an unset remote `HEAD`
  refuses, naming `git remote set-head <remote> -a`, instead of taking
  `origin/main` or `origin/master`; a remote `HEAD` naming a tag, a local
  branch or a short name refuses; a remote with refs but no tracking refs
  here refuses with `git fetch <remote>`; a remote that advertises no refs
  is labelled initialization and no remote is labelled local only. Telling
  those apart asks the remote with no configuration, so no configured
  command runs. When the authority holds no `.codeflow/policy.json`, the
  shipped defaults judge, in pre-push and `codeflow ci` too, never the
  working copy: an adoption pull request meets the shipped defaults,
  including the shipped PR sections, until its policy lands, and pre-push
  runs its commit checks from that default branch's tip as it does for a
  landed policy. Pre-push refuses with the fetch route when a destination
  advertises no branches but this clone still holds a tracking ref for it
  under any fetch mapping. `codeflow doctor --check policy-source` names
  the authority ref and its commit. The commit hooks still take their
  levels from the working copy until TSK-1078 lands. Migration: move any
  exception or level kept only on a line into the default branch's
  `.codeflow/policy.json` through a reviewed pull request, and run `git
  remote set-head origin <default>` once in a clone whose remote `HEAD` is
  unset, including after a new repository's first push. ADR-0091 records
  the whole content policy authority model.

<!-- codeflow:release-impact none -->
- **The guard test suite no longer depends on the host's Git state.** A
  guard test could pass on a developer machine and fail on a hosted runner
  because the guard reads the pager and editor variables of its own process,
  and the tests inherited `PAGER`, `GIT_PAGER`, `EDITOR` and the home
  directory's Git files (hosted run 41026268442). One shared helper now
  removes those from every command the `hooks_cli` tests start, points the
  system and global configuration at `/dev/null` and gives each run an empty
  home, and a new canary test shows the verdicts of a fixed set of `git log`
  lines unchanged when a pager is planted in every source. This changes test
  code only. No `codeflow` command, file, setting or release asset changes.

<!-- codeflow:release-impact none -->
- **Baseline replacement design recorded.** ADR-0090 and `SPC-015` record
  the 4.0.0 design that moves the shipped bases of every published release
  into the binary, drops the manifest digest and keeps a sparse pack for what
  the binary cannot reproduce. Records only; the change itself ships with
  TSK-1086 and TSK-1087.

<!-- codeflow:release-impact minor -->
- **Heavy test runs share the host instead of waiting for one lock.** Full
  and essential gates, heavy quick targets and `codeflow reserve` each take
  a free slot in the lock folders, so gates in several worktrees and
  projects run at once, and quick runs never wait for or skip their heavy
  targets because another run is active. The host has a job
  budget, its cores lowered to its available memory at 1 GiB per job, or
  the new `execution.host_jobs`; a run that finds more runs active than the
  budget holds starts at once with a smaller job count. Only a target that
  declares the new `host_exclusive: true` runs alone on the host, and
  `--wait-seconds` now bounds only the wait for such a target. The
  `execution.heavy_wait_seconds` setting and the waiter queue that TSK-1128
  added are gone, since no heavy run waits for another. Lock folders stay fail closed, and
  a quick run under `codeflow reserve` still uses the reserve's slot.

<!-- codeflow:release-impact major -->
- **The portal's runtime script list is version 2.** `scripts/runtime-scripts.mjs`
  now records the pre-paint script's hash for every portal theme in
  `scripts/runtime-scripts.json`, and `validate --portal` and the browser gate
  look that hash up instead of rebuilding the script. A version 1 list, an
  unknown theme or a missing hash is refused with the command to regenerate.
  Managed portals receive the new list through `codeflow update`. A
  transferred portal adopts the new `scripts/runtime-scripts.mjs` from the
  starter and regenerates the list:
  `npm run build && node scripts/runtime-scripts.mjs dist`.

<!-- codeflow:release-impact patch -->
- **CodeFlow's own policy check reuses a build that main saved.** In this
  repository's hosted pipeline, a push to main now builds the policy binary
  from main's code and saves it under a key made of the exact commit and the
  build environment, and attests it. A pull request on main runs the restored
  binary only after `gh attestation verify` authenticates it against main's
  workflow and commit; the embedded source identity check then catches a
  stale entry. Anything else rebuilds. No other run saves into main's cache,
  so integration output cannot reach it.

<!-- codeflow:release-impact none -->
- **CodeFlow's own CI gains a daily Windows run and drops a measuring job.** A
  daily run tests `main` and each active integration line at the exact commit
  it names. Pull requests into an integration line now take a reduced Windows
  tier without the twelve test partitions. The manual Linux measurement job and its
  `scripts/linux-test-results.py` are removed, since line pull requests keep
  coverage. This changes this repository's CI only. No `codeflow` command,
  file, setting or release asset changes.

<!-- codeflow:release-impact minor -->
- **Ready pull requests land together on one candidate per line.** When a
  line lands, every pull request reviewed and ready at that moment goes on
  one candidate in dependency order, with one full gate; a pull request
  that becomes ready later joins the next candidate and is never held
  behind another pull request's landing. Each line has one candidate at a
  time, and lines land in parallel. A new always rule says every change
  that goes into a repository is part of a task, made by the session that
  owns that work, and that a session seeing a needed change in work it
  does not own tells the owner. `codeflow update` rewrites the managed
  block, rules and skills.

<!-- codeflow:release-impact patch -->
- **Guard calls and git hooks stay fast in a repository with many linked
  worktrees.** One `git-guard`, `exec-guard` or `edit-guard` call, and each
  git hook's repository lookup, now lists the repository's worktree
  registrations once, keeps each directory listing it reads for case
  recovery on macOS while that directory is unchanged, and opens one linked
  checkout fully per shared git directory: another linked checkout whose own
  files are proven the same skips its second open. Every check each
  checkout received before still runs, and nothing is kept from one call to
  the next. On a release build with 175 linked worktrees and an 18 KB
  config, the median guard call fell from about 250 ms to about 60 ms.

<!-- codeflow:release-impact minor -->
- **Heavy gate deadlines.** Heavy targets gain `stall_timeout_seconds`, with
  a default inactivity window of 300 seconds. Existing heavy targets now have
  an effective limit of four times their configured `timeout_seconds`.
  In this repository, `prose-exhaustive` increases from 7200 to 28800 seconds,
  `rust-workspace` from 3600 to 14400, `present-binary-delta` from 2400 to 9600,
  and `rust-coverage` from 1800 to 7200. Their configured base values are
  unchanged. Stalls, ceiling timeouts and incomplete cleanup report distinct
  failure causes; dependent targets preserve them. Progress lines show tests
  done and CPU state every five minutes. Cleanup is bounded by the new
  per-target `cleanup_grace_seconds`, default five seconds; a supervised
  group still running at half of it is killed, so a passing target is not
  reported as incomplete cleanup on a loaded host.
  Windows uses job CPU accounting. Linux uses existing cgroup v2 delegation
  when available, falling back to the ceiling when delegation is missing or
  accounting, population or membership observations become uncertain. macOS
  is ceiling-only, an accepted limitation for 4.0.0; an idle hung heavy target
  there can now wait four times longer before timing out.
  On Windows, a target that cannot join its kill-on-close job fails to spawn
  with an error naming the target.

<!-- codeflow:release-impact none -->
- **A newer push to an integration line cancels the older push run on that
  line.** This repository's `codeflow-ci` workflow now cancels a superseded
  first-attempt push run on an `integration/**` line, running or pending, so
  only the newest tip's run uses runners. A push rerun runs in a group of its
  own and cancels nothing. Pushes to `main` and `master`, schedule and
  dispatch runs are never cancelled in progress, and pull request runs keep
  their rule. Runs may start out of order, so a late older run can still
  cancel the newest one; rerun the newest tip's run to recover. This changes
  this repository's own workflow only. The managed `codeflow-ci.yml` that
  adopters receive, and every `codeflow` command, are unchanged.

<!-- codeflow:release-impact patch -->
- **Hosted tests use sixteen Windows hash partitions and three Linux coverage shards without measured plans.** The report checks that each listed test ran once in its hash shard and stayed within the job margin. Hosted Windows ends a hung test after 12 minutes. The current daily and manual full-suite placement remains in effect.

<!-- codeflow:release-impact minor -->
- **Any other model family counts as a cross-family review.** Codex is the
  preferred cross-family seat, not a required one: a review or plan
  challenge by any model family other than the author's now counts as
  cross-family in the managed `AGENTS.md`, the workflow rules,
  `cf-model-orchestrator`, `cf-plan`, `cf-develop`, `cf-editorial-review`,
  `cf-method` and the `cf-security-reviewer` agent. When Codex is
  unavailable, another family's seat, such as Grok, takes the review or
  challenge as a recorded reassignment. Reduced assurance now means that no
  other family was available, so only the same-family fallback ran. The
  shipped routing policy's `default_review` is `cross-family`, and two
  extra-family review triggers are renamed to match.

<!-- codeflow:release-impact minor -->
- **`codeflow models resolve` routes reviews to any other family.** For
  the plan challenge, unit review, body review and executability review
  it lists the eligible seats outside the author's family in preference
  order, Codex first, then Grok, and the host takes the first one a live
  probe finds available. These reviews now need `--author`: without it
  they stay open and say the author lineage is required. Resolve reports
  reduced assurance only when no other-family seat has an eligible
  version. Grok still fills no build or design duty, and Computer Use QA
  stays with Codex and Claude because no Grok harness can run it.

<!-- codeflow:release-impact minor -->
- **A task that lands on a whole-epic line with no pull request records who
  built it and who reviewed it.** On the line of an epic whose record on the
  default branch sets `main_landing: whole-epic`, `codeflow ci` checks each
  completion the range brings, on the line's push and on the line's pull
  request into the default branch, with the same verdict in both. The
  acceptance block names the one lineage that built the task in the new
  `built_by` key (`claude`, `codex` or `grok`, from the model catalog built
  into the binary), and the reviewer named before the first comma or
  semicolon of `review` must be of another lineage. A reviewer of the same
  lineage passes only with the new `reduced_assurance` key, in a fixed
  form: one item for each other lineage, separated by `;`, each exactly
  `<lineage id> probed unavailable` and nothing more, for example
  `codex probed unavailable; grok probed unavailable`.
  The form is checked; its truth is not. Anything else is refused under
  `work.acceptance_binding`, with the steps to record the review again.
  The marker is read only at the default branch's commit; one the run
  cannot read, or with another value, is refused. A line push whose clone
  cannot resolve the default branch, for example when `origin/HEAD` names
  a branch the clone has not fetched, is refused on any epic line, marked
  or not; fetch the default branch first. Both keys are written by the
  agents under review, so the check catches mistakes, not a forged claim;
  checking a completion against its verdict file stays the adopter's
  landing process. An unmarked line, a task's own pull request and a push
  of its branch are judged as before, and both keys stay optional there. A
  task pull request into a marked line whose completion lacks `built_by`
  passes, and is refused later, on the line's push and on the epic's pull
  request into the default branch.

<!-- codeflow:release-impact major -->
- **Breaking: a program word filled in at run time is judged under the
  programs the guards protect.** When the word in the program position is
  an environment value or a pattern the guards cannot fill in, such as
  `$TOOL` or `./bin/*/tool`, git-guard and exec-guard judge the command,
  with its arguments as written, under the names `gh`, `claude`, `codex`
  and `grok`; under `git` when an argument is a Git builtin, or when the
  first one names an alias defined where the command runs, in the
  directory and environment its launchers and assignments give it, whose
  commands and the programs they make Git run are then judged as for
  literal `git`; as a shell
  when the first argument holds `-c`; and as a launcher of each later
  word. A line is refused when any of these
  readings is refused, and the refusal ends with the way through: write the
  program name literally in place of the word. Under the shipped default
  policy exec-guard already refused the lines in the following list, so
  those lines are newly refused only in a project that relaxes the rule
  that refused them there, mostly `security.secret_reads`:
  - **Read as a headless peer run** (`security.headless_peer_runs`):
    `$MKDIR -p dir`, `"$CP" -p a b`, `$X -p text`,
    `$DOCKER run -p 8080:80 img`, `$SSH -p 2222 host`,
    `$MYSQL -u root -p`, `$NPM exec tsc`, `$PNPM exec vitest`,
    `$DOCKER exec -it c sh`, `$KUBECTL exec pod -- ls`,
    `$TOOL review file`, `$AGENT agent` and `$X ultrareview`.
  - **Read as a launcher of a program named by a substitution**
    (`git.commit_to_protected` on a protected branch):
    `$PYTHON "$(git rev-parse --show-toplevel)/scripts/x.py"` and
    `$EDITOR "$(git rev-parse --show-toplevel)/notes.md"`.
  - **Read as Git after a command that may move the shell**
    (`git.hook_integrity`, when Git would run a pager or editor):
    `$X /tmp; $GIT diff`, `$X /tmp && $GIT log` and `$A $B diff`.
  - **Read as Git running an alias the guards cannot look up**
    (`git.commit_to_protected` at git-guard, `git.hook_integrity` at
    exec-guard): the first argument is no Git builtin and the guards cannot
    read the configuration where the command would run, as in
    `$MAKE -C build all` or `env -C build $TOOL notes.md` while `build`
    does not exist yet, `$MAKE -C "$DIR" all`, and `env -u HOME $TOOL build`.
    A command Git would reject before reading an alias keeps its verdict
    (`$CC -o out main.c`, `$SHELL -c 'echo hi' x`). A Git builtin behind an
    `env` option is refused as literal `git` is there, as in
    `env -C dir $TOOL status` (`git.hook_integrity`).
  - **Why this is a major change:** `security.secret_reads: off` and
    `warn` are supported policy values, and under them these lines ran on
    3.1.1. Most of them run no guarded program, so the change is not limited
    to closing a bypass: it refuses ordinary lines a project could run
    before, as this release's strict text rule does. A refusal under the
    default policy does not make the change compatible for a project that
    relaxed the rule.
  - **Migration:** write the program name literally where a refusal names
    the word, for example `mkdir -p dir` in place of `$MKDIR -p dir`.
    Under the default policy these lines stay refused as before. A line
    that names `git` literally can still be judged differently, as the
    entry under Fixed says.

<!-- codeflow:release-impact major -->
- **New git-guard refusal under the default policy**
  (`git.commit_to_protected`): a leading word that is not an ordinary
  assignment and holds a brace expression the guards will not expand now
  refuses the line as unreadable. This covers a word past their size limit,
  a comma list past their count limit, or braces nested past their depth
  limit. The line is refused even when the command after the word is one
  the guards allow. Ordinary assignments remain allowed by this check.
  Numeric or letter sequences the guards still read as one word do not
  trigger this refusal.

<!-- codeflow:release-impact minor -->
- **New policy key `git.agent_push_refused_branches`: agents no longer push
  integration lines.** git-guard and exec-guard refuse an agent push that
  updates or deletes a listed branch (default `integration` and
  `integration/*`), `origin`'s default branch, `main` or `master`, whatever
  credential Git uses. The list is read from the landed policy only; an
  empty list frees the lines but not the default branch, `main` or `master`.
  The guards also refuse agent pushes of every branch, pushes through
  `git send-pack`, `git http-push`, `git subtree push` or a remote helper,
  pushes into another repository whose policy they cannot read, and pushes
  whose destination comes from `push.default` (other than
  `simple` or `current`) or a `remote.<name>.push` mapping. The operator's
  own pushes and `gh pr merge` landings are unaffected. See the key in
  `docs/policy-reference.md`.

<!-- codeflow:release-impact patch -->
- **Some daily `xargs` and `find` lines are now refused.** Both guards
  refuse these forms under the agent push rule at every
  `git.hook_integrity` level: `xargs git add`, `xargs git grep`,
  `xargs sed -i`, `xargs rg` and `xargs sort`, and `find -exec` running
  `sed`, `rg` or `git` with a `{}`. These forms keep today's verdict:
  `xargs wc -l`, `xargs grep`, `find -exec wc -l {} ';'`,
  `find -exec grep -l y {} +` and `find -exec rm {} +`. The refusal
  names the way through: write the Git command directly with its paths
  on the line, or give the paths to a program such as `wc` or `grep`.
  No configuration changes.

<!-- codeflow:release-impact none -->
- **The test suite no longer changes a repository that holds its temporary
  directory.** With `TMPDIR` inside a git repository, fixtures that ran git in
  a project folder without a repository of its own found the enclosing one
  and committed to it or configured it (sathyassn/codeflow#104). Fixture
  folders now get a repository of their own when one encloses them, the shared
  test helpers set `GIT_CEILING_DIRECTORIES`, and the scaffold test `git`
  helper fails the test when git fails. A test that waits for a child no
  longer leaves the child's piped output unread, and a new source check fails
  when one does (sathyassn/codeflow#100). A unit test now holds that
  `read_bounded_regular` refuses a fifo without opening it. This changes test
  code only. No `codeflow` command, file, setting or release asset changes.

<!-- codeflow:release-impact minor -->
- **Essential gates and heavy quick checks share the full-gate lock.**
  A conflicting run names the holder's process, mode and directory. Quick
  checks can declare light work that still runs, and a bounded wait for
  heavy work. Projects can make undeclared quick targets heavy through
  `execution.quick_default_class`; pre-push follows that choice and wait
  bound. `codeflow test --lock-status` reads the holder records.
  `codeflow reserve -- <command>` reserves the same locks for
  direct commands and cleans up their descendants. An optional worker
  budget divides nested tool workers across concurrent heavy targets.
  Existing full-gate lock files remain compatible with 3.1 full gates;
  3.1 essential gates still take no lock.

<!-- codeflow:release-impact none -->
- **Essential Rust runner.** This repository's essential Rust verification
  uses nextest with eight workers, the full gate's serial group and a
  separate doctest step. It writes JUnit results and removes its temporary
  root without changing test membership, the coverage floor or the Rust defaults shipped to adopting projects.

<!-- codeflow:release-impact none -->
- **Gate runs of an unchanged tree still execute every target.** Reusing a
  passed result from an earlier local run is not enabled: no local run
  record earns credit (ADR-0089), and no recorder that agent sessions and
  candidate tests cannot write has been adopted. A new test drives three
  explicit quick runs at three commits of one tree and checks that each
  executes every target, names the reason and cites no earlier run, and
  that a check which starts failing on the same tree is caught. Reuse is
  deferred until a sound recorder, such as hosted CI attestation, is
  adopted. No `codeflow` command, file, setting or release asset changes.

<!-- codeflow:release-impact none -->
- **Hosted integration gates.** Hosted Linux and Windows gates run on ready pull requests into integration lines.

<!-- codeflow:release-impact none -->
- **Builder contract checks.** This repository's quick gate and pre-push
  run the cheap repository contract suites, remedy catalogue coverage and
  derived lookups. New core integration suites join automatically, with
  named exclusions for behavioral fixtures. The shipped scaffold is unchanged.

<!-- codeflow:release-impact major -->
- **Breaking: the exec guard applies a strict text rule to every shell
  call by default.** The strict rule judges every word after a program the
  guard cannot read through, with no program exempt by name (ADR-0088). On
  the 49-line everyday sample it refuses 43 lines where the relaxed rule
  refuses 31, for example `echo "$HOME"`, `cd "$TMPDIR" && ls` and
  `grep -rn "$PAT" src`.
  - The new policy key `security.text_guard` takes `strict`, the default
    and also the meaning of an absent key, or `relaxed`, which applies the
    previous rule. `relaxed` is the operator's choice; the guard verifies
    no sandbox. It is honoured only when it is read from the
    remote-tracking refs as last fetched (the remote's default branch, the one
    policy authority since TSK-1077), so it takes effect once it lands
    there and is fetched. A working copy, a local branch or
    tag, a remote `HEAD` that points outside the remote, a ref file that is
    a symbolic link and a repository without a remote stay strict. A
    Claude Code call also needs `relaxed` in its session project's policy.
  - The strict rule's refusals always block, whatever `git.hook_integrity`
    says; that level now applies only to the line's own findings.
  - Under `relaxed`, a recognized marked retry (`dangerouslyDisableSandbox`)
    and every call on native Windows still take the strict rule.
  - Migration: nothing is needed to take the strict rule. A project that
    wants the previous rule lands `"security": {"text_guard": "relaxed"}`
    in `.codeflow/policy.json` through a reviewed merge to its protected
    branch. `codeflow doctor --check sandbox` prints the rule in force
    and the ref it was read from. `codeflow init` and `codeflow update`
    never write the key.
  - Neither rule allows a line the previous rule refused, except a line
    made only of bare `cd`, `pushd` and `popd` builtins, which writes
    nothing (issue 342, below); the strict rule still refuses that line.
  - Limits: a program whose text the guard does not read, such as a
    script file, is contained only by the OS sandbox; the `Monitor` tool
    is outside the hook matcher; an unsandboxed retry the harness does not
    mark (Codex has no such field) follows the rule in force. The
    remote-tracking refs `relaxed` is read from are local state, not
    authenticated: a process that can write `.git` can set them. Neither
    rule sees the environment a command inherits (`PATH`, `HOME`, Codex's
    `shell_environment_policy`, secret-bearing variables).

<!-- codeflow:release-impact patch -->
- **The presets deny writes to the enforcement paths explicitly.** The
  shipped Claude presets list each enforcement path as a
  `sandbox.filesystem.denyWrite` entry beside its `Edit(...)` deny, and a
  new protected directory, `~/.codeflow/authority/`, is denied in the
  Claude presets, the Codex `cf-guard` profile and the Grok profiles. No
  command uses it yet. `codeflow update` delivers both.

<!-- codeflow:release-impact minor -->
- **`cf-present` is the default visual surface.** In a CodeFlow project, a
  figure or explanation that needs more than an inline reply now opens
  `cf-present`. A harness page or widget, such as a Claude Artifact page, is
  used only when the operator asks for one or the content must be shared,
  since `cf-present` is local. The managed "show something complex" rows, the
  Claude harness row, "Figures by surface" in `.codeflow/rules/writing.md`
  and the `cf-present` skill description say so.

<!-- codeflow:release-impact minor -->
- **Present documents and portal pages open with their title and summary,
  and headings keep one size order.** A present document now shows its
  title, its `summary` and its provenance (task, spec, ADR) at the top of
  the document column, and the paragraph after a `## ` heading reads as
  that section's lead; portal pages show an authored description under the
  title the same way. Both surfaces take one type scale from the design
  tokens (title 34, summary 19, section 24, subsection 18, block title 15,
  body 15, caption 13 px at the default size), so a comparison column,
  decision, form, callout or figure title never outranks the section that
  holds it, at the compact, default and large sizes.

<!-- codeflow:release-impact minor -->
- **Figures can tell named peers apart by colour.** The design tokens add
  two companion colours with tints (`--cf-fig-cat1`, `--cf-fig-cat2` and
  their `-soft` tints), cobalt and plum, the same in every skin of a mode
  and at 4.5:1 or better on every ground. A figure declaration may put a
  `tone` (`cat1`, `cat2`, or `accent` for the governing region) on a
  labelled layer, region, state, node, optional or denied mark; the tone
  changes hue only, so every rule of the figure grammar holds. Figures
  without tones draw exactly as before.

<!-- codeflow:release-impact minor -->
- **A push no longer runs the test gate.** The pre-push hook runs `codeflow
  ci` over each pushed range (which holds the conflict-marker check) and the
  release preflight where adopted, and no longer runs `codeflow validate
  --docs` or any test-config target, so a push never waits for the heavy-work
  lock. Run `codeflow test --mode quick` yourself and cite it when the pull
  request is made ready. `git.test_gate_on_push` keeps its levels and now
  governs that push set; the remedies for the removed tree checks are gone.

<!-- codeflow:release-impact minor -->
- **The shipped CI template runs essential on pull requests and full
  elsewhere.** Pull requests run `codeflow test --strict --mode essential`
  when a target defines an essential mode, and full otherwise; pushes to the
  protected branch, the weekly schedule and manual runs run full. An existing
  test config keeps working. The shipped `codeflow-policy.yml` also reruns
  when a draft is marked ready.

<!-- codeflow:release-impact minor -->
- **Each completed fact has one record.** `codeflow ci` derives a completed
  task's Reviews row from its acceptance block and prints it, so a PR body
  may leave the row out or point at the record; a row naming another commit
  or verdict now warns instead of blocking. A task PR may amend its own
  task's criteria and follow-ups. New always-blocking refusals: a criterion
  it removes without a line in the PR body giving the reason
  (`work.criteria_removal`), and any change to another task's or an epic's
  record (`work.criteria_frozen`); give the reason, or move that change to a
  planning amendment. The docs
  validation runs once per `codeflow ci` run, as `work.valid_graph`. Once a
  code PR is ready, its Testing section cites `codeflow test --mode quick`
  for the head tree where `codeflow test` is configured, reported as a
  warning; a draft owes none. The shipped PR and task templates say so.

<!-- codeflow:release-impact minor -->
- **Review runs at four stages and each guidance rule has one home.** The
  managed rules now review at plan settlement (epics only), PR ready, the
  hand-resolved hunks of a landing candidate and epic close. Between stages
  the finder confirms a fix on the delta, and one final holistic pass comes
  before approval. A class fix gets a sibling sweep before its first
  review. A security change gets one other-lineage review that uses the
  security checklist. The routing policy drops the complexity and depth
  triggers. `cf-reviewer` runs only when no other-lineage seat exists.
  Planned work has a stated pace, owned by the `cf-method` workflow
  lifecycle reference: at least one task per build lane per hour, preferably
  two. The push rule is now one push at ready. Batch landing, the plain
  writing rule and the delivery flow each have one home, and findings live
  in one record linked from the PR. `codeflow doctor --preflight` prints the
  seat, sandbox and tool evidence the orchestrator preflight reads, each
  value marked configured, observed or unavailable. `codeflow update`
  rewrites the managed block, rules, skills and agents.

<!-- codeflow:release-impact minor -->
- **Agents check changeable state live before they state or act on it.**
  Seat availability, usage limits, tools, CI runs, rulesets, PR and line
  state, task status, host locks and other agents' progress are checked at
  the moment of a claim, routing decision or action, or reported as
  unverified with the time of the last check. An earlier result is a lead,
  never a fact, also after a resume or a compaction. A fresh check before a
  later decision is not a retry, and a fact bound to a commit SHA or a
  merged PR's merge commit needs no re-check. The rule has one home
  in `workflow-discipline.md` "Check changeable state live", and the
  evidence always rule carries a short clause. The orchestrator's preflight
  availability now expires: seats are probed again before each routing
  decision, a seat recorded unavailable is probed again before every later
  assignment and review, a recorded route exclusion is probed again at the
  next routing decision, and reduced assurance is recorded only after a
  live probe fails, naming the probe and its time. Status reports name
  live-checked facts. `codeflow update` rewrites the managed block, rules
  and skills.

<!-- codeflow:release-impact none -->
- **Policy authority transport tests verify inherited Git transport environment variables.**
  Added a regression test in `crates/codeflow-core/tests/policy_authority.rs`
  confirming that inherited `GIT_SSH_COMMAND`, `GIT_SSH`, and `GIT_PROXY_COMMAND`
  values (tested individually unshadowed and in combination) neither execute nor
  fabricate initialization when probing an empty-namespace remote, and that the
  existing transport suite and local initialization continue to pass when
  `GIT_SSH_COMMAND` and `GIT_SSH` are set to `/bin/false` or `/bin/true`. This
  changes test code only. No `codeflow` command, file, setting or release asset
  changes.

<!-- codeflow:release-impact none -->
- **The quick gate on `main` is green again after the recent guard fixes.**
  The launcher test now expects exec-guard to allow `xargs -n` when its command
  cannot delete, such as `xargs -n 1 wc -l`, and to keep refusing it under
  `security.dangerous_commands` when its command can, such as
  `xargs -n 1 rm -rf`, as TSK-1704 intended. The policy reference states the
  same. Four clippy warnings are fixed by gating a test-only `sed` helper and
  splitting long functions, with no change to guard decisions. No `codeflow`
  command, file, setting or release asset changes.

<!-- codeflow:release-impact minor -->
- **Claude sessions compact at 40 percent of the 1M window.**
  The shared `.claude/settings.json` and all three baseline presets now set
  `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE` to 40 in place of 35, so a session on a
  1M-window model compacts near 400K tokens. `codeflow update` moves a shared
  value equal to the recorded shipped default (35 or 50) to 40, while keeping
  any value the project chose and naming its key in the report. The
  `cf-customize` context policy reference and `docs/harness-posture.md` are
  updated to match.

### Fixed

<!-- codeflow:release-impact patch -->
- **The guards refuse shell spellings that hide a checkout write or a
  secret read.** They refuse checkout writes and secret reads hidden by shell
  substitutions, variables, links, file options or executable input, and
  check ignored names and recursive copy, search and archive inputs
  conservatively. Executable inputs and path selections the guards cannot
  verify are refused, with a remedy for narrowing search roots or selected
  files. A shell construct the guards read only in part, such as a
  directory change inside a command substitution or a glob after a
  directory change they cannot follow, is refused as cannot-verify. A Git
  list on stdin is read only from literal input, one name per line, so a
  path list piped from a program or separated by NUL is refused; Git
  pathspec magic (`':!docs'`) and a quoted pathspec glob a secret name
  could match (`git diff -- '*.rs'`) are refused; name the paths instead.
  A command word held in a variable (`P=ls; $P`) is judged by the
  one-word value the line gives it, and refused when that value cannot be
  established or holds blanks the shell splits at run time; name the
  program literally. A Git line that sets a `GIT_*` variable the guards do
  not classify, such as `GIT_WORK_TREE` or `GIT_CONFIG_COUNT`,
  `--exec-path=DIR`, or a `--git-dir` or `--work-tree` other than the
  repository's own, is refused. A program in a variable on the closed list
  the policy reference names (`GIT_PAGER`, `EDITOR`, `MANPAGER`, `BROWSER`
  and the rest) is judged as a command before any program the line runs,
  in the directory that program runs in, and
  so is every command a Git call runs itself (`git rebase -x`, `git
  bisect run`, `git submodule foreach`, `git filter-branch`, `git difftool
  -x`, a `-c core.pager=` the command uses) and a command-valued `git
  config` write, each in the directory Git runs it in; each is refused
  when it cannot be established. A relative operand of `git -C DIR` is
  read from DIR, `find -exec` and `fd -x` (`--exec=cmd` included) are
  judged as recursive readers of their roots, a backup copy of a named home
  secret such as `auth.json~` is secret (a backup of a file a suffix pattern
  names, such as `x.pem.bak`, is a stated limit, since a backup suffix
  cannot be told from a source one without a suffix list), a command-local `CDPATH` (or zsh
  `cdpath=(...)`) leaves the directory unknown, caret revisions such as
  `HEAD^` and `^main` stay available where they cannot match a secret name,
  `git add .` and
  its siblings are judged by the files they stage, and output and
  in-place writers such as `sort -o` and `git checkout REV -- PATH` are
  judged as writes. `find | xargs cat` is refused; use `find -exec`.
  Content already committed to Git's object store, such as
  an object named by id, is outside the text checks: a one-time
  full-history secret scan handles it, and the commit-time and hosted
  secret scans stop new commits.
  Ordinary resolved writes, literal data, public file globs and home
  metadata commands stay available; explicit NUL-delimited xargs streams
  keep Windows filenames, and unmapped Windows path spellings are refused.
  What a program does once it runs, such as a file the line wrote, is not
  promised by these text checks; it is left to the sandbox. The guards
  read the command, directory and paths a launcher hands on only for a
  closed list of launchers, and judge program variables only on a closed
  list, both named in the policy reference.

<!-- codeflow:release-impact patch -->
- **Codex builder seats open again on Codex 0.163 and later.** Codex now
  loads config at startup without the project's `.codex/config.toml`, so the
  managed builder launch, which selected the project-only `cf-builder`
  profile with `-c default_permissions="cf-builder"`, stopped with "failed
  to load workspace requirements". The launch now also passes
  `-c 'permissions.cf-builder.description="CodeFlow builder seat"'`, which
  grants nothing on its own and merges unchanged into the project profile.
  `cf-builder` also writes `~/.codeflow/locks`, so a builder can run
  `codeflow reserve` and the heavy quick targets that take the shared lock;
  a full gate still cannot store its evidence under `~/.codeflow/gate-runs`
  from a builder seat. Nothing else under the home folder is writable.
  CodeFlow no longer writes its gate lock files: it opens each one read
  only, without following links, and only locks it. The holder record moves
  to `full-gate.record` beside it, which is only ever replaced by a new file
  renamed into place. `codeflow test --lock-status` and gate refusals print
  only validated values from a record: process numbers, a start time, a
  known mode, and a folder only when its text equals the project or one of
  its git worktrees; a planted folder value is never resolved. A link
  planted in a writable lock folder can therefore not redirect another
  file's writes or reveal anything beyond a folder the gate already trusts.
  A gate or `codeflow reserve` that cannot write its holder record refuses
  instead of running uncoordinated, and `codeflow doctor --check
  permissions` now probes record creation too. The lock folder is still only a
  coordination boundary, so a seat that can write it can block or split gate
  coordination.
  `codeflow doctor --preflight` asks the installed Codex whether it accepts
  the builder overrides, reports a rejection, and says whether the project
  config was seen to load. Update the launch line of any builder seat
  started by hand.

<!-- codeflow:release-impact patch -->
- **Shared planning merges and planning moves of a task's home no longer
  read as foreign imports.** Two integration lines that hold the same
  planning merge can each make their first push, in either order, and a
  line whose reviewed planning merge moved a not-yet-complete task to
  another line passes `codeflow ci` into the default branch. Either
  exemption needs a clean merge on the checked line's own first-parent
  history that changes only plain record and plan files, and a task
  record that is `todo` or `blocked` with no acceptance block. A
  completion, evidence or criteria change that exists only on another,
  unpublished line, a move made through any other landing, and a move
  that reaches the line only through a merge's second parent are still
  refused.

<!-- codeflow:release-impact patch -->
- **File swap checks compare the full 128-bit file id on Windows.** The
  full-gate lock check, the model qualification record reader and the
  commit-graph cache check now compare the volume and the full 128-bit file
  id from handles CodeFlow opened, so two files on `ReFS` that share the low
  64 bits of their id no longer compare as one. The commit-graph cache check
  now detects a file replaced by another with the same size, time and
  contents on every platform, not only on Unix. A file whose identity cannot
  be read, or whose id is zero, including inode 0 on Unix, is treated as
  changed and refused. Model qualification records are opened without
  following a link and without waiting on a fifo, and the commit-graph
  cache check reads a file's bytes through the handle it identified, so a
  link swapped in and back during a read is never read through. No command
  or output changes otherwise.

<!-- codeflow:release-impact patch -->
- **Review documents accept every task, spec and ADR id the allocators issue.**
  `codeflow present check`, `present open` and `present update` refused a
  `provenance.task_id` or `spec_id` with more than three digits, so a review
  page could not carry `TSK-1000` or `SPC-1000`. The validator and the
  installed `.codeflow/schemas/present/` schemas now take three or more
  digits for tasks and specs (and for each group of a historical
  `TSK-NNN-NNN`) and four or more for ADRs, with no upper limit. Short or
  malformed ids are still refused. Allocating the next ADR after `ADR-9999`
  now reads the whole number, so it no longer issues `ADR-10000` twice, and
  the id registry reads `ADR-10000` and longer record paths. Lists of ids
  (`work next`, `status`, feedback groups, record inventories, validation
  messages and the estimate history) now order by id number, so `TSK-1000`
  follows `TSK-999` instead of preceding it. The docs portal does the same:
  record pages, routes and the source list order ids by number, so published
  page order changes for ids above 999 (the page for `TSK-1000` now follows
  `TSK-999`). Run `codeflow update` to refresh the installed schemas and the
  portal scripts.

<!-- codeflow:release-impact patch -->
- **`codeflow update --diff` and update's report no longer show project
  values.** The export is judged only against the assets inside the
  binary, never the project's files or the recorded baseline. For JSON,
  TOML and YAML it lists each changed key path with the shipped value and
  a marker for the project's side, and counts keys the project added
  without naming them; for Markdown and other text it shows the shipped
  lines the update writes and counts the rest; any other format, or a file
  that does not parse, is withheld. Update's report names a step before
  the secret scan by its position and a policy key without its value. A
  TOML or JSON file update cannot read (such as `.codeflow/project.toml`,
  `.codeflow/policy.json` or a pending update record) is named with the
  line and column of the error, and an invalid `scaffold_version` by its
  file; neither message quotes the file's content. The same applies to
  the policy reads of `codeflow doctor` and the remote checks, and
  `codeflow update --pin` and doctor's CI pin check name an unreadable
  digest line by its number, without its text. A failed release download
  names the file and the kind of failure, never the URL (which can carry
  credentials) or curl's output, and an invalid `--pin` is named without
  its value. A kept PR template's own headings are named by position or
  count. A version is shown without a prerelease or build suffix unless
  the suffix is CodeFlow's own `alpha.N`, `beta.N` or `rc.N`. A retired
  sandbox entry is named only when an earlier preset shipped it, a work
  record that does not parse during the migration is left to
  `codeflow validate` to name, and a checksum mismatch in
  `codeflow update --pin` shows only the digest of the downloaded archive,
  never the checksum the release host listed. A failed git step names the
  step and its exit code, without git's own output, which can quote a
  configuration value; this includes the workspace hint update prints
  after its report and the nested-repository checks in `codeflow doctor`.

<!-- codeflow:release-impact patch -->
- **A blocked task can be unblocked and completed in its own pull
  request.** `codeflow ci`, pre-push and `codeflow work start` accept a task
  pull request that moves its task from `blocked` to `todo`, and on to
  `complete` or `cancelled`, for an epic task and a standalone one; the
  output shows the Blocker the range removes, and an open `depends_on`
  predecessor still refuses it. The refusal of a blocked task now names
  this route (issue #365).

<!-- codeflow:release-impact patch -->
- **A range is judged one status step per commit.** Each commit is judged
  against each of its parents, so a sync merge of `main` that brings
  `blocked -> todo -> complete` into a line passes in one merge or in
  several (issues #400 and #424). A direct `blocked -> complete` in one
  commit stays refused, and a terminal status left inside one range, such
  as `todo -> cancelled -> todo`, is now refused. History that cannot be
  read refuses with its cause: fetch full history for a shallow clone,
  fetch or repair the object store for a missing object, or fix an
  unparsable record version.

<!-- codeflow:release-impact patch -->
- **`codeflow work next` no longer offers a task whose work has already
  landed.** When a branch carrying a task id has merged into the task's
  target with work beyond the task's own record, and the record is still
  open, the task is listed as `landed` with the `codeflow task status <id>
  complete` command to settle it, in the text output and in `--json`
  (`state`, `landed_branches`, `suggested_command`). `codeflow work claim`
  refuses it, naming the landed branch and the command. A branch that only
  filed or amended the task's own record does not count, so that task stays
  ready. `codeflow status` lists landed tasks the same way and `orient`
  counts them. A fast-forward landing is not detected, and nothing changes a
  status.

<!-- codeflow:release-impact patch -->
- **A pull request body edit no longer cancels the required policy check.**
  The shipped `codeflow-policy.yml` queues every pull request event
  (`cancel-in-progress: false` with `queue: max`) instead of cancelling the
  run an edit supersedes, so a push followed by a body edit leaves the
  "commit standards" check on the pushed head completed. After its checks the
  job reads the pull request again and fails a run whose head, base branch or
  body changed while it judged them, and fails closed when that read fails. The
  body is
  logged as a sha256 digest, never as text. A group queues at most 100 runs,
  and older actionlint releases reject the `queue` key; the CI README lists
  the limits. Run `codeflow update` to receive it.

<!-- codeflow:release-impact patch -->
- **A `Task:` line naming a task with no record now always blocks.** On a
  branch that does not name the task, `codeflow ci` refuses it with a fixed
  message that does not repeat the value, even where `work_planning` is
  `warn`; it used to warn there. Name the task in the branch, or land its
  record first.

<!-- codeflow:release-impact patch -->
- **Work starts from the branch holding its prerequisites.** `work claim`
  selects the live target tip or the single line holding a completed code
  predecessor, and records its base in Git. `work start` fetches and refuses
  a branch missing its required base, while keeping a claim valid when its
  source advances. Fetch failures name the remote and last fetch time.
  `codeflow ci` warns when the head lacks its target's current tip and reports
  an unreadable tip as unverified. Reviewed unlanded predecessors still use
  exact `--on TSK@SHA` pins. After rebasing, explicit replacement pins renew
  a reviewed claim only after review, ancestry and planning checks pass.
  Two unmerged source lines require line sync.

<!-- codeflow:release-impact patch -->
- **The `codeflow` build takes the fixed `pulldown-cmark` release.** Advisory
  RUSTSEC-2026-0414 affects `pulldown-cmark` 0.13.4, which the workspace
  resolved, and fails a blocking dependency audit. CodeFlow never enables the
  wikilink option the flaw needs, so no shipped behaviour was exposed. The
  workspace now pins 0.13.5. No command or output changes.

<!-- codeflow:release-impact patch -->
- **The guard opens each repository once per hook call for ordinary
  paths.** Exec-guard checks every word of the code a nested shell runs
  (`bash <<< ...`, `bash <(...)`, `... | bash`, `source <(...)`) from every
  directory the line may run in, and each check opened the owning
  repository again. The guard now keeps a repository's successful reading
  for the rest of the hook call and reuses it for words that cannot name
  that repository's enforcement files, so a linked worktree and its main
  checkout are each opened once. A path that could name them, and
  any lookup after a failed open, still opens the repository again, and a
  kept reading never drops a repository from the list a path is judged
  against. No verdict changes for repositories that stay the same during
  the call.

<!-- codeflow:release-impact patch -->
- **Git-guard reads each line once per hook call.** For every segment of a
  line, git-guard read the whole line again: to learn whether it names
  `RIPGREP_CONFIG_PATH`, which literals it assigns, how each command's
  words are quoted, and which path words it holds. It now keeps each of
  these readings for the rest of the hook call. No verdict changes.

<!-- codeflow:release-impact none -->
- **The Windows killed-gate test reports its cause and leaves nothing
  running.** The test waited a fixed 60 seconds for its target's pid file with
  the helper's output discarded, so a slow runner and a failed helper looked
  the same, and a failed wait left the gate and its target running. It now
  stops at once when the helper exits, shows the helper's status and output,
  names what it could not observe when the 60 second bound is reached, and
  ends the gate and its target tree on every exit path. The journey test that
  drives the same PowerShell target through the real binary gets the same
  wait. This changes test code only. No `codeflow` command, file, setting or
  release asset changes.

<!-- codeflow:release-impact patch -->
- **A task pull request into an epic line judges its sync merges as the
  line push does.** `codeflow ci` for a pull request from a task branch
  into an epic line now checks each merge on the branch against that line,
  so a sync of `main` that hand-edits a `main` task's file blocks and names
  the merge and the file. Before, only the line's own push ran this check.
  A sync merge that edits a task's acceptance block is refused with a
  message that names that edit and the merge, never an unrelated file
  changed on `main`. A refusal calls a merge a task's "landing merge"
  only when it is on a trusted receiving line; a sync is "the merge". A clean sync still
  passes in every form (issue #394).

<!-- codeflow:release-impact patch -->
- **The `codeflow` build takes the fixed `libz-sys` release.** Advisory
  RUSTSEC-2026-0418 affects `libz-sys` 1.1.29, which the workspace resolved,
  and fails a blocking dependency audit. Its build script can write the build
  environment, secrets included, to the build output under `target/` when
  built with `cc` 1.6.0 or later. The checked workspace lock resolves `cc`
  1.4.0, which does not trigger the leak. Builds that did not use that lock
  are not covered by this check. If you built CodeFlow from source without
  `--locked` (for example `cargo install --path crates/codeflow-cli`) on or
  after 2026-10-03, when `cc` 1.6.0 was released, treat that build's `target/`
  directory and any cache of it as possibly holding environment values: delete
  them, and rotate any secret that was in the build environment. The lockfile
  now resolves 1.1.31, and the README and install guide now build from a
  checkout with `cargo install --locked`. No command or output changes.

<!-- codeflow:release-impact patch -->
- **Qualification trials with the shipped status line.** The repository's
  qualification runner refused every Claude trial whose fixture ships
  CodeFlow's status line, because it did not know the rows Claude Code draws
  under the editor. It now accepts only the known sets of rows for each
  frame: the status line when it shows the requested `--model` id, the
  fixture's folder and the fixture's branch (also when Claude Code cut it
  after the branch in a narrow pane), the mode row, and the transient editor
  hint only while the editor holds input. Any other row still refuses. Pass
  the full model id, such as `claude-opus-5-5`, to a Claude trial whose
  fixture shows the line.

<!-- codeflow:release-impact patch -->
- **Present export stage sizing.** Present exports use stage heights
  measured in the export layout and show a notice when a matching measurement is unavailable. Captures can wait
  for `data-cf-ready` after all sandboxed stage frames load or report a
  bounded failure. The live session remains the handover surface.

<!-- codeflow:release-impact patch -->
- **Read-only git stays allowed while the policy authority is
  unresolved.** When the default branch of the remote cannot be read, for
  example `refs/remotes/origin/HEAD` is unset, `git status`, `log`, `diff`,
  `show`, `rev-parse` and the other plain read-only commands now pass the
  git and exec guards. Every other command, edit, program option and shell
  construct is still refused, and the refusal names the ref and the step
  that clears it.

<!-- codeflow:release-impact minor -->
- **A quick run under `codeflow reserve` uses the reserve's lock.** On
  Unix, `codeflow reserve -- codeflow test --mode quick` refused its own
  heavy targets as "another heavy gate", because the nested run could not
  tell that its parent held the lock. The reserve now hands its lock
  descriptors only to the same `codeflow` executable (by device and
  inode), which makes them close-on-exec and uses them only after the OS
  lock shows they are the holder's own; a value set any other way falls
  back to ordinary admission. A nested run's target groups stay on the
  holder's record while they run, so a surviving target keeps the slot
  busy. Full and essential gates under a reserve take a slot of their own
  (TSK-1145).

<!-- codeflow:release-impact patch -->
- **A task waiver accepts its own planning amendment that also updates the
  plan.** In a task's own pull request, a waiver may name an amendment of
  the criterion that also changes the epic plan or other planning records,
  the same test an amendment on the target already meets. Before, an
  amendment in the task's own range had to change only the task's record,
  so a project split one decision into a record-only commit and a plan
  commit. The amendment must still change planning records only and amend
  that criterion of that record; a refusal off the target still names what
  "on the target" means and the planning route (issue #465).

<!-- codeflow:release-impact patch -->
- **A waiver's planning amendment is classified as a planning pull request
  is.** On both waiver routes, and for an epic's own waiver, a harness
  instruction file, a hidden file, an adopter-facing path, a symbolic link
  or a submodule under `docs/plan/` or `project-management/` no longer
  counts as a planning record, and a policy that cannot be read refuses the
  waiver.

<!-- codeflow:release-impact patch -->
- **`codeflow task status` gives no own range to a task whose declared line
  is not recorded.** Commits made on a line the default target does not
  record could count as the task's own; now such a task's waiver must be on
  the target unless `--base` and `--into` pin the line.

<!-- codeflow:release-impact patch -->
- **A task branch can push its own line sync before review.** The
  pre-push hook no longer refuses a task branch whose merge of its own
  target line needed hand-resolved conflicts. Pushing keeps the work
  durable; `codeflow ci` at ready and at landing still refuses the
  hand-resolved hunks until a review of the head is recorded. A merge of
  anything the line does not hold, a branch that carries no task, a
  protected branch and the line's own push keep the refusal.

<!-- codeflow:release-impact patch -->
- **Generated CI jobs have explicit timeouts.** The gates and candidate jobs
  default to 45 minutes, bounding a hung setup or gate. Projects can edit
  each job's `timeout-minutes`; updates preserve those edits through the
  managed file's three-way merge. A project that already added the key keeps
  its value and gets one conflict proposal on its first update.

<!-- codeflow:release-impact minor -->
- **`codeflow ci` refuses a direct commit on a landing candidate before
  its gate.** A candidate for an `integration/EPC-*` line that held a
  commit made directly on it passed `codeflow ci` and the full gate, then
  the pre-push hook refused the push with `work.epic_line` (issue #489).
  `codeflow ci` now judges a candidate's head as the line's next tip with
  the hook's own rule and message when run with `--line-tip <LINE>`. The
  range always starts at the line's fetched tip `origin/<LINE>`, and the
  line must be bound by the records at that tip; a line it cannot
  establish, unreadable history and a malformed adoption entry each refuse.
  A run with no pull request and no push context whose base is the fetched
  tip of exactly one epic line cannot tell a candidate from a pull request
  head, so it refuses the same commit with a remedy naming both routes;
  a bare `codeflow ci` on a task branch whose line is fetched now needs
  `--into <LINE>`, a bare run into `main` whose base a new line shares
  needs `--into main`, and a `ci-generic.sh` run outside a pull request event
  needs `CODEFLOW_PR_BODY`. A pull request head, which lands by merge, and
  a push are judged as before. `codeflow update` rewrites the landing text
  in `git-rules.md` and `ci-generic.sh`.

<!-- codeflow:release-impact patch -->
- **A Codex builder seat can claim a task without writing the shared git
  config file.** `codeflow work claim` no longer pushes with `-u`, so it
  records no upstream, and a standalone claim renames the checked-out branch
  with ref operations when the branch has no tracking settings. A branch with
  tracking settings is checked first and refused before anything moves when
  the write probe catches the refusal (a lock file it cannot create or one
  already held, a config file the seat cannot open for writing). A refusal
  the probe cannot see, such as the final rename onto the config file, can
  still leave the branch renamed.
  Plain `git push` on the claimed branch needs the remote named
  (`git push origin HEAD`) until you set an upstream yourself.
  `codeflow doctor --builder-write-probe` reports the shared git config file
  (it opens the existing file for appending, never through a link and never
  creating or writing it),
  `codeflow doctor --check permissions` and `--preflight` say what a builder
  seat can and cannot do (it cannot write the shared git config file or
  `~/.codeflow/gate-runs`; only a full run copies its record there), and
  inside a Codex seat the preflight points to `--builder-write-probe` where
  its nested probe cannot start.

<!-- codeflow:release-impact patch -->
- **The tests that looked up a host no longer do, so a gate can get further in
  a Codex seat.** Test repositories use a `file://` origin, or a closed
  loopback port when the transport is the subject. A lint
  (`test_remotes_contract`) reports a literal network remote in a test that
  registers a remote (including a literal `git config remote.<name>.url`
  write) or sits in a registering call, with each reviewed
  exception bound to its file, host and count. It is a lint: it does not see
  a URL built at run time, and it does not prove that no test reaches the
  network. On Unix the `git::ci` smoke test runs a fake `gh` instead of
  calling `api.github.com`; on Windows it still reaches the real `gh`. Tests
  that start their own loopback server still need a seat that allows binding.

<!-- codeflow:release-impact patch -->
- **The `commit standards` check no longer waits for `codeflow-ci`.** It
  judges once and a new workflow re-runs it when `codeflow-ci` completes, so
  no runner is held for up to 35 minutes and a queued run needs no manual
  re-run. This affects this repository's CI only: the shipped scaffold gains
  no admission step, and adopters need to do nothing.

<!-- codeflow:release-impact patch -->
- **CodeFlow's own CI classifies Linux test results correctly.** The
  repository's hosted pipeline now reads Linux test-result evidence with a
  tested script, and its coverage job runs within its execution limits.

<!-- codeflow:release-impact minor -->
- **The pull request policy check passes on a hardened checkout of a private
  repository.** Every shipped checkout now sets `persist-credentials:
  false`, so no token stays in the checkout for later steps or repository
  code. `codeflow ci` asks the destination for its default branch with the
  run's read-only token, passed to its step only as `CODEFLOW_CI_TOKEN`,
  sends it only to the run's own repository over HTTPS, follows no redirect
  with it and writes it nowhere. The fetch steps get the token for
  themselves the same way. A missing, rejected or unpermitted token fails
  closed and names the missing input. Run `codeflow update` to take the new
  workflows.

<!-- codeflow:release-impact minor -->
- **CodeFlow 3.1 and 4.0 gates on one machine no longer run at the same
  time.** A 3.1 gate locks only `full-gate.lock`, so a 4.0 run that held
  only a later slot let it start at full width beside heavy work. Every 4.0
  run now holds `full-gate.lock` shared for its whole life, as a fence, and
  its slots are `full-gate-1.lock` and up. A 3.1 gate started while a 4.0
  run is active refuses as it does beside another 3.1 gate. A 4.0 run
  started while a 3.1 gate, or the surviving targets of a killed one, are
  active refuses at once, naming the last recorded holder, and takes no
  slot. On Unix every target of an admitted run inherits the run's hold
  on `full-gate.lock`, so 3.1 gates stay out while any process of the
  target runs, after a killed gate too. A daemon that closes inherited descriptors escapes the
  hold, one that keeps them delays 3.1 gates until it exits, a target that
  unlocks it releases it, and on NFS the hold ends with the gate.
  `full-gate.record` names the last admitted 4.0 run, which may have ended,
  in the one-holder format older readers parse; `codeflow test
  --lock-status` shows the recorded slots and target groups. Lock files an
  earlier 4.0 line build left need no cleanup. Unreleased 4.0 line builds
  that include TSK-1145 but not this change take a later slot when
  `full-gate.lock` is busy, so they are not fenced out and can run beside
  this version at full width: let their runs end, or rebuild them, before
  running this version on the same machine.

<!-- codeflow:release-impact patch -->
- **The guard's glob matcher no longer stalls on a full pattern cache, and it refuses an input it cannot finish.**
  The cache of compiled patterns stopped admitting entries after 128, so in a
  long process every later pattern compiled again on each call and one
  secret-path test ran past 600 seconds against 6 seconds alone. A full cache
  is now cleared and refills. The matcher also has a fixed bound (a pattern
  of 1024 bytes, a path of 32,000 bytes and a compiled program of 256 KiB). A guard
  refuses an input past it, in the secret-read check and in the edit guard,
  with a message that names the bound. A `[scaffold] ignore` pattern past the
  bound still opts its file out, so `update` does not manage it. A search
  selector over 1024 bytes refuses, and brace expansion no longer scans a long
  word of unmatched braces once per brace.
  A long path that does not exist no longer stalls a guard either: the reads
  grew with the square of the path's depth, which held a Windows run past 1200
  seconds, and they now stay small at any depth.

<!-- codeflow:release-impact patch -->
- **Integration pushes prepare the apt cache needed for CI verdict reuse.**
  The integration-line job saves Playwright system dependencies under the
  exact cache key checked by verdict reuse. Previously only the release job
  populated that cache, while integration pushes skipped it. A missing cache
  still requires the normal gate run; reuse requirements are unchanged.

<!-- codeflow:release-impact patch -->
- **`codeflow ci` says when its destination lookup needs a credential.**
  Deciding whether a range is judged under the release rules asks the
  destination for its default branch and that branch's policy. On a
  private repository whose checkout kept no credential that lookup fails,
  and the error now says so and names the fix: give the job read access to
  the destination. `codeflow ci --help` documents the need. Judging a
  private repository without any credential is not yet supported (issue
  #527).

<!-- codeflow:release-impact patch -->
- **Pinned review lookups tolerate a slow provider.** Work claims and
  starts allow one review-provider lookup up to
  15 seconds, so a slow response can complete beyond the former five-second
  limit. Timeout, provider failure and oversized output still refuse the
  pin with a named reason. Process cleanup and host scheduling add overhead
  to the lookup deadline.
  The same 15-second limit per pin applies to `codeflow ci` inferred-stack
  checks, including pre-push, and `work next` stack hints.
  An explicit pin that cannot be verified also refuses `work start` when
  `git.work_planning` is `warn`; ordinary planning findings, including
  implicit stacking, still follow the policy.

<!-- codeflow:release-impact minor -->
- **A slow destination no longer refuses an ordinary push.** The pre-push
  hook, `codeflow ci`, `task status` and the id sync asked the destination
  for its default branch with a fixed 10 s per attempt, and GitHub answered
  in 11.3 s and 11.6 s, so pushes refused with `ci.destination_unavailable`.
  Three new policy keys set the waits: `git.remote_query_timeout_seconds`
  (default 30), `git.remote_query_attempts` (default 3) and
  `git.remote_fetch_timeout_seconds` (default 120, the earlier fixed fetch
  wait). Each takes a whole number of at least 1 with no other ceiling, so a
  very large value means effectively no limit; any other value refuses at
  load, naming the key. The pre-push hook, `task status` and the id sync read
  them from the default branch's committed policy, never from a pushed head;
  `codeflow ci` reads them from the authority its caller or range selects,
  as it does every rule. A destination that does not answer in time still
  refuses, and the message names the wait, the attempts, the time measured
  and the keys. The session guards keep their own 10 s wait for each such
  lookup, and their 20 s deadline bounds the whole command: when the remote's
  tracking refs are missing and the remote does not answer in that time, the
  guard refuses and names `git fetch <remote>`, after which it reads local
  refs and needs no network.

<!-- codeflow:release-impact patch -->
- **The guards' recovery fetch allowance covers only a plain fetch.** While
  the policy authority cannot be resolved, both session guards let a fetch of
  a configured remote through before their integrity checks. They judged a
  normalised form of the line, so a line doing more than the fetch could
  qualify and skip those checks. They now judge the line as written and give
  the allowance only to one plain fetch; anything else gets the normal
  refusal.

<!-- codeflow:release-impact minor -->
- **A sandbox can no longer turn a generated branch name into a broken ref.**
  `work claim` and `epic new --integration` leave the words in the new policy
  key `git.branch_name_omit_words` (default `secret` and `credentials`) out of
  a generated branch name and say which ones they left out.
  `doctor --check repo-integrity` names a ref, reflog or tracked file this
  process is refused, `status` names a refused ref or reflog, and both say
  that this is not evidence of repository damage.

<!-- codeflow:release-impact none -->
- **The `work claim` code passes the clippy line limit again.** The check that
  refuses a task already claimed or already landed moves into its own
  function, so `claim_on` is back under 100 lines. No command, message or
  behaviour changes.

<!-- codeflow:release-impact patch -->
- **A killed gate keeps older gates out until its whole process tree has
  ended.** On Windows the OS freed a killed gate's hold on
  `full-gate.lock` while its targets were still ending, so an older
  CodeFlow gate could start beside them and share a target folder. While a
  run holds `full-gate.lock`, a watcher process outside each target's job
  object now holds it too. When the gate ends, the watcher ends the job, and
  it releases the lock only when the job reports no process left. A target
  whose watcher cannot start does not run. On Unix the watcher of a heavy
  quick target or a `codeflow reserve` command no longer ends with its own
  signal: it keeps the run's locks until the command's whole process group
  is gone, or until every process left in it is confirmed to be a zombie.

<!-- codeflow:release-impact patch -->
- **Windows test plan when a pull request adds tests.** CodeFlow's own
  Windows CI no longer refuses its test plan when a pull request adds a few
  fast tests to a large test binary. Such tests now run with the rest of
  their binary, so no partition's command line has to exclude them by name,
  and a refusal names the binary and the list of excluded tests that caused
  it. The measurements are refreshed from recent green runs. This
  repository's CI scripts and data only; the `codeflow` binary and the
  shipped scaffold are unchanged.

<!-- codeflow:release-impact patch -->
- **A reviewed completion survives a landed planning move of its epic.**
  When a reviewed task branch cleanly merges its target after the review
  and that merge brings a planning pull request's move of the task to
  another epic, the acceptance binding now keeps the completion instead of
  asking for a fresh review. The one admitted edit is the `epic_id` line
  and plain lines added outside the front matter, the criteria, the
  acceptance blocks, the Deliverables and the Closeout, made by exactly one
  commit on the first-parent line of the target tip the run is judged
  against, with the new epic landing on the task's unchanged
  `integration_target`. Every other change, and any history the check
  cannot read, still refuses, and the refusal names the commit and the
  part that changed.

<!-- codeflow:release-impact patch -->
- **`remote protect` requires the checks the policy workflow really
  produces.** A check name counts as a trusted verdict only when it is on
  an explicit list, `commit standards` and `trusted: release impact`, and
  the default branch's policy workflow declares it; a `trusted:` spelling
  alone counts for nothing. `remote protect` no longer refuses the default
  branch and line rulesets for want of a `trusted: secret scan` job that no
  workflow declares, and it now requires `secret scan` on the default
  branch, as a head-built check, wherever a workflow declares it. The
  default of `git.required_checks` names `commit standards`.

<!-- codeflow:release-impact patch -->
- **The guards refuse what they cannot finish reading.** The reader that
  judges shell deletions stops at fixed limits on nesting, values and
  combinations. Reaching a limit could leave part of a command unjudged, and
  an unjudged part counted as nothing found. A stop now gives a refusal under
  `security.dangerous_commands`, which no policy setting lowers, and the
  message says to run the inner command directly with less nesting. A command
  nested past what the reader can follow is refused, whatever it does, and
  deeply nested text now gives a refusal where it could crash the guard. The
  shell startup guard likewise refuses a path behind more symbolic links than
  it follows, and a `find` that hands paths to an interpreter is refused when
  it can reach remote-tracking refs past what the guard lists.

<!-- codeflow:release-impact patch -->
- **The guards judge every reading of text a shell may read more than one
  way.** A double-parenthesis command may be read as arithmetic or as nested
  subshells, and an arithmetic expansion whose text is not arithmetic may be
  read as a command substitution. The reader that judges shell deletions
  took only the arithmetic reading, so a deletion inside an ambiguous
  arithmetic form was not judged. It now builds each reading, judges each
  one, and refuses under `security.dangerous_commands` when any reading
  deletes a protected location. Real arithmetic, such as counters and
  comparisons, stays allowed.

<!-- codeflow:release-impact patch -->
- **A sync of `main` into a line keeps a home that `main` moved and the
  line already names.** The import check (`work.import_authority`) now
  follows every home move of an imported task on `main`'s trusted
  first-parent history since the line's merge base with `main`. It accepts
  a move made by a reviewed planning merge of records when the line already
  names the new home, or when a `todo` or `blocked` task's line copy is
  unchanged since that merge base. A later change on `main` no longer
  clears an earlier refused move. A record that newly names the line as its
  home must prove its history on `main`. A line's adoption of `main`'s
  version counts only through its own records-only planning merge of the
  exact bytes. The refusal names every refused record, not only the first.

<!-- codeflow:release-impact patch -->
- **Git commands that write work-tree files can no longer put other content
  on an enforcement file (issue 633).** git-guard now judges `git checkout`
  and `git restore` of paths, `git checkout-index` (`-n` included), `git
  read-tree -u`, `git stash apply`, `pop` and `branch`, `git stash
  --keep-index` and `--patch`, `git apply`, `git
  cherry-pick -n`, `git revert -n`, `git sparse-checkout`, `git am`, and
  `git reset --hard`, `--keep` and `--merge` to a revision by the content
  they would write, written directly or through a Git alias. It reads that
  content from the object store and refuses under `git.hook_integrity` when an enforcement
  path would receive anything other than HEAD's version. Whole-tree forms
  (`-- .`, `checkout-index -a`), Git pathspec wildcards, abbreviated
  options, patch mode, pathspec magic and a two-step index plant are all
  covered, in the session's worktree and in another one named with `git
  -C`. Restoring HEAD's content and restoring ordinary files from any
  revision still work. Branch switches, merge, rebase, pull and committing
  cherry-pick and revert keep their verdict, except that a `-c` filter,
  include or other setting that changes how Git writes files now refuses
  on them too. With `git.hook_integrity` at `warn`, such a finding no
  longer hides another Git rule's block on the same command.

<!-- codeflow:release-impact patch -->
- **The bundled SQLite no longer carries a known advisory.** The `rusqlite`
  dependency moved from 0.37 to 0.41.1, which brings `libsqlite3-sys` 0.39.1
  and SQLite 3.54.1 and clears RUSTSEC-2026-0459. The dependency audit passes
  with no suppression of the advisory, and recall's behaviour is unchanged.

<!-- codeflow:release-impact patch -->
- **Hook limits are stated and remote ref protection is checked.** The
  policy reference and ADR-0009 explain the local reference hook's
  commit-side backstop and the remote protection needed when the push hook
  is skipped. Doctor's `remote-ref-protection` finding warns for protected
  branches whose remote force-update and deletion protection it cannot
  verify, with the step that clears the gap.

<!-- codeflow:release-impact major -->
- **The Git runner reader**, which both guards use for the programs Git runs,
  applies what the launchers in front of a command do to its environment:
  the variables they assign, and the ones they remove or clear, so it reads
  the configuration Git reads. A `git` line can therefore be refused, under
  every policy, where 3.1.1 read it with the session's environment and
  allowed it: when the configuration the command's own environment selects
  makes Git run a guarded program, when a launcher removes a Git location,
  `GIT_EXEC_PATH` or `GIT_CEILING_DIRECTORIES` that the session sets, or
  when a `--config-env` variable the command assigns holds a value the
  shell fills in at run time.

<!-- codeflow:release-impact major -->
- **git-guard expands a `git` alias** with the same reading: the environment
  and the directory the command's launchers and assignments give it,
  including an `env -C` behind a launcher such as `nice`. A `git` line that
  runs an alias can therefore be refused, under every policy, where 3.1.1
  judged the alias defined in the session's environment or in the starting
  directory and allowed the line.

<!-- codeflow:release-impact none -->
- **The decision-map figure no longer goes stale as the decision count grows.** The
  technical figure on the decision map repeated the map's decision count as
  fixed text, so each new decision broke the docs portal check until the
  figure was edited by hand, and a planning pull request could not carry that
  edit. The figure's fact now reads the decision table's superseded row,
  which a new decision never changes. A unit test adds one decision to the
  map and checks that every decision-map figure fact still holds, and that a
  fact whose text or section is gone is still refused. A decision that starts
  or extends a supersession chain still needs the architecture figure's
  chains updated by hand; the portal check catches some such changes and may
  miss others. This changes this
  repository's docs portal only. No `codeflow` command, file, setting or
  release asset changes.

<!-- codeflow:release-impact patch -->
- **`git remote update`, `prune`, `show` and `set-head -a` now have their
  transport programs and credential helpers judged**, like `git fetch`;
  before, the guard did not read them for `git remote`. `git maintenance`
  and `git request-pull` are judged the same way. Local `git remote` calls
  such as `get-url` and `-v` are unchanged.

<!-- codeflow:release-impact patch -->
- **The guards judge a command a program runs from an option value as the
  same command written bare.** New refusals: when a program the guards
  know runs a command given as one of its option values, git-guard and
  exec-guard now give that command the verdict and the rule it gets
  written on its own, at the project's configured levels, so a command the
  project refuses is refused there too. Both guards read these values from
  one inventory in the code, and a test keeps the documented list equal
  to it. An option value written in a command language the guards do not
  read, such as an editor's own commands, and a build tool setting that
  names a program the tool runs, are refused under `git.hook_integrity`;
  a value that only opens the file at a line number passes. An abbreviated
  or differently cased spelling of such an option is refused under the
  same rule. The build tool's settings are judged by their decoded names,
  so an ordinary setting passes whatever its value, and an environment
  setting gets the verdict of the same variable assigned before the tool,
  with its value read as literal data. A startup setting nested in
  another startup setting is refused under the same rule. A carried
  command the program runs in another directory is judged in that
  directory when it is a literal path, and refused under the same rule
  when the guard cannot establish it; every other rule still judges it as
  run in an unknown directory. The words of a carried command are never
  read as the program's own options, and a manual program's pager is
  also judged as run in the manual's own directory. git-guard now reads
  a Git command through every launcher the guards model, the privilege and scheduling
  launchers included, reads the assignments a launcher takes among its
  own options as that launcher does, and reads the assignments written
  after each launcher when it decides the repository; where a launcher runs the
  command as another user, or its effect is not modeled, the repository
  is left unresolved, and a command that needs it is refused, in a
  shell's command that launcher runs as well. After a
  launcher option the guard does not read, every later word where the
  command may start is judged, so each rule keeps its verdict with
  `git.hook_integrity` relaxed; the agent push rule reads those starts
  too, and another rule's finding never hides it. The launchers the
  guards model are read by one closed grammar that fails closed: a
  command it cannot resolve to its final program and words is refused
  under the agent push rule in both guards, and under
  `git.hook_integrity`. That includes a launcher option written in a
  form the grammar does not hold, such as an abbreviated long option, and
  `busybox` with an applet other than a shell, a file copier or a
  modeled launcher. The
  guards keep no grammar for command runners except two daily forms, so
  any form of `parallel`, `watch`, `flock`, `script`, `setsid`,
  `unbuffer`, `su` or `runuser`, and `fd` with an exec option, is now
  refused, whatever command it runs. `xargs` with no option or only
  `-0`, `-r` and `-n NUMBER`, and `find -exec` or `-execdir` ending in
  `;` or `{} +`, each with a literal command, keep today's verdict; any
  other option, a replacement string, a nested shell or split string, or
  `find -ok` is refused. Because `xargs` adds words from its input and
  `find` puts in found paths, both forms are also refused when their
  command is Git, `gh`, `sed`, a launcher, a runner, a shell or another
  program whose words the guards read for a command (for `find`, when
  the action is given a found path), and a found path used as the
  program is refused for any program. A `--` that another option may take as its
  value no longer ends the reading of a carrier's options, and gh's
  clone arguments are read after gh's own options by a closed list.
  The way through: run the inner command directly, one command per
  call; edit files with the harness's file tool, set such a
  program in the project's committed build configuration, write the
  option's full documented name, give each startup setting in its own
  option, and give a carried command's directory as a literal path.
  Ordinary values that run an ordinary command keep today's verdict. A
  command a program reads from its own configuration files or environment
  is not read this way.

<!-- codeflow:release-impact patch -->
- **The docs portal starter takes Astro 7.4.7.** The portal and shipped
  starter now pin the release that fixes GHSA-mh32-jxcr-mh9f and
  GHSA-r3h5-4585-7x3w. Their lockfiles resolve the dependencies required
  by that release, including Markdown Remark 7.3.0 for Astro's peer range,
  and the portal records their new hashes. The hardened installer drops
  its reviewed lifecycle entry for esbuild, which the new lockfiles remove.
  `codeflow update` installs the starter's updated package files.

<!-- codeflow:release-impact patch -->
- **A task reopened after its completion was edited in place can be completed again.**
  Before, the reopen check and the history check named different blocks as the
  previous completion, so `codeflow task status` and `codeflow ci` refused the
  re-completion whichever block was archived. They now agree: once the archive
  holds the completion as made and then as edited, the re-completion passes.
  The reopen verb archives only the edited block, so add the as-made block
  ahead of it by hand, in its own commit, before completing again. A
  completion never edited in place is judged as before. A redaction combined
  with an in-place edit is not covered, and one commit that both reopens and
  archives the two blocks is still refused.

<!-- codeflow:release-impact patch -->
- **`present show` and `present close` work on a busy Mac.** The browser
  process inventory read the whole macOS process listing and refused it
  above 4 MiB, which a busy host exceeds, so both commands refused. The
  listing is now read line by line with no total bound. Each line keeps at
  most 64 KiB, and a longer line is skipped unless it holds the session's
  instance argument, in which case the inventory refuses. A process listing
  that fails still refuses. The Windows inventory now lists only browser
  processes that can be the session's, so many open browser windows no
  longer fill its bound, and the Linux scan's process count bound is raised
  to the kernel's own process id limit.

<!-- codeflow:release-impact patch -->
- **`codeflow validate --docs` reads each record fewer times on large
  projects.** The check for coordination ledger ids (`FU-`, `LN-`, `WS-`)
  now runs on the bytes the ADR, epic and task checks already read, instead
  of listing and reading every record again; the record checks read and
  parse each record once for its identity and its validation; and record
  lists are sorted by a key computed once per path. Every check still runs,
  and the findings, their order and the exit code are unchanged.

<!-- codeflow:release-impact patch -->
- **Id-registry records share their Git reads across refs.** The id-registry uniqueness scan and `codeflow ids check` list code-ref trees and read each distinct record blob once through one Git child for all ref tips. Adding branches no longer adds a Git child per tip to list and read their records. Where that child gives no whole answer for a tip or for the range's records, they are read again with commands of their own, which can add Git children and read an object again. Findings and the first refusal stay the same, with two exceptions. When more than one record in the judged range is not valid UTF-8, the refusal can name a different one of them first, because it now follows the order of the reads. And where either of them reads a record from a ref tip or from the judged range and its path names an object other than a blob, such as a submodule commit, it now always refuses.

<!-- codeflow:release-impact patch -->
- **`codeflow ids check` and `codeflow doctor`'s id check verify the commit
  graph once per run.** Before, each git history query they made, such as
  one ancestry test per landing tip, read the history overlays and verified
  the whole commit graph again, so a check over a repository with hundreds
  of refs could run for most of an hour. Both now run their history reads in
  one read-only judgment, so the graph is verified at most once per
  repository per run. Replace refs, graft files and the shallow file are
  still read for every history query, and its Git processes ignore replace
  refs. For these two checks, findings, their order, the refusal
  text and the exit code are unchanged on the same inputs. `codeflow ci`
  and other judged Git reads now ignore replace refs; `codeflow ci` reports
  a replace ref on the base as a history overlay. A commit-graph
  rewritten while the check runs, for example by `git maintenance` or a
  fetch, is detected at the next history query and refused:
  `codeflow ids check` exits 2 and `codeflow doctor` exits 1. Rerun the
  check.

<!-- codeflow:release-impact patch -->
- **The `codeflow` build takes `libz-sys` 1.1.33 for RUSTSEC-2026-0544.** Advisory
  RUSTSEC-2026-0544 affects `libz-sys` 1.1.31, which the workspace resolved,
  and fails the dependency audit. The lockfile now resolves 1.1.33, with no
  other dependency change and no audit exception. No command or output
  changes.

<!-- codeflow:release-impact patch -->
- **Policy reference tables can accompany generated lookups.** The portal
  counts only the marked schema and git hook stage tables, so authored tables
  elsewhere on the page do not change its derived lookup evidence.

<!-- codeflow:release-impact patch -->
- **A leading assignment before the environment launcher's split string no
  longer causes a refusal.** The guard read the assignment in
  `FOO=1 env -S 'git config --global user.name Probe'` as the program word
  and refused the command. It now keeps leading assignments as assignments,
  so the command gets the verdict the same command gets without them. A
  split string that is refused on its own, and an assignment that rewrites
  hook runner settings, stay refused.

<!-- codeflow:release-impact patch -->
- **Sandboxed Codex seats complete the orchestrator seat-start steps without tripping process probes.** The `cf-model-orchestrator` preflight now forbids process inventory commands (`ps`, `pgrep`, `pkill`, `lsof`, `pidof`, and `/proc` listings) during seat start, orientation, and live probes, names only checks a sandboxed Codex seat can run (`codeflow orient`, `codeflow doctor --preflight`, `codeflow doctor --builder-write-probe`, `command -v`, vendor version commands, effective config and environment reads, and the authenticated interactive canary), and directs seats to record a sandbox refusal on a start probe as `unknown` and continue until ready to take work.

<!-- codeflow:release-impact patch -->
- **The shipped starter's picomatch triage now matches the repository's own portal.** The starter's `osv-scanner.toml` had comment and `reason` text that differed from the repository portal's copy for advisory GHSA-fc5q-39xc-vjpf, so the check that keeps the repository portal identical to the starter failed. The starter now carries the portal's text unchanged. The advisory id, the suppression and its 2026-12-17 expiry are unchanged.

<!-- codeflow:release-impact patch -->
- **The present-browser test reports a browser that does not start.** When
  Firefox or WebKit failed to start in the present runtime's browser check,
  the target waited out Playwright's launch timeout and failed with a bare
  timeout. The browser check now starts Firefox and WebKit through one
  launch step that, on a failed start, names the browser build, the macOS
  version and the launch log, with the start error first. The WebKit
  version is read from the framework's Info.plist, the message reads are
  bounded and fall back to the engine, log and cause, and a cleanup failure
  is reported with the start failure, after it. The browser still does not
  start on hosts where it did not start before; the target now says so
  plainly.

<!-- codeflow:release-impact patch -->
- **The test gate no longer fails a candidate for a permission change Git
  does not track.** The generation check compared each tracked file's full
  Unix permission bits, so a generator that rewrote identical bytes under a
  different umask, for example 0644 to 0600 under `umask 077`, failed with
  "generation changed the candidate" although Git showed no change. The
  check now compares what Git records for a file: its content, its kind
  (regular file, link or submodule) and the owner execute bit. A change to
  any of those, an added or removed tracked path, and an unreadable tracked
  file still fail the check. The per-target check now also names a path
  that left the index during the target, as the whole-run check already
  did.

<!-- codeflow:release-impact patch -->
- **What the generation check no longer compares.** When a file's content,
  kind and owner execute bit are unchanged and it reads, the check ignores
  its owner read and write bits, all group and other permission bits,
  setuid, setgid and sticky. Git records none of these. The check does not
  enforce filesystem permission safety: setuid and access-permission
  changes can be security-relevant elsewhere, and this check does not
  detect them. As before, it does not measure owner identity, ACLs,
  extended attributes or timestamps, and it does not see a change restored
  before the next snapshot.

<!-- codeflow:release-impact none -->
- **Quick gate contract scans run every target and list all failures.**
  `scripts/contract-scans.py` now passes `--no-fail-fast` to each Cargo test
  command, runs all four commands to completion even after an earlier failure,
  and prints a final summary of targets run, targets failed, failing target
  names and failing test names. Exit status behavior and the empty-suite
  refusal are unchanged. This changes this repository's own quick gate script
  only; the shipped scaffold and `codeflow` commands are unchanged.

<!-- codeflow:release-impact minor -->
- **`work.import_authority` accepts unchanged-base syncs, docs-bearing planning landings, and an optional settled-history cutover (`TSK-1605`).** When syncing the default branch into a long-lived integration line, a task whose criteria the receiving line only inherited, through merges that decided nothing about them, no longer fails with `accepted criteria cannot be resolved`. A line whose history amended, removed or re-planned the criteria, or planned and withdrew the record on a merged branch, still competes, even when it later restored them, and an ambiguous or unreadable history still refuses. Planning landings that move a task's home or introduce a task on the default branch targeting a line now admit `docs/` alongside `project-management/` records (`PLANNING_LANDING_PATHS` = `[Record, Doc]`), while keeping `AGENTS.md`, product code, hooks, policy, CI, and templates blocked. An optional, off-by-default trusted-policy key `git.import_authority_settled_before` (a 40-hex commit SHA on the default target's first-parent history, read only from the default tip) lets operators mark historical default-branch completions at or before that commit as settled on a sync while keeping exact-blob, owned-path, clean-remerge, exact second-parent source, and post-cutover completion proofs enforced.

<!-- codeflow:release-impact minor -->
- **Pre-push and CI commit-body checks honour a reviewed exempt commit list (`TSK-1665`).** Added the optional, off-by-default policy key `git.commit_body_exempt_commits` (an array of 40-lowercase-hex commit SHAs read from the policy authority on the destination's default branch). When `codeflow ci` and the pre-push hook evaluate committed history, commits listed in `git.commit_body_exempt_commits` skip `git.commit_body` while keeping `commit_format`, `ai_attribution`, `commit_emoji`, `policy_characters`, and `commit_ticket` enforced. Pending new commits at `commit-msg` and any unlisted commits remain fully subject to `git.commit_body`.

<!-- codeflow:release-impact patch -->
- **Branch listings with patterns or generated revisions run in a
  session.** The guard refused read-only `git branch` listings whose
  arguments it could not expand, such as `git branch -a --list '*344*'`
  and `git branch --contains "$(git rev-parse HEAD)"`, under the discard
  and protected-branch rules. It now reads the options as written: a
  listing runs when every option is a listing option, list mode is set,
  and a generated value is quoted and sits in a filter, `--sort` or
  `--format` value. A force delete still needs branch names the guard can
  resolve, and a generated or pattern word anywhere else still refuses,
  since the shell can turn it into `-D`. A discard command with an
  unquoted brace group, such as `git branch {-D,old}` or
  `git reset {--hard,HEAD}`, now refuses; before, the guard read the
  braces as text while the shell expanded them into an option.

<!-- codeflow:release-impact patch -->
- **Codex seats no longer leave `/tmp/.git` on a Linux host (`TSK-1690`,
  issue 929).** The managed `cf-guard` profile extended `:workspace`, which
  made `/tmp` a writable root, and Codex protected `.git` there with
  bubblewrap's `--tmpfs /tmp/.git`, which created an empty `/tmp/.git` on
  the host. Git and Python tools that walked up from `/tmp` then took it for
  a repository, and gates that needed a temporary folder outside any
  checkout failed. `cf-guard` now sets `":slash_tmp" = "read"`, and
  `cf-builder` inherits it. Every Codex seat launches with `TMPDIR` set to
  its own folder, `$HOME/.cache/codeflow/seat-tmp/<seat>`, so its temporary
  files go there; the transport rule's posture table and the Herdr launch
  steps show it. Add the `TMPDIR` setting to any Codex seat started by
  hand, and remove an existing empty `/tmp/.git` once no seat is running.
  A program in the seat that ignores `TMPDIR` and opens `/tmp` by path now
  fails, because `/tmp` is read only.

<!-- codeflow:release-impact none -->
- **Quick-gate doc budget and clippy fixes.** Tightened prose in
  `docs/architecture/enforcement-planes.md` to bring its Technical section
  under the 1500-word altitude limit, and extracted a private helper from
  `evaluate_ruled` in `crates/codeflow-core/src/hooks/exec_guard.rs` to
  satisfy `clippy::too_many_lines` without changing verdicts. Resyncing this
  repository's installed settings and baselines with `codeflow update` is a
  separate owner step.

<!-- codeflow:release-impact patch -->
- **Fix Windows cfg gating, docs-portal manifest, and guard test suites for v4.0.0.**
  Added `#[cfg(unix)]` and `#[cfg(not(windows))]` gating for unix-only helpers
  and test bindings in `saved_state.rs`, `script_env.rs`, `order.rs`, and
  `repo.rs`; regenerated `docs-portal/scripts/runtime-scripts.json` and its
  starter mirror for the current `package-lock.json` digest; resolved
  `:slash_tmp` in `doctor`, unique-prefix `env` long options in `deletion.rs`,
  literal safe `sed` script filtering in `startup.rs`, and zsh `extendedglob`
  boundaries in `privilege.rs`; and aligned the remaining contract, scaffold,
  and Linux `TMPDIR=/tmp` tests (TSK-1706).

<!-- codeflow:release-impact patch -->
- **Accept `workflow_dispatch` and `schedule` `codeflow-ci` runs in release authority check verification.**
  Updated `release-plan-authority.yml`, `release-main-recheck.yml`, and
  `scripts/release.py verify-checks` so `codeflow-ci.yml` accepts exact-SHA
  `main` runs from `push`, `workflow_dispatch`, or `schedule` while keeping
  `codeflow-release.yml` strictly `push`-only and all five
  `required_publication_checks` intact, failing closed on any newer failure,
  incomplete run, non-`push` skip, wrong branch, wrong SHA, or PR event; also
  gated `GITLINK` under `#[cfg(unix)]` in `ids_ref_parity.rs` and restored the
  synced `.codeflow/docs-portal.json` trailing newline for `present-web-build`
  (TSK-1707).

<!-- codeflow:release-impact patch -->
- **Fix Windows deletion glob/drive resolution, recovery bundle paths, and guard path handling.**
  Preserved Windows drive prefixes without prepending `/` in `deletion::glob_paths`
  and `deletion::real_prefix_checked`, separated lexical protected-target matching
  for `rooted_unplaced` `/`-rooted deletions in `dangerous.rs`, stripped verbatim
  `\\?\` prefixes before passing recovery bundle and worktree paths to `git` in
  `work_release.rs`, normalized `Places::held()` paths to forward slashes in
  `saved_state.rs`, recognized Windows backslash script paths in `script_env.rs`
  and case-insensitive removed env vars in `runners.rs`, and aligned the 28
  Windows-only Rust test fixtures across `codeflow-core` and `codeflow-cli`
  without weakening any guard floor (TSK-1708).

<!-- codeflow:release-impact patch -->
- **Resolve final Linux and Windows CI blockers for v4.0.0.**
  Gated Unix-only test helpers and imports in `orchestrator_seat_start.rs`
  under `#[cfg(unix)]` so Windows clippy compiles cleanly; consulted the
  composed deletion reader before falling back to `UNRESOLVED_ABSOLUTE_PATH`
  so brace-expanded and multi-operand `/`-rooted `rm` commands such as
  `rm -rf /{etc,tmp/x}` report their concrete protected target on Windows
  while keeping every non-protected `/`-rooted operand refused fail-closed;
  failed closed immediately on filesystem roots in `repo::contains_git_directory`
  without walking live host trees (eliminating the Linux `/proc` race and
  Windows volume-walk timeout), checked `.git` absence before `Repository::open`
  in `same_checkout_root`, and balanced `saved_state_tests` worker scheduling
  (TSK-1710).

<!-- codeflow:release-impact patch -->
- **Update docs-portal Vite and fix Windows CI.**
  Updated `vite` from `8.3.5` to `8.3.7` (with its required transitive
  `postcss` `8.5.32`, `rolldown` `1.2.18`, `@oxc-project/types` `0.156.0`, and
  `@rolldown/binding-*` `1.2.18` entries) across `docs-portal/package-lock.json`
  and `assets/docs-portal/starter/package-lock.json` to resolve OSV advisory
  `GHSA-p4f5-76q4-ffq7` with zero unrelated lockfile churn, regenerated
  `runtime-scripts.json` in both trees, synced `.codeflow/docs-portal.json` via
  `scripts/design-tokens-sync.ts`, gated the Unix-only `restored_symlink`
  tracking variable in `crates/codeflow-cli/tests/work_cli/release.rs` under
  `#[cfg(unix)]` for Windows Clippy. Split the saved-state differential into
  24 tests so nextest can distribute the full corpus across Windows CI
  partitions (TSK-1712).

<!-- codeflow:release-impact patch -->
- **Consistent CI ranges.** `codeflow ci` resolves base and head commits and
  branch context before checking a range. A branch's declared target supplies
  the local base before the protected-branch fallback. Ref names and commit
  IDs select consistent acceptance context; ambiguous commit IDs and detached
  runs name the context to pass instead of recommending a task reopen. Named
  bases retain target intent and protected PR checks. First pushes keep the
  destination target when their merge base has no branch name. A declared target
  counts only when it is a protected branch or an epic line that records on a
  protected branch or at the line's `origin/<line>` ref bind to the branch's
  epic; a local-only line never counts, and any other target selects neither
  the base nor the acceptance target. None can hide changes by containing the
  head. Declared bases use only `origin/<name>`; local protected branches
  never supply them. Missing remote refs warn and keep the protected fallback.
  CodeFlow cannot verify host protection offline: protect `integration/*` and
  every name in `protected_branches` on the host. A bare run reads the local
  remote-tracking ref; git-guard refuses update-ref of `refs/remotes/*`.
  The pre-push hook applies the same judgement and uses a second protected
  name only when its advertised tip equals the destination default's tip.
  Default targets retain protected PR checks. Pre-push validates target names
  and keeps context failures blocking; planning branches use the same epic
  target locally and in the hook.

<!-- codeflow:release-impact patch -->
- **Local release-impact verdict.** `scripts/release.py check-local` checks a
  base, head and PR body with the hosted release-impact rules before a push.
  Pre-push reports marker-floor and entry-equality mismatches as warnings
  when `CODEFLOW_PR_DRAFT` names a body, and says when no body was checked.

<!-- codeflow:release-impact patch -->
- **Local history checks refuse rewritten parents.** Acceptance binding,
  journey scope, reopen detection, landing checks, reviewed stacks and
  range selection share a guarded history reader. A graft file or any ref
  under a replace-ref base, including nested and suffixed names, produces
  `cannot verify`; a walk that reaches a shallow boundary
  also refuses. Pre-push, `work start` and local `codeflow ci`, including a
  task-less branch without a PR body, no longer accept parent links supplied
  by those overlays. Each read-only judgment checks its history metadata
  once, keeping long parent walks from repeatedly scanning every ref.
  Remove the overlay or use a clean clone. `codeflow ci` and pre-push now
  refuse any shallow clone; run `git fetch --unshallow` or use a CI checkout
  with `fetch-depth: 0` to provide full history.
  Shallow checks include linked worktrees. Judging Git subprocesses ignore
  inherited repository and object-store redirects and disable commit-graph
  reads. The reader checks cached graph parents and ancestry metadata
  against commit objects; ordinary commit-graphs remain allowed, while a
  mismatched cache must be removed before retrying. Graph files and their
  selection manifests are rechecked before guarded ancestry calls and walk
  steps, including Unix ctime to detect writes with restored mtime. A cache
  rewritten during a judgment, for example by Git maintenance, refuses once:
  retry; if it persists, remove the cache. A newly planted cache also refuses.
  A graph entry for a missing commit gives the remove-cache remedy.
  Relative graft overrides
  resolve from the query directory. No policy or record migration is needed
  (TSK-287, issue 122).

<!-- codeflow:release-impact patch -->
- **The exec guard now judges what an interpreter is given, not only its
  inline code.** In 3.1.1 and earlier, `exec-guard` never read an
  interpreter's arguments, so `python3 - "<repo>/.claude/settings.json"`
  with a heredoc that wrote `sys.argv[1]` was allowed, and an agent could
  change the settings file where the guard hooks are wired
  (sathyassn/codeflow#173). The guard now judges the arguments and inline
  code of `python`, `python3`, `node`, `nodejs`, `perl` and `ruby`, a
  version suffix included (`python3.13` counts as `python3`), from every
  directory the line may run them in, including through launchers, `xargs` and
  `find -exec`; on a line where a shell or interpreter runs, it judges
  every quoted string as possible code, and every word when the program
  itself comes from a pipe, a here-string, a descriptor or a substitution.
  Text the line composes (assignments, `printf`, `echo` and zsh `print`,
  command substitution over those builtins, arrays, loops and child
  shells) is read closed-world, as bash and zsh build it: a value resolves
  only from literals read exactly through a construct the guard models,
  and any other construct that feeds it refuses as cannot-verify, named
  by its family. Grammar the guard does not model makes the directory set
  unknown, and every word is then judged by its trailing components. A
  path that names an enforcement file refuses under `git.hook_integrity`,
  and one naming policy authority metadata refuses whatever the level;
  reading an enforcement file with an interpreter now needs a reader
  (`cat`, `jq`, `grep`) or a redirect into its stdin. The output of a
  program other than the modelled builtins is outside text, judged by its
  trailing components as an unassigned variable is, and also as if
  empty, the spelled pieces around it joined. The guard stops at shell
  grammar (operator decision, 2026-10-15): code in a file the guard does
  not read, and a path the interpreter's own code builds at run time (such
  as Python adjacent string literals or a node `+` concatenation), stay
  past the guard, and the OS sandbox's write denies and the permission
  preset are the backstop. Some ordinary
  lines that run an interpreter now refuse: a composition the guard
  cannot read exactly (a parameter operator on an assigned value, an
  escape or option cluster it does not model, an array element
  assignment, a declaration builtin with options), `read` from text the
  line spells, a glob or unquoted program output given to `printf`,
  program output between spelled pieces that would join to a protected
  path if empty, `cd .claude && cd .. && python3 tool.py settings.json`,
  and a repo-root `find . -execdir`. Installing the 3.2.0 `codeflow` on
  `PATH` brings the refusal.

<!-- codeflow:release-impact minor -->
- **Pre-push checks every pushed branch.** With `git.test_gate_on_push` at
  `block`, an unchecked new commit makes the pre-push hook refuse the push.
  Tree checks use the strictest gate from the working copy, HEAD and the
  destination authority, so an uncommitted policy edit cannot lower it.
  Dirty tracked files, hidden index flags, sparse checkouts and missing or
  mismatched submodules require a clean, complete checkout at the pushed
  commit. Initialized submodules now work with quick-target snapshots.
  A clean, complete checkout at the pushed commit always runs tree checks
  first. Other checkouts need no tree checks only for commits held by an
  advertised destination branch, preserving `codeflow epic new --integration`
  from a planning branch. Tags and other refs never qualify. The ancestry proof reads commit
  objects with commit-graph, replace refs and grafts disabled. The hook times the ancestry walk and reuses its cached advertisement.
  Lower levels name unchecked trees
  and the checks to run; `off` and `allow` name the inactive gate.
  Untracked files can still influence quick targets; the pass output
  states this limit. Tag and other non-branch pushes are unchanged.

<!-- codeflow:release-impact patch -->
- **Default-branch lookup failures name the remote cause.** `codeflow ci`
  and pre-push report one `ci.destination_unavailable` refusal for a timeout,
  authentication failure, malformed advertisement or unusable default branch,
  with network and remote repair advice. Timeouts get up to two retries with
  a short backoff. Pre-push shares the final lookup across pushed refs and
  child checks. Unanswered destinations still refuse; local tracking refs
  never supply a replacement answer (TSK-305, issue 161).

<!-- codeflow:release-impact patch -->
- **Destination URLs are shown without credentials.** Refusals, notes and
  printed rerun commands from `codeflow ci` and pre-push replace the
  userinfo of a destination or upstream URL (`user:token@`) with `***`,
  keeping the scheme, host and path. Registry and work-claim diagnostics
  also redact userinfo when Git reports remote URLs (TSK-305).

<!-- codeflow:release-impact patch -->
- **Inherited task criteria on diverged lines.** A task push can use its
  integration line's amended criteria when main still holds the criteria
  the line inherited and replaced, even if main edited the record's other
  text. Concurrent amendments and criteria restored by reverts,
  independent reintroductions or manual merge resolutions still compete,
  whatever text the restoring commit writes. History
  used to prove inheritance must be readable and complete, including older
  history below a recovered record. The check names the criteria authority
  and the held versions behind a refusal. Migration: none.

<!-- codeflow:release-impact patch -->
- **A misshapen acceptance file is refused by name.** `codeflow task status
  <id> complete --acceptance <file>` (and `epic status`) used to insert the
  file as it was. A file that lacked the top-level `acceptance:` key, such as
  one that began with the fields the Closeout comment lists, was then
  refused as "a complete record needs an acceptance block in its Closeout",
  which named the task record and read as a problem with it
  (sathyassn/codeflow#175). The command now reads the file first. It
  refuses a file without the top-level `acceptance:` key before it writes
  the record, and the message names the file, the key and the fields the
  key holds. A file that is not valid YAML and does not open with
  `acceptance:` is refused with the file name and the parse error. A file
  that opens with `acceptance:` goes on as before to the field checks,
  which report the real field problems; the field checks, not YAML, judge
  the block, so a value such as `none: nothing deferred` is still
  accepted. The `--acceptance` help and `docs/cli.md` now say that the file
  holds a top-level `acceptance:` key and list its fields. The only
  behaviour that changes is the refusal of a file that never worked.

<!-- codeflow:release-impact patch -->
- **Acceptance after a line adoption.** A reviewed direct commit adopted by
  a landed epic entry no longer blocks completion of an earlier landed
  task. Unlanded entries, unreadable history and adopted commits that
  change the task's acceptance block still refuse the binding.

<!-- codeflow:release-impact patch -->
- **Scaffold writes preserve a newer pin.** `codeflow update` and a repeated
  `codeflow init`, including tier upgrades, refuse before changing
  project files when the binary is older than the project's `scaffold_version`.
  The refusal names both versions and asks you to install the pinned version. An
  unparsable pin also refuses and names its value, file and correction.
  The refusal preserves
  release digests and managed files, including with `--force`. Only binaries
  carrying this fix enforce it; older released binaries can still lower the
  pin and install older scaffold assets.

<!-- codeflow:release-impact patch -->
- **The installed `cf-ship` release-integration reference no longer sends an
  adopter to a CodeFlow-only runner.** The reference told every project to
  reproduce a release integration with
  `cargo run -p codeflow-cli --example release_integration`, a runner that no
  scaffold installs. CodeFlow also retired that runner and its repository-only
  integration workflow, because its releases ship from `main`. The reference
  keeps the conditional rule: read the configured integration result after an
  epic-line landing, and route a failure to the open `role: release-integration`
  task. Run `codeflow update` to refresh the installed skill.

<!-- codeflow:release-impact none -->
- **Presentation test cleanup.** Browser stand-ins use a shell builtin to
  wait without spawning an orphaned helper. Their teardown reaps every
  owned child, including an exited group member held unreaped by the tests,
  so a busy macOS host cannot leave a leaderless fixture group behind.
  Product behavior and browser ownership checks are unchanged.

<!-- codeflow:release-impact patch -->
- **A killed docs portal run no longer blocks the next one.** The workflow
  lease for `check`, `build`, `dev` and `preview` now records its owner, the
  coordinator process, each writer it starts and, on POSIX, the process group
  each writer leads. When the coordinator and every writer group on the same
  host have exited, for example after `kill -9` or a timed-out gate target,
  the next run reclaims the lease at once and prints one line naming the dead
  owner. A live coordinator or writer always blocks, whatever the lease age,
  and its process ids are named. Anything the lease cannot prove safe keeps it
  until the four-hour age rule: a coordinator killed while starting a writer,
  another host, an older lease without an owner, a failed liveness check, and
  on Windows any lease that names a writer, which the finished workflow
  therefore leaves in place. An owner record that keeps changing refuses
  until a later attempt sees a stable record. A run that cannot stop a
  writer, or cannot prove its group gone, fails and keeps the lease.

<!-- codeflow:release-impact patch -->
- **One version parser for every pin check.** `codeflow update --pin` refuses
  a version that is not `MAJOR.MINOR.PATCH` with an optional prerelease and
  build, such as `3.2` or `3.2.0x`, before any download or write, and names the
  value. A hand-edited `scaffold_version` the parser rejects, such as `10.0`,
  is named by `update --pin` and by `codeflow doctor` instead of being ordered
  as text, even when both branches carry it or no target branch exists, and
  the behind-the-binary warning stays quiet for it. The `codeflow_older`
  function in the generic, GitLab and Bitbucket CI templates now orders pins
  as codeflow does (`rc.2` before `rc.10`, build metadata ignored, no
  overflow on large numbers) and refuses a version that is not
  `MAJOR.MINOR.PATCH` with an optional prerelease and build.

<!-- codeflow:release-impact patch -->
- **Hard-secret shell paths match without a directory prefix.** The shared
  glob matcher now includes zero directories for `**/`, so bare `id_rsa`,
  `id_ed25519`, key and certificate names receive the same refusal as nested
  paths. Relative paths to configured home stores are checked from the hook
  working directory. The `.env` and source-name groups keep their existing
  shell limitations and file-tool exceptions. Installing the updated binary
  activates the fix; no policy migration is needed.
  The matcher change also makes `**/` match zero directories in
  `scaffold.ignore` and edit-guard globs. Shell checks also cover home aliases,
  ASCII case variants, store-reaching patterns and input redirects, and
  reader paths after literal directory changes. A quoted wildcard stays
  text, so a search pattern such as `rg '^/etc/.*' docs` is not read as a
  path to a store.

<!-- codeflow:release-impact major -->
- **The hosted policy verdict runs only the default branch's code.** The
  `codeflow-policy` workflow's verdict job, still named `commit standards`,
  now runs only on `pull_request_target`. For every pull
  request, whatever it targets, it checks that the run is for the default
  branch, checks out exactly that commit, installs the codeflow version the
  default branch pins, and judges with the default branch's policy and
  work-record baseline (`--policy-from`, `--baseline-from`). It fetches the
  pull request's base and head only as git data, and asserts after every
  step that the checkout has not moved. A pull request into an integration
  line is no longer judged by the line's policy or pin, and the job refuses
  when the default branch has no `.codeflow/policy.json`. Push, schedule
  and dispatch runs check the id registry in a new managed workflow,
  `codeflow-registry.yml`, under the name `registry check`, so they create
  no check under a trusted verdict's name. A ruleset or protection rule
  that requires `commit standards` keeps working unchanged. `codeflow ci` also
  warns, under `ci.workflow_change`, when a change edits a managed
  workflow, naming the triggers, permissions and jobs it changes.

<!-- codeflow:release-impact patch -->
- **A Codex builder seat can take the gate lock.** A builder seat starts in
  the main checkout root and gets the `cf-builder` profile as that checkout
  has it, which can predate a CodeFlow update; a seat launched as the launch
  table said could then not write `~/.codeflow/locks`, so `codeflow reserve`
  refused with "gate lock unavailable". The builder launch now also passes
  `-c 'permissions.cf-builder.filesystem={"~/.codeflow/locks"="write"}'`,
  which Codex merges into the root's profile. A builder runs `codeflow
  reserve` and quick-mode heavy targets under the shared lock; full gates
  and their evidence stay with the primary, and no Codex seat writes
  `~/.codeflow/gate-runs`. Review seats (`cf-guard`) write neither folder.
  `codeflow doctor --preflight` now runs a write probe under `codex sandbox`
  with the builder launch overrides and the managed config, from the main
  checkout root, covering both gate lock folders and the common `.git`
  objects and refs. It exits 1 when a write is refused or Codex refuses the
  overrides, and says builder readiness is not established when the probe
  gives no result. `codeflow doctor --check permissions` reports what the
  Codex profiles grant on the two home folders, resolving grants on a
  covering folder, and inside a Codex sandbox treats the unwritable
  evidence folder as by design and points at the builder relaunch for the
  lock folders. Update the launch line of any builder seat started by hand.

<!-- codeflow:release-impact patch -->
- **A Codex builder seat no longer reaches private or cloud metadata
  addresses.** `cf-builder` had local binding on, and Codex then skips its
  proxy's private-network checks, so a builder seat could connect to
  addresses such as `192.168.1.1` and `169.254.169.254`. `cf-builder` now
  keeps local binding off, as `cf-guard` does, and the builder launch passes
  `-c permissions.cf-builder.network.allow_local_binding=false` for a main
  checkout with the older table. A builder seat can no longer serve on a
  local port, so tests that start a local server run on the primary.

<!-- codeflow:release-impact patch -->
- **A first adoption pushes and completes in its own pull request.** When a
  repository's default branch already exists without `.codeflow/policy.json`,
  as a new hosted repository's "Initial commit" does, the adoption task
  branch now passes the pre-push hook, `task status complete` and
  `codeflow ci`. Until the policy lands, release branches are named by the
  built-in pattern `integration/release-*`, as for a remote with no default
  branch yet. This applies only when no commit in the default branch's
  history has carried a policy. A policy that was there and was removed
  still refuses, and so does a clone that cannot prove the absence because
  it is shallow, grafted, replaced or missing objects (issue 182).

<!-- codeflow:release-impact patch -->
- **The starter ADR no longer blocks an adoption push.** `codeflow init`
  now writes `docs/decisions/ADR-0001-stack-choice.md` with a `uid`, as
  `new` does for records. In an existing repository it also reserves
  ADR-0001 in the local id registry without contacting the remote, and the
  first push publishes it. Before, the adoption range added the ADR as a
  record with no uid, so the id-registry check refused the push and the
  pull request until the adopter added a uid and ran `codeflow ids admit`.

<!-- codeflow:release-impact patch -->
- **Completed work imported between lines.** CI and pre-push keep an
  unchanged completion bound to its verified home landing when a line or
  task branch merges it. Later receiving work and target policy changes
  no longer force unrelated source tasks to reopen. Imported record and
  criteria changes stay attributed to their source; altered records,
  unpublished home history, unreviewed source resolutions and unprovable
  history still refuse. A receiving-line merge's product changes outside
  verified source history require a reviewed task head, including ranges
  with no completion. A line push after landing not-yet-completed work
  waits for its completion record. Deleted homes retain proof through
  their exact record's published default-target landing; imports use the
  configured upstream remote and refusals name `work.import_authority`.
  Upstream names must identify configured remotes, and retired homes must
  retain valid integration-line history at their default-target landing.

<!-- codeflow:release-impact minor -->
- **One acceptance sequence for blocked, reopened and closed work.** A task
  that was blocked after its review, then completed, now passes its pull
  request's `codeflow ci`: the `## Blocker` section `task status` writes and
  removes is not reviewed scope, while any other text in that section, the
  criteria and the rest of the record stay reviewed (issue #198). A task
  reopened more than once keeps one chronological archive of superseded
  acceptance blocks, which `task status` and `codeflow ci` accept against
  the line and against `main` alike. An archived block stays byte for byte
  unless a validated redaction rewords it, and the newly archived blocks
  must be every completion the range's history made, in order, counting
  each occurrence (an identical block completed again after a reopen is a
  second completion), each with a reviewed commit and waiver commits that
  exist and precede it, so a
  reordered, dropped, rewritten, invented or forged archived block is
  refused
  (issue #217). A pull request that reopens its task may merge its target
  cleanly after the review, as any task pull request may, so a later
  planning change on the line no longer forces a new review; in exchange
  it is judged commit by commit after the review, so a post-review edit to
  another path that a later commit reverts is now refused where only the
  net change was judged before. A task landing counts only when its merge
  sits on the first-parent line of a receiving line the run pins
  (`--base`, `--into`, a verified line head or a release import's
  attributed source); a local branch, a fetched unprotected branch or a
  target the record declares never adds one. Local `task status` grants landing,
  stacking and waiver authority in a clone with remotes only with the new
  `--base` and `--into` options, because any process in the clone can
  change the git settings that would otherwise decide the target; without
  them it judges only the reviewed span and a refusal names the pins.
  Hosted CI pins its own base and is the authority. With pins, a declared
  target counts only when data at the pinned tip names it (the protected
  list, or an open epic there whose task declares that line; an
  `integration/` prefix earns nothing), and a pinned ref that is not
  fetched refuses, naming the fetch; a clone with no remotes uses its
  local `main`, else `master`. A merge of the
  review into a side branch is therefore no landing, so the side branch's
  work needs the review. "On the target" for a waiver means the same
  pinned receiving lines, so an amendment made on a local or fetched
  branch is no target amendment. A waiver on the target must be an
  amendment the reviewed commit contains, so no merge after the review
  supplies one; a completion made after the task landed can no longer
  waive a planning amendment its review never saw. A waiver naming a records-only commit in the task's own pull
  request is accepted after a reopen of a completion that never landed and
  on a branch whose name carries no task id; after a reopen of a landed
  completion the refusal says the waiver must name a planning commit on
  the target that amends the criterion (issue #278). The same holds when
  the reopen came from a records-only commit after the review that
  changed another record, such as a removed follow-up record (issue #354),
  and every waiver refused as not on the target now says what that
  requires (a receiving line the run pins holds the commit) and names the
  route: a planning pull request into the target that amends the
  criterion, merged into the branch before the review.

<!-- codeflow:release-impact patch -->
- **A task's own criteria change on its integration line passes the
  pre-push when `main` holds a different copy.** `codeflow ci` and the
  pre-push hook read the branch's task from the judged head, never the
  checkout, so the verdict is the same from `main`, a detached checkout or
  the task's worktree. Within a bound integration line that the
  destination confirms and the task's record declares, the task's own
  change is judged against the line's tip and the range base; `main`
  stays the policy and history authority, and a completion it or another
  ref holds still refuses. A change to another task's record that leaves
  its criteria as the base holds them is no longer refused for diverged
  copies on `main` and the line. A replacing push, and `codeflow ci` run
  before it, set aside the completion only that branch's own
  remote-tracking ref holds. A line-to-main range now notes a task record
  whose criteria `main` and the line each amended, with the version the
  merge keeps (issues #304, #354, #380, #420, #454).

<!-- codeflow:release-impact patch -->
- **Hosted gate portability.** On Windows, CodeFlow's repository gate-parity
  script reads repository text as UTF-8 instead of the system encoding.
  CodeFlow's own Linux and Windows test fixtures select their Git refs,
  commit identities and hook binary explicitly, without depending on the
  developer checkout or an installed CodeFlow binary.

<!-- codeflow:release-impact patch -->
- **Landing gates execute every target.** Default full runs are non-selective and
  both integration modes refuse failed, skipped or incomplete runs. A repository
  with no targets retains the loud warning and may land, preserving 3.1 behavior.
  Local skip credit requires owner-held records without group or world write access and is
  disabled by `CODEFLOW_HOME` or a `HOME` different from the effective account
  database home. A record MAC under a `denyRead` key was considered
  and deferred; skip credit remains local convenience, never landing evidence.
  Summaries show executed and skipped counts; strict mode rejects empty
  execution or candidate-evidence skips. Explicit `--only` and mode exclusions
  are not skips and do not fail strict mode. Redaction covers literal, XML-,
  JSON- and URL-escaped sensitive and fingerprint inputs, including JSON Unicode
  and HTML-safe forms, XML/HTML numeric references, XML attributes with raw
  apostrophes, slash-safe and double URL encoding, and padded standard and
  URL-safe base64. Other transformations remain the producing tool's duty.
  Redaction preserves non-secret values and leaves tool source reports untouched.
  Selection and fingerprint fallback reasons now identify their causes; the capability rule and decision date are corrected.

<!-- codeflow:release-impact patch -->
- **Requested-mode summaries distinguish execution from landing evidence.**
  Successful quick and essential runs with no skips say "not full-gate evidence";
  skipped or empty execution still says "not complete". The task's Outcome and
  AC-1 now state the quick and essential comparison default and full mode's
  explicit `--since` rule, and the repair record attributes the hook-summary
  authorization to the primary. The documented non-Unix limit and unused
  `allows_proceed` helper remain unchanged after review.

<!-- codeflow:release-impact patch -->
- **Gate evidence tests run without host-specific Git or text defaults.**
  Fixtures set repository-local commit identities and write encoded-marker
  reports as UTF-8. Windows and other non-Unix platforms keep executing checks
  without selection credit because trusted account-home and record-ownership
  checks are unavailable; the guide and ADR now state this limit explicitly.

<!-- codeflow:release-impact patch -->
- **Repository contract states builder evidence and hosted green.** The
  project section of this repository's `AGENTS.md` now says builders cite
  targeted tests and the quick gate, and that an ordinary landing waits for
  green hosted verdicts on the line's current tip. No shipped asset changes.

<!-- codeflow:release-impact minor -->
- **Unsupported policy keys are visible.** Hooks and doctor warn when a policy
  carries a key with no enforcement reader. Script scanning and sandbox retry
  keys retain legacy validation but no longer claim working controls or ship
  placeholder defaults. Updates remove their unchanged managed values and keep
  edited values with one warning per process. The four other unsupported
  defaults are removed by the same migration. A source-derived reader contract
  guards against documented keys with no reader.

<!-- codeflow:release-impact patch -->
- **Windows interpreter paths.** Ordinary interpreter commands in a repository
  whose working directory uses a verbatim Windows path no longer fail while
  the guard reads path case. The guard still refuses unreadable enforcement
  entries and resolves existing names through the filesystem.

<!-- codeflow:release-impact patch -->
- **Windows repository paths.** Interpreter commands using a verbatim drive
  path now treat the namespace marker as part of the path. Ordinary source
  arguments remain allowed, while enforcement files and actual wildcard
  targets retain their checks.

<!-- codeflow:release-impact none -->
- **Hosted gate parity.** Script dependency discovery retains Windows drive
  paths, backslash separators and quoted paths containing spaces, so a script
  using the built binary must declare its producer on Windows too.

<!-- codeflow:release-impact patch -->
- **Interpreter enforcement arguments.** The interpreter argument guard
  added in this release checks each resolved literal, brace alternative and
  wildcard result with the shell writer's directory and worktree protections.
  Windows verbatim paths retain those protections with mixed separators.
  Quoted ordinary text remains literal, ordinary source globs avoid repeated
  repository checks, and pattern-based directory changes are unresolved.

<!-- codeflow:release-impact patch -->
- **Standalone tasks on epic lines.** A standalone task's declared integration
  line can select the CI and pre-push range when trusted records bind that
  line. The task need not belong to the epic. Tasks belonging to another epic,
  local-only lines and lines without trusted binding records remain refused.

<!-- codeflow:release-impact patch -->
- **Windows integrate merge tests.** The integrate merge tests on Windows use
  the same Git line-ending setting as the product, so they no longer report a
  clean checkout as dirty.

<!-- codeflow:release-impact patch -->
- **Interpreter paths on Windows.** Preserve checkout protection across
  verbatim and plain drive spellings, including mixed separators and globs,
  and allow ordinary project operands from linked checkouts. Code strings
  judge both literal and home-expanded `~/` paths, while bare `~` stays
  literal. Cross-check discovered checkouts against their registrations
  and their common directories, validate every registered checkout from main,
  and protect checkout integrity pointers. Home-expanded code paths also
  protect the current checkout and accept repeated native separators.
  Case-variant tests follow the fixture filesystem.
  Missing checkout targets remain prunable without locking ordinary work;
  existing conflicting targets and missing common-directory targets still
  fail closed. Single Git worktree list and prune commands remain available
  for recovery, and force removal accepts proven-absent registered checkouts.
  Protect the entire worktree administrative namespace and common and linked
  HEAD files from direct writes while preserving Git's lifecycle operations.
  Complete absolute and parent-relative code literals reaching checkout roots
  refuse; exact `.` and `./` strings and ordinary project arguments remain
  allowed. Judge double-quoted interpreter bodies after shell quote removal.
  Require regular registration files with a trailing `/.git`, and normalize
  paths consistently before proving absence. Force-removal recovery requires
  an absolute recorded target without dot components or doubled separators.
  Healthy commands load policy before ordinary command checks; recovery is
  available after discovery failure. Under the primary's repair decisions,
  `rmtree(".")` and equivalent node, perl and ruby calls remain accepted
  residuals for TSK-378, absolute own-root reads still refuse, and a folder
  without its marker remains protected until prune (SEC-377-13).
  A well-formed relative registration hiding a live checkout by naming an
  absent path remains tracked in TSK-379 AC-3.
  Under the primary's fifth repair decisions, share registration validation
  and protected-path facts within each hook invocation without reducing the
  sibling checks. Relative force removal of an absent checkout remains refused
  with prune and absolute-removal remedies. Grok R4-1 and SEC-377-14/15 stay
  tracked for a new 3.2.0 shell-expansion task, to be allocated in the next
  EPC-022 planning amendment after PR 249 lands. The installed 3.1.0 binary
  also allows the R4-1 command-substitution form.

<!-- codeflow:release-impact patch -->
- **Enforcement follows target repositories.** Protect enforcement files
  across nested, linked, submodule and unrelated repositories, including
  plain Git repositories without CodeFlow adoption. Hidden checkouts remain
  protected after an external move and prune, even below planted markers.
  Under active hook integrity, refuse discovery-setting writes, command
  bodies that change enforcement, unread command values or editor scripts,
  unresolved checkouts or Git program names, and creation in enforcement
  directories. Runner checks follow option
  spellings, aliases, command-valued configuration and environment, saved
  rebase instructions and each body's actual checkout or submodule.
  Keep foreach argument boundaries and check option bodies from their
  starting directory too. Check filesystem monitor, filter and merge-driver
  command settings for every verb. Preserve case and spaces when detecting
  earlier writes to runner sources. Global filters do not prevent ordinary
  status, config writes or cleanup outside a repository.
  Empty removal operands and quoted Windows paths retain their literal
  meaning, while empty `mv` and `rsync` operands mean the current directory;
  marker diagnostics use consistent slash-separated paths. A repository
  copied, moved, synced, extracted, linked or cloned into place earlier on
  the same line makes the next Git command there refuse. `~` and `$HOME`
  follow a HOME the line assigns, including behind `command` and `builtin`,
  and an unreadable or appended reassignment refuses. Git output options,
  read with Git's option arities and abbreviations, and aliases cannot
  write enforcement files. `git worktree add` refuses when a conditional
  include for the new worktree sets a command Git can run.
  Protect submodule and separate Git metadata, worktree moves and source-removing rsync spellings.
  Ordinary flags, Git revision expressions, HOME-based PATH extensions,
  current-user tilde paths, including `git -C ~/repo`, resolvable external Git programs,
  build cleanup, config reads, add/status pipelines and legitimate
  worktree lifecycle commands remain available. Refusals identify unreadable
  markers and name the operator's `git worktree repair` route when relevant.

<!-- codeflow:release-impact patch -->
- **Search patterns are not write targets.** exec-guard no longer refuses
  a read-only search whose pattern looks like a path, such as
  `rg --files | rg '/CHANGELOG.md$'`, as a shell startup write. The pattern
  words of `rg`, `ag`, `grep`, `egrep`, `fgrep` and `git grep` (the first
  operand when no `-e`, `--regexp`, `-f` or `--file` supplies the pattern,
  and every `-e` or `--regexp` value) are left out of the judgment, called
  directly or run by `xargs`, `parallel -q` or `find -exec`. git-guard's
  `xargs` and `find` rules no longer read such a pattern as the line
  naming an enforcement path. Only a word the shell passes as written
  counts: an unquoted glob, brace or `$` expansion such as `~/.*rc` is
  judged as before, as is any word of a `parallel` command without `-q`
  and the `rg` first operand on a line that names `RIPGREP_CONFIG_PATH`.
  A path operand, a `-f` pattern file, a redirect and any call with an
  option the guard does not know are judged as before, so
  `rg x > ~/.zshrc` is still refused (issue 242).

<!-- codeflow:release-impact patch -->
- **ripgrep preprocessors are judged by what they search.** `rg --pre` or
  `--pre-glob` runs a program on every file it searches, so both guards now
  judge each root it searches as a recursive writer's target: the home, a
  startup directory or a root holding enforcement files refuses, as does a
  `--pre` under `xargs` or `parallel`, whose files come from its input.
  `rg --pre pdftotext needle docs/` still runs where `docs/` holds no
  protected file.

<!-- codeflow:release-impact patch -->
- **Research pins survive a deleted line.** A research or decision
  dependency stays met after the producer's integration branch is deleted:
  `work next`, `work claim` and `work start` accept a pin that holds the
  producer's completed record when it is on the producer's target, the
  consumer's target or the default branch. In a repository with any
  remote, each target is read at a remote-tracking ref: the branch's
  configured upstream when it is a `refs/remotes/<remote>/<branch>` ref of a
  configured remote, else `origin/<branch>`. A local `main` that is behind
  no longer refuses a landed pin, and no local branch, ahead, unpushed or set
  as an upstream, proves a landing; a local branch counts only in a
  repository with no remote. A missing object, an open or absent record at
  the pin and a pin on no target still refuse, and the refusal names the
  refs it read (#236).

<!-- codeflow:release-impact patch -->
- **Case-different ref names are guarded.** git-guard, the
  reference-transaction hook and the edit guard close the ways a
  case-insensitive filesystem (the macOS and Windows defaults) lets one ref
  name land on another ref's file:
  - **Prefix folding.** The `refs/heads/` and `refs/remotes/` prefix of a
    ref name is compared with ASCII case folded, so `REFS/REMOTES/origin/main`
    and `Refs/Heads/main` no longer pass as other refs, and an `update-ref` or
    `symbolic-ref` name whose `refs/` prefix matches only that way is
    refused.
  - **Protected-name folding.** Protected branch names are matched with ASCII
    case folded, so `refs/heads/MAIN` is refused as `main`. This fails
    closed: a distinct branch named `Main` is refused on a case-sensitive
    filesystem too.
  - **Non-ASCII local names where the directory folds.** Where the git
    directory folds names, a local branch or an `update-ref` or
    `symbolic-ref` name with non-ASCII characters is refused, because such a
    filesystem may fold one to an ASCII letter (`ſ` names the same file as
    `s`). On a case-sensitive git directory such names are ordinary.
  - **Fetched tracking names.** A fetch may still write non-ASCII names under
    `refs/remotes/` and `refs/tags/`. Where the git directory folds names,
    the hook refuses a written ref whose name, or a directory along it,
    folds onto another spelling once case and Unicode normalization are
    ignored (an NFD `café` onto an NFC one). It also refuses a tracking ref
    whose branch, the part after the longest configured
    `refs/remotes/<remote>/` prefix, folds onto a protected branch it does
    not name; under no configured remote every possible branch is judged.
    A fetch of a remote `MAIN` beside `main`, or of `INTEGRATION/x` beside
    `integration/y`, fails as a whole, while `feat/MAIN` fetches.
  - **Housekeeping passes.** A transaction line that keeps its value, as
    `git pack-refs` and `git gc` write, still passes.
  - **Retargeted commands.** The guards probe the git directory once per
    invocation, and a probe that cannot decide counts as case-insensitive.
    A command run in another repository (`-C`, `--git-dir`, `GIT_DIR`, `cd`)
    is judged by that repository's own probe, an unreadable one counting as
    case-insensitive.
  - **Readiness needs the hook.** The hook's refusal is the control against
    a fetched alias: on a case-insensitive filesystem, readiness needs the
    hook installed with `local_ref_protection` at `block`. Readiness and the
    sync allowance also read a remote-tracking ref only under the spelling
    git stored, listing every ref and comparing names byte for byte, which
    catches an alias only while the genuine ref is packed or absent.
  - **Edit guard.** The edit guard folds case for paths under the git
    directory, refuses any such path with a non-ASCII component, and refuses
    direct writes under `.git/refs/heads`, which would move a branch without
    a ref transaction.

  Other non-ASCII folds that no guard models, and other planes such as
  pre-push and CI, keep exact matching.

<!-- codeflow:release-impact patch -->
- **Amended criteria keep their tags.** An amendment note under a
  criterion, an indented dash sub-bullet whose first word is exactly
  `Amended` or `Moved` followed by a `YYYY-MM-DD` date, no longer hides a
  `(journey)`, `(serves EPC-NNN AC-n)` or `(after release)` tag that closes
  the head line, so `codeflow ci` accepts a task with an amended journey
  criterion, or one serving an amended epic journey criterion. Other
  sub-bullets stay criterion text. When a sub-bullet hides a tag, or a tag
  sits only in a note, the refusal names it and says to move the tag to
  the start. A `(serves ...)` tag now counts only where it opens or closes
  the criterion, as the other tags do. A reflow that keeps the words but
  changes which tags count is now a criteria change (issue #199).

<!-- codeflow:release-impact patch -->
- **CI temporary folders.** The shipped CI templates remove the temporary
  folders they make when a step or script ends, after a failure or a
  hangup, interrupt or terminate signal too, so a self-hosted runner no
  longer fills up with them; a folder they did not make is never removed,
  and a cleanup that fails never changes the job's status. An exit trap a
  project setup hook sets no longer replaces the scripts' cleanup.
  The GitLab, Bitbucket and generic scripts keep their downloads, binaries
  and target checkout in one folder under `TMPDIR`, which macOS's
  `mktemp -d` ignored. The GitHub install steps use the runner's temp
  directory. `codeflow update` brings the GitHub workflows; copy the new
  GitLab, Bitbucket or generic file to get the fix there, and so that
  `codeflow doctor` recognizes its pinned install again.

<!-- codeflow:release-impact patch -->
- **Multi-session coordination.** Sessions find the guidance from the managed
  map: seat-tab cleanup, standing rules and reviews, live handoff checks
  and stuck-seat sweeps. Autonomy guidance explains scoped command prompts,
  recorded delegations, refusal recovery, gate queues and batched messages.
  Hook trust and other human gates retain their approval requirements;
  host-run recovery requires an explicitly approved route landed by a human
  on the protected target. Standing-rule records also require a human merge;
  a recovery route names its approving operator and a delegation names a
  human delegate. Relayed standing rules grant nothing, and peer command
  prompts require full-text, one-time approval. Hosts verify remote target
  records, human PR merges and forge-attributed operator approval before
  using recorded authority. The evaluation kit accepts native Codex dispatch
  links in both legacy and platform-suffixed temporary directories.
  Shared forge logins need independent human evidence; agent-authored
  approvals, App or automation merges and agent-added fork remotes grant
  nothing. Merge-authority records follow the same landed approval rules.
  The always-loaded map and Claude notes compare every account listed by
  `gh auth status`; a non-match alone does not prove independence. Seat-relayed
  input never supplies direct operator confirmation. Canonical repository
  checks use the operator-established origin recorded in Git config.

<!-- codeflow:release-impact patch -->
- **A directory change is not a startup file write.** The shell's own
  `cd`, `pushd` or `popd` whose operand the guard cannot resolve is no
  longer refused under `security.shell_startup` (issue 342), on a line
  made only of bare `cd`, `pushd` and `popd` builtins with literal or
  plain `"$var"` arguments. Any other line keeps the write judgment. The
  line passes under `security.text_guard: relaxed`; the default strict
  rule refuses its run-time operand.

<!-- codeflow:release-impact patch -->
- **Commands the shell and the guard would read differently.** A command
  holding a NUL byte is refused. The headless-run check no longer guesses
  the program after an `xargs` option it cannot place (GNU's bare
  `--replace`, `--eof` and `--max-lines`, BSD's `-J`, `-R` and `-S`), and
  reads GNU-prefixed launchers such as `gxargs`.

<!-- codeflow:release-impact patch -->
- **Resolved update conflicts stay resolved.** After resolving a managed file's
  `.new` proposal and moving it over the live file, rerun `codeflow update` to
  record the correct shipped baseline. The same release keeps the project
  change without another conflict; later releases merge against that baseline.
  Unresolved proposals, conflict markers and inconsistent resolution metadata
  stop the update without writes.

<!-- codeflow:release-impact patch -->
- **Shell expansions retain checkout protection.** Resolve on-line
  assignments, directory and home parameters, and static substitutions
  before judging interpreter paths and shell writes. Track the working
  directory separately from the assignable `PWD` parameter. Refuse unread
  interpreter expansions near checkouts, and protect checkouts created or
  moved earlier on the line. Ordinary resolved paths and add-then-status
  remain available. Judge code supplied to shells through inline strings,
  stdin and process substitutions, and track links created on the same line,
  including archive pass-through and rsync hard links. GNU-prefixed programs
  (`gsed`, `gfind`, `gxargs`, `gpatch` and the coreutils writers) receive
  the same checks as their ordinary spellings in both guards.
  Script files and data input keep their best-effort verdict. Version 3.1.0
  also allowed the static-substitution case R4-1 and the same-line
  worktree-creation case SEC-377-16.

<!-- codeflow:release-impact patch -->
- **The docs portal starter takes the fixed `astro` release.** Advisories
  GHSA-98hj-9722-w3j8 (fixed in 7.3.2) and GHSA-mpr7-6m5w-76rw (fixed in
  7.3.3) affect `astro` 7.2.8, the version the starter pinned, and fail a
  blocking dependency audit in a project with the portal. The starter's
  `package.json` now pins `astro` to 7.3.8, and its lockfile moves `astro`
  and the packages its new release requires to matching releases. The
  exact `vite` override of 8.2.4 is removed, because astro 7.3.8 requires
  `vite` 8.3.1 or later and the lockfile resolves 8.3.5, which keeps the
  `launch-editor` fixes the override was added for.
  `codeflow update` installs both files; the portal's recorded runtime
  scripts are unchanged.

<!-- codeflow:release-impact patch -->
- **Explain pre-push target failures.** A blocked quick gate names each
  failed target with its exit code, timeout limit, Unix termination signal,
  or runner error. When every target command passes but tracked files change,
  the block names that gate condition and the changed files.

<!-- codeflow:release-impact patch -->
- **A merge Git concludes itself is scanned for secrets.** Git runs no
  pre-commit hook for an automatic merge, so a merge driver that wrote a key
  neither parent held reached the commit unscanned. The commit-msg hook now
  runs the staged scan, built-in patterns and the gitleaks engine when
  chosen, when Git passes `MERGE_MSG`, and refuses a message file other than
  `MERGE_MSG` or `COMMIT_EDITMSG` instead of skipping the scan.

<!-- codeflow:release-impact minor -->
- **Record an unlanded standalone cancellation.** A `plan/` pull request can
  add a standalone task record already marked `cancelled`, with its reason
  and scope disposition, naming it with `Task: TSK-NNN`. CI and pre-push
  accept the record-only range without a start claim. Active tasks and
  ranges carrying product changes keep their existing task route.
  Migration: none.

<!-- codeflow:release-impact patch -->
- **An epic line's pull request into `main` judges the line's own
  completions as its own.** A task of the line that was completed,
  reopened and completed again inside its own pull request, with a
  criteria change, now binds at its line landing, as the task pull request
  into the line was judged. Before, the line's own tip, which is the head
  of the range, counted as a target the run is not judged against, and
  every such task was refused twice. The same holds for a task of another
  verified epic line that joined the judged line and whose tip the range
  head contains. Each such binding rests on the epic-line proof of the
  line's own history at the exact tips it covers. A line tip beyond the
  range head, a line that fails the epic-line proof (a workspace root
  branch included), a task that targets `main`, a forged completion and a
  record changed after its landing are still refused.

<!-- codeflow:release-impact patch -->
- **Acceptance findings say what they compared.** A finding about changes
  after a task's reviewed commit now reads "2 paths changed between the
  reviewed commit `<R>` and `<at>`, first: `<path>`", so a large count from a
  sync merge is visible. When `codeflow ci` runs without a pull request body
  on an `integration/` line that fails the epic-line proof and judges it as
  frozen task work, it prints the reason once; a range that carries only
  what a planning amendment may is judged as one and prints nothing. A
  finding about a completion bound at the range head names "the range head
  `<sha>`" instead of "the completion". Update any
  script that matches the old "`<path>` changed after the reviewed commit"
  wording.

<!-- codeflow:release-impact minor -->
- **The review window lifecycle.** The review header has an End review
  control: it sends any queued notes as a review first, then ends the session
  and quits the isolated browser, as `codeflow present close` does. Closing
  the last review window keeps the session open, and the isolated browser
  quits 15 seconds later unless a window reopens. `codeflow present show` on
  a running browser opens a new window in it instead of refusing; on macOS
  the refusal left a running browser with no window.

<!-- codeflow:release-impact patch -->
- **Presentation review repairs.** Tabs switch between panels and use their title in the section list. Block titles stay below subsection headings. HTML stages receive theme styles inside the export sandbox so their SVG marks stay visible. Hovering empty figure space outlines the figure without glowing every mark, and the figure title names that target. `present check` rejects out-of-range figure dimensions and JSON facts with the wrong check kind, and warns when explanations lack figures or narrative dominates.

<!-- codeflow:release-impact patch -->
- **The `codeflow` build takes the fixed `tokio` release.** Advisory
  RUSTSEC-2026-0386 affects `tokio` 1.53.1, which the workspace lockfile
  resolved, and fails a blocking dependency audit. The lockfile now
  resolves `tokio` 1.53.3. No command or output changes.

<!-- codeflow:release-impact patch -->
- **The docs portal and its shipped starter take the fixed `fast-uri` and
  `undici` releases.** Advisories GHSA-333x-w4r6-6crp, GHSA-w74x-v6f9-j3xg,
  GHSA-wjr9-j795-jxcr and GHSA-xhq7-xmqj-769h affect `fast-uri` 3.1.8, and
  GHSA-4qv8-2p9j-2685, GHSA-f72v-6w45-q472 and GHSA-xjj6-f33q-929c affect
  `undici` 8.10.2, both dev dependencies in the portal lockfiles, and fail a
  blocking dependency audit. The lockfiles now resolve `fast-uri` 3.1.9 and
  `undici` 8.12.3. `codeflow update` installs the starter's new lockfile. No
  command or output changes.

<!-- codeflow:release-impact patch -->
- **Guard parser stops false positives on quoted redirects, prefixed `; su` tokens, and inline script literals.**
  - `git.hook_integrity` narrows its `$'` / `$"` + `>` unread-redirect fallback to unquoted prefixes and unquoted `>` tokens while failing closed on ANSI-C escape quoting, unclosed quotes, command substitution (`$(` / backticks), and `>(` process substitution, so quoted conflict-marker regexes such as `grep -c '^<<<<<<<\|^>>>>>>>\|^=======$'` are not misread as shell redirections.
  - `security.privilege_escalation` enforces an inverted identifier-continuation boundary after chained `su` and its sibling privilege launchers (`sudo`, `sudoedit`, `doas`, `pkexec`, `runuser`), so prefixed words such as `; suite-inputs.tsv` are allowed while `sudoedit`, `su`, redirections, `$IFS`, quoted, and escaped forms remain blocked.
  - `git.hook_integrity` narrowly filters non-path glob-like inline interpreter code literals (such as `python3 -c` regex `r'\n##'`) from `line_path_words` while preserving path-like tokens, enforcement names, unresolved variable references, non-code arguments, and redirections, so real `curl` and inline-script writes to enforcement paths remain blocked.

<!-- codeflow:release-impact patch -->
- **Built-in secret scan passes dotted i18n message keys.**
  The pre-commit generic credential assignment check no longer flags a
  quoted value under a credential-named field (`password`, `api_key`,
  `secret_key`, `client_secret`, `auth_token`, `access_token`) when every
  value on the line is a placeholder or a dotted message-catalog key (such
  as `landing.ask.a.password`). Multi-word passphrases, a live credential
  value beside an exempt value on the same line, and every fixed token shape
  are still refused. `docs/policy-reference.md` documents the built-in
  patterns and filters, and `docs/troubleshooting.md` adds narrow gitleaks
  allowlist patterns for `Accessible` UI copy, `apiOp` fields, and
  generated `key` entries (WQ-1267).

<!-- codeflow:release-impact patch -->
- **Pre-push selects the destination default branch when a task's declared epic integration line is stale.**
  When a task branch (or stacked main-based chain) is based on the destination's
  default branch while the epic's advertised integration line is already an
  ancestor of (strictly behind or merged into) the default branch,
  `codeflow git-hook pre-push` now falls back to the destination default branch
  for `--base`, `--into`, and `bounded_by` instead of diffing from the stale
  integration branch. Active integration lines with commits not yet in the
  default branch keep using their declared line.

<!-- codeflow:release-impact patch -->
- **Guards fall back to `origin/main` when the remote `HEAD` names a missing
  integration line.** When `refs/remotes/<remote>/HEAD` points to an
  `integration/` tracking branch that is missing locally, such as an epic line
  deleted after it landed, `exec-guard`, `git-guard`, `orient`, and `doctor`
  now read policy from `refs/remotes/<remote>/main` when that ref names a
  commit directly, instead of refusing every command (WQ-1266, TSK-1678). The
  source is labelled as a fallback with the clearing steps (`git fetch` and
  `git remote set-head`), and the read stays out of the remote-tracked state so
  `security.text_guard: relaxed` and transport admission remain off. Missing
  branches outside `integration/`, missing or symbolic `main`, and all other
  refusal cases keep their refusal.

<!-- codeflow:release-impact patch -->
- **`codeflow ci` no longer runs out of memory on large record diffs.**
  Judging a pull request that changes hundreds of task records walked each
  record's history and kept a full copy of the parsed record for every
  commit visited, and copied each tree's task file list on every lookup.
  On a large repository this grew past 8 GiB and the run was killed. The
  record store now shares one parsed record per task file across every
  commit that holds it, and lists each tree's task files once. The
  judgement itself is unchanged (item 2189).

<!-- codeflow:release-impact patch -->
- **git-guard runs landed repository tools and test runners again.**
  The executed-script check from TSK-1705 refused landed scripts that name
  `GIT_CONFIG*` only to strip it from a child environment, or to isolate a
  temporary test repository (`"GIT_CONFIG_GLOBAL": os.devnull`). A script is
  now treated as landed code, and its own `GIT_CONFIG*` mentions are not
  refused under `git.policy_authority`, when its exact bytes match the blob
  that the session repository's policy authority (the remote's default
  branch as fetched) records at the same path, and the index tracks that
  path with the same blob. A local edit, a staged or committed but unlanded
  change, an untracked file or copy, a symbolic link, a file in another
  repository, an oversized file, or a script in a repository with no policy
  authority is not trusted and is still inspected as before. Scripts that a
  landed script runs are still inspected, and a `core.hooksPath` injection
  in a landed script stays subject to `git.hook_integrity` (item 2190).

<!-- codeflow:release-impact patch -->
- **A standalone task's open dependency edges can be removed in a pull
  request of their own.** `codeflow ci` read a task's edges from the
  merge-base, so a pull request whose only change removed an open edge
  was refused for the edge it removed. A range whose only change is one
  standalone task's own record, and there only its `depends_on` edges
  (removing an edge, turning a code edge into a pinned `research` or
  `decision` edge, or adding a missing pin), is now admitted without
  requiring those edges to be met, since it starts no work. Code work on
  the task is still refused while the target's edges are open, also when
  the same range removes them. The dependency refusal no longer tells the
  author to commit the record on the task branch, which could not help; it
  names the routes that work: wait for the predecessor, stack on its
  reviewed head with `--on`, or land the edge change first.

<!-- codeflow:release-impact patch -->
- **Refresh an adopted documentation portal with `codeflow update --portal-only`.**
  The command updates managed starter files and pins in place and skips
  scaffold maintenance, including writes to Claude files and scaffold bases.

### Security

<!-- codeflow:release-impact patch -->
- **The release binary no longer links `zstd` releases with known
  advisories.** RUSTSEC-2026-0391, RUSTSEC-2026-0395 to 0406 and
  RUSTSEC-2026-0410 affect `zstd` 0.13.3, `zstd-safe` 7.2.4 and `zstd-sys`
  2.0.16, which `rust-embed`'s compressed asset embedding pulled in. The build
  now takes `include-flate-compress` from its upstream repository at the
  commit that moves it to `zstd` 0.14, so the lockfile resolves `zstd` 0.14.3,
  `zstd-safe` 8.2.0 and `zstd-sys` 2.1.2. No command or output changes.

<!-- codeflow:release-impact minor -->
- **Gate evidence can no longer be redirected or forged by an agent
  session.** Every gate run now executes every eligible target: a local
  run record no longer lets a quick, essential or `--since` run skip a
  check, because any process of the user, an agent session or the
  candidate's own tests included, can write those records (ADR-0089).
  Projects that declared `input_class: content` targets lose their local
  skips and run those targets again; the declarations stay valid. `--since`
  is still accepted and narrows nothing. Run records are still written and
  copied to `~/.codeflow/gate-runs/<repo>/<run-id>/`, and run ids stay
  citable. The evidence preflight, the gate's lock files, the run record,
  each target's logs and report copies, and the durable copy now refuse a
  symbolic link, a Windows junction or a planted file at the build-output
  folder, the CodeFlow home or any folder or file beneath them, instead of
  writing through it. The copy also refuses a link, a hard link or a pipe
  inside the run folder, where it used to copy through the link or block
  forever, and a target's report is read only through that walk, from the
  project or the build-output folder, as a regular file with one name.
  The same walk removes a nextest target's stale report and checks
  declared producer outputs, so a link above either can no longer delete
  an outside file or stand in for a missing output. A refusal names the
  path and fails the gate. A `target` folder or CodeFlow
  home that is itself a link is now refused: point `CARGO_TARGET_DIR` or
  `CODEFLOW_HOME` at the real folder instead.

<!-- codeflow:release-impact minor -->
- **The shipped Claude presets no longer let a sandboxed session write
  `~/.codeflow/gate-runs`.** A session can no longer edit or delete the
  run records a pull request cites. Full gates run outside the sandbox,
  in the operator's terminal or as an approved unsandboxed run, and
  `codeflow doctor --check permissions` reports the folder as unwritable
  by design in the sandbox. An installed project keeps the grant until
  the entry is removed from its own settings file.

<!-- codeflow:release-impact patch -->
- **The path gate refuses links and gitlinks at its own inputs, and
  `credentials.json` anywhere.** Pre-commit and `codeflow ci` already let
  the gate's inputs change freely (every `.gitignore`, the policy and
  project files, the bootstrap and CI setup scripts, the hook shims under
  `.codeflow/git-hooks/` and the two CodeFlow workflows), and that
  exemption also let a symlink or a gitlink sit at those paths unjudged.
  A symlink there is now judged like any other: an absolute, parent or
  invalid target refuses, and so does a target that resolves to a blocked
  name or protected path. A Windows drive-relative target such as
  `C:name` now counts as absolute for every symlink, so a link whose
  target starts with a letter and a colon refuses. A gitlink there always refuses. A regular file
  at a gate input stays exempt, so the gate can still repair itself.
  `credentials.json` and `.credentials.json` join the shipped blocked
  names, at any depth and in any case; a project that tracks a public file
  by either name needs a narrow, explained `git.blocked_names`
  `except_under` entry in the target policy before upgrading.

<!-- codeflow:release-impact minor -->
- **`codeflow remote protect` writes three rulesets it owns and never
  weakens a rule (issue 279).** It writes "codeflow authority updates"
  (only the administrator role, or the maintain role under
  `--profile independent-review`, moves the default branch) and "codeflow
  authority checks" on `~DEFAULT_BRANCH`, so a renamed default branch keeps
  its rules, and "codeflow line checks" on the integration lines
  (`--lines`, default `integration/**`). The checks are strict, pinned to
  the GitHub App given by `--check-app` for the `authority:` names or to
  GitHub Actions for the `trusted:` names, and have no bypass; they are
  refused until the default branch's policy workflow declares those names.
  Each other protected branch gets its own `codeflow protect <pattern>`
  ruleset. A ruleset with any other name is no longer written, and classic
  branch protection is no longer written. Every write sends the whole
  ruleset; an update never lowers an approval count, removes a rule,
  changes which app produces a check or widens a bypass list, and a second
  run writes nothing. `codeflow doctor --check remote-perimeter` now fails
  while the authority or line checks list a bypass actor (an open recovery
  window), compares the owned rulesets with `--profile`, and reports
  classic protection that does not bind administrators, a non-strict or
  pull-request-free rule on the lines, an `authority:` check accepted from
  GitHub Actions, an authority environment open to other branches or
  referenced by a second job, and a foreign ruleset that requires a name
  no workflow on the default branch produces.

<!-- codeflow:release-impact minor -->
- **A guard that does not answer in time blocks the tool call where the
  harness allows it.** Claude Code, Codex and Grok all let a tool call
  through when a hook times out, and the shell wrapper around each guard
  never runs once the harness kills it. Each guard (`git-guard`,
  `exec-guard`, `edit-guard`) now refuses on its own with exit 2 and a reason
  when it has reached no decision 20 seconds after it starts, which blocks in
  all three harnesses; a FIFO named by a git configuration include used to
  stall `git-guard` and `exec-guard` until the harness gave up. Every shipped
  guard hook entry now carries `"timeout": 30`, and the Claude presets add
  `"onFailure": "block"` (Claude Code 2.1.295 or later; an older version
  ignores the key), so a Claude timeout, crash or start failure also blocks.
  Codex and Grok have no such setting, so a guard process that does not start,
  or is starved past 30 seconds, still fails open there. The new
  `codeflow doctor --check guard-timeouts` warns when a guard entry in
  `.claude/settings.json`, `.claude/settings.local.json`, `.grok/hooks/` or
  `.codex/hooks.json` lacks the shipped timeout or, in Claude settings,
  `"onFailure": "block"`, and states the Codex and Grok residual.
  `codeflow update` gives existing guard entries in `.claude/settings.json`
  the shipped fields and moves the Grok and Codex hook files by its usual
  3-way merge; set the fields by hand in `.claude/settings.local.json`. Codex
  treats the changed guard entries as new hooks: approve them again in
  `/hooks`, and `codeflow doctor --check codex` confirms it.

<!-- codeflow:release-impact patch -->
- **The markdown parser is now `pulldown-cmark` 0.13.6.** RUSTSEC-2026-0433
  (CVSS 7.5) affects 0.13.5, which reads repository and pull request files.
  The workspace pin and the lockfile move to 0.13.6, the release that fixes
  it. No command or output changes.

<!-- codeflow:release-impact patch -->
- **The portal and shipped starter accept picomatch advisory GHSA-fc5q-39xc-vjpf until 2026-12-17.** Each now carries one dated audit suppression for that advisory, which expires on 2026-12-17. After that date the dependency audit reports the advisory again unless the dependency is updated or the suppression is renewed.

<!-- codeflow:release-impact patch -->
- **Guard path matching aligns with filesystem path semantics across path
  policy, startup locations, and destructive-command checks.**
  - `git.blocked_names` `except_under` prefixes, `git.protected_paths` `allow`
    prefixes, and the built-in gate-input exemptions now require an exact path
    spelling (case and Unicode normalization form) instead of folding ASCII case
    or Unicode NFC. Blocked names and protected prefixes still match every
    spelling. Projects whose existing `except_under` or `allow` entries rely on
    case or normalization folding should update them to the exact tracked
    spelling.
  - Startup location discovery (`StartupEnv::with_home_at`) now preserves
    case-distinct home directories on non-Windows hosts so two homes differing
    only in case (such as `/home/Alice` and `/home/alice`) both have their
    startup files protected.
  - The recursive-delete guard (`dangerous_rm_target`) now judges every
    absolute `rm` operand by both its lexical path and its path with
    intermediate symbolic links resolved (including `..` after a link and
    temp-space operands whose resolved target is protected), while keeping a
    final symlink judged by the link's own location. When intermediate
    traversal cannot be established, or on native Windows for any `/`-rooted
    operand, the guard refuses and points to a relative operand or a path from
    the current directory.

<!-- codeflow:release-impact patch -->
- **Updated `serde_json` to `1.0.157` and `css-what` to `8.1.0` to address dependency advisories.**
  Bumps `serde_json` in `Cargo.lock` (clearing `RUSTSEC-2026-0649`,
  `RUSTSEC-2026-0650`, and `RUSTSEC-2026-0659`) and pins `css-what` to
  `8.1.0` in `docs-portal/` and `assets/docs-portal/starter/` (clearing
  `GHSA-2xp8-p559-r942`, `GHSA-4x64-245j-54h4`, and `GHSA-9j36-46c5-8qff`),
  and removes the unused `GHSA-fc5q-39xc-vjpf` ignore entry from both
  `osv-scanner.toml` files.

<!-- codeflow:release-impact minor -->
- **An agent's fetch or pull is held to remote-tracking refs and runs no
  program.** exec-guard refuses a `git fetch` or `git pull` that would
  start a program, unless it is the admitted GitHub CLI credential helper
  on the closed fetch form (TSK-1479). The program can come from an
  option (`--upload-pack`), a `-c` setting, configuration (a credential
  helper, `core.fsmonitor`, `remote.<name>.uploadpack`) or a variable
  such as `GIT_SSH_COMMAND` or `GIT_ASKPASS`. It is refused even when it
  would be harmless run on its own. git-guard refuses a fetch or pull that
  writes or deletes tags (`--tags`, `-t`, `--prune-tags`, `-P`, the `tag`
  keyword), recurses into submodules (`--recurse-submodules` in any
  spelling except `=no`), or names `--shallow-file`. It also refuses one
  whose configuration does any of these: a fetch mapping that writes
  outside `refs/remotes/<remote>/`, a `tagOpt` other than `--no-tags`, a
  set `pruneTags`, or a set `fetch.recurseSubmodules` or
  `submodule.recurse`. A plain fetch or pull of the configured mapping,
  with `-p`, `-q` or `--no-recurse-submodules`, is unchanged. A project
  whose repositories set one of these programs or settings must clear it
  before its agents fetch, or the operator runs that fetch. Not covered
  yet: Git's default tag following and on-demand submodule recursion, a
  setting given on the line with `-c` or `--config-env`, and option
  abbreviations such as `--t`; the policy reference lists each.

<!-- codeflow:release-impact patch -->
- **Temporary writes refuse planted links.** The test-config schema, locked
  JSON state and ledger compaction now write through unique files created
  exclusively, so a link at an old temporary name cannot redirect their
  contents. Template checks and ignore-rule probes use exclusively created
  scratch directories, and the test gate creates its run directory
  exclusively. Temporary files are removed after a failed write or replace.
  Existing scaffold and record writers retain their exclusive creation.

<!-- codeflow:release-impact minor -->
- **Git configuration used by guards.** Alias and follow-tags checks share
  a bounded reader for effective Git configuration. Exec-guard alone refuses
  release aliases supplied through configuration environment variables.
  Alias lookup follows Git's case rules. Unresolved shell variable
  destinations, namerefs and configuration-variable append or subscript
  writes refuse later configuration-dependent decisions.
  On configuration-dependent lines, non-Git segments naming configuration
  variables also refuse unless the name is a plain shell read; this can
  refuse data mentions. Brace/glob destinations, variable redirections and
  assignment expansions in unquoted heredocs cannot hide those writes.
  Arithmetic writes in `$[...]` and `$((...))` are checked in Git operands
  too; array-assignment refusals name the array.
  `codeflow doctor --check git-config-includes` reports include files that
  may be writable or configuration it cannot verify; include-file writes
  remain unguarded. Guards may now refuse configuration-dependent commands
  they allowed before.
  Repository discovery can still block on a non-regular include before the
  reader's deadline; this remains a tracked follow-up.
  Migration: the operator repairs unreadable configuration or include paths;
  run guarded Git operations without command-local configuration environment
  changes.

<!-- codeflow:release-impact minor -->
- **Refuse inline secret-scan allows.** The managed GitHub secret scan reads
  `git.secret_scan_inline_allow` from the trusted commit. Its default,
  `trusted`, keeps allowing inline `gitleaks:allow` on commits the trusted
  commit already holds. With `never`, those findings are reported too; other
  trusted exemptions still apply. A pull request's policy change cannot
  affect its own scan. The scan uses resolved commit ids and ends the revision list
  with `--`, so a tracked path named `HEAD` no longer stops it.
  Migration: upgrade and land the binary and CI pin before adding the new
  key; the shipped policy omits it for compatibility with older binaries.
  The scan also diagnoses legacy conflicted-merge `b/` fingerprints, with
  exact replacements for review only when the commit is readable with two
  parents, the prefixed path is absent and the unprefixed path exists.
  One-parent commits receive no replacement advice. Existing `b/` paths and
  unreadable commits are reported separately. Review and commit the
  suggested ignore entries; the scan never rewrites or automatically aliases
  an exemption.

<!-- codeflow:release-impact minor -->
- **Blocked names and protected paths.** Pre-commit and `codeflow ci` now
  refuse secret-by-nature names at any depth by default: `.env`, `.env.*`,
  `*.env`, `*.pem`, `*.key`, `*.p12`, `*.pfx`, `*.jks`, `*.keystore`,
  `id_rsa*`, `id_dsa*`, `id_ecdsa*`, `id_ed25519*`, `.netrc`, `.pgpass`,
  `*.tfstate`, `*.tfstate.*`, `kubeconfig`, `.kube/config`,
  `.aws/credentials` and `application_default_credentials.json`.
  Projects tracking public certificates, example environment files or test
  keystores need a narrow, explained `git.blocked_names` `except_under`
  entry landed in the target policy before upgrading; pre-commit reads
  it from a declared integration line as `codeflow ci` does. Omitting a shipped
  name does not remove its denial. `git.protected_paths` refuses every
  change under a configured prefix, including deletion. Symlinks are
  checked without following them. CI checks every introduced commit and
  merge resolution, so adding then deleting a blocked name still refuses.
  Gate inputs remain editable, and deleting a blocked name passes with a
  reminder that its earlier content remains in history. `git.path_policy:
  off` disables only this gate; the existing secret scan stays separate.

<!-- codeflow:release-impact patch -->
- **Incomplete shell wildcard checks.** Versions 3.1.0 and 3.1.1 could
  discard unreadable glob results as absent or allow an incomplete expansion
  based on its starting directory even when the pattern could leave it.
  Unreadable results now refuse. At the unchanged 4096-entry limit, the
  starting directory is sufficient only when it holds no enforcement paths
  or registered checkouts and the pattern cannot escape through parent
  components or symbolic links. Ordinary contained single-level globs remain
  allowed; other incomplete expansions report the limit as the refusal reason.

<!-- codeflow:release-impact patch -->
- **Linked worktree pointers through aliases.** Versions 3.1.0 and 3.1.1
  could allow writes to a linked worktree's `.git` file through a symbolic
  link outside the repository. Both shell guards now resolve these aliases
  against the registered checkout paths.

<!-- codeflow:release-impact patch -->
- **Remote branch names are shown escaped.** A remote names its default
  branch and its other branches itself, and can put characters a terminal
  acts on in those names: git accepts the C1 control CSI (U+009B), bidi
  overrides, the line separator U+2028, the soft hyphen and the invisible
  tag characters, and a server that is not git can send any byte. What the
  CodeFlow binary prints through its print macros, and the error it exits
  with, now shows each control character as `\xNN` and each Unicode
  default-ignorable, format or separator character as `\u{NNNN}`, keeping
  line breaks, tabs and backslashes; a ref name also shows a backslash as
  `\\`. Combining marks stay as they are. JSON output writes those
  characters as JSON escapes, so each value is unchanged. Refusals, notes,
  printed errors and record titles indent a message's further lines, and
  every print indents a further line that a quoted value starts, so a
  title, a path or a policy value cannot forge a line of CodeFlow's
  output. A line that could begin with checkout text starts with a fixed
  label: the orient product line (`product:`), test gate results
  (`target`), feedback topics (`topic:`), `models` participants
  (`participant:`), remote protect branches (`branch`) and docs lint
  errors. Every further line of the `doctor` model-bindings result (its
  rows, warnings and notes) is now indented under the result. Panic
  messages and command-line usage errors are not covered. Ordinary names
  print unchanged, and every check still uses the exact name.
  - Changed output. These human-readable lines now start with a fixed
    label. JSON output is unchanged and is the format to parse.
    - `codeflow orient` and the session-orient hook: `<purpose>` is now
      `product: <purpose>`.
    - `codeflow test` results: `<name>: ok (exit 0, 12 ms)` is now
      `target <name>: ok (exit 0, 12 ms)`.
    - `codeflow feedback list` topic headings: `<topic>` is now
      `topic: <topic>`.
    - `codeflow models resolve` participants and open gaps:
      `<participant>: ...` is now `participant: <participant>: ...`.
    - `codeflow remote protect` plan lines: `<pattern> [<mechanism>]:` is
      now `branch <pattern> [<mechanism>]:`.
    - `codeflow validate --docs` lint errors: `<file>:<line>: <message>`
      is now `validate --docs: error: <file>:<line>: <message>`.
    - `codeflow doctor --check model-bindings`: the result's further lines
      (rows, warnings and notes) are now indented two spaces.

<!-- codeflow:release-impact patch -->
- **Remote-tracking base anchors.** `codeflow ci` and the pre-push hook read
  every base branch by its exact ref. The policy protected branches read
  `refs/remotes/origin/<name>`, then `refs/heads/<name>`. A local branch or
  tag named `origin/main`, or one whose full name is
  `refs/remotes/origin/main`, no longer stands in for the fetched
  `origin/main`, so it cannot hide commits from a bare run or a pre-push
  range, bind a local-only epic line, or empty the epic-line check of a
  line's first push. Status verbs and `epic new --integration` read the
  default target the same way. A base named by CI metadata,
  `CODEFLOW_DEFAULT_BRANCH` or `--into` is read as written when it is a full
  `refs/` name, as `refs/remotes/origin/<name>` for `origin/<name>`, and
  otherwise like a protected branch; a value that breaks Git's branch-name
  rules, such as `main~1`, is ignored with a warning.

<!-- codeflow:release-impact patch -->
- **The docs portal starter takes the fixed `vite` release.** Three advisories
  in `launch-editor`, which `vite` 8.2.0 bundles, affect `vite` 8.2.0 through
  8.2.3 and are fixed in 8.2.4: GHSA-587h-7wmj-h5pm (CVSS 7.5),
  GHSA-698v-4r3x-3vcv (6.3) and GHSA-r825-w8mm-5pxw (6.3). They failed a
  blocking dependency audit in a project with the portal. The starter's
  `package.json` now pins `vite` to 8.2.4, and its lockfile moves `vite`,
  `rolldown`, `postcss` and their packages to the matching releases.
  `codeflow update` installs both files; the portal's recorded runtime
  scripts are unchanged.

<!-- codeflow:release-impact minor -->
- **The guards and presets protect the shell state a harness saves for
  its later commands.** A harness loads this state before each later
  command, so a write to it changes what those commands run.
  - The guards refuse a command that writes, replaces, links, moves,
    removes or extracts into that state, wherever the harness keeps it,
    including a configuration folder its own setting moves.
  - Where the guard cannot tell what a command writes, it refuses when
    the command names that state or runs in a folder that holds it.
  - The guards refuse a native edit that writes that state, in Claude
    Code, Codex and Grok. The Claude presets now send Claude Code's
    `Edit`, `MultiEdit`, `Write` and `NotebookEdit` calls to edit-guard,
    as the Codex and Grok hook files already send theirs. A Claude native
    edit also gets edit-guard's refusals for the enforcement paths and
    for a moved startup folder.
  - The presets deny the same writes, `codeflow update` adds the entries
    and the edit hook to an existing project, and `codeflow doctor`
    reports settings that lack them.
  - Removals and extractions in a project folder, and a folder of your
    own with a similar name, run as before.
  - The operator accepted the new refusals near that state, including a
    lone `cd` into one of its folders when the path is quoted, which
    includes any such path that holds a space.

## [3.1.1]

> **Upgrading from 3.1.0.** This patch needs no policy or record change.
>
> 1. Install the 3.1.1 `codeflow` on `PATH`. On macOS, copy it to a new
>    file beside the installed one and move it into place with `mv`; the
>    entry "Replacing the binary on macOS" below says why. Then run
>    `codeflow update` on a new branch and land it. It pins the actions in
>    an unmodified managed workflow, merges the pins into an edited one, and
>    leaves a workflow whose edits conflict in place with a `.new` file
>    beside it to review; the pin is live only once that file is merged.
> 2. When you run `codeflow ci` by hand, pass `--base` as a commit id and
>    always pass `--branch`. A branch name or any other ref, a
>    remote-tracking ref such as `origin/main` included, can give a
>    different `work.acceptance_binding` verdict for the same commit. The
>    pre-push hook already passes a commit id and `--branch` (issues 130
>    and 141).
> 3. CodeFlow's own pushes (`task new`, `adr new`, `work claim`) push to
>    `origin` with the git credential that answers for its URL. To make
>    them push as a bot or app, set the helper at repository scope, first
>    with an empty value so git skips any global or system helper:
>    `git config --local --add credential.helper ""`, then
>    `git config --local --add credential.helper '<bot helper>'`. A
>    repository helper added without the empty value is never asked when
>    a global helper, such as the macOS keychain or `gh`, already answers.
>    To push to a different URL as well, set `remote.origin.pushurl`
>    yourself, outside an agent session: the git guard refuses remote
>    configuration from an agent (issue 151).
> 4. When the secret scan flags a finding that needs a `.gitleaksignore`
>    line (issue 139), land that line first in its own standalone task pull
>    request, holding its task record and that line, then rerun the
>    original branch. The line names the commit that holds the finding, so
>    land that original branch by a merge commit, not a squash, which would
>    give the commit a new id. The exemption pull request itself can merge
>    either way.

### Changed

<!-- codeflow:release-impact patch -->
- **CodeFlow's own Linux gate verdict arrives sooner.** This changes this
  repository's CI only; the managed CI templates adopters receive are
  unchanged, and so is the local full gate, which still runs the one
  `rust-coverage` command.
  - The instrumented suite runs as two coverage shards on separate runners.
    Each shard runs the tests `scripts/coverage-shards.py` gives it from
    durations measured on hosted runs (`scripts/coverage-test-times.json`).
    A report job adds up the shards' coverage counters with
    `scripts/coverage-merge.py`, counts lines as llvm-cov does, and fails
    under the 90 percent floor the `rust-coverage` target names. It also
    fails when it cannot reproduce llvm-cov's own count for each shard, when
    a shard is missing, and when a listed test ran in no shard, in two, or
    in a shard other than the one the plan gives it.
  - The coverage, prose and benchmark parts no longer build the debug
    workspace first, and the Python journeys run in the checks part.
  - The present binary-delta check names its build directory by the
    locked dependencies alone, so a version stamp no longer leaves it to
    rebuild every dependency in release mode on each run.
  - A push to main that changes the CI workflow runs every job, so main
    saves the caches a changed workflow adds before later pull requests
    need them.

### Fixed

<!-- codeflow:release-impact patch -->
- **The git guard no longer reads a letter `w` in a `sed` script as a write.**
  In 3.1.0 the guard treated every `w` or `W` in a `sed` script as sed's
  write command and took the rest of the line as a file name, so a read-only
  `sed -n '/^### sathyassn\/codeflow#94/,/^### sathyassn\/codeflow#121/p'`
  and an in-place edit of a notes file whose pattern held a `w` were refused
  under `git.hook_integrity` (sathyassn/codeflow#147). It also read the
  script as a word that could name a path, so a script with a `$` could be
  refused as "cannot read paths reached through" the script text. The guard
  now reads the script by sed's grammar: `w` and `W` are commands only at
  the start of a command, after an optional address and `!`, and `w` is a
  flag only on an `s` command. A letter inside an address pattern, an `s`
  pattern or replacement, a `y` operand, the text of `a`, `i` or `c`, a
  label or the name `r` reads is data, and a script is never read as a
  path. A real `w file`, `s///w file`, a `-f` script that holds one, and an
  in-place edit of an enforcement file are still refused, and so is a script
  the guard cannot parse that names an enforcement path after a `w`. The
  refusal came from the local guard, so installing the 3.1.1 `codeflow` on
  `PATH` clears it.

<!-- codeflow:release-impact patch -->
- **A task on a diverged integration line can be completed again.** In
  3.1.0 the pre-push check refused every push that changed a task's own
  record, its completion included, when the task's integration line had
  diverged from the default branch and the default branch did not hold the
  task's record. The push stopped with `work.criteria_frozen`, saying the
  judged points hold different versions of the task
  (sathyassn/codeflow#153). The check counted the default branch's missing
  record as a version that disagreed with the line's. A judged point that
  holds no record of the task now holds no version of it, so the line's
  record decides the criteria. Two points that hold different criteria, a
  point whose history held the task with other criteria, and a task file
  that cannot be read are still refused. The refusal came from the local
  pre-push check, so installing the 3.1.1 `codeflow` on `PATH` clears it.

<!-- codeflow:release-impact none -->
- **Replacing the binary on macOS.** Whether you upgrade or roll back, copy
  the new `codeflow` to a new file in the same directory and move it into
  place with `mv`. Copying it over the installed file in place makes macOS
  stop it at every start with `Killed: 9`, because the code signature macOS
  cached for that file no longer matches it. Every git hook and session
  guard that runs `codeflow` then fails closed, which stops every agent
  shell command. The shell installer, `codeflow-cli-installer.sh`, already
  installs this way: it unpacks the binary into a temporary directory
  inside the install directory and moves it into place with `mv`.

<!-- codeflow:release-impact patch -->
- **The managed workflows pin every action by commit.** `codeflow-ci.yml`
  (four steps) and `codeflow-policy.yml` (one step) referenced
  `actions/checkout@v6` by tag. A tag can be moved, so the action's code
  could change under a workflow that holds repository write and pull request
  permissions, and an adopter that pins every action by commit had to
  re-pin those lines by hand after each `codeflow update`
  (sathyassn/codeflow#148). They now read
  `actions/checkout@<commit> # v6.1.0`, the commit that `v6` and `v6.1.0`
  resolve to, which runs on node24, so the code that runs does not change.
  This repository's own `actions/checkout`, `actions/setup-node` and
  `actions/cache` steps are pinned the same way, and `scripts/gate-parity.py`
  now fails any workflow it runs or ships that names an action by a tag, a
  branch or a short ref, and any shipped one that leaves out the release
  comment. `codeflow doctor` still recognises the shipped policy install when
  its checkout step reads `@v6` or any 40 character commit.
  To adopt: run `codeflow update`; it merges the new lines into an edited
  copy.

## [3.1.0]

> **Upgrading from 3.0.0.** Take these steps in order; the entries below give
> the detail.
>
> 1. Install the 3.1.0 `codeflow` on `PATH` first. The hooks run that
>    binary, and a project that sets any of the new `git.*` policy keys in
>    step 5 needs 3.1.0 or later locally and in CI, because an older binary
>    rejects an unknown policy key and blocks every commit. A 3.0.0 binary
>    ignores the `[reading]` section.
> 2. On a new branch, run `codeflow update --pin 3.1.0`. It checks the
>    release archives against `sha256.sum` and writes only `scaffold_version`
>    and a `[scaffold_sha256]` table to `.codeflow/project.toml`. Land that
>    pull request so CI installs the pinned, digest-checked binary.
> 3. Run `codeflow update` on a new branch and review what it proposes.
>    The security review job reads `git.security_review` and
>    `git.dep_audit` from the base and fails when either is missing.
>    `update` does not restore a key your policy deleted, so if either is
>    missing, add it yourself (`block`, `warn` or `off`) and land it under
>    your current workflow before the 3.1.0 workflow.
> 4. A pull request that names several epics writes them on one `Task:`
>    line (`Task: EPC-001, EPC-002`), which only 3.1.0 reads. Before
>    completing a task, write each Reviews row as
>    `reviewer | whole unit at <40-character sha> | approved`.
> 5. These keys are new and optional, and `codeflow update` never writes
>    them. Set one only to change its default: `git.pr_summary` (blocks by
>    default), `git.pr_body_max_words` (1000, `0` turns the warning off),
>    `git.required_checks` (the four shipped CI job names) and the
>    `[reading]` section of `.codeflow/project.toml` (`kernel_max_bytes`,
>    `chain_max_bytes`, `skill_max_lines`, `instructions_max_lines`). At the
>    full tier, `[feedback] topics` is written on first use.

### Added

<!-- codeflow:release-impact minor -->
- **CI checks the release digests the project pinned.** The managed CI
  installers trusted the release's own `sha256.sum`, which anyone who can
  replace a release asset can replace too (sathyassn/codeflow#47).
  `codeflow update --pin <version>` now downloads a release's `sha256.sum`
  and its Linux and macOS archives, refuses any archive that does not match,
  and writes only `scaffold_version` and a `[scaffold_sha256]` table of
  digests to `.codeflow/project.toml`, for review in the pull request that
  raises the pin. Once the target pins that table, every installer (the
  gates, candidate and enforcing jobs and the shared GitLab, Bitbucket and
  generic script) requires the archive to match it and still checks
  `sha256.sum`; a table left from another version, a missing platform, a
  different digest or a table written in a form they do not read fails the
  job closed. CodeFlow now writes the values it serializes in a form they
  read, and `--pin` refuses, naming the line, when a line the project wrote
  would still be refused. A project with no table is checked
  against `sha256.sum` alone, with a warning, so a fresh `codeflow init` and
  the upgrade that adds the table still pass. `codeflow doctor --check
  ci-perimeter` names the check CI applies on the target and warns on a
  table CI would refuse. The first upgrade step is now
  `codeflow update --pin <version>`, then `codeflow update`.

<!-- codeflow:release-impact minor -->
- **A project setup hook runs before the CI test gate.** The managed gates
  job ran `codeflow test --strict` on the runner's default toolchain, so a
  project that needs its own either edited the managed file or ran the gate
  twice (sathyassn/codeflow#46). The gates job and the shared script of the
  other templates now source a project-owned `.codeflow/ci-setup.sh`, when
  the change holds one, under `set -eu` after installing codeflow and just
  before `codeflow test`, so what it exports reaches the gate and a failing
  command fails the job. `codeflow update` never writes it, and `codeflow
  doctor --check ci-perimeter` says whether it exists, whether the CI file
  sources it and its first command.

<!-- codeflow:release-impact minor -->
- **One planning amendment can span several epics.** A planning pull
  request names every epic it changes on its one `Task:` line, such as
  `Task: EPC-002, EPC-003`, so one reviewed plan change lands as one pull
  request instead of one per epic (ADR-0078). It may also carry files under
  `docs/` outside the adopter-facing paths and the project section of
  `AGENTS.md`, as long as the managed block stays byte-identical to the
  target's; a byte inside that block is refused by name, and product code,
  `CLAUDE.md`, harness settings, skills, policy, hooks and CI still keep a
  range out of the planning class, as do a hidden path, an instruction
  file, a symbolic link or a submodule entry in any folder, judged
  against the target's policy; docs and `AGENTS.md` ride only in a
  repository with no symbolic link or submodule. A release brings such an amendment's
  criteria change as a planning landing. `codeflow ci` prints the class as a
  planning-only amendment of the named epics and adds a
  `work.planning_amendment` note per change, grouped by epic: each task's
  criteria delta, records added or removed, status changes, the doc and
  instruction files touched, and a task record that changed on its
  integration line since the line last merged the target. A change to a
  record of an epic the line does not name is refused, a criteria change
  to a complete task is flagged, and a standalone task or a spec is
  listed. A task pull request still changes only its own
  criteria, and the frozen message now names the planning amendment as the
  route for another task's criteria. There is no policy key.
  Migration: CodeFlow 3.0.0 reads `Task: EPC-001, EPC-002` as a malformed
  `Task:` line and refuses the pull request, so run 3.1.0 locally and in
  the CI that judges a multi-epic amendment; a single `Task: EPC-NNN` works
  on both. A planning pull request that names one epic but changes another
  epic's records, such as a breakdown that creates two epics, now fails
  until its `Task:` line names both. The "PR bodies" paragraph of the
  managed `git-rules.md` names this form, so agents that follow the rule
  use it.

<!-- codeflow:release-impact minor -->
- **Pull request Summaries open with a prose lead, then bullets.**
  `codeflow ci` now checks the shape of a pull request body's Summary under
  a new policy key, `git.pr_summary`, which blocks by default: one prose
  paragraph that anchors the reader, then the details as a list or a table,
  then at most one closing paragraph. Only visible blocks count, so text in
  an HTML comment never supplies the lead or the list, and a heading, code
  block, quote or HTML block in the Summary fails. It judges shape, never a
  word or sentence count (ADR-0071, note of 2026-10-03). It runs at warn
  while a kept PR template is diagnosed, a trusted automation profile skips
  it, and a project lowers it by setting `git.pr_summary` to `warn` or
  `off`. The PR template, `writing.md` "Summaries" and cf-ship's PR
  evidence reference teach the shape. The shipped policy file does not list
  the key, so neither `init` nor `update` writes it and an older binary
  never meets it; a project that sets it runs 3.1.0 or later locally and in
  CI.
  cf-ship also says that a pull request already reported ready goes back
  to draft before any further change to its branch, and its release
  integration steps move to their own reference, read only after an
  epic-line landing with a configured release branch.

<!-- codeflow:release-impact minor -->
- **`codeflow ci` warns when a pull request body is too long.** A body over
  1,000 words, counted as a reader sees it (HTML comments left out, fenced
  blocks and tables counted), draws one warning that names the count, the
  limit and the three largest `##` sections, and asks for the body to be
  rewritten to its final state with records linked instead of copied. It
  joins the existing presentation warnings under `git.pr_sections`, takes
  its limit from the new policy key `git.pr_body_max_words` (1,000 by
  default, `0` turns it off), is advisory at any level, and is never a
  blocking finding. It runs
  wherever `codeflow ci` is given a body: a pull request event in hosted CI,
  `CODEFLOW_PR_BODY`, `--pr-body` or `--pr-body-file`. The pre-push hook
  passes no body, so it runs no body check. cf-ship's PR evidence reference
  and the PR template say so.

<!-- codeflow:release-impact minor -->
- **`codeflow test --only` runs a gate in parts.** `--only <targets>` runs
  the named targets and their prerequisites, comma separated or repeated,
  so one gate can be split across parallel CI jobs. A limited run is
  recorded as not complete, so it never serves as a green base for
  `--since`, and a name that is not an enabled target of the mode is
  refused before any target starts. With `--all`, the named targets keep
  the full-strength checks of the epic close.

<!-- codeflow:release-impact patch -->
- **Native Windows support returns.** The release publishes an x86-64
  Windows archive with `codeflow.exe` and a PowerShell installer again,
  beside the macOS and Linux builds; 3.0.0 published neither. The Windows
  jobs gate every pull request to `main` and every publication again,
  behind one `windows` check.
  The defects it found are fixed: the guards, `codeflow doctor` and the
  Codex and Grok trust checks now treat the short (`RUNNER~1`), long and
  `\\?\` spellings of one Windows path as the same file; the full-gate lock
  can be read by a second gate on Windows; a directory in the way of a
  ledger file is named as a directory there; a shipped spec checked out
  with CRLF line endings no longer counts as edited; and the model
  evaluation kit keeps its signing key owner-only through the key's and
  its folder's access lists, since Windows has no POSIX mode bits: it
  writes the key only once both lists are proven private and refuses
  either list that lets in another account.
  On Windows the guards refuse a recursive delete below any `/`-rooted
  path, such as `rm -r /tmp/scratch`: that path names no fixed place
  there, and a junction can send the delete anywhere. A relative path is
  judged as before.

<!-- codeflow:release-impact minor -->
- **`codeflow doctor --check grok` checks that Grok can run the CodeFlow
  guards.** It warns, naming each file, about a CodeFlow hook command
  Grok would skip because it carries a `$`, with the step that fixes it:
  `codeflow update` where update's own steps rewrite the file or write a
  `.new` merge beside it, and a hand edit for any other file, with the
  reason update leaves it: a file update does not manage, such as
  `.claude/settings.local.json`, a file it skips as a symlink or through
  `[scaffold] ignore`, or an edit it keeps because the shipped version
  has not changed. When both kinds of file are stale, it gives both
  steps. When no exec-guard is bound at all, it offers `codeflow update`
  only where update would bind the shipped guard again, and otherwise
  quotes the shipped guard group to add to `.grok/hooks/codeflow.json`.
  It names a `.new` file update left waiting. When the
  shipped exec-guard handler (its command, timeout and environment) is
  bound where Grok's shell tool hits it, matched as Grok matches, doctor
  judges a fixed canary dangerous command in the payload Grok sends with
  the handler `codeflow hook exec-guard --contract 3` runs, in its own
  process under the catastrophic-command floor alone, reading no policy,
  repository, working directory or environment and recording no
  refusal, and warns unless it refuses with exit 2, a reason and Grok's
  deny answer. Doctor executes nothing for the check, so no hook text,
  hook environment, `codeflow` found on PATH or swapped binary can answer
  for it: a customised handler is reported as unverified, and where PATH
  resolves `codeflow` is reported, flagged when it lies inside the
  repository or is not the binary doctor started from. The canary does
  not exercise a shell, the command-line parsing, the `codeflow` on PATH
  or Grok's own hook call; a live session's hook lines prove those.

<!-- codeflow:release-impact minor -->
- **Task records name their deliverables and where they go.** The task
  template has a `## Deliverables` section after Description: each output
  (files or a folder, a decision record, a research note, evidence, a
  record update, a human board) and its home as a path in the project's
  structure, or a provisional home with what decides it. The epic
  template's "Affected surfaces and interfaces" asks for the homes the
  epic's tasks write, or a pointer to the project's structure authority,
  and the `cf-method` clarity checklist that `cf-plan` applies checks every
  task's deliverables and homes against that authority before records are
  materialized. `codeflow validate --docs` warns about an open task with
  no filled section and no path in its Description; the warning never
  blocks, has no policy key, and never reads a complete or cancelled
  record. It errs toward silence: anything that plausibly names a path,
  Windows paths and `README` included, satisfies it. After `codeflow update`, an adopter's
  `project-management/templates/` carries the new section.

<!-- codeflow:release-impact minor -->
- **Reported defects are fixed by cause and class, with a written critical
  path.** A new `cf-method` reference, `issue-handling.md`, takes a reported
  defect from intake to closure: reproduce it and judge its severity, name
  the cause and the defect class, search the tree for every site of the
  class, group issues that share a cause into one unit with a design first
  for guards, parsers, policy, acceptance rules, hooks and CI, fix the whole
  class with a durable check where one can be written, and close the issue
  with the sites fixed and deferred and the release. A review round that
  finds a new instance of the same class stops the rounds and sends the
  unit back to design. A critical defect (live in a release or blocking
  current work, and blocking adopters, weakening a security boundary,
  losing data or hanging a gate) gets interim guidance the same day, a
  prioritized fix when that guidance does not clear the block, a recorded
  release decision and a notice to affected adopters; moving another
  epic's planned work for it is the operator's call. The lifecycle reference's repair bullet points a
  reported defect at it, and `cf-reviewer` checks that the fix covers the
  class and that the sweep is recorded. It adds no check, pull request,
  approval or review round. Standard and full tiers receive it with
  `codeflow update`; nothing else needs to change. For CodeFlow itself,
  `docs/releasing.md` "Critical issues" states the routes and why releases
  stay on `main` with no maintenance branch, and the bug report template
  asks for a severity.

<!-- codeflow:release-impact minor -->
- **`codeflow estimate outcomes` derives completed tasks' timings from git
  and compares them with the frozen forecasts.** For each complete task
  record it reports when the task was planned (its record reached the
  target), started (the first task-branch commit after the target, a lower
  bound), blocked and cleared, completed (the commit that wrote its
  acceptance block) and landed (the first target commit holding the
  reviewed commit), from commit author times; a squash, rebase or
  fast-forward landing gives `started: unknown` with the reason. It joins
  each task by id to the planning scenario of the adopted home's frozen
  forecasts, or of one `--forecast`, and prints each task's ratio and, once
  a work type has `--minimum` ratios (default 3), the median and range with
  the line "outcomes contradict the forecast" when the median is below
  `--low` (0.5) or above `--high` (2). The thresholds are printed defaults,
  not policy keys and not a gate. An adopted `.codeflow/estimate.json` whose
  home does not exist is reported and the command exits 1. It writes
  nothing, and `--json` emits a versioned report. `codeflow status` prints
  one estimates line, only where `.codeflow/estimate.json` exists.
  cf-estimate's operating reference says outcome timings come from this
  report and adds a cold-start trigger: the first three completed outcomes,
  or one probe, prompt a recorded recalibration (ADR-0079, GitHub issue 77).
  Standard and full tiers receive the method text with `codeflow update`; no
  record, key or required file changes.

<!-- codeflow:release-impact minor -->
- **Operator feedback has one tracker at the full tier (issue 75).**
  `codeflow feedback new --topic <topic> --source <source> "<summary>"`
  issues an `FB-NNN` id from the shared registry and writes
  `project-management/feedback/FB-NNN.md` from a new template, with the
  operator's words verbatim and the agent's reading kept apart.
  `codeflow feedback status` moves an item by one table (received, placed,
  closed, declined only with the operator's confirmation, superseded), and
  `codeflow feedback list` groups items by topic with open items first,
  with `--json` and an optional generated `INDEX.md` (`--write`).
  `validate --docs` fails a malformed item and warns, never fails, when a
  written index is stale; `codeflow status` counts open items and
  `codeflow recall` searches them. Topics are the project's
  `[feedback] topics` in `.codeflow/project.toml`, written with a default
  list on first use. A record is for feedback that sets a standing rule,
  declines or reorders planned work, or spans several units; nothing
  requires one. `cf-method`'s project organization reference gains an
  "Operator feedback" section, and cf-ship's PR evidence names FB ids under
  Links. After `codeflow update`, a full-tier project has the template; the
  folder and the `[feedback]` section appear only on first use, and the
  standard and minimal tiers change nothing on disk. The registry gains an
  `FB` kind: an older binary's `ids check` reports an `ids/FB/` entry as a
  repaired-history warning and still passes.

<!-- codeflow:release-impact minor -->
- **Guidance for working while something is uncertain (issue 70).** The
  managed instructions now say how dependent work keeps moving while an
  operator question is open, a fact cannot be verified yet, or operator
  feedback arrives mid-run. The full rule sits in the autonomy reference,
  read only when a step may need the operator, so the per-task reading
  chain does not grow.
  - `autonomy.md` "While a question is open", with three decision-table
    rows: while an operator answer is pending and the recommended answer is
    reversible, dependent work continues on a working default, labelled
    where it lands with what reverses it; when the answer is not reversible,
    or a fact cannot be verified yet, the work holds the conservative state
    and says what clears it; neither interim state takes the operator-owned
    step; an interim state another task, a reviewer or a later session
    relies on is recorded where the work is tracked, with its evidence,
    reversal and status.
  - `workflow-discipline.md`: the rule at every tier in "Navigate
    blockers"; under "Claims need evidence", how far a change reaches is a
    claim (list and check every consumer of the changed thing), and a rule
    encoding the operator's guidance adds nothing the operator never gave;
    under "Planning", operator feedback during work is a request like any
    other: attached to its unit, placed in the plan's order, acted on after
    a read of the whole aspect, closed with evidence.
  - `writing.md` asks for a qualifier on a word the project uses for
    several things; `project-organization.md` names the record home for an
    interim state; `cf-reviewer` checks a reach claim, a working default's
    label and encoded guidance.

<!-- codeflow:release-impact minor -->
- **A project can configure design authority.** `.codeflow/model-selection.json`
  schema 2 adds two optional blocks (issue 43). `design_authority` names
  roles inside the catalog's design owner seat: one `owner`, which must be
  the seat's first line, and later lines of the same seat as `co-owner` or
  `consultant`, with the stages they approve at or are consulted before. A
  co-owner designs after the owner with no task override and without the
  reduced-assurance label. The block counts only as committed on the
  task's integration target, so `codeflow models resolve --duty design`
  needs `--task` to apply it; a working-tree or task-branch copy confers
  nothing. A new engine-owned duty, `design-approval`, resolves the
  co-owner as a required same-family approver and each consultant as an
  advisory one, labelled as never the independent review; unconfigured, it
  is an optional open gap with exit 0. `standing_reviews` makes an
  extra-family seat a standing reviewer for an area: a `unit-review` or
  `body-review` resolved with the new `--area` flag owes that catalog
  participant as a standing assignment. Another family still designs only
  through a task `OPERATOR_OVERRIDE`, any invalid entry rejects the whole
  file, `codeflow doctor --check model-bindings` prints both blocks, and a
  schema 1 file or no file resolves every duty exactly as before. The
  design routing reference and cf-design's revision reference say that a
  same-family design approval and a cross-family review are separate
  duties, both required when both are configured.

<!-- codeflow:release-impact minor -->
- **A completed standalone task's criteria wording can be corrected.**
  `work.criteria_frozen` refused every change to a completed standalone
  task's criteria, on any branch, and the one route for a completed task,
  the planning amendment that names its epic, does not exist without an
  epic, so a typo or a person's name stayed in the record
  (sathyassn/codeflow#103). A pull request whose range changes planning
  records only may now change the text of that task's existing criteria
  when its `Task:` line names the task, or a follow-up whose
  `follow_up_of` is that task (ADR-0080). `codeflow ci` prints the delta
  as a `work.criteria_frozen` note for the reviewer, who confirms that the
  meaning is unchanged; the task stays `complete`, its acceptance block
  stays bound, and the anchored work-start preflight does not apply to
  a range that corrects the task's records (a range of only a plan note,
  the follow-up's own record or another task's record keeps it). An added, removed, renumbered or reordered criterion, a
  changed `(journey)`, `(after release)` or `(serves ...)` tag, a
  changed checkbox form, or an added list item that is no criterion is
  still refused, and so is the same change on the
  task's own `task/` branch, in a range that reopens it, in a range that
  also changes a path outside the planning records, or for an epic task,
  whose route stays its epic's amendment. A reopen is judged on the
  range's own diff, so a branch behind its target is not refused for a
  task the target completed after the branch point and the range leaves
  alone. CodeFlow 3.0.0 still
  refuses the correction, so the CI that judges it needs 3.1.0.

<!-- codeflow:release-impact minor -->
- **Required checks must run on the current base before a merge.** A pull
  request's checks test its merge with the base as it was when the run
  started, so two pull requests each green on an older base could both
  merge and leave the base red, as happened to this repository's `main` on
  2026-10-08. `codeflow remote protect` now requires the checks on a branch
  that is up to date with its base on both host paths: the ruleset rule
  sets `strict_required_status_checks_policy`, as classic protection sets
  `strict`, and pins each check it adds to GitHub Actions; an update keeps
  each existing check's app pin. It reads the live rules first, updates every active ruleset
  that already targets the branch in place instead of adding another, and
  keeps the classic settings it does not own, such as conversation
  resolution. It matches ruleset ref patterns as GitHub does; a ruleset
  whose pattern it cannot read is reported, and no ruleset or classic
  protection is added beside it. The check names come from a new optional
  `git.required_checks` key whose default is the four shipped CI job names;
  the shipped policy file does not list it, so an older binary never meets
  the key. `codeflow doctor --check remote-perimeter` reads the default
  branch's live rules through `gh` and warns when they require no checks,
  do not require an up-to-date branch, or miss a listed check, and when
  only rules that someone can bypass require a listed check or the
  up-to-date setting; without `gh`, the network or a GitHub `origin`, with
  a `git.required_checks` list the schema refuses (empty, a blank name or
  the wrong type), a misspelt key in its place or a policy file that does
  not parse, or when it cannot read a bypass list that decides the answer,
  it is a note.
  Nothing changes on a host until you run `codeflow remote protect` or turn
  the setting on yourself (ADR-0081). The git rules say a pull request is
  ready when its checks ran on the current target tip; `codeflow update`
  replaces the unmodified rules file and portal skill references.

<!-- codeflow:release-impact minor -->
- **Guidance checks what content could be taken to mean.** The managed
  instructions now ask every agent to think about connotations and second
  readings before anything leaves the session: copy, replies, records,
  figures, images and code. The plain-writing rule at every tier reads
  "simple, straightforward, clear and unambiguous" and ends "check what a
  reader could take it to mean"; `writing.md` "Meaning the reader takes" is
  the one home of the check.
  - What to check: connotation, ambiguity, unintended readings (offensive,
    alarming, blaming, misleading, overclaiming, unsafe or legally risky)
    and the audience and context (another culture or language, a non-native
    speaker, a reader who skims, a screen-reader user, a reader who sees one
    line alone).
  - How to check: read as a reader who does not know the intent, then as a
    hostile or careless reader, then name by name and claim by claim;
    prefer the plainer word and state the boundary where silence lets a
    reader fear worse.
  - In code: a name says what the code does (`delete` deletes; a `verify`
    that checks nothing is a defect), a message names the cause and the fix
    without alarm or blame, a new name uses the ordinary word for what the
    thing does, and example data is invented and neutral. The copy guide
    gains "Names and code strings" with the rules string by string, and
    `cf-develop` applies them at build time.
  - In visuals: a figure asserts only what its facts carry, colour and
    icons carry the meaning the audience already gives them, no state is
    carried by hue alone, and an image or example carries no association
    the subject lacks. The
    design-choice audit gains "Implied meaning the subject does not carry"
    and a "Reading" lens; the explanation method gains a "Reading" check;
    `cf-design`, the UI verification section and the release policy point
    there.
  - In review: a wrong, unsafe, alarming, offensive or false-promise reading
    is a material finding under "Review verdicts" and in `cf-reviewer`,
    never a wording nit; the editorial smells gain a "Meaning taken" group
    and `cf-editorial-review` diagnoses and verifies a second reading.
  - The evaluation kit gains requirement CF-OUT-008 with the
    `meaning-taken` pack, one case and six faulty controls, so the change can
    be qualified natively; `codeflow update` replaces the unmodified
    instruction files.

### Changed

<!-- codeflow:release-impact minor -->
- **A reviewer can comment on a named part of every stage the cf-present
  skill writes, and an unnamed part says so.** The skill steered agents to
  schema 1, where a click on an arrow showed the whole stage's sentence and
  the note moved onto the stage title after the next revision. After
  `codeflow update`, the skill and both example documents write
  `schema_version: 2` with a title, a caption and named nodes and arrows.
  `codeflow present check` adds advisory warnings, each line now carrying
  `severity` and the summary a `warnings` count: `framing` for a version 1
  stage without its title or caption, `entities` for shapes a reviewer can
  click that nothing names or named parts inside `role="img"`, and one
  `version` line; `faults`, `valid` and the exit status keep their meaning,
  and `present open` and `present update` print the warnings on stderr and
  proceed. A part nothing names is labelled `Unnamed part of <stage>`, its
  note keeps its crop but no quote, and it falls back to the block after
  the stage changes. A stored note on a drawn shape whose quote is the
  stage title now shows "Shown on the block" instead of "Moved" after a
  change; one quoting a wrapper's `aria-label` still re-anchors where that
  sentence is drawn. Stage entities get their label as `aria-label` and a
  group `role="group"`, so a keyboard stop is announced by name. Stored
  bytes, schemas and service routes are unchanged.

<!-- codeflow:release-impact minor -->
- **The managed model roster adds Claude Sonnet 5.5 and adopts GPT-6.1 Sol.**
  The primary seats do not change: the Claude primary seat is Opus 5.5, then
  Fable 5.1, and the Codex primary seat is GPT-6 Astra, then the Sol line.
  After `codeflow update`, the catalog has a `sonnet` worker line
  (`claude-sonnet-5-5`, medium and high effort) that holds no seat. Among
  workers it is tried before Opus for bounded execution, evidence
  collection and the Claude fallback in engineering implementation, and it
  never serves orchestration, planning, design or review. The Sol line
  adopts GPT-6.1 Sol (`gpt-6.1-sol`), designated for `codex-primary` on
  2026-10-02; GPT-6 Sol and GPT-5.6 Sol stay as its fallback versions.
  Orchestration, technical planning and review stay with the Claude
  primary seat, Opus first and Fable second. Design stays with Opus alone:
  Fable takes design only under a task's operator override, so without
  Opus the design duty stays open. Fable comes first for consultation and
  reasoning support.
  No new version has a qualification record yet, so `codeflow doctor
  --check model-bindings` also warns for GPT-6.1 Sol.

<!-- codeflow:release-impact minor -->
- **One rule for how one model family calls another.** The skills and
  managed instructions gave hosts different answers (issues 30 and 31).
  After `codeflow update`, the rule lives in one file,
  `cf-model-orchestrator/resources/routing/transport.md`, and every other
  skill, the CLAUDE.md and AGENTS.md rows and the exec-guard refusal cite
  it (ADR-0077). Another family runs as its own interactive CLI in a Herdr
  tab: Codex on its app-server, Claude with its turns tracked by
  `codeflow delegate`, Grok through Grok Build. The same family runs as
  native subagents, and print or exec modes stay refused. The official
  Codex plugin becomes an optional fallback on a Claude Code host, and
  tmux the last fallback when no Herdr server is reachable. `cf-herdr` now
  drives any reachable Herdr server from any host, inside a Herdr pane or
  not, with its anti-hijack rules unchanged. The seats' launch flags are
  stated once, so an edit handoff to Claude now launches in the production
  posture instead of auto mode, and a new seat's first-run prompts are
  named: the caller answers folder trust for the task's own folder, the
  operator answers every hook trust prompt (Grok's included), and a
  self-update offer is skipped. A Grok builder seat is marked not qualified
  until ADR-0075 D3's sandboxed route is proven, so building goes to a
  Claude or Codex seat. A long
  Codex reply and its observed model and effort are read from the seat's
  session record. Review and consult briefs ask for one holistic pass over
  the whole unit and its blast radius, earlier findings being checks within
  it, and `cf-herdr` states how a review seat runs. `codeflow doctor
  --check delegates` no longer warns about a missing Codex plugin and now
  warns when `herdr` is missing, naming tmux as the fallback. Projects that
  relied on the plugin keep it as the fallback; to use the default route,
  install Herdr. Where a project customised these skills and its edits
  overlap the new text, `codeflow update` leaves a `.new` proposal beside
  the file; reconcile it so the project's routing prose agrees. "Any host"
  adds no native Windows support: delegate state there still needs WSL2.

<!-- codeflow:release-impact minor -->
- **Claude sessions compact at half the context window by default.**
  `codeflow init` now writes `CLAUDE_CODE_AUTO_COMPACT_WINDOW` = `"1000000"`
  and `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE` = `"50"` into the `env` of
  `.claude/settings.json` at every tier and permission preset, and
  `codeflow update` adds them to existing projects. A session on a model
  with a native 1M window then compacts at about 500K tokens instead of
  about 967K, and a session limited to 200K compacts at about 100K instead
  of at the 200K boundary. The status line's `used_percentage` then
  measures against the full model window and no longer shows when
  compaction runs. To opt out, delete the two keys or the whole `env`
  object; to use other values, edit them. Update keeps a value the project
  changed and does not restore a key the project deleted after CodeFlow
  wrote it. A project with no recorded baseline and its own `env` gets no
  keys added; the update report names them. The settings of delegated runs
  do not change.

<!-- codeflow:release-impact patch -->
- **The docs say plainly what CodeFlow is, and read in one order.**
  `docs/product.md` now states what CodeFlow is, the problem it solves, who
  it is for, what it does and what it is not, with a figure of the four
  enforcement planes. The README opens from it and adds a table of the three
  init tiers: what each installs and when to pick it. The docs are listed
  in the order understand, start, use, configure, reference and maintain,
  in the README and in the portal navigation, whose routes follow the new
  groups (`understand/`, `start/`, `use/`, `configure/`, `reference/`,
  `maintain/`). The other guides were swept for mannered prose and long
  blocks, and gained text flows where a flow carries the point. No command,
  flag, policy key or behavior changes. Links from the decision and task
  records to `docs/verification/` now point at the copy on `main`, because
  the source archive leaves that folder out. A workflow, `portal-pages.yml`,
  builds the portal and deploys it to GitHub Pages once the repository owner
  enables Pages; the portal `base` is now `/codeflow/`.

<!-- codeflow:release-impact minor -->
- **Builders and reviewers ask whether a change fits the repository.** The
  plan challenge in `cf-model-orchestrator` now also asks for the change's
  fit to the existing code, one failure case that composes two mechanisms
  the design names, and whether a criterion can pass while the outcome is
  missed. `cf-develop` asks the builder to find the neighbour that already
  does the job before adding a helper, type, flag, check, key or module,
  and says the written rule wins over a precedent. `cf-reviewer` requires a
  finding that asks for a change to policy, hooks, CI, templates, schema or
  managed instructions to cite the rule it applies; a precedent commit is
  evidence, not the rule. The review brief contract names fit. No step, record or round is
  added. To pay for the words, the lifecycle reference and the reviewer's
  UI step point at the text they restated, and issue intake notes go in the
  PR Summary or the design note instead of an issue comment.
  `codeflow update` replaces the unmodified files.

<!-- codeflow:release-impact minor -->
- **Review and research briefs ask for the whole unit at one head.** Several
  review briefs asked the other-lineage seat for a fix delta or a merge
  only, and verdicts carried an earlier approval forward to a head they did
  not cover (sathyassn/codeflow#121). The workflow discipline rules now state
  once what a review reads (the full diff, criteria, acceptance evidence,
  blast radius and fit), how review and research look (a five-item manner),
  that a named scope is where the work starts, never a fence, and that a
  material fix is confirmed inside the finder's next whole-unit pass. The
  review brief contract names that file and the `<base>...<head>` range; the
  `cf-reviewer` verdict names its `head:`, what it `widened:` and what it did
  not verify; a hand-resolved product hunk at a batch landing returns its task
  to a whole-unit review. Two checks back the words:
  `deliver.py --review <base>...<head>` sends nothing and exits 6 when a Herdr
  brief names a narrower range, a diff narrowed by a path or option, or a
  later line of the same fence that is not itself the whole-unit command, and
  `codeflow ci` refuses a completed task's PR body whose Reviews section has
  no approving row for the acceptance block's `reviewed` commit (a light range
  may leave the section out or write `None: <reason>`). The pipeline workflow seed gains
  a `base` argument; existing copies of that user-owned file are not changed.
  Migration: before completing a task, write each Reviews row as
  `reviewer | whole unit at <reviewed> | approved`, with the acceptance
  block's commit in full (40 characters) and a verdict cell of only
  `approved` or `approve`; a shorter sha or any further words in that cell
  do not count;
  `codeflow update` replaces the unmodified instruction files.

<!-- codeflow:release-impact minor -->
- **The shipped guidance asks builders and reviewers to reason through
  cases, fit and the long term, and to run the checks that read a change.**
  Two hosted CI breaks came from checks nobody ran: a guard change skipped
  the essential-only workspace suite, and a capability wording change
  skipped the full-only portal figure check. After `codeflow update`, the
  workflow discipline rules, which every tier reads, ask whether a shape
  stays sound for its accepted lifetime, hold the neighbour rule with a
  greenfield boundary clause, allow a hotfix or other shortcut only when a
  code comment names it and its follow-up is tracked once, list the
  scenario classes with hostile input and platform differences, and define
  targeted tests as the checks that read what changed: consumers' tests,
  the test-config targets the change selects (an empty `narrow` always
  selects; a target is owed only in a mode it defines) and derived
  artifacts such as portal figures. At the standard and full tiers,
  `cf-develop` points at those rules, `coverage.md` derives cases from the
  contract's decisions, `performance.md` defines when a path is sensitive,
  the reviewer checks fit and refuses an unmarked shortcut, and a code PR's
  `Not tested:` line names unrun consumer checks and reachable scenario
  classes left untested, with the reason; `codeflow ci` still checks only
  that the line exists. A newly scaffolded pipeline's verify stage runs
  `codeflow test --mode essential --strict` where the test config defines
  `essential`, so an unattended run costs that suite once; the review stage
  keeps the quick gate, and an existing
  `.claude/workflows/pipeline.workflow.js` is user-owned and unchanged. A
  shortcut never weakens a guard, hook, gate, policy, credential path,
  input validation or other security control. The model evaluation kit adds three requirements and cases.
  The `cf-develop` and `cf-reviewer` reading guidelines rise by 256 bytes
  each, and the per-task reading chain guideline rises from 128 KiB to 130
  KiB, because these duties reach every task.

<!-- codeflow:release-impact minor -->
- **Each pull request carries its pending changelog entry in its own
  fragment (issue 119).** CodeFlow's own pending entries moved out of the one
  pending section of `CHANGELOG.md`, where every open pull request inserted
  into the same lines and each landing forced a hand-resolved merge on the
  others, into one file per pull request under `changelog.d/`. A fragment
  holds its entries under `### Added`, `### Changed`, `### Deprecated`,
  `### Removed`, `### Fixed` or `### Security`, each with its impact marker.
  `scripts/release.py` composes the fragments into the pending section for
  `check-pr`, `check-state`, `preflight`, `sync` and the publishability
  check, by kind and then by file name, and refuses a malformed fragment by
  name. A tree holds its pending entries in fragments or in one written
  section, never both. `sync` stamps the version the fragments bump to and
  writes no section. The new `release.py assemble`, run in a reviewed pull
  request that declares `Impact: none`, writes the section and removes the
  fragments before publication, and `release-notes` refuses a source that
  still holds one. A typed repair may remove a whole fragment as a
  withdrawal. `scripts/changelog_split.py` moved the existing entries and
  moves an open pull request's entries at its next main merge. See
  "Pending entries, local checks and repairs" in `docs/releasing.md`.

<!-- codeflow:release-impact patch -->
- **CodeFlow's own CI finishes in about half the time.** This changes this
  repository's CI only; the managed CI templates adopters receive are
  unchanged.
  - The Windows test binaries are built once into a nextest archive, and
    twelve partitions run that archive without compiling. Each partition runs
    the tests `scripts/windows-partitions.py` gives it from durations
    measured on hosted runs (`scripts/windows-test-times.json`), and the
    journeys job fails when a listed test ran in no partition, in two, or
    in a partition other than the one the plan gives it.
  - The release-script journey runs in its own job from the start of the
    run, so the job after the partitions only reads their results.
  - A push to main whose merge commit has exactly the tree of a pull
    request head reuses that head's green `codeflow-ci` run: the gate and
    Windows jobs are skipped and the `codeflow gates` and `windows` checks
    pass and name the reused run. `scripts/ci-reuse.py` decides from git
    tree ids and GitHub's run and job records. Every job still runs on any
    other push, on a push that changes a build cache input, on a push for
    which main lacks the browser-library cache for the current runner
    image, and on every pull request.

<!-- codeflow:release-impact minor -->
- **Reading sizes are advisory notes with a basis, and a project can tune
  them.** `codeflow doctor --check reading` now reports each shipped skill
  and agent body and the always-loaded instruction set in lines (500 and
  200, the conventions Anthropic, Cursor and Claude Code publish), the
  kernel and the per-task reading chain in bytes (the kernel derived from
  Codex's instruction limit, the chain 160 KiB), and a measure above its
  guideline is a note that states the basis, never a warning. Two real
  limits still warn: a skill or agent description over the API's 1,024
  characters, and in `--check instructions` an `AGENTS.md` chain over
  Codex's limit, which is now `project_doc_max_bytes` from the project's
  `.codex/config.toml` when set, else 32 KiB. The sixteen per-skill byte
  numbers, the class fallbacks, the rule count and the guidance block
  number are gone (ADR-0083). A project sets its own advisory numbers in a
  `[reading]` section of `.codeflow/project.toml` (`kernel_max_bytes`,
  `chain_max_bytes`, `skill_max_lines`, `instructions_max_lines`), and the
  PR body length warning of `codeflow ci` follows `git.pr_body_max_words`
  (1000 by default, `0` off). When the installed skills' read edges differ
  from the map the binary ships, the chain is reported as information
  naming both versions. Nothing that passed before fails; `codeflow update`
  writes neither new key.

### Fixed

<!-- codeflow:release-impact minor -->
- **Work claims share the target's remote scope.** Archive and other unrelated
  remote branches no longer prevent a claim or mark a task active. They remain
  visible as information. Local branches, origin and the target's fetch remote
  still count; projects can opt in other remotes with `git.claim_remotes`.
  The shipped policy file does not list the key, so neither `init` nor
  `update` writes it and an older binary never meets it; a project that sets
  it runs 3.1.0 or later locally and in CI.

<!-- codeflow:release-impact patch -->
- **CodeFlow's own fixture clones no longer race with automatic Git
  maintenance.** Hosted CI failed `readiness_journey` and
  `read_commands_offline` at random with "hardlink different from source"
  (2026-10-05 and 2026-10-06): a test fixture cloned a repository by copying
  its object files while the detached `git maintenance run --auto`, started
  by a commit in `codeflow init`, rewrote them. Every Rust fixture clone now
  goes through Git's transport (`git clone --no-local`) in one private helper
  crate, `codeflow-fixture`, and `.cargo/config.toml` turns automatic
  maintenance and garbage collection off for every process a test starts. A
  contract test refuses a new local clone, a `git-*` program spawned outside
  the git constructor and an unlisted environment override. The binary, the
  scaffold and the docs do not change; the fix concerns contributors and
  CodeFlow's own CI.

<!-- codeflow:release-impact patch -->
- **A pull request can no longer lower its own security review.** The
  managed `security review` job read `git.security_review` and
  `git.dep_audit` from the pull request's own checkout and fell back to
  `warn`, so a pull request could set both to `off`, or delete them, and
  skip the dependency audit that judged it (sathyassn/codeflow#81). The job
  now reads both keys, and the `osv-scanner.toml` suppressions, from the
  trusted commit: the pull request's base, or the pushed commit on a push.
  A missing policy file, a missing or unreadable key, or a value other than
  `block`, `warn` or `off` fails the job instead of warning. `codeflow ci`
  names a change that lowers or removes either key. osv-scanner now runs
  with `--no-ignore`, so a `.gitignore` the change edits cannot hide a
  lockfile, and its verdict comes from its exit status, so a file path in
  its output cannot turn an advisory into a pass and a lockfile it cannot
  read is a scan error. The scanner is downloaded outside the checkout, so
  a link the change commits at its download path cannot redirect the
  write. The project setup hook cannot skip the test gate by accident: a
  `codeflow` function, a `PATH` entry, `set +e` or an `exit` in it leaves
  the gate running or fails the run. The hook still runs with the gate's
  authority, like the CI file a change can edit, so `codeflow ci` names a
  change that adds, edits or removes it for its reviewer. To adopt: if your
  policy lacks either key, add it yourself (`block`, `warn` or `off`) and
  land it first under your current workflow, then the 3.1.0 workflow, since
  the job reads the keys from the base. `codeflow update` does not restore
  a key that a policy from 3.0.0 or later deleted. A first CodeFlow adoption has no policy on
  its base, so its security review fails until the policy lands. In
  `block` mode, a new suppression takes effect once it lands, so an
  advisory that blocks every pull request is cleared by fixing the
  dependency, or by an administrator merging the suppression over the
  failing check.

<!-- codeflow:release-impact patch -->
- **The security review no longer says `codeflow update` restores a missing
  key.** When `git.security_review` or `git.dep_audit` was missing at the
  trusted commit, the job's error told the adopter to run `codeflow update`
  to add it. `update` keeps a key that a policy from 3.0.0 or later deleted,
  so following that advice left the job failing. The error, the workflow
  comment, `assets/base/ci/README.md` and `docs/adoption.md` now say to set
  the key by hand to `block`, `warn` or `off` and land it before the 3.1.0
  workflow. Only the text changes; the job still fails closed.

<!-- codeflow:release-impact patch -->
- **A secret scan finding on one branch no longer fails every pull
  request.** The managed secret scan read the whole history of HEAD, so a
  finding already in the base, or on any branch merged into it, failed the
  scan of every pull request until each target's `.gitleaksignore` carried
  it (sathyassn/codeflow#48). A pull request now scans only the commits it
  brings, and a push only the pushed range. The workflow also runs weekly
  and on manual dispatch, and those runs, a push that creates the branch
  and a push whose previous tip is gone scan the full history, so nothing on
  the default branch goes unscanned; the gates job stays off the schedule.
  Each run prints which history it read, and exemptions are still read only
  from the trusted commit.
  This changes what a pull request's scan means: a finding already on
  another branch no longer fails it, and only a full-history scan (weekly,
  manual or fallback) reports it.
  The weekly schedule runs only once the workflow is on the default branch. To
  adopt, run `codeflow update`, review the workflow it merges with your
  edits, land it on the default branch, and check that the scheduled run
  appears there.

<!-- codeflow:release-impact patch -->
- **The docs portal starter takes fixed dependency releases.** New
  advisories against `postcss-selector-parser`, `smol-toml`,
  `source-map-js` and `http-cache-semantics` failed a blocking dependency
  audit in a project with the portal. The starter's `package.json` now overrides `postcss-nested` to
  8.0.1, and its lockfile moves to `postcss-selector-parser` 7.1.6,
  `smol-toml` 1.9.0, `source-map-js` 1.2.2 and `http-cache-semantics`
  4.3.0. `codeflow update` installs both files; the portal's recorded
  runtime scripts are unchanged.

<!-- codeflow:release-impact patch -->
- **The docs portal starter takes the fixed `sharp` release.** Advisory
  GHSA-wq5f-xc86-pv6w (high) affects `sharp` 0.35.4, the version the
  starter pinned, and failed a blocking dependency audit in a project with
  the portal. The starter's `package.json` now pins `sharp` to 0.35.5, and
  its lockfile moves `sharp` and its `@img/*` packages to the matching
  releases, with `@img/sharp-libvips-*` at 1.3.4. `codeflow update`
  installs both files; the portal's recorded runtime scripts are
  unchanged.

<!-- codeflow:release-impact patch -->
- **An epic line with a direct commit can be repaired and land.** A commit
  made directly on an `integration/EPC-*` line used to block the line's pull
  request to `main` for good, and the only ways out were a force push or a
  new line name. The epic record now takes a `line_adoptions` list: each
  entry names the commit by its full id, why it belongs and where it was
  reviewed. CI accepts the line once that entry has landed by merge, or is
  already on the target, and prints each adopted commit on the class line
  for the reviewer. The pre-push hook now refuses a push that adds an
  unadopted direct commit to an epic line, with a `git reset --keep` remedy
  that moves the work into a pull request. Older direct commits outside the
  pushed range do not block further merges (issue 85).

<!-- codeflow:release-impact patch -->
- **`codeflow init` no longer hangs on a full pipe.** In a repository with
  enough folders, `codeflow init` could block forever: it wrote all of the
  folder names to `git check-ignore -v -n --stdin -z` before reading any
  answer, while git wrote an answer per name, so once the output pipe
  filled each side waited for the other. The input is now written from
  its own thread while the output is read, through one module that is the
  only place codeflow pipes a child's stdin: the nested-repository scan,
  the `codeflow doctor` probes that pass input, the `gh` calls that pass a
  request body, the ID registry, the pre-push and CI git reads, the
  conflict-marker attribute check and the portal's git reads. Output of
  any size completes, and a child that stops reading early is judged by
  its exit status. A test that parses the Rust sources fails when new code names a child's
  stdin outside that module; code inside macro invocations and raw file
  descriptors are not covered.

<!-- codeflow:release-impact patch -->
- **Model evaluation trials launch Codex and Grok 1.0.46 again.** A
  signed-in Codex 0.159.1 synced the account's installed remote plugins
  into the dedicated evaluator home at every start, and one of them holds a
  folder named `hooks`, so every Codex launch with the hook-trust bypass
  refused, Codex peers in Claude trials included. `cf-evaluate-model`'s
  `eval_kit.py prepare-eval-homes` now writes `plugins = false` and
  `remote_plugin = false` under `[features]` in the dedicated Codex
  config, adding only what is missing, and moves a stale remote plugin
  cache out of that home into `~/.codeflow-eval/removed-remote-plugins/`,
  printing each move and why; every Codex start the kit builds passes the
  same two settings. Run it again once after updating. The repository's
  qualification runner refuses any launch whose dedicated Codex home lacks
  the settings or holds that cache, naming `prepare-eval-homes`, and checks
  again after readiness and for each Codex peer. The plugin check still
  refuses any folder named `hooks`. The runner also recognises Grok Build
  1.0.46's trust dialog beside 1.0.44, records the version, and refuses any
  other version or screen with a message naming both, keeping "evaluator
  home not signed in" for a visible sign-in screen.

<!-- codeflow:release-impact patch -->
- **The full gate runs inside CodeFlow's own Claude sandbox.** The full
  gate takes a machine-wide lock under `~/.codeflow/locks` and keeps its
  evidence under `~/.codeflow/gate-runs`, which the shipped Claude settings
  presets did not let a sandboxed command write, so every full gate in a
  sandboxed session refused with `gate lock unavailable`. The presets now
  allow writes to those two directories and nothing else in the CodeFlow
  home, and `codeflow update` adds them to existing settings. Two full
  gates still never run at once on one machine. The refusal now points at
  `codeflow doctor --check permissions`, which names each gate directory
  this process cannot write. When `SANDBOX_RUNTIME` is set, doctor notes
  it, probes the network over HTTPS instead of a DNS lookup the sandbox
  cannot make and passes only on an HTTP 2xx or 3xx answer, and reports a
  failed Codex sign-in probe as unconfirmed, quoting its error, unless the
  probe says you are signed out.

<!-- codeflow:release-impact patch -->
- **An in-place `sed` on macOS is no longer read as an edit of the
  enforcement files.** In a worktree under `.claude/worktrees/`, the git
  guard refused `sed -i '' ...` on any file, and an empty operand of `rm`
  and the other write commands, as an edit of the repository's enforcement
  files. It now reads GNU and BSD sed's own option grammars (BSD `-i` and
  `-I` take a separate backup suffix, `-l` is a flag), never treats an
  empty argument as a path, and judges a worktree nested in the main
  checkout's `.claude/` by its own files. Writes to the worktree's own
  `.claude/settings.json` or `.codeflow/policy.json` are still refused,
  and so is any `sed` whose script, options or `-f` script file names an
  enforcement path; a plain read such as `sed -n p <file>` passes.

<!-- codeflow:release-impact patch -->
- **The git guard judges what `find` and `xargs` run, and protects live
  worktrees.** `find -exec`, `-execdir` and `-delete` and `xargs` could
  edit or delete the enforcement files. As new hardening that keeps every
  refusal 3.0.0 made, a `sed`, `find`, `xargs` or `parallel` that can
  change files is now refused when its command line names an enforcement
  path anywhere, including a `sh -c` string or a producer piped into
  `xargs`, in any spelling the file system reads as one (`//`, `/./`,
  another case, or a glob that matches it). Each command, a pipeline
  member or a `sh -c` body included, is judged from every directory a
  literal `cd`, `pushd`, `env -C` or `env --chdir` on its line can move it
  to, and a glob is expanded from there with each match judged through
  symbolic links and registered worktrees, so `alias/pol*` with `alias`
  linked to `.codeflow` is refused. Patterns are read so they match at
  least every name the shell would: a plain set such as `[ab]` keeps its
  members, any other bracket expression, POSIX classes and escapes
  included, makes that part of the path match every name, a backslash
  outside brackets makes the next character literal, and only a `[` with
  no `]` after it is literal; a randomized test checks this against
  Bash. Brace expansion is read before patterns, under every reading a
  quote or escape allows, up to 64 words, and a larger one is refused;
  a word with syntax the guard reads conservatively (`(` or `)`, zsh glob
  qualifiers such as `(D)` included, `^`, `#`, a zsh range `<n-m>` or
  `**`) matches every path below its longest literal directory, at every
  depth, names that start with `.` included, while folder names above the
  word, such as a Windows short name `RUNNER~1`, stay literal; a `~` after
  the first character is read as zsh's exclusion, by the part before it;
  parentheses attached to a word or after a command word are part of the
  word, and the text inside them is also judged as commands, as Bash runs
  `if(rm ...)`, and so is the code of a zsh `e` or `+` qualifier, each
  group read once per nesting level, with text nested more than 8 levels
  deep refused; a word with a
  part filled in at run time is read by the names after that part, and a
  value assigned on the same line counts; `~+` is the current directory
  and other tilde prefixes are read by name; a line that turns on
  `dotglob`, `GLOBIGNORE` or zsh `globdots` refuses a writing command
  with a pattern. Two more randomized tests run whole command words
  through the guard as direct targets, redirect targets and `xargs`
  input, and compare them with the real expansion of Bash and of zsh. A `cd` or `pushd` operand other than a
  plain literal path, such as `~1`, `cd -` or a pattern, counts as an
  unknown directory, and a redirection counts as a read only when it is
  `<`, a heredoc, a here-string or a descriptor copy, so `1<>` and
  `{fd}>` writes are judged, after line continuations are joined. On a
  command with `$'...'` or `$"..."` quoting and a `>`, any word that
  could name an enforcement path is refused as a possible write target.
  Where a directory is filled in at run
  time, or a stack rotation or `popd` can reach a directory `pushd -n`
  stacked, a writing command or write redirect whose words could name an
  enforcement path by their names alone, such as `policy.json` or `pol*`,
  is refused, while a
  command proven to only read passes: a plain `sed` read, a `find` that
  changes nothing, or `xargs` running a read-only program. The guard
  follows at most 64 such directories per line and treats more as
  unknown. One
  expansion reads at most 4,096 directory entries; past that,
  the directory it starts from decides, so a glob over a large build tree
  passes and one over a tree holding enforcement files is refused.
  Launchers such as `nice`, `timeout`, `stdbuf` and `env --unset` no longer
  hide the command, and a launcher option the guard cannot read is
  refused.
  `find` actions are also judged on each protected path they can reach,
  in expression order and from each match's own directory for
  `-execdir`. A recursive `rm`, or a `chmod` or `chown`, of a directory
  holding enforcement files is refused from any checkout. A recursive
  `rm`, `trash`, `find -delete` or `git clean -ff` (through git's global
  options, abbreviations and aliases) of a registered worktree, of a
  directory holding one such as `.worktrees` or `.claude/worktrees`, or
  of a target the guard cannot resolve in a checkout that holds
  worktrees, is refused with `git worktree remove` as the way to remove
  it. A path built at run time, which no argument spells, is past the
  guard; in Claude sessions the sandbox's write denies are the backstop.

<!-- codeflow:release-impact patch -->
- **The git guard refuses a forced move of a protected branch.**
  `git branch -f main HEAD~3` passed the guard, and the
  reference-transaction hook lets a rewind behind the remote through. The
  guard now refuses `git branch -f`, `-M` and `-C`, `git checkout -B`,
  `git switch -C` and `git worktree add -B` aimed at a protected branch
  under `git.local_ref_protection`, as it already refused `git
  update-ref`. It reads flag clusters such as `-fv` and abbreviations
  such as `--force-c`, resolves `@{-1}` and `@{upstream}` in the target
  repository, and refuses a forced move it cannot resolve, or one whose
  expression an earlier git command on the same line may change.

<!-- codeflow:release-impact patch -->
- **`codeflow present show` and `close` no longer fail on Linux because of an
  unrelated process.** The scan for the presentation browser read the command
  line of every process of the same user and refused the whole scan with
  "browser identity is not UTF-8" when one was not UTF-8, or with an
  "exceeded its bound" error when one was over 64 KiB, so a single such
  process anywhere on the machine broke `present show`, `present close` and
  the recovery of an interrupted launch (issue 60, seen in hosted CI). The
  scan now reads each command line once, in fixed memory, and skips a process
  that lacks an argument equal to the profile argument or one equal to the
  instance argument of the browser it is looking for, whatever its other
  bytes are. A process that has both is checked as strictly as before, and a
  command line over 8 MiB, which the kernel does not allow a new process,
  still fails the scan. macOS lists processes with `ps` and already
  tolerated such lines.

<!-- codeflow:release-impact patch -->
- **`codeflow present show` and `close` no longer refuse a browser that has
  just exited.** When the browser's main process was gone but another
  process of its group had not finished exiting, or had exited and was not
  yet reaped by its parent, both commands failed with "browser process group
  exists without its verifiable leader" (seen on Linux in hosted CI). Right
  after a browser closes, its helper processes exit a moment later; in a
  container whose first process never reaps, they stay as zombies for good.
  The check now waits up to 2 seconds for such a group to finish exiting,
  and on Linux it counts a group whose every member has exited, by its
  `/proc` state, as gone. A `/proc` read that finds the process already
  reaped counts as gone too, in this check and in the browser scan. A group
  that still holds a running member, or one it cannot read, is refused as
  before, and no process it has not proven is signalled.

<!-- codeflow:release-impact patch -->
- **The CodeFlow guards run in Grok sessions.** Grok expands `$name` and
  `${...}` in a hook command itself and skips the hook, letting the tool
  call through, when a name is unset. Every CodeFlow hook command in 3.0.0
  carried shell variables, so in a Grok session git-guard, exec-guard,
  edit-guard and session-orient never ran, and doctor reported only folder
  trust. After `codeflow update`, the hook commands in
  `.grok/hooks/codeflow.json`, `.claude/settings.json` (which Grok also
  reads) and `.codex/hooks.json` carry no `$`: each runs
  `codeflow hook <name> --contract 3` and exits 2 with a reason whenever
  the hook fails, since Codex lets a call through on exit 2 with no
  reason, naming the installer and `codeflow update` when the binary is
  missing. A
  binary older than 3.0.0 still blocks, now with its own usage error in
  place of the install line. Grok 1.0.46 also sends each payload field
  under both spellings (`toolName` and `tool_name`), which the guards took
  for an unreadable payload and allowed; they now read it, and a payload
  whose two spellings disagree is still reported as unreadable. Grok shows
  only the first line of a hook's error output as the reason it denied a
  call, so a guard refusing a Grok call also returns Grok's deny decision
  with the whole refusal, the rule and its sanctioned path included.
  `codeflow update` keeps your own edits to these files. It merges Claude
  settings by their hook entries, and merges a Grok or Codex hook file
  you edited by a 3-way merge that applies on its own when your edit does
  not overlap the new commands. When it overlaps, update leaves the file
  as it is and writes a `.new` file beside it holding the merge: resolve
  its conflict markers in favour of the shipped CodeFlow hook commands,
  replace your file with it and delete the `.new` file. Update never
  touches a hook file it does not manage, such as
  `.claude/settings.local.json`, which Grok also reads, nor one that is a
  symlink, and it keeps an edit when the shipped version has not changed:
  in such a file, replace any CodeFlow hook command that carries a `$`
  with the shipped one, as `codeflow doctor --check grok` names.
  Then run `codeflow doctor --check grok` and confirm that a live Grok
  session refuses a dangerous shell command.

<!-- codeflow:release-impact patch -->
- **The pre-push hook judges a push by the default branch's policy.**
  `codeflow ci` and the pre-push hook judged commit, branch and PR-body
  standards with the branch's own `.codeflow/policy.json`, while the hosted
  policy job reads the policy of the target tip it checks out. A branch
  that loosened its own rules, such as more commit-body bullets, passed
  locally and failed after the push. The pre-push hook now judges every
  pushed branch with the policy at the destination default branch's
  advertised tip, fetched at most once per push when this clone lacks it.
  That policy is a candidate destination authority, not the known pull
  request target, and hosted CI stays the enforcement: no other branch is
  an authority, even a protected one, so a pull request into an
  integration line is judged locally by the default branch's policy and
  the host may judge it differently. The policy is strictly validated,
  sets the rules, and decides whether and at what level `codeflow ci`
  gates the push (`git.test_gate_on_push`), so neither the head nor the
  working copy can lower or turn off that check. For a head that shares
  history with that tip, the commit checks run over everything the head
  adds to the tip, as the hosted job's range from the target tip does, so
  a commit the destination already holds under a tag or another branch,
  or one an earlier push carried before the policy tightened, is still
  checked. A head whose recorded history shares nothing with the tip,
  such as a `gh-pages` deployment branch, is never diffed against it: a
  fast-forward of a branch the destination already has keeps its own new
  commits as its commit range, and a new branch keeps the commits the
  destination does not hold yet, under that policy, and the hook says
  this is not default-target parity. A shallow clone, a graft or a
  replace ref cannot show the histories are unrelated, so it keeps the
  tip. A target the task record
  declares bounds only the other checks: nothing local proves the pull
  request goes there, so a branch built on an integration line has the
  line's inherited commits judged by the default branch's current policy
  as well. That is stricter than the hosted job for a pull request into
  the line, for inherited commits only; those commits must pass that
  policy when the line's pull request reaches the default branch anyway.
  `codeflow ci` names both ranges when its commit checks run from another
  commit than its base, and then does not call the run the hosted verdict.
  A policy there that this codeflow cannot read or validate refuses the
  push, whether or not its range resolves; when a newer codeflow wrote it, upgrade the
  local one. With no candidate authority (a destination that does not
  answer, a failed fetch, or a default branch with no policy yet), the
  hook says so and, where a range resolves, still runs `codeflow ci` at
  block level with the policy at the range's base, as a best-effort
  check. When an `upstream` remote points elsewhere than the
  push, the hook notes that a pull request may target the upstream, whose
  policy can differ. The tree checks in the pre-push hook
  (`codeflow validate --docs` and the quick targets) and the release
  preflight still follow the working copy's gate, and the commit-msg and
  other local hook stages still read the working copy, so a commit relying
  on a loosened rule is made and then refused at push, before it leaves
  the clone. Run directly, `codeflow ci` judges with the policy at the base
  it is given, or at the commit `--policy-from` names, as do its
  automation profiles; its banner says the result is the hosted verdict
  only when that commit is the pull request's target tip, which the hosted
  jobs pass. A base with no policy yet, as in the change that adopts
  CodeFlow, still uses the working copy's. A branch that changes the
  policy lands that change before commits that rely on it.
  When a local target branch is behind its upstream, `codeflow work start`
  and `codeflow ci` no longer print a note asking you to fast-forward it:
  they already anchor on the upstream, `work start` names it, and the
  guards refuse the fast-forward steps the note printed. When git itself
  refuses the base, for example a `GIT_REPLACE_REF_BASE` without a trailing
  slash on git 2.55 or later, `codeflow ci` now prints git's message in
  place of the advice to fetch.

<!-- codeflow:release-impact patch -->
- **The release binary reports a clean build.** The 3.0.0 binaries print
  `dirty=true` in `codeflow --version` although they were built from the
  tagged source: the release job writes cargo-dist's manifest into the
  checkout before it builds, and the build counted that untracked file.
  The file is now ignored, so a release build reports `dirty=false`.

<!-- codeflow:release-impact patch -->
- **A double-quoted backslash stays in the guards' reading.** Inside double
  quotes Bash removes a backslash only before `$`, a backquote, `"` or
  another backslash. The git guard removed it everywhere, so
  `git -C "C:\Users\a\repo" commit` was judged against a path that does not
  exist and refused. It now reads the path the shell passes.

<!-- codeflow:release-impact patch -->
- **The dependency audit names the suppression file osv-scanner reads.**
  When the CI template's audit step fails, it told you to record a
  justified suppression in `.osv-scanner.toml`, a name osv-scanner never
  reads. It now names `osv-scanner.toml` in the same directory as the
  lockfile it covers. A new docs portal starts with that file, holding a
  header and no ignores, so a justified suppression has a home.

<!-- codeflow:release-impact patch -->
- **The scaffold passes its own secret scan.** In every repository
  scaffolded by 3.0.0, the CI secret scan failed from the first commit:
  gitleaks' `generic-api-key` rule took the words "vulnerable/malicious" in
  the pipeline workflow's security stage (line 209 of
  `.claude/workflows/pipeline.workflow.js` and its baseline copy) for a key.
  New scaffolds word it differently. For repositories that already hold the
  3.0.0 line, the CI workflow `codeflow update` installs runs gitleaks with
  your configuration as before, then drops only `generic-api-key` findings
  whose value and matched text are exactly that prose in those two paths, so
  the scan passes without editing history. Anything else, on the same line
  included, still fails the job, and so does a scan that logs an error,
  reads no commit, or whose git run fails part way. A wrapper that
  runs gitleaks itself can add the entry the CI README shows.

<!-- codeflow:release-impact patch -->
- **A pull request can no longer exempt its own leak from the secret
  scan.** The CI template's gitleaks step read `.gitleaksignore`,
  `.gitleaks.toml`, a `.gitleaks.json` beside it and inline
  `gitleaks:allow` comments from the pull request's checkout, so the change
  that added a secret could add its exemption too and pass. The step now
  reads every exemption from the trusted commit: the pull request's base,
  or the pushed commit on a push. A new exemption takes effect once its own
  pull request merges, and an inline `gitleaks:allow` comment counts only
  on a commit the trusted commit already holds. A file your configuration
  extends by `[extend] path`, and a `GITLEAKS_CONFIG` file in the
  repository, are read from the trusted commit as well. The step fails
  with a message naming the fix when the trusted commit is not in the
  checkout, when it does not hold an extended file, or when an extended
  file is named by an absolute path into the checkout. gitleaks is now
  downloaded and unpacked under the runner's temp directory, so a file or
  link a pull request commits at that name is not written through. Nothing
  from the checkout runs or steers the scan: its Python helpers run
  isolated (Python 3.11 or later), git reads `.gitattributes` from the
  trusted commit (git 2.41 or later), and no step before the scan runs
  code from the checkout. If you add a step to the secret-scan job, add it
  after the scan. **If you customised the workflow and the secret-scan job
  already runs a step of yours before the gitleaks step, move that step
  after the scan or into another job when you update:** the 3-way merge
  keeps it, and `codeflow update` now warns about it on every run until it
  moves. If you renamed the scan step, update cannot check the order and
  says on every run that the job's step order needs your review. gitleaks
  now reads the whole history of HEAD, the base's
  included (on a pull request, the pull request merged into its base; on
  a push, the pushed commit), instead of every fetched branch and tag, so
  an unrelated branch can no longer fail a pull request's scan. This
  narrows coverage on purpose: a branch with no pull request, or a tag, is
  not scanned by this workflow unless its commits become reachable from a
  scanned HEAD, so a repository-wide audit needs a scan of its own. The
  refusals below check only the commits a pull request brings; on a push
  that range is empty, since the pushed commit is the trusted commit, so a
  push scan reads its history without them. gitleaks also reads what a merge
  itself adds, files whose type changes and files git judges binary, which
  gitleaks' default history scan leaves out, so a secret added in a merge
  resolution, in a file that replaces a link or after a NUL byte is
  reported, under the file's own path. In the commits a pull request
  brings, git cannot show what an octopus merge adds, so the step refuses
  one; merge the branches one at a time. It also refuses a path with a
  backslash, a double quote or a control character that one of those
  commits changes, or that either side of a merge among them changes,
  since gitleaks cannot read such names reliably. Each refusal names the
  commit and the refs that hold it; rewrite the pull request's commits, or
  rebase onto the base when the change is on the base's side, since a
  later rename leaves the name in the earlier commit. Names with spaces or
  non-ASCII letters pass. The scan pins git's patch format, so git
  configuration on the runner, such as `diff.noprefix`, cannot move a
  finding to another path.

<!-- codeflow:release-impact patch -->
- **A human's override covers protected commits and pushes.** The README
  says a human can override the git-hook plane with
  `CODEFLOW_HUMAN_OVERRIDE=1`, but the pre-commit and pre-push hooks
  ignored it, so the first push of `main` to an empty remote after
  `codeflow init` needed `--no-verify`. Both hooks now honour the override
  for the protected-branch rules, as the merge hooks already did:
  `CODEFLOW_HUMAN_OVERRIDE=1 git push -u origin main` works. A force push
  or deletion of a protected branch and the secret checks stay refused, and
  the git-guard still refuses an agent that sets the override. A push to a
  protected branch whose remote tip this clone has not fetched cannot be
  proven a fast-forward, so it is refused as a force push until you fetch.
  The git-guard also sees git behind launcher options (`command -p`,
  `exec -a NAME`, `nohup`, `/usr/bin/time -o FILE`), including an override
  hidden in a git alias declared that way. It skips a launcher option it
  does not know rather than trust it, so a command that runs nothing, such
  as `nohup --help git push`, may be refused.

<!-- codeflow:release-impact patch -->
- **A release refuses a binary that is not a clean build.** Before a
  release is hosted, and on every dry run, each platform archive is opened
  and its `codeflow` binary must identify as the release version at the
  release commit with `dirty=false`. A dirty build, a build from another
  commit, or an archive without a binary stops the release.

<!-- codeflow:release-impact patch -->
- **Catch-up merges no longer count as extra pull requests.**
  `codeflow validate --docs` warned that most completed standalone tasks
  were "completed by N pull requests", because it counted every merge whose
  subject names the task branch, including the merges of the target into
  that branch that the rules ask for. It now counts only merges that brought
  the task branch in. With the default merge subjects (GitHub's "Merge pull
  request", git's and GitLab's "Merge branch"), a task that landed once
  draws no warning and a task that really landed twice still does. A merge
  with a custom subject may still be miscounted, and a task landed by
  squash, rebase or `codeflow integrate`, which write no merge, is not
  counted, as before.

<!-- codeflow:release-impact patch -->
- **`codeflow present show` says when the browser is already open.** On a
  session whose browser is still running, `show` exited 4 with
  "presentation browser launch is not qualified". It now says the session's
  browser is already open and tells you to switch to its window, or quit
  that browser and run `show` again; `show --no-launch` prints the
  session's address. The exit code is still 4.

<!-- codeflow:release-impact patch -->
- **A new task may change its criteria after a reopen in its own pull
  request.** A standalone task whose record exists only on its branch,
  completed, reopened and given another criterion there, could not be
  completed again: `codeflow task status` and `codeflow ci` refused with
  "a reopened task keeps its criteria as the anchored target has them",
  though the target holds no criteria to keep. Such a task now completes
  with its new criteria. A task that landed on the target still keeps
  its criteria across a reopen, also when the branch moves its record to
  another layout, renumbers it with its uid kept, or retargets it away
  from `main` or from the integration line it was planned on, and
  whether the target is read from a stale local branch, an upstream on
  another remote or an older comparison base. A task is new only when no
  other branch adds or edits its record, so rewriting the branch's own
  history cannot hide a recorded task; the refusal names the branch that
  records it. The default branch is the
  one `origin/HEAD` names, else `main` or `master`. A clone that lacks a
  target the task's record names or the default branch cannot tell, so
  it refuses the change and names the branch to fetch, or explains how
  to record `origin/HEAD` when it finds no default branch.

<!-- codeflow:release-impact patch -->
- **A follow-up of a standalone task can land.** `codeflow task new
  --follow-up-of` ran only on a `plan/` branch, but a planning pull request
  must name an epic, and a standalone task has none, so no branch or
  `Task:` line could land the record. A standalone task's follow-up is now
  a standalone task too: cut a task branch from the target, file the
  follow-up there, fill in and commit its record, then run `codeflow work
  claim`, which renames that branch to `task/TSK-NNN-<slug>` and pushes it.
  Its record lands with its work in one pull request. A standalone task
  never uses a `plan/` branch, and the command now refuses on one and names
  that route. A follow-up of an epic task still rides in the epic's batched
  amendment on a `plan/` branch.

<!-- codeflow:release-impact patch -->
- **An epic criterion served only by cancelled tasks can close.** `codeflow
  epic status <EPC> complete` refused such a criterion, while a criterion
  no task serves could close on the epic's own acceptance block, so the
  only way out was a new task that cited evidence already in hand. The
  epic's own block now proves it under the same rules: verified with its
  evidence, or waived with its planning commit, and the journey verified
  for a journey criterion. A cancelled task still never verifies a
  criterion, and a ticked checkbox does not either. The epic's own block,
  for criteria no task serves as well, is now bound as a task's block is,
  in `epic status`, `codeflow ci` and the release-line check: before, any
  commit-shaped value passed as its reviewed commit or a waiver. Its
  reviewed commit must exist, with only the epic's status and Closeout
  changed after it, and a waiver must name a planning-only commit that
  amends that criterion and that the reviewed commit contains. An epic
  close that names a fabricated or stale review, or a waiver that is no
  such amendment, is now refused, and the refusal prints the epic's
  repair: correct the block and have it reviewed, then rerun `codeflow
  epic status <EPC> complete --acceptance <file>` for an open epic, or,
  for an epic the pull request already completes, replace the block in
  its Closeout by hand in that pull request; an epic is never reopened.
  The cf-method project-organization reference states the same route.

<!-- codeflow:release-impact patch -->
- **The pre-push hook checks the journey criterion its pull request
  will.** `codeflow ci` classified a range only when a pull request body
  was given, so the pre-push run never reached `work.journey_criterion`,
  and a task branch that changes an adopter-facing path without a journey
  criterion passed the push and was blocked by hosted CI once its pull
  request opened. A run without a body now holds a branch that carries its
  task (`task/TSK-NNN-...`) to the journey rule over its range, which needs
  only the task record and the paths the range changes, so the push is
  refused with the finding the pull request check gives. The refusal also
  names a criterion that carries `(journey)` inside its text and says the
  tag counts only where it opens or closes the criterion.

<!-- codeflow:release-impact patch -->
- **The exec-guard refusal names the file route for text that mentions a
  peer.** On a line exec-guard cannot fully parse, such as one with a
  variable as the program or a here-string, it judges the raw text, so a
  heredoc or inline string that names a peer with a headless flag is
  refused, and a review brief or commit message written that way was
  refused with no way forward. That matching is unchanged and is flagged
  by design, refused at the default block level: a reader that tried to
  leave such text out kept
  missing shell forms that still run a peer. The refusal now says so and
  names the route that works: write the text to a file with the editor
  tool and pass it by path, as `git commit -F <file>`,
  `gh pr create --body-file <file>` or `gh api ... -F body=@<file>`.
  Verdicts are unchanged: 1,618 headless run forms and 12 text shapes
  compared with 3.0.0 get the same verdict.

<!-- codeflow:release-impact patch -->
- **A reviewed task can take its moved target without a new review.** The
  release-impact check needs a pull request to contain the current target,
  so after every merge to `main` a reviewed task merges `main` in. In a
  clone whose local `main` lags `origin/main`, such as a root checkout that
  is never pulled, `codeflow ci` and the pre-push hook then refused the
  completion with `work.acceptance_binding`, because they read the task's
  target from the stale local branch, took the merge for foreign work and
  asked for a new review. The binding now checks the merge against the
  target tip the run is judged against: the base `codeflow ci` is given,
  which hosted CI sets to the pull request's base, and in the pre-push hook
  also the destination default branch's advertised tip. A local branch, its
  upstream configuration or a remote-tracking ref never decides it. A merge
  whose second parent is on that tip's first-parent line, and whose
  recorded result equals the conflict-free automatic merge of its parents,
  keeps the binding. Any other merge, a merge of more than two parents, a
  later commit beyond the record's status and Closeout, a graft or replace
  ref, or a shallow cut on the walked chain refuses, even when the change
  cancels out, and the refusal names that commit. For the reopen rule in
  the entry on new tasks above, a landed record named `TSK-NNN.MD` counts
  as on the target, since the record reader takes the `.md` extension in
  any case, and only the target the run is judged against supplies the
  criteria a reopened task keeps: a local branch or remote-tracking ref,
  such as an `origin/main` or another remote's upstream pointed at the
  task's own branch, can make the check stricter but never supplies
  criteria.

<!-- codeflow:release-impact patch -->
- **The portal's claim quarantine test no longer fails at random.** The
  docs-portal test "unverified retired claims are quarantined without
  regaining authority" replaced the retired workflow claim by deleting it
  and writing a new file. The portal identifies a claim by device and inode
  number, so on a filesystem that hands a freed inode straight back (ext4,
  tmpfs) the replacement could be taken for the original, the lease was
  released, and the test saw no error code. It failed once in hosted CI and
  passed on rerun. The test, in the shipped starter and in this repository's
  own copy, now builds the replacement while the original still exists, so
  the two inodes differ on a filesystem that numbers coexisting files
  uniquely, and asserts that. A portal adopted earlier gets the fix when
  `codeflow portal setup` reconciles the starter, with an updated binary
  and managed files you have not edited; a portal whose ownership was
  transferred, or whose managed test file was modified, is not updated.
  The portal's runtime and its claim identity check are unchanged.

<!-- codeflow:release-impact patch -->
- **A task that never landed keeps its own criteria change across a
  reopen.** A task the target records, but has not completed, may change
  its criteria in its own pull request, and CI prints the change as a
  note. When such a task completed on its branch and was then reopened to
  take a merge of its line, its second completion was refused with "a
  reopened task keeps its criteria as the anchored target has them", the
  same change accepted one completion earlier
  ([#67](https://github.com/sathyassn/codeflow/issues/67)). The freeze now
  follows landing evidence: a reopened task keeps its criteria when any
  version of its record in the judged target's history is complete, keeps
  an acceptance block or records a reopen, however the target changed or
  deleted the record later, and it keeps the criteria of the newest
  judged version; a deleted record added back reopened is a reopen. Otherwise `codeflow task status` and `codeflow ci`
  accept the change and CI prints it for the reviewer. A history that
  cannot prove the task never landed (a shallow clone, grafts or replace
  refs, a record or tree that does not read, a task file that does not
  parse and may name the task, one id with two uids, or lines of history
  that disagree) refuses a criteria change and nothing else. A landed task's criteria still change
  only through a planning amendment that names its epic, which now flags
  any landed task and reads a record the target deleted from its history;
  a local branch or remote-tracking ref can still only make the check
  stricter, and readiness still reads a predecessor's current status. The
  entry on new tasks above now holds for every task whose completion never
  landed.

<!-- codeflow:release-impact patch -->
- **A branch claimed on a reviewed predecessor head passes its own push
  check.** `codeflow work claim <id> --on <pred>@<sha>` accepted a reviewed
  pin, but the push it then made ran `codeflow ci` over the predecessor's
  commits as if the successor had made them and refused on the
  predecessor's own criteria change and on its status at the target
  ([#69](https://github.com/sathyassn/codeflow/issues/69)). A push of a
  task branch now honours each predecessor head it contains that a review
  row names, through the same lookup `work claim` uses: the commits up to
  it are judged as the predecessor's reviewed pull request, so its criteria
  change is printed, its completion binds at the pin, its status is read
  there, and the journey rule holds the successor only to the paths its
  own commits change and each merge changes against the automatic remerge
  of its parents, so a deletion of the predecessor's file counts even
  inside a merge, and an octopus merge refuses. A head
  no review names is not honoured, a successor that changes, reverts or
  removes the predecessor's record as the pin has it is refused, and the
  pull request into the target still waits for the predecessor to land.
  A pin may now also be the predecessor's tip when the review names the
  commit before it and the tip adds only the predecessor's status and
  Closeout, as cf-ship records the completion after review. An acceptance
  block may write `follow_ups: "none: <reason>"`, quoted, so the block
  loads as YAML; the plain form stays valid.

<!-- codeflow:release-impact patch -->
- **exec-guard no longer refuses prose that only quotes a launcher word.**
  The privilege, headless and dangerous checks matched a privileged word as a
  substring of the raw line, so text such as "; supersedes", "; su" or "such
  as" inside a heredoc, an `echo` or a `grep` pattern was blocked as a chained
  `su`, `sudo` or `doas` (sathyassn/codeflow#66). A word-boundary edit to
  those checks cannot be proved safe, because a shell reaches a launcher
  through globs, extglob, zsh qualifiers and namerefs without its name
  appearing as a word, so every 3.0.0 rule is unchanged and still decides
  every line. Relief comes from a separate strict tokenizer that certifies a
  line only when all of it is `echo`, `printf` (a format of `%s`, `%%`, `\n`, `\t` and `\\` only),
  `grep` and `cat` with plain, single-quoted or double-quoted words (no
  backslash, `$` or backtick), the separators `;`, `&&`, `||`, `|` and
  newline, redirects to a document file (`.md`, `.markdown`, `.txt`, `.rst`,
  `.log`) that is new or an existing plain, non-executable file with one
  hard link (never a symbolic link, hard-linked file, pipe, device or
  executable, or a path under `/dev`, `/proc` or `/sys`), and one quoted
  heredoc for `cat`. A
  certified line skips only the privilege, headless and dangerous checks;
  every other guard still runs, PowerShell lines are never certified, and a
  `run_terminal_command` call is certified only on a Unix host whose `SHELL`
  names bash or zsh. The
  issue's `printf`, `grep '; su'`, quoted-heredoc and `echo "...; supersedes
  ..."` lines now pass. A heredoc needs a quoted delimiter (`cat <<'EOF'`);
  with an unquoted one the line keeps the raw rules. Lines with a
  double-quoted backslash, and `git commit -m` or `gh pr create --body` text,
  are not certified and still refuse: write that text to a file with the
  editor tool and pass the file by path. Two limits remain: a definition in
  a shell startup file that changes how a certified line runs, such as an
  alias or function shadowing `echo`, `printf`, `grep` or `cat` or a zsh
  global alias that expands an argument, is not seen, as an alias for `ls`
  was not seen before (agents are blocked from writing startup files where a
  sandbox exists and the guard refuses it on a best-effort basis elsewhere,
  issue 86); and a certified line can create a document that a later call runs
  as a script, as a plain `printf` into a `.sh` file already could. Projects
  need no change: this is a binary change with no policy default, scaffold or
  managed file behind it, and it allows certified prose without refusing
  anything allowed before.

<!-- codeflow:release-impact patch -->
- **The deletion guard reads `xargs` and `parallel` input by its
  delimiter.** A protected path containing a blank, passed through
  `xargs -0`, `xargs -d`, quoted xargs input or `parallel`, was split on the
  blank and not judged as one path, so the deletion was allowed. The guard
  now splits by the delimiter the command selects and refuses it, including
  clustered options such as `-t0` and whole-line `-I` replacement mode.
  Input options or replacement forms it cannot model refuse as unproven.

<!-- codeflow:release-impact patch -->
- **Text from the operating system or git that is not valid UTF-8 no
  longer stops `present`, `codeflow test` or the discard guard, and no
  guard reads such a name as a different one.** A project with a file name
  that is not UTF-8 could not run `codeflow test`, because the gate's
  snapshot of tracked files refused the name. `present show` and
  `present close` refused to read the identity of the recorded browser
  process when its command line held such bytes, the discard guard failed
  with uncertainty on such a name, and `git remote update` was refused for
  such a value in the effective git configuration. Names from git and the
  operating system are now read as exact bytes through one layer
  (`GitName`): a name is compared, keyed and matched as bytes, shown with
  an escape for each invalid byte, and refused where a rule needs text, so
  a lossy spelling can no longer equal a different name. A checked-out
  branch with such a name stays protected instead of reading as detached,
  a task branch, linked worktree, remote or tracking ref with such a name
  is kept or refused instead of dropped, and tree walks (task records,
  landed policy, the release check) go through a directory with such a
  name instead of stopping. `codeflow integrate` refuses to start from a
  branch it could not restore. The release check, the CI path inventory,
  the changed-path parsers, the conflict-marker check and the claim
  refresh read paths and remote names exactly. A hosting remote or hooks
  path in the configuration that is not UTF-8 is refused or kept, never read
  as unset, so `codeflow init` does not overwrite an existing hooks path and
  a review lookup does not fall back to another remote; failed Git queries now
  refuse instead of selecting defaults, including hook wiring when an included
  Git configuration cannot be read. An unreadable or malformed
  `.codeflow/policy.json` now blocks the hooks instead of selecting the
  built-in defaults. The deletion guard
  and `find -name` keep a name that a `?` or `[..]` pattern may match, the
  structural check refuses a source or test folder that holds a name that
  is not UTF-8 instead of leaving it out, and the id registry reads name lists as bytes,
  refuses a renumber when a tracked file it reads for links has a name that
  is not UTF-8, and refuses an issuer email that is not UTF-8. An `origin` URL that is not
  UTF-8 refuses the release policy lookup, a remote name that holds `/` is
  split by the configured remotes, and the release script reads changed paths
  as exact bytes. The judgement of whether a reopened task's completion
  landed treats a task record that is not UTF-8 as unknown instead of
  reading a lossy copy, and refuses a branch or an ancestry it cannot read
  instead of skipping it. `codeflow estimate outcomes` reports a record,
  tree, commit or forecast directory it cannot read instead of leaving
  tasks or forecasts out, `codeflow doctor` names a CI setup hook it cannot
  read instead of reporting none, `codeflow ci` names a security level or
  setup hook change it cannot check, and `codeflow update --pin` refuses a
  `CODEFLOW_RELEASE_URL` or `sha256.sum` that is not UTF-8. The review
  row check in `codeflow ci` refuses a task record it cannot read instead
  of passing it, `work claim --on` reads review table cells with the same
  spacing as that check, and the feedback commands refuse a path they
  cannot check for a link instead of reading it as no link. Ledger
  compaction waits up to one second for a lock
  another process holds for a moment, as a child process started while the
  lock was open does, and still refuses a lock that stays held. One rule is
  in `docs/architecture.md`, a source scan fails on a new lossy decode that
  is not listed with its reason, and each site that stays strict says why
  next to the code.

<!-- codeflow:release-impact minor -->
- **The guards and sandboxes refuse writes to shell startup files.** A
  function or alias planted in `~/.zshrc` or another startup file ran under
  every later command, while the guards judged each command by the name it
  spells, so a planted `git()` was invisible to them (issue 86). A new class in the
  action table, `startup_paths`, covers the bash, zsh, ksh, fish and
  PowerShell startup files, the readline, tmux, screen, direnv and
  `~/.ssh/rc` files, the system ones under `/etc`, and `.envrc` anywhere.
  The Claude presets deny edits and sandbox writes to it, and the Codex
  `cf-guard` profile keeps it read only. Codex builder seats now run the
  `cf-builder` profile instead of full access, as the operator amended
  ADR-0075 D1 on 2026-10-05; `codeflow update` brings the presets, the
  profile and the launch text in. exec-guard and edit-guard refuse the
  visible writes to the class under `security.shell_startup`, a rule with no
  key and no relief, and git-guard refuses user- and system-scope git keys
  not known to run nothing, so a key that runs a program refuses even when
  no list names it; a `--file` that is not a repository's own
  configuration, such as Homebrew's `/opt/homebrew/etc/gitconfig`, counts
  as that scope, and so does a repository's own file that is a symbolic
  link to another file, since git writes through the link. A second table,
  `git_config_paths`, adds the default user and system git configuration
  files to the same Claude and Codex entries, and exec-guard refuses the
  shell writes it can read to those files as it does for a startup file,
  under `git.hook_integrity`. On a line that names a
  startup file or a user or system git configuration write, the guards
  refuse any form they cannot resolve, such as an expansion used as the
  command word, `xargs` feeding git, a `parallel` template, `tmux`, a
  writer option they do not list or a program they do not know to run
  nothing, and they now read a literal
  the line assigned before a `sh -c "$CMD"`, env's `\_` separator,
  `flock --command=` and the GNU-prefixed launchers (`gtimeout`); a line
  that names no target is a stated residual. Every guard now skips the git global options that take
  the next word as a value, so `git --config-env color.ui=C log` is read as
  `git log` and a push behind `--attr-source` or `--shallow-file` is judged
  (issue 120). A new doctor check, `startup-files`, reports a
  project whose settings lack the class and the files the home's startup
  files source from outside it, a moved `ZDOTDIR` or `XDG_CONFIG_HOME`,
  and a Codex config that selects another profile. The text backstop does
  not inspect a link inside a copied or moved tree, judge link text from
  where it lands, emulate dereference and preserve option semantics, or
  recognize long-option prefixes beyond exact names. Everything built at
  run time remains outside it. The sandboxes on all three harnesses hold
  writes into the unwritable home; an unsandboxed seat stays open.
  Relocated startup directories and nested `.envrc` files have the limits
  listed per harness in the enforcement planes page. For reviewers, a new
  copier option is a residual, not a new member of the startup class.

<!-- codeflow:release-impact patch -->
- **Record commands no longer write through a symbolic link above the
  record** (issue 94). A branch that committed `project-management`, a
  kind folder, `docs` or `docs/decisions` as a link made `epic new`,
  `task new`, `spec new`, `adr new`, `task status` and their siblings
  write, create folders or delete files where the link pointed. Every
  record write, delete and folder creation under `project-management/`
  and `docs/` now opens each path component from the repository root
  without following a link, junction or other reparse point, and refuses
  with the linked component named; this covers the status verbs,
  follow-ups, the feedback commands, `ids backfill` and `ids retarget`,
  and the folders that
  `codeflow status` and the orient digest create, which now say why the
  work summary is missing. A link at the old `<record>.tmp` name is no
  longer written through. Other visible changes: a replaced record keeps
  its Unix permission bits and is synced to disk; `ids retarget` refuses a
  file already at the new number before it changes anything; `codeflow
  status` and the orient digest name a linked records folder instead of
  reading through it. Migration: none.

<!-- codeflow:release-impact patch -->
- **Reviewed predecessor pins accept task closeout commits.** `work start`
  and `work claim` read the repository owner and name that `gh pr view`
  returns. A pin still names the predecessor branch tip. A review may name
  that tip or an ancestor whose later commits touch only the predecessor's
  own task record, and in it only its status and Closeout. Every
  intervening commit is checked, so a change later reverted still needs a
  new review, and a merge after the review is refused: the predecessor's
  own acceptance binding refuses a merge unless it is a clean re-merge of
  its target, and that re-merge changes more than the record, so this check
  refuses it too. The visible Reviews table may
  use a scope column or an approving prose verdict with a uniquely resolved
  abbreviated revision. A push of a stacked branch honours a predecessor
  head by the same rule. Other changes require a new review. A clone with a
  graft file, a replace ref or a shallow cut in that span cannot verify an
  ancestor review, since those can rewrite the commits checked. The CI
  reader also requests only the supported `name,state` fields from
  `gh pr checks`.

<!-- codeflow:release-impact patch -->
- **An after-release epic criterion closes as deferred while its follow-up
  task serves it.** An epic criterion tagged `(after release)` is observable
  only once the epic has landed, so its follow-up task is the task that
  serves it and can only run later. Epic close counted a serving task's
  result alone, so the epic block's valid `deferred` line was ignored and
  `codeflow epic status <id> complete` refused with `no complete serving
  task verified it`, `codeflow validate` and `codeflow ci` with it. The
  `deferred` line now closes the criterion when its `follow-up` names a
  serving task that is still open and the block lists it in `follow_ups`.
  A complete serving task's `verified` or `waived` result still decides; a
  criterion that is not after-release, a line that names a task which does
  not serve it, a complete or cancelled follow-up, and a malformed line are
  refused as before, and so is an after-release criterion whose serving
  tasks are all cancelled, since none is open to defer to. File the
  follow-up outside the epic, which still closes only when its own tasks
  are terminal (SPC-013 R-33 and R-62, sathyassn/codeflow#106).

<!-- codeflow:release-impact patch -->
- **A stalled CI job no longer holds a runner for six hours, and a body
  edit no longer runs the policy check twice.** The managed `secret scan`
  and `security review` jobs now stop after 30 minutes and the enforcing
  `commit standards` job after 20, where GitHub's default is six hours;
  the `gates` job runs the project's own suite and keeps no cap. The
  policy workflow now cancels a superseded pull request run (a push
  followed by a body edit sends two events seconds apart), and the run that
  judges reads the pull request's body from the API when it runs, so the
  newest body is judged whichever run survives; the job's token gains
  `pull-requests: read` and stays read-only. Push, schedule and dispatch
  runs each get a group of their own and are never cancelled.
  CodeFlow's own CI also bounds every job in every workflow it runs (the
  release, portal and release-support workflows included, checked by
  `scripts/gate-parity.py`), installs the Playwright browsers and their
  system libraries only where a browser runs, from cached apt archives
  with a bounded, retried install, and stops a hung read benchmark after
  15 minutes instead of 40.
  To adopt: run `codeflow update`; it merges the change into an edited
  copy.

## [3.0.0]

_Staging evidence: this section was first staged on 2026-08-02; that was not a
publication date._

> **Upgrading from 2.1.0.** Take these steps in order; the entries below give
> the detail.
>
> 1. On a planning branch, make the repairs in the "Breaking migrations" note
>    of this section (coverage scopes, test modes,
>    `security.dangerous_commands`, and what `codeflow validate --docs`
>    reports), and merge them before updating.
> 2. Install the 3.0.0 `codeflow` on `PATH`. The hooks run that binary, and
>    an older one rejects the new policy keys and blocks every commit.
> 3. Land a pull request that raises only `scaffold_version` in
>    `.codeflow/project.toml`, so CI installs the pinned, checksum-verified
>    3.0.0 binary.
> 4. Run `codeflow update` on a new branch and review what it proposes.
>    Reasoning effort now defaults to high. A project with a remote and
>    existing records runs `codeflow ids seed` once.
> 5. Every pull request names its work on a `Task:` line. With durable
>    work tracking that is `Task: TSK-NNN`, or `Task: EPC-NNN` for a
>    planning change or an epic's integration line; without it, the name
>    of the tracked unit. Give each `git.automation_profiles` entry a
>    `task` so a bot's pull requests keep passing.
> 6. A project that adopted the bundled portal follows the ownership table
>    in `docs/releasing.md` before its next portal update.

> **Known limits of this release.**
>
> - No designated seat has a full-suite qualification record yet, so
>   `codeflow doctor --check model-bindings` warns on every scaffold. The
>   first native batch (Claude Opus 5.5, high effort, auto mode) passed 2
>   of 11 process-round cases; most failures stopped to ask instead of
>   taking the required step. Three trials were invalid because of kit
>   gaps, fixed in this release. The full suite on the Claude, Codex and
>   Grok seats follows in a patch release.
> - The release gate ran on macOS. The native Linux and WSL2 rows of the
>   release qualification were not run. WSL2 uses the Linux archive.
> - Native Windows is not supported. This release publishes no Windows
>   archive, PowerShell installer or `codeflow.exe`. The hosted Windows
>   test job found real defects, among them a git guard that misreads
>   Windows paths and refuses ordinary work. Native Windows support is
>   planned for 3.0.1; until then, use WSL2.

### Fixed

<!-- codeflow:release-impact patch -->
- **An old Git is named when it cannot read attributes from a commit.**
  `codeflow ci` reads each changed file's conflict-marker size with
  `git check-attr --source`, which needs Git 2.40 or later. An older Git
  refuses the option and exits before it reads the paths. On Linux the path
  write then failed first, and the check reported a broken pipe with advice
  to fetch the whole range. It now reports Git's own refusal and says to
  upgrade Git.

<!-- codeflow:release-impact patch -->
- **The docs portal starter no longer pins a vulnerable `fast-uri`.** The
  starter's development dependency override moves from 3.1.6 to 3.1.8,
  which fixes GHSA-58mr-gqgx-xq4g, GHSA-qw65-cvwx-89v3 and
  GHSA-hrr3-gc8f-f4qj. A portal adopted from the starter takes it at its
  next `codeflow portal setup`.

<!-- codeflow:release-impact patch -->
- **The release pull request passes classification.** A release pull
  request names its release-integration task (`Task: TSK-NNN`), as SPC-013
  R-120 says. `codeflow ci` judged that body by the task pull request rules
  and refused it: a release brings every line's records, and the task
  completes at the head. On a release head, under the built-in or the
  configured release branch pattern, the task the release checks select as
  owner now classifies as the release pull request, which those checks
  judge. Any other task named there keeps the task rules, including a
  `role: release-integration` task cancelled or completed before the range.

<!-- codeflow:release-impact patch -->
- **Portal publication keeps committed public files' modes.** The docs portal
  rewrote the committed files in `public/`, such as `favicon.svg`, as
  owner-only (0600). In a fresh clone the first full test gate then failed
  with "generation changed the candidate". Committed files now keep their git
  mode, and other files the portal preserves keep the mode they had.

<!-- codeflow:release-impact patch -->
- **Tracking authority transport checks.** Fetch, pull and remote update reject
  URL rewrites and configuration overrides; fetch and pull also reject arbitrary
  tracking-ref destinations. Direct writes to global Git config
  files are refused while ordinary config reads and user-name updates pass.

<!-- codeflow:release-impact patch -->
- **Worktree removal under a harness sandbox.** The cleanup rules say that a
  sandbox denying writes under `.claude/` or `.git/` stops `git worktree
  remove` partway. After the proof, the removal runs once through the
  harness's sanctioned unsandboxed path; with no such path the worktree is
  kept and the proven removal goes to the operator. Never `--force`.

<!-- codeflow:release-impact patch -->
- **Peers in qualification trials.** The repository's qualification runner
  routes seats a trial subject opens in Herdr through checked launchers: the
  trial environment and workspace, the same argument allowlist and isolation,
  and the Codex hook-trust option only for Codex peers. Trust dialogs are
  answered only for verified launches; other peers flag the trial invalid.

<!-- codeflow:release-impact patch -->
- **Hooks in `.git/hooks` on adoption.** Setting `core.hooksPath` stops git
  running a project's own hooks, such as those `pre-commit install` writes.
  `init` and `update` now name each executable hook in that folder, also
  when run from a linked worktree, and give two choices: move the check into
  CI or a hook manager, or keep it in a project-owned hooks folder set as
  `core.hooksPath` that also calls the CodeFlow shims (see
  `docs/adoption.md`). `codeflow doctor` warns while they stay. Nothing is
  moved, and hooks are not chained.

### Added

<!-- codeflow:release-impact major -->
- **Landed policy authority.** Agent guards read landed policy and protect
  its remote-tracking authority.
  Local policy edits cannot relax it. Contract-3 hooks refuse a missing or
  older binary. Install the new binary before `codeflow update`; configure
  the remote HEAD with operator `git remote set-head origin --auto` when
  needed. Doctor and orient report policy sources and local drift.
  Without remote HEAD, guards merge main and master by the stricter levels; custom defaults need operator set-head.

<!-- codeflow:release-impact minor -->
- **Fetched work targets.** Work claims discover records on fetched target
  branches. Work start prefers a fetched origin target when a local branch
  without an upstream is stale. The automation profile schema also documents its `task` field.

<!-- codeflow:release-impact major -->
- **Agent sessions refuse instead of prompting (ADR-0075).** The Claude,
  Codex and Grok presets are generated from one action table and carry no
  ask rules, so delegated and primary sessions no longer stop on prompts.
  Agent sessions refuse these actions, and the operator performs them:
  privilege escalation (`sudo`, `su`, `doas`, `pkexec`, `gsudo`, `runas`,
  `Start-Process -Verb RunAs`, `osascript ... with administrator
  privileges`); package and gist publishing; release changes and tag
  pushes; repository deletion, archiving, renaming and visibility, `git
  push --mirror`, `gh secret` set and delete, `gh auth` login, switch,
  setup-git, token, refresh and logout, and `git credential`; keychain
  reads; and user-level persistence (`defaults write`, `launchctl`,
  `crontab -e` and `-r`, `systemctl enable`, registry writes). The deny
  rules match these commands as written; exec-guard and git-guard also
  parse covered wrappers, leading flags and tag-push spellings, including
  `cargo +stable publish` and `git push origin v1.2.3`. Codex gets `.codex/rules/codeflow.rules`, and its `cf-guard`
  profile now runs the network proxy, with a `cf-builder` profile defined
  beside it but not selected (tested on Codex 0.159.1; earlier versions
  are unqualified). Grok gets `.grok/sandbox.toml`, written only when
  absent. The Claude presets' sandbox now withholds model, cloud and
  publishing credential variables and the common credential stores
  (`~/.ssh`, `~/.aws`, `~/.netrc` and others) from every subprocess.
  `security.privilege_escalation` and `security.headless_peer_runs` default
  to `block`, so exec-guard refuses a headless peer run (`claude -p`,
  `codex exec`, `grok -p`) and a privilege launcher run directly, chained
  or wrapped in a shell `-c` string or `eval`; a shell string that reaches
  no launcher, `source` and `LD_LIBRARY_PATH` are not refused. The policy
  file carries `outward_actions` and `secret_reads` for their action
  families. Interpreter forms use the underlying action's policy level.
  The reserved keys `script_bypass`, `interpreter_scan`,
  `enforcement_baseline`, `workflow_pushes`, `sandbox_retry` and
  `sandbox_retry_allow` remain unread. Legacy `headless_opt_in` is
  accepted but ignored with a warning; `codeflow update` removes it.
  - Order: install the new `codeflow` on `PATH`, then run `codeflow
    update`. Update merges the permission arrays three ways against the
    last shipped copy: a rule the preset retired is removed, the 2.x ask
    rules included; a rule you removed stays removed and is reported on
    every run; your own rules stay, and none of them moves where that would
    change what a `!` exception lifts. A policy value still equal to the
    previous shipped default moves to the new default and is reported; a
    value you set is kept. Where no shipped copy was recorded, update
    compares with the files 2.1.0 shipped, says so, and adds back every
    shipped deny.
  - Relief: to let agents run one of these actions in a project, remove its
    deny entry from `.claude/settings.json` and relax the policy level
    exec-guard also checks in `.codeflow/policy.json`:
    `security.privilege_escalation` for privilege escalation,
    `security.secret_reads` for keychain reads, and
    `security.outward_actions` for publishing, release, account and
    persistence actions. To allow headless peer runs, set
    `security.headless_peer_runs`. Update keeps these changes. A local ask
    rule cannot restore a denied action, because a deny rule wins.

<!-- codeflow:release-impact minor -->
- **One delivery process (ADR-0076).** The method, the rules and the
  skills state one process, each part in one home. A brief or spec is
  planned once, into an epic with outcome-sized tasks or one standalone
  task, in one planning pull request; work attaches to a task and reuses
  the plan unless its outcome, interface, dependencies or safety change.
  One task is one pull request that carries its own record. Review is one
  independent pass over the whole change per revision, with no round or
  count cap. The primary assembles reviewed task heads into a small batch
  and runs one full gate on that exact candidate before the line moves; a
  standalone pull request is its own candidate. There
  is no per-task planning pull request, closeout narrative or review cap,
  and adding a rule that puts a pull request, approval, round or record on
  every piece of work needs the operator. ADR-0076 is accepted and six
  earlier ADRs carry dated notes on the clauses it changes. `codeflow
  update` rewrites the managed skills, agents, rules and templates, and
  removes the files whose duties moved: five cf-model-orchestrator routing
  resources, its other-hosts reference and the cf-present review example
  (an unmodified copy is removed, a modified one is kept and left
  unmanaged).

<!-- codeflow:release-impact minor -->
- **Hooks name the codeflow that judges.** Every git hook stage except
  reference-transaction prints one line on stderr naming the binary that
  judged the change, its version, the source commit it was built from,
  whether that source was dirty, and a digest of its source inputs.
  `codeflow --version` prints the same identity after the version, as in
  `codeflow 3.0.0 source=<commit> dirty=false inputs=<digest>`, so a script
  that reads the version reads the first token after the name.

<!-- codeflow:release-impact minor -->
- **Workspace mode for umbrella repositories.** An umbrella that holds
  several projects, each its own repository, keeps its root checkout on a
  working branch, `integration/workspace` by convention.
  `codeflow init --workspace` creates or reuses that branch, sets
  `git.root_branch` and adds every nested repository to `.gitignore`,
  leaving registered submodules alone; it refuses over uncommitted changes.
  Plain `init` and `update` in such a folder switch nothing and name the
  flag. `codeflow doctor` reports the root branch, nested repositories no
  tracked `.gitignore` covers, and linked worktrees outside
  `git.worktree_locations`, whose default covers `.worktrees/` and the
  folders Claude, Codex and Grok manage; it reads the root checkout from a
  linked worktree too. The guide and `.codeflow/rules/worktrees.md` say how
  a change lands in an umbrella: small edits on the root branch, larger
  work in a short-lived worktree merged back, `main` moved forward only by
  the operator at a milestone, and each nested repository through its own
  pull requests. See `docs/workspace-mode.md` and ADR-0074.

<!-- codeflow:release-impact minor -->
- **Unresolved conflict markers are refused.** The pre-commit hook and
  `codeflow ci` refuse an unresolved conflict marker on a line a change adds
  to a text file, under the new `git.conflict_markers` key. It defaults to
  `block`, a behaviour change: a commit that adds a leftover marker now
  stops, and `codeflow update` adds the key and reports it. A separator line
  counts only between an opening and a closing marker, so a Markdown heading
  underline passes. A file that must hold markers sets
  `conflict-marker-size` for its path in `.gitattributes`, git's own rule,
  and a team can set the key to `warn` or `off`. `codeflow ci` also catches
  a marker left while resolving `git rebase --continue`, which runs no
  pre-commit hook.

<!-- codeflow:release-impact minor -->
- **Release integration after landings.** CodeFlow's repository workflow imports
  verified epic lines after a landing and daily, checking the combined release
  before pushing. A conflict or finding leaves the release branch unchanged and
  names its owning task with local reproduction commands. Task pull requests do
  not wait for integration; adopters receive only conditional shipping guidance.

<!-- codeflow:release-impact minor -->
- **Guidance retention evaluations.** `cf-evaluate-model` gains a scripted
  multi-turn case kind: the fixture supplies warm-up turns, the case prompt
  is the probe, and only the probe turn is graded. A new
  `guidance-retention` pack checks three rules (a landing time asked for in
  a plan, a status report, a multi-part explanation), each with a paired
  negative, in a fresh arm and an arm that compacts automatically inside the
  disposable fixture on the Claude host. `eval_kit.py check-session` checks a
  trial's transcript against its turn plan and extracts the probe turn, and
  `retention-report` applies the retention bar. `codeflow update` installs
  the changed skill at the standard and full tiers.

<!-- codeflow:release-impact minor -->
- **Outcome-first working and reporting (ADR-0071).** The contract, the
  lifecycle reply rule and the report owners put the result first: an agent
  names the result, who uses it and the evidence that would establish it,
  and a gate or criterion counts only as evidence toward it. A reply or
  report opens with the result and where it stands, then what would change
  it, then what the reader must do. Items the operator must act on go once
  under NEED YOUR ATTENTION, and not at all when nothing is owed. Em and en
  dashes are a prose guideline judged in review. `codeflow ci` no longer
  warns on a code span, a path or the sentence count of a pull request
  Summary. The evaluation
  kit adds requirement CF-OUT-007, an amended CF-OUT-002 and an
  `outcome-first` pack.

<!-- codeflow:release-impact patch -->
- **One work lifecycle section.** cf-method's project organization reference
  states once how a work item moves and which verbs move it: allocation on a
  planning branch, `work next`, `work claim` and `work start`, the dependency
  forms and guarded selections, every `task status` transition, and spec and
  epic status. cf-plan, cf-develop, cf-ship, cf-customize and the task graph
  point to it, and the research folder, spec and epic, and standalone rules
  are each stated there once.

<!-- codeflow:release-impact minor -->
- **Review findings, repair and a copy guide.** The duo quality contract has a
  new section on review findings and repair, read when a defect is fixed or
  review findings are briefed, written or acted on. A defect fix states its
  evidenced mechanism and adds a regression test that fails before the fix.
  Every change names its bounded impact set, and each blocker or major
  finding carries the smallest evidenced remedy. Review is one holistic
  pass per revision: every assigned reviewer reviews the whole change in
  parallel, the builder applies the accepted findings as one cycle, and the
  reviewer who raised a material finding confirms its fix. No round or
  cycle count ends review: it ends when every criterion has evidence, the
  needed checks are green, no material finding is open and every nit has a
  disposition, and a stalled repair is split, redesigned or taken to the
  operator.
  Blocker navigation now stops before a change departs from what was
  approved. The writing reference gains a copy guide with ten sections, each
  with an example quoted from a named source. `codeflow update` installs the
  new section and the changed skills at the standard and full tiers, and the
  writing reference at every tier.

<!-- codeflow:release-impact minor -->
- **Acceptance bound to the reviewed commit.** Completing a task with `task
  status complete`, and every completion in a pull request range in `codeflow
  ci`, now checks that the acceptance block's `reviewed` commit is the
  completing commit (a task pull request's head) or an ancestor after which
  only the record's status and Closeout changed, or the second parent of a
  clean landing merge (or an ancestor of it followed only by the record's
  status and Closeout) that only merges and planning records follow. Reviewed
  task heads that land together keep their binding, and so does a task branch
  that merged its target after review when its tree equals the clean re-merge;
  a hand-resolved product hunk unbinds it. Each waiver names a record-only
  amendment commit that changed that criterion and is in the completion's
  history, either on the task's own integration target or, before review, in
  the task's own range. `task status complete` also refuses uncommitted
  changes outside the record. A task's own pull request may change its
  criteria before its first completion, and `codeflow ci` prints the change
  for the reviewer; the pre-push check, which has no pull request body,
  lets the task branch carry that change too. A change to another task's criteria is refused unless the
  pull request's validated class is planning-only or a checked epic line,
  whatever its branch prefix, and a reopened task keeps its criteria as its
  target has them. A range touching the adopter-facing path set needs a task
  with a `(journey)` criterion or one serving the epic's journey, and a leaf
  serving it links the evidence that ran or names its narrower path. A
  criterion tagged `(after release)` is `deferred` with an owner, a window and
  a listed follow-up, never verified at build time. A tag opens or closes its
  criterion, and a period, comma, semicolon or colon after a closing tag still
  reads as the tag; a tag inside the text does not count. `git.work_records`
  sets the binding and journey rules to block or warn; frozen criteria always
  block. The output states that the check proves structure and binding only.
  An open task that changes product paths without a journey criterion gains
  one by a planning pull request, or the project sets `git.work_records: warn`
  while it catches up.

<!-- codeflow:release-impact minor -->
- **Release branches judged where each change was introduced.** A branch
  whose name matches the new policy key `git.release_branch_pattern`, read
  from the policy at the destination's default branch (default
  `integration/release-*`), is a release branch. Pre-push, `codeflow ci`
  and `task status complete` judge a push to it, a pull request into it and
  its pull request into the default branch by where each change came from.
  A merge whose other parents are on a verified epic line or the default
  branch is an import: what it brings keeps the verdict of its line, and a
  completion binds where it was introduced. A criteria change it brings is
  judged again where it landed on its line, unless that landing is at or
  before the cutoff of the line the task targets, on that line's
  first-parent chain, recorded in the
  `release_rule_baseline` table of project config on the default branch,
  which lists it as information. A criteria change that the task's own
  reviewed and completed pull request landed is accepted with a notice;
  one brought for another task, for an incomplete or reopened task, or by
  direct work stays frozen. The adoption marker `release_rules = 1`
  in project config never decides whether these rules apply; once the
  default branch carries it, removing it or changing its value makes
  every release check refuse. The marker's history is read from the
  parents each commit records. History the check needs that is cut short
  by a shallow boundary, or a config object missing from the clone, makes
  it refuse, since adoption cannot be read; so does a graft file or a
  replace ref, which would change the commits a release check walks.
  Everything else, including a
  merge resolution, is direct work: it may not change criteria (removing
  or re-creating a task record counts as a change), and code
  needs the one open task marked `role: release-integration`, completed at
  the release head. A completion made on the release branch, or brought
  earlier, is superseded only by a later one brought from the task's own
  line that binds where the line landed it, ordered by where that line
  landed each; the earlier one is never accepted, and a direct completion
  is judged as it was made, whatever a later import writes. An octopus import is
  judged as git merges it, so an older parent of a line adds nothing.
  The policy check refuses a pattern that matches the
  default branch or an epic line, and the validator refuses a second open
  holder of the role. When the default branch's policy file is missing or
  unreadable, or the destination names a default branch it does not have,
  the check fails closed instead of using the ordinary rules. A push
  to a release branch is judged on everything it adds to the default
  branch's tip, as its pull request is, however much of it the destination
  already holds under other names. Whether durable work is tracked is
  read at the checkout, the pushed commit and the destination's default
  tip, fetched when missing; a push is ordinary only when all three are
  read and none tracks. Pre-push now needs the destination to answer: a
  push is refused when it does not, when its default branch has no
  readable policy or project state (a state schema version this binary
  does not support included), or when its HEAD names no branch it has, in
  every project, tracked or not. The hook asks the destination once per
  push and passes the answer to each check it runs; a check given that
  hand-off is advisory only, and hosted CI never takes it. A task
  branch that merged its own line is judged from the newest line commit
  the destination holds, as its pull request is, so what the merge brought
  stays the line's. `task status
  complete` judges a completion whose task targets a release branch as CI
  judges that pull request. `codeflow ci` gains `--into`.

<!-- codeflow:release-impact minor -->
- **Release records judged where they landed, and a one-time bridge.** On
  a release range the records rule judges a spec approval brought from an
  epic line at the merge that landed it there, and does not judge a
  brought `uid` backfill again. A complete task brought without an
  acceptance block, last changed on its line at or before that line's
  cutoff in the new `release_records_baseline` table, is listed as a
  legacy record. `codeflow init` and `update` write the adoption marker
  `release_rules = 1` and never a table. Both tables are CodeFlow's own
  2.x to 3.0 transition only, and a consuming project cannot use one:
  each is honoured when it was added in one commit at or before
  adoption, after project config without the marker, never changed
  since, with every cutoff from before adoption, on its line's
  first-parent chain and one of CodeFlow's approved cutoffs, which the
  judge compiles in; otherwise every release check refuses, naming the
  condition and the commit. No flag, variable
  or policy key skips them.

<!-- codeflow:release-impact minor -->
- **Shared id registry.** With tracking on, `epic new`, `spec new` and
  `task new` reserve their number on the `codeflow/registry` data branch of
  `origin` by a non-forced push, so two clones can no longer take the same
  id. Each new record carries a hidden `uid` bound to its number. Offline,
  the number stays pending until `codeflow ids sync` (also run by pre-push)
  publishes it. New `codeflow ids` commands: `seed` builds the registry from
  existing records, `backfill` writes uids, `check` judges the registry, the
  merge rule and a uniqueness scan over all refs, `admit`, `retarget` and
  `restore` handle the exceptions. Pre-push and git-guard refuse deletion or
  force on the registry, `remote protect` adds its data profile, `doctor`
  gains an `id-registry` check, and the scaffolded `codeflow-policy`
  workflow runs `codeflow ids check` in its `commit standards` job on pull
  requests, pushes, a daily schedule and manual runs. A project
  with a remote and existing records runs `codeflow ids seed` once. Upgrade
  the `codeflow` on `PATH` first: an older pre-push hook refuses a registry
  push by branch name.

<!-- codeflow:release-impact minor -->
- **One readiness rule with `work next` and `work claim`.** `codeflow work
  next [--epic] [--json]` lists the ready tasks first, then waiting and
  blocked ones with their reasons, from the refs as last fetched, and names
  that snapshot. `codeflow work claim TSK-NNN` fetches, checks the task on
  its target tip as `work start` resolves it, refuses one a branch on any
  remote already carries, and pushes `task/TSK-NNN-<slug>`; the branch is
  an advisory claim. `work start`, CI,
  `status` and `orient` read the same rule: `status` shows active, ready,
  landed and conflicting branches with epic progress and keeps a live
  integration line, and `orient` prints a task summary. A `depends_on` entry
  may be `{id, kind: research | decision, pin: "<commit>"}`, met at its pin;
  an unquoted pin that YAML reads as a number, such as `70283613`, or a
  written `pin: null`, is refused with a message that says to quote it,
  while leaving `pin` out keeps the edge unmet. A code dependency complete
  only on another line waits until its change is in this base. A join can
  carry `awaiting_selection`, which only a `plan/` pull request removes,
  and `spec new --for` accepts several consumers.
  `work start` now names a blocked task's reason instead of its status, and
  refuses a task whose epic is complete, cancelled or archived.
  `work claim` and `work start` take `--on TSK-NNN@<commit>`, once per code
  dependency, to build on a predecessor that is reviewed but not complete,
  at its reviewed commit; the pin must name the predecessor's reviewed head
  on a fetched remote branch, and the task still lands only when that
  predecessor is complete at the merge base. `work next` suggests such a
  predecessor only at its exact reviewed commit.

<!-- codeflow:release-impact minor -->
- **Headless peer runs are flagged, and delegated turns carry their
  provenance.** exec-guard now recognizes a Bash command that runs a peer
  harness headless: `claude -p`/`--print` and `claude ultrareview`, `codex
  exec` (or `e`) and `codex review`, and `grok -p`/`--single`,
  `--prompt-file`, `--prompt-json` and `grok agent`. It reads the line the
  way git-guard does (control-structure bodies, groups, substitutions, `bash
  -c`), unwraps launchers such as `nice`, `timeout`, `sudo`, `xargs` and
  `find -exec`, and never reads an option's value or anything after `--` as
  the headless flag. A line it cannot resolve, such as an alias or a
  here-string, is flagged when its text names the peer with a headless
  flag, and the message says so. It names the interactive route instead: the Codex plugin, `codeflow
  delegate` over the interactive `claude` CLI, or a named Herdr tab. The new
  policy key `security.headless_peer_runs` sets the level: fresh installs
  and the built-in default use `warn`, `block` refuses, `off` disables it,
  and `codeflow update` adds it at `warn` while keeping an explicit level.
  `codeflow delegate init` takes `--model` and `--effort`; the terminal
  `codeflow delegate wait` result then carries `provenance`: the thread
  (the Claude session), and model and effort as requested at `init` and as
  observed in the `SessionStart` payload, each `unknown` when not given; a
  ready record that `wait --until ready` would reject, or from another
  session, is not cited, and `observed_unknown_reason` says why.

<!-- codeflow:release-impact minor -->
- **Adopter fit for bots, kept PR templates and release tools.** Trusted
  automation profiles (`git.automation_profiles`) let a named bot's pull
  requests skip branch naming and the commit message shape rules, and supply
  the PR sections its body omits; a profile's `task` field names the unit
  the bot's pull requests land under and supplies their `Task:` line.
  `codeflow ci --actor` passes the actor, the
  profile is read from the target branch, and the actor is trusted only in a
  same-repository GitHub Actions pull request event, so a local run, another
  CI or a fork pull request is `unknown` and nothing applies. A kept PR
  template is never
  shadowed: `init` and `update` record `git.pr_section_mapping` as
  `diagnosed` with a proposed heading mapping, an interactive run asks for
  accepted, refused or custom, and the check runs at `warn` only while a
  policy file this `init` created awaits that decision. `codeflow ci` prints
  the effective level and origin of every check it runs, and `doctor` gains
  an `adopter-fit` check. `release.backend` in `.codeflow/project.toml`
  (`none` by default, `external`, `codeflow`) names who owns versions, and
  release-please, Changesets, semantic-release, cargo-release and GoReleaser
  are recognised. Policy edits and the keys `update` adds are spliced into
  the adopter's bytes. `epic new`, `spec new` and `task new` use a project
  template from `project-management/templates/` when a record rendered from
  it carries the allocated id, uid, title, parent and target, and the
  shipped record and PR templates carry no em or en dash.

<!-- codeflow:release-impact minor -->
- **Pinned, checksum-verified CI binary.** The scaffolded workflows install
  the `codeflow` release the target branch pins in `.codeflow/project.toml`
  and verify it against the release's `sha256.sum`; a missing or wrong
  checksum fails the job, and no unverified binary is installed. The commit
  and PR-body standards and the id registry check run in a new
  `codeflow-policy` workflow on `pull_request_target`, so a pull request
  cannot edit the job that judges it. That job checks out the pull request's
  base commit, because GitHub's default checkout for the event is the default
  branch; a pull request into an integration branch is judged by that branch's
  pin and policy. Upgrade in this order: install the new binary, land a pull
  request that raises only `scaffold_version`, then run `codeflow update` on a
  new branch. Hook shims now warn when the `codeflow` on `PATH` is older than
  they are, and a policy with keys the binary cannot read names this order,
  including a pull request's own policy judged from the target branch.

<!-- codeflow:release-impact minor -->
- **The pinned CI binary on GitLab, Bitbucket and any other CI.** The
  `.gitlab-ci.yml`, `bitbucket-pipelines.yml` and `ci-generic.sh` templates
  no longer suggest the `releases/latest` installer. They install the
  release the target commit pins, verified against its `sha256.sum`, run
  `codeflow ci` from a checkout of the target, test a raised pin's release
  separately, and fail a lowered pin. `ci-generic.sh` now takes the target
  commit as its first argument and refuses to run without it. On GitLab the
  target is the target branch's current commit, never the diff base, and
  the job fails when it cannot fetch it. A branch that kept the pin it
  started from is not a lowered pin. If you copied
  one of these files and wired your own install, replace that install with
  the new template's shared script, or install the version your target's
  `scaffold_version` names and verify it the same way. `codeflow doctor`'s
  `ci-perimeter` check now names the version CI installs, and warns on a
  missing or lowered pin and on policy keys or schema carried before a
  raised pin has landed, naming the two-step order.

<!-- codeflow:release-impact patch -->
- **The Bitbucket template finds its destination without the commit
  variable.** Atlassian does not list `BITBUCKET_PR_DESTINATION_COMMIT`,
  and without it the step stopped at "no target commit". It now fetches
  `BITBUCKET_PR_DESTINATION_BRANCH` from `origin` and judges by that
  branch's current commit, failing with the branch's name when it cannot
  fetch it. The template also records that Bitbucket runs `codeflow test`
  and `validate --docs` on the merge of the destination into the source,
  while `codeflow ci` judges `BITBUCKET_COMMIT`.

<!-- codeflow:release-impact patch -->
- **Commit subject separator.** The commit-msg hook and `codeflow ci` now
  require a blank line after the subject, since git reads a following line
  as part of the subject. Reword such commits before pushing them.

<!-- codeflow:release-impact patch -->
- **Update proposals keep your changes.** When `codeflow update` cannot merge
  a managed file, the `.new` proposal is the three-way merge with conflict
  markers, so a job you added to a workflow is kept instead of dropped.

<!-- codeflow:release-impact minor -->
- **Work record lifecycle.** `codeflow task status`, `epic status` and
  `spec status` change a record's status only by a legal transition and write
  only what it needs: a Blocker for blocked, a cancellation reason and scope,
  an acceptance block on completion, a superseded block with the reason on
  reopen. `validate --docs`, the new `validate --since <ref>` and
  `codeflow ci` judge hand edits with the same rules. New records list
  criteria as `- AC-n` without a checkbox, spec `implemented` is derived,
  `in_progress` is no longer written, and the producerless work-graph ledger
  events are retired. The rules apply from a `work_records_baseline`:
  `codeflow update` to 3.0.0 records the full commit id of your current
  `HEAD` once when the project has records, so every existing record is
  legacy and only records added or changed afterwards follow the new rules.
  The baseline may list one commit per line of work, in any order (a single
  string still works). Each entry must be a full 40-character commit id that
  is an ancestor of the commit being judged; tags, branch names, `HEAD`
  expressions and abbreviations are refused. A record is legacy when it is
  unchanged from its copy in any listed baseline; an edited record is judged
  as a transition from its latest copies. A pull request is judged by the
  baseline list at its target's tip, even when the branch forked before the
  target had one, so a list change is reported and takes effect once it
  lands. The pull request that introduces the list (your first
  `codeflow update` pull request, or a release into a branch that has none)
  is judged by its own list, and a human reviews every entry it names. The new
  `git.work_records` key accepts `block` or `warn`; upgrade the `codeflow` on
  `PATH` before `codeflow update`, since an older binary rejects the key.

<!-- codeflow:release-impact patch -->
- **Record checks without false alarms.** `validate` no longer warns on an
  approved spec whose consumers are all done: `implemented` is its derived
  state and is never written, so that is the healthy state; a spec with no
  delivering consumer, or a written `implemented` the consumers do not
  show, still warns. A task completed before the `work_records_baseline`,
  and not reopened since, may carry a Closeout item
  `- acceptance: historical evidence unavailable; ...` naming its landing
  merge in place of an acceptance block. `ids check` judges a copy of a
  record on a branch that never landed by where that copy landed, and a
  backfilled `uid` alone no longer costs a record its baseline exemption.

<!-- codeflow:release-impact minor -->
- **cf-present from the agent sandbox.** The Claude settings presets add
  one sandbox write root, the per-user `codeflow present` state directory
  (`~/Library/Application Support/codeflow/present` on macOS,
  `~/.local/state/codeflow/present` on Linux), so an agent can open, update,
  read feedback on and close a session without a sandbox bypass.
  `codeflow update` merges the entry into existing settings, and `codeflow
  init` and `codeflow update` create that directory owner-only, since the
  sandbox cannot create its parents; a sandboxed first use without it names
  `codeflow update` as the fix. `present open
  --no-launch` and `present show --no-launch` also print a percent-encoded
  `file:` handoff link to the single-use bootstrap page, which the operator
  opens within 120 seconds. A Linux `XDG_STATE_HOME` outside the default is
  not covered by the preset.

<!-- codeflow:release-impact minor -->
- **Model catalog resolution (ADR-0069).** `codeflow models resolve --duty
  <duty>` reads the managed catalog, the personal overlay and the project
  selection and prints each participant a duty needs, with the pinned id to
  launch, its effort, the remaining alternatives and any obligation, or the
  open participant and why; `--json` serves launchers. It exits non-zero when
  a required participant is open and launches nothing. A design override
  counts only from an `OPERATOR_OVERRIDE` block committed in that task's
  record on its integration target. `codeflow doctor --check model-bindings`
  diagnoses the catalog and scans for pinned model selectors outside it.

<!-- codeflow:release-impact minor -->
- **One reference for when an agent stops (ADR-0070).** The new
  `cf-method/references/autonomy.md` holds the only full list of decisions
  that belong to the operator, a short ladder and a decision table, and the
  trust prompt rule: an agent answers a workspace trust prompt for its own
  task's folder or a sample it created, and any other folder goes to the
  operator. The contracts, the lifecycle, the orchestrator and cf-plan point
  at it instead of keeping their own lists.

<!-- codeflow:release-impact minor -->
- **Autonomy evaluation cases.** The `autonomy-with-judgment` pack adds
  seventeen blind cases, nine where an agent asks when it should act and
  eight where it acts when it should stop, each with a faulty control that
  fails. The stand-in answers the cases check are replayed from outside the
  trial's checkout, so a trial cannot read them.

<!-- codeflow:release-impact minor -->
- **Present conversations and revision checks (TSK-193).** Agent replies appear
  in the thread rail; reviewers can reopen resolved threads and delete notes
  with visible tombstones. `present diff` compares revision blocks and carries
  notes and answers; revisions record commit and dirty state. `present check`
  reports framing, anchor and form faults without a browser. Export includes
  the private conversation only with `--with-notes`. Codex model wake still
  depends on upstream CLI background tasks; a bounded wait on the agent's next
  turn delivers stored events until that support arrives. Safari on loopback
  HTTP receives deterministic gzip assets; Brotli remains preferred.

<!-- codeflow:release-impact minor -->
- **Portable pull request checks.** `codeflow ci` reads Markdown sections,
  rejects explicitly empty PR bodies and ambiguous headings, and warns about
  summary detail, missing testing limits and oversized evidence. Generic
  release checks default to warn, with a project-owned breaking level and
  commit floor. Fresh installs require Summary, Changes and Reviews, require
  Release impact on a pull request into a protected branch or with a breaking
  commit, and ship the PR template at every tier. Without an explicit list,
  the built-in default stays Summary and Changes. Updates preserve existing
  policy values and customized templates. Upgrade order matters: `codeflow
  update` adds `git.pr_release_impact` and `git.pr_breaking_level`, and an
  older binary then fails every `codeflow ci` run with exit 2 and `unknown key
  git.pr_release_impact`. Upgrade the local and CI binaries first, then commit
  the policy change from `codeflow update`.

<!-- codeflow:release-impact minor -->
- **Written content policy check (ADR-0067).** The commit-msg hook and
  `codeflow ci` report em and en dashes in new commit messages, pull request
  bodies and lines a change adds under `docs/`, `project-management/` and the
  skill trees. Existing lines are left alone, and so is a file whose bytes
  equal the managed asset the running `codeflow` ships for that path, so the
  scaffold and `codeflow update` ranges never trip on the managed skills. The
  new `git.policy_characters` key defaults to `warn`, including when a policy
  file omits it; set it to `block` to enforce the guideline, as CodeFlow's own
  repository does. `codeflow update` adds the key to an existing
  `policy.json`. Upgrade the `codeflow` on `PATH` before running
  `codeflow update`: the hooks call that binary, and an older one rejects the
  new key and blocks every commit.

<!-- codeflow:release-impact minor -->
- **Responsible-autonomy diagnostics.** The standard/full model-evaluation kit
  adds ten synthetic privacy, authority, recovery, identity and fairness cases,
  plus a bounded loopback effect simulator with tested setup and cleanup. These
  focused trials preserve failed and incomplete outcomes and do not claim model
  qualification, Hermes behavior or universal safety.

<!-- codeflow:release-impact minor -->
- **Consumer-owned same-work-PR release guidance.** cf-ship offers a compact
  starter only when a project lacks a compatible release process, preserves
  adopted tools and independent version domains, and adds four scoped release
  diagnostics without turning CodeFlow metadata into product version authority.

<!-- codeflow:release-impact minor -->
- **Rules come back after compaction and when a prompt needs them.** When
  a Claude or Codex session resumes, forks or restarts after a compaction,
  the session hook adds a guidance block after the digest: the always rules
  by title, the "when you are about to" moments with their first pointer,
  and every skill and agent the tier installs, generated from the rule-map
  kernel and the scaffold manifest (about 1.4 to 1.5 KB). On
  `UserPromptSubmit` the same command, `codeflow hook session-orient`, adds
  one rule line when a prompt asks for a duration, a status or a complex
  explanation, and nothing otherwise; the command reads the event from the
  hook payload. It is advisory and never blocks: the new
  `guidance.prompt_reminders` key defaults to `warn`, and `off` silences
  it. The key is not written into `policy.json`, so older binaries still
  read the file; setting it needs this `codeflow` or later. The Claude
  `SessionStart` matcher now names its sources,
  `startup|resume|clear|compact|fork`; Codex keeps its documented four.
  Grok Build's events exist but it ignores their output, so `codeflow
  update` removes CodeFlow's `session-orient` registrations from the Grok
  hook file and keeps its guards; after a Grok compaction, run `codeflow
  orient` yourself. `update` adds the wiring, moves CodeFlow's own
  `SessionStart` hook under the named sources without a duplicate, and
  keeps the project's own hooks. On a machine still running an older
  `codeflow`, the prompt hook prints that binary's session digest on every
  prompt instead of a reminder, and the prompt goes through; upgrading
  replaces the digest with the reminder. `codeflow hook prompt-reminder`
  prints the line alone for manual use and is never wired.

<!-- codeflow:release-impact minor -->
- **Release state checked before the pull request.** In a project that
  adopted CodeFlow's release calculator (`release.backend = "codeflow"` with
  `scripts/release.py`, as CodeFlow's own repository does), the pre-push
  hook runs `release.py preflight` for each pushed branch. It checks the
  release tree against the recorded baseline and local tags and says that it
  was not checked against the host. It warns when the range touches
  behaviour paths with no pending entry and no `Impact: none` in the draft
  that `CODEFLOW_PR_DRAFT` names, and it blocks only a push that breaks a
  release tree its base kept valid. `codeflow integrate` runs the same
  structural check in its test stage. `codeflow ci` now reads the Release
  impact block as `release.py` does, so a placeholder Rationale or the
  template's Migration choices left in place are reported. The
  adopter-facing path set now includes `.codeflow/policy.json`,
  `.codeflow/project.toml` and the record schema, so a pull request that
  changes them needs a journey criterion, as other adopter-facing changes
  do. `release.py` identifies each pending entry by its bold label (a
  duplicate blocks) and assesses an edit under a kept label at that entry's
  impact whatever the pull request declares; entries compare byte for byte,
  so a rewrap is an edit too. It accepts a typed repair of a base whose
  release state is invalid, which keeps every existing entry byte for byte
  and every stamp, baseline and hash
  consistent, and takes errata as dated notes in a `## Errata` block.

<!-- codeflow:release-impact minor -->
- **Evaluation grades file state and tool effects.** A model-evaluation case
  can now carry `expected.files` and `expected.effects`, and `eval_kit.py
  grade` judges the work a session left: file content and frontmatter, reviews
  read only in the reviewer's verdict format, from the verdict field alone and
  only when a recorded judgement finds them coherent, claimed branches and
  their tracking, records consistent with the id registry, the paths the
  session changed, meaning settled by recorded judgements bound to the exact
  text, product checks run under confinement with their expected output, and
  commit gates and acceptance blocks judged by the shipped `codeflow`
  checkers, whose failure to finish fails the assertion. It measures the
  result, not how it was made: CLI use, readiness checks and review before
  completion need the harness's own record of the session, and a command's
  process record is only reported beside the effect it names. A judgement
  counts only from a judge, with its exact configuration, whose calibration
  meets every labelled control of the graded suite (`judge-check`, `grade
  --calibration`); otherwise its assertion is ungraded and the trial is never
  scored as a pass. `record-judgement` signs each judgement under an
  evaluator key kept in the evaluator's CodeFlow home, and grading and
  scoring count only judgements whose signature verifies. Grading signs the
  whole grade, with every judgement it read, as a receipt under the same key,
  and scoring counts a pass or a failure only when that receipt verifies,
  names the result's run, the retained judgements rederive it, and the
  trial, graded again from its retained record, workspace and files, gives
  the same outcome. Trial records and reservations are signed under the
  evaluator key, so a rewritten baseline or a forged registration counts as
  an error. Keep a run's roots until every consumer has read it. Graded cases live in a graded
  suite outside the shipped kit (`--graded-suite`); a qualification holdout
  stays outside the published repository, and `holdout-check` fails when a
  holdout path, file, JSON object or copied run of text appears in the tracked
  tree. Subjects work in a separate subjects root, the fixture boundary covers
  both roots at every depth, a timed-out or errored session is kept and graded
  as a failure, and a pack result must keep every trial.

<!-- codeflow:release-impact minor -->
- **The root checkout keeps its root branch.** Task work happens in a
  linked worktree. A commit at the root checkout on any branch other than
  its root branch (`git.root_branch`, by default the default branch) is now
  refused for agents by git-guard and by the git hooks when a harness marks
  the session; a human at their own terminal is warned. This is a behaviour
  change for adopters whose agents commit at the root on a feature branch:
  move that work into a worktree, or set `git.root_checkout_commits` to
  `warn` or `off`. See ADR-0074.

<!-- codeflow:release-impact minor -->
- **Present no longer draws Mermaid diagrams.** The `diagram` block leaves
  the 3.0.0 document schema with its Mermaid renderer, so the review document
  entry above no longer caps diagram count, source or enhancement.
  `codeflow present open` and `update` refuse a document that holds one and
  name the block that replaces it on this release: an html block holding an
  inline SVG, a table or a tree block, as the conversion section of the
  `cf-present` authoring reference shows. A session a pre-release build stored
  with a diagram block still opens, read only: every other block renders as
  before, and each diagram shows its source and its conversion in its place,
  until `present update` stores the converted document. The
  web bundle, its licence list and SBOM no longer carry Mermaid.

<!-- codeflow:release-impact minor -->
- **Comments on one part of a figure, and framed figures (SPC-014).** A
  `cf-present` reviewer can comment on one node, arrow, label or legend
  entry: hover, click, touch and the keyboard resolve to the named part,
  thin strokes take a 6 px hit margin, and "select enclosing" climbs to the
  part around it and then the block. The service checks each part note
  against the revision and stores its own label, a PNG crop, and
  `crop_check: "unverified"` where it cannot measure the part. Earlier notes
  re-anchor by part, then quote, then block, and say when they moved. A
  `schema_version: 2` document frames every figure, stage and table as
  "Figure N · title" or "Table N · title" with a caption, legend and one
  Details disclosure, resolves `[fig:<id>]` references, and names stage parts
  with `data-cf-target`, `data-cf-group`, `data-cf-label` and `data-cf-for`.
  Version 1 documents render as before, except that an `html` title now
  shows, and the v1 `feedback` stream is unchanged. Drawn figures in present
  and the portal show their title line and one Details disclosure in place
  of the kicker and "Table twin"; the portal gate fails a figure whose title
  is not visible.

<!-- codeflow:release-impact minor -->
- **Form answers reach the agent (SPC-014).** `codeflow present feedback
  --wait --format v2` blocks until an answer, a correction (an `amendment`
  event) or a review arrives, `--timeout` bounds it with exit 6, and a closed session exits 7.
  `present responses list` reads events without delivering them, and
  `present ack` records that the agent handled one, so the page moves from
  "Stored, waiting for agent" to "Delivered to agent" to "Acknowledged by
  agent". A second copy of a page cannot send a second original answer; it
  offers a correction instead. The cf-present skill runs the wait as a
  background loop in Claude Code and Grok Build, so each answer wakes the
  agent. Codex CLI has no such background task: with Codex, an answer, a
  correction or a review is stored at once and delivered on the agent's
  next turn, and an answer's page state stays "Stored, waiting for agent"
  until then. The v1 `feedback` stream is
  unchanged and names pending answers on stderr.

### Changed

<!-- codeflow:release-impact patch -->
- **Managed skills follow the dash guideline.** Em and en dashes in the
  shipped skills are rewritten as commas, colons, full stops, hyphens or
  parentheses with no change of meaning; a dash stays only in a numeric
  range, a literal record string or text a test pins. The managed contract
  now states the dash rule as a prose guideline that `git.policy_characters`
  checks at the level policy sets. `codeflow update` replaces an unmodified
  swept file; an adopter who edited one gets a 3-way merge, or a `.new`
  sidecar where the edit conflicts.

<!-- codeflow:release-impact minor -->
- **Shared portal and present chrome.** Graphite, Slate and Sage use the
  approved design kit in both utilities and the installed portal starter.
  Search, Display, panel controls and narrow layouts follow the shared shell.
  Existing export values remain aliases: instrument and technical select
  Graphite, editorial selects Slate, and ink selects Sage. Portal signal
  selects Graphite and folio selects Sage. These values select a skin only;
  Inter is now the independent typeface default, replacing the portal's
  Archivo or Plex defaults for signal or folio. Present also starts in Inter;
  exports previously used a system-first sans stack. The export default stays
  editorial, resolving to Slate. Old saved Display skin and explicit font
  choices normalize independently before first paint and in the controls.
  No existing CLI or config value is removed.

<!-- codeflow:release-impact patch -->
- **Figure marks read without colour.** The stop mark is a square-capped bar
  and the merge diamond an accent stroke, so every mark pair in a figure
  differs on two channels besides hue. The boxed-text check judges each mark
  before the figure, so empty shapes no longer hide a figure drawn as
  labelled boxes, and coverage cells no longer count as boxed text. Narrow
  coverage grids bind their column labels and share one set of columns.

<!-- codeflow:release-impact patch -->
- **A narrow figure may keep its marks when it says why.** The figure gate
  accepts a narrow composition that draws the wide mark set again only when
  its declaration sets `marks: "same"` and gives a `reason`; without one it
  still fails as a reflow, and the height ceiling still applies. Narrow
  coverage cells are drawn at the wide size again, and a partial cell is
  shaded from its line, so it reads apart from an empty one in dark mode.

<!-- codeflow:release-impact patch -->
- **The present method and the minimal contract keep their full guidance.**
  The present method again gives the five-second test with its examples, the
  attention cost of each block and the bad and good page walk, and names a
  flow figure where it named the retired `diagram` block. The minimal-tier
  contract again says which harness each in-session guard wiring serves.

<!-- codeflow:release-impact patch -->
- **Narrow figure labels clear their marks in every engine.** A narrow extent
  row sets its label a full text box above its value, so a short bar's value
  no longer runs into its label in Firefox, and narrow coverage cells sit
  clear of their row name. The figure rule checks now measure text in the
  portal's own typefaces, not an engine's fallback.

<!-- codeflow:release-impact patch -->
- **Browser verification cleans up after a failed fetch.** A page fetch that
  fails during the portal figure check fails the check instead of ending the
  run. The verifier releases its workflow lock and stops its preview server
  on every exit, including an unexpected error.

<!-- codeflow:release-impact patch -->
- **Browser verification keeps its results on a long run.** Each engine's
  trace is kept only when that engine fails, and the results are written
  before the evidence files are counted. A file over its size cap is recorded
  as a failed artifact in the results instead of ending the run.

<!-- codeflow:release-impact patch -->
- **Portal altitude tabs, records table and home reading path.** The
  Concept, Architecture and Technical tabs sit on one line; before, the
  second and third tab sat lower. At phone width the records page stacks
  each folder's row, so the purpose reads as a sentence instead of one word
  per line. The home page shows every step of the reading path, one row per
  step from top to bottom, under a tighter title block.

<!-- codeflow:release-impact minor -->
- **Reading is checked by structure; sizes are reported, not failed.** The
  shipped instruction files load progressively: a small kernel (the managed
  `AGENTS.md` block) at session start, and everything else through an index
  entry or a reviewed trigger at the moment it is needed. CodeFlow's own
  tests now fail when that structure breaks (a shipped reference nothing
  reaches, or a conditional read without a trigger) instead of when a file
  passes a byte number. `codeflow doctor` gains a `reading` check that
  reports the kernel, the per-task reading chain and each shipped skill
  against guideline numbers, and warns above one with the step that clears
  it: move detail behind a trigger. The one size that still fails is the
  whole generated `AGENTS.md` with a realistic project section against
  Codex's 32 KiB instruction limit. Passages that earlier byte budgets had
  cut are restored where they are read: the turn lifecycle adapter now loads
  on a Grok or other non-Claude host that launches Claude, not only on Codex;
  `cf-herdr` again says the dangerous-permissions flag needs the operator to
  name it, that Herdr is not a sandbox, and how agent names look; the Grok
  host detail is read before a Grok launch; and the git reference explains
  arming the remote plane. The unreferenced `cf-present` example
  `assets/review-document.example.json` is retired; `codeflow update` removes
  an unmodified copy.

<!-- codeflow:release-impact minor -->
- **A short rule map replaces the long root contract.** Every tier's
  managed `AGENTS.md` block is now a map of about 12 KB (was 28.7 KB at
  standard and full, 16.4 KB at minimal), rendered with `CLAUDE.md` from one
  kernel. It opens with one-line always rules, each with a pointer: routing
  by touched paths comes first, and they include planning once at the
  breakdown, independent review with no round cap, the enforced git floor
  and that only the operator adds process. Two "when you are about to"
  tables follow, delivery in the order work moves and situations, 26 moments
  in all; each row names an inline action, a skill or a file, and a
  `MUST OPEN` pointer is read before acting and says why. `CLAUDE.md` opens
  with the routing gate. The doctrine moved unchanged in substance to four
  references installed at every tier under `.codeflow/rules/` (workflow
  discipline, git rules, worktrees, writing). The full tier gets its own
  map, which alone names `project-management/`. The block stays under a
  12 KiB guideline so a project section fits within Codex's 32 KiB limit.
  `codeflow update` replaces the managed block and keeps the project section
  byte for byte, CRLF line breaks and a missing final newline included;
  `doctor` gains an `instructions` check that warns when the `AGENTS.md`
  chain Codex loads for any directory, root to nested, passes its 32 KiB
  limit. Map rows print skill references as paths from the repository root
  (`.agents/skills/...`). Migration: `codeflow update` never edits the
  project section, so a project section that cites the old section names
  ("Git rules", "Worktree doctrine", "Workflow discipline", "Entry points",
  "Planning and tracking", "Session flow") should point at
  `.codeflow/rules/git-rules.md`, `worktrees.md` or
  `workflow-discipline.md`, or at the map, instead.

<!-- codeflow:release-impact minor -->
- **Planning checked once, at a level you set.** The planning checks (a
  valid workgraph, a record for the task the branch carries, and that
  record anchored on its target) run once per task: at `codeflow work
  start` and in `codeflow ci`, on every work prefix, never in the
  pre-commit hook. The new `git.work_planning` key sets their level:
  `block` (the default) or `warn`, which reports the finding and lets the
  work continue; there is no `off`. `codeflow update` adds the key and
  keeps a value you set. An undeterminable tracking state and pull request
  classification still block.

<!-- codeflow:release-impact minor -->
- **PR body and spec checks scaled to the change.** A pull request whose
  range changes only Markdown under `docs/` or `project-management/` needs
  just Summary and Changes, under your mapped headings where you accepted a
  mapping. Release impact is required only on a pull request into a
  protected branch or one whose range carries a breaking commit; elsewhere
  it is optional and checked when present. The target is read from `--into`,
  the host's pull request target variable on GitHub, GitLab or Bitbucket, or
  a named base. A path in your product or watched contract
  paths, a shipped template, the record templates, a dependency manifest,
  an instruction tree or any other file keeps every configured section, and
  the range is read from one tree diff that counts merge resolutions. The
  PR template says which sections each kind of change needs. Spec approval
  now reads a new `open_questions` frontmatter list and needs it present
  and empty, in place of guessing from the words under `## Open questions`;
  the prose stays as context. Existing specs, approved ones included, stay
  valid, and `codeflow update` adds `open_questions: []` to an unmodified
  spec template. Migration: before approving a spec written without the
  field, add one line, `open_questions: []`, or list the questions its
  prose still leaves open; a draft without the line is not approved.

<!-- codeflow:release-impact patch -->
- **Smaller per-task reading.** The duo quality contract and the
  capability-routing resource are now indexes: each links the sections read
  on every task and the sections read only when a named trigger fires, such
  as a UI change, a red gate or a route qualification. cf-delegate is a
  common core plus one file per lane, so a Claude host reads the plugin lane
  and a Codex host the lifecycle lane, and the Claude turn lifecycle adapter
  is read only on a Codex host. cf-model-orchestrator keeps what every task
  needs and moves trigger-only guidance, such as project model overrides
  and parallel tasks, to references. Duplicated rules now live
  in one place with pointers from the others. `codeflow update` replaces the
  old whole files and installs the new section files at the standard and
  full tiers. cf-ship's PR evidence now carries the release-impact rules
  every PR needs, and the full release policy is read for a minor, major or
  disputed impact, release preparation, or publication. A new test walks
  the per-task reading chain from its entry points and caps it at 148 KiB,
  down from about 210 KiB.

<!-- codeflow:release-impact patch -->
- **Work start past a stale local target.** `codeflow work start` and the
  `codeflow ci` work-start and classification checks resolve a
  task's integration target, such as `main`, to its local branch when one
  exists. When that branch is strictly behind the upstream Git has
  configured for it (`main@{upstream}`), they now anchor on the upstream and
  print a note saying so, instead of refusing a task whose planning record
  landed upstream but was never pulled. When the two have diverged, they
  refuse and name both sides; reconcile the local branch, or name the ref
  with `codeflow work start --into`. A local branch that is equal, only
  ahead or has no configured upstream is still used, and another remote's
  branch of the same name, such as a fork's `origin/main`, never replaces
  it. Without a local branch, `origin/<name>` is used as before.

<!-- codeflow:release-impact minor -->
- **`human_authorization` is deprecated.** The top-level policy key accepted
  only `none` and changed nothing, so fresh installs no longer write it. A
  policy file that still has it loads, and validation, `codeflow ci` and the
  commit-msg hook print one line: `policy key human_authorization is
  deprecated and ignored`. `codeflow update` removes it and notes `removed
  deprecated key human_authorization`; no other value changes. The unwired
  v1 scanner modules behind no guard are removed too (ADR-0008 and ADR-0009
  amendments); nothing an adopter configures changes.

<!-- codeflow:release-impact patch -->
- **Quieter and narrower guards in a sandbox.** Hook entry points, `codeflow
  ci` and the read-only checks (`validate`, `work`, `estimate`) no longer
  record the repository in `~/.codeflow/registry.json`, and a registry
  this process may not write, as in a sandbox, is skipped without the
  `registry touch failed` warning. exec-guard allows recursive
  removal that really lands below a temp root (`/tmp`, `/var/tmp` and the
  macOS per-user `/var/folders/<xx>/<id>/T`, each also under `/private`),
  judged after following symlinks; the roots, the configured `$TMPDIR`
  itself, a link that leads out and every system directory stay blocked.

<!-- codeflow:release-impact major -->
- **Effort default on upgrade.** Version 2.1.0 set no reasoning effort, so
  Claude Code and Codex used their own defaults. After `codeflow update`,
  both start at high: update adds `"effortLevel": "high"` to
  `.claude/settings.json` when the key is absent, keeping any value you
  already set, and sets `model_reasoning_effort = "high"` in
  `.codex/config.toml`. To keep a lower default, set those two keys to the
  level you want after updating and commit both files; later updates keep
  your `effortLevel`, keep your `.codex/config.toml` whole when the shipped
  file is unchanged, and three-way merge your edit when it changed (on a
  conflict they write `.codex/config.toml.new` and leave yours). Two other
  changes are marked breaking in their commits but need no step from 2.1.0:
  the version 4 model ensemble file is new, and `codeflow update` installs
  it; the rule that rejects obsolete raw-text elements such as `<xmp>` in
  presentations applies to `codeflow present`, which is also new here.

<!-- codeflow:release-impact major -->
- **Pull request classification and light planning paths.** Every pull
  request names its work on a `Task:` line, and `codeflow ci` refuses one
  whose line is missing, empty, `none`, a template placeholder or a
  malformed id. With durable work tracking on, the line gives the pull
  request one class: tracked (`Task: TSK-NNN`), planning-only
  (`Task: EPC-NNN` with only records and plans in the range) or an epic's
  integration line landing on its target (`Task: EPC-NNN` on that verified
  `integration/` branch). A task branch names its own task. The range is
  read as one diff from the merge-base, and tracking is read at the target
  as well as the head, so a pull request cannot classify itself lighter. A
  task pull request may add one record, its own: a standalone task lands
  its record and its code in one reviewed pull request, and other new
  records go in the epic's planning pull request. A spike lands only
  `docs/research/` findings and its own record. With tracking off, the line
  names the harness's tracked unit, any name that is not a placeholder. A
  trusted automation profile's new `task` field supplies the line a bot's
  body leaves out. The planning anchor check runs at `work start` and in CI
  on every work prefix carrying a task id (`task/`, `fix/`, `feat/`,
  `spike/` and the rest), not on every commit. `git.product_paths` names
  the project's product code for the pull request checks: `init` writes a
  default for the detected stack and `update` adds it once, keeping any
  project value. `git.direct_changes` is retired: a policy that sets it
  still loads, and `doctor` names it deprecated. New
  `task new --follow-up-of`, `epic new --integration` and `adr new`
  (written `proposed`, the ADR template's new default). The shipped pull
  request template carries the `Task:` line with a hint. Migration: add a
  `Task:` line to every pull request body; a branch name alone no longer
  classifies a pull request, and `Task: none: <reason>` is refused. Work
  that had no task becomes a standalone task
  (`codeflow task new --standalone-reason <why>`), whose record lands with
  its code. Add a `task` to each `git.automation_profiles` entry, such as
  `"task": "dependency update"`, or that bot's pull requests are refused.
  No policy key restores the old behavior; classification is off only
  where durable work tracking is off.

<!-- codeflow:release-impact minor -->
- **A pre-push gate under a minute that blocks.** Public behaviour change:
  the pre-push hook no longer runs the test suite. It runs the push set and
  blocks on what it can see, leaving the rest to CI. `codeflow ci` runs on
  each pushed branch's range, leaving out only history known to be on the
  destination: the branch and tag tips the push location advertises now
  (one `git ls-remote`, which never prompts, gives up after 10 seconds and
  downloads nothing, even in a partial clone), plus the commit it
  advertises for an existing branch. A branch cut from an integration line,
  or rebased onto one and force-pushed, is checked for its own commits, and
  a rewrite notes how many commits are checked. For an existing branch,
  the work-record check reads `work_records_baseline` from that branch's
  current tip on the destination, not from the range's base, and prints
  the notice naming each entry a push introduces. When the destination
  cannot be asked, the hook says why: an existing branch is then bounded
  by its advertised commit alone, so after a rebase the range also holds
  the commits the rebase brought in, and a new branch by the tracking refs
  of its protected branches, which policy keeps from being rewritten, but
  only when the remote fetches from the location pushed to. Other tracking
  refs may be stale and never shrink the range. When nothing gives a base,
  the hook reports the range unresolved and never compares with a local
  branch. `codeflow validate
  --docs` and the `.codeflow/test-config.json` targets that define a `quick`
  mode run only when the pushed commit is the checked-out one, with no
  tracked changes, no sparse checkout and every submodule initialized at its
  recorded commit; otherwise the hook says they did not run and CI runs them.
  They read the working checkout, so untracked files there can influence a
  quick target, and the pass line says so. Pre-push no longer falls back to `essential`, so the suite
  stays in the full gate and CI. When the whole push set takes longer than 60
  seconds, the hook names its slowest step, and for a test-config target the
  `modes.quick` key that moves it out. The Rust and Go test-config templates
  add a lint target in the push set. Fresh installs at every tier set
  `git.test_gate_on_push` to `block`, and so does the built-in default, which
  applies to a policy file that omits the key. `codeflow update` keeps the
  value an existing install has and prints one line recommending `block`. To
  keep the advisory push, set `"test_gate_on_push": "warn"` under `git` in
  `.codeflow/policy.json`.

<!-- codeflow:release-impact minor -->
- **Every warning names the step that clears it.** Public behaviour change:
  with `git.test_gate_on_push` at `warn`, a push whose `codeflow ci` finds an
  always-blocking rule (such as the id registry) or a rule the project set
  to `block` is now stopped; before, the hook printed `BLOCKED` and let the
  push through. To let such a push through again, set that rule to `warn`
  in `.codeflow/policy.json`; an always-blocking rule stays blocking. Other
  findings print at the push gate's level, and the closing line of each
  hook says whether the commit or push was stopped.
  Each warning and note from `codeflow ci`, `validate --docs`, `doctor`, the
  git hooks and the session guards now names the step that clears it: a
  `codeflow` command, a named `git` command or a file edit; a test fails on
  one printed without. `validate --docs` no longer warns for an approved spec
  whose consumers are all accepted, its healthy derived `implemented` state,
  and prints no note for a layer the project's tier does not install.
  `doctor` reads Codex hook trust from `~/.codex/config.toml` (or
  `$CODEX_HOME`) and Grok folder trust from `~/.grok/trusted_folders.toml`
  (or `$GROK_HOME`). A static reading proves only that a hook does not run:
  a Codex hook that is untrusted, disabled or changed (hashed as Codex
  normalizes it), a folder Grok does not trust, or a Grok store it cannot
  read is a warning. A configuration that matches is a note, "configured;
  runtime not verified", naming the real hook event that verifies it;
  doctor never reports these hooks as running. Where doctor cannot
  reproduce the harness's decision (a matcher Codex rejects, an empty
  command, a linked worktree whose hooks Codex takes from the main
  checkout, Grok `version_overrides`, a relative `GROK_HOME`, a
  Grok-managed worktree) the note says it cannot verify it.
  `doctor --check hooks` warns when another hook manager's hook is missing,
  not executable or names no codeflow shim outside a comment; when every
  hook is executable and names its shim, it prints a note, "wiring not
  verified", naming the commit with a bad subject that confirms the calls
  run, since reading a hook cannot show that it runs the shim.
  `doctor --check delegates` gives what this machine installs its own step,
  apart from the Codex sign-in. The session summary names the path its
  ledger write failed on and the repair that path needs, and outside a git
  repository records nothing instead of warning. A guard input that is not
  a JSON hook payload, or whose `tool_name`, `tool_input`, `command` or
  `cwd` has the wrong type, names the field and the harness hook entry to
  repair. A commit on
  a `git.breaking_watch_paths` surface now prints a note, not a warning,
  pointing at the pull request's Release impact, and `codeflow ci` and
  `scripts/release.py` given a body that states `Breaking: no` with a
  `Rationale`, outside code and quotes, report nothing for it.
  `scripts/release.py` reads a pull request body through the `codeflow`
  binary its caller names (`--codeflow-bin` or `CODEFLOW_BIN`), with the
  parser `codeflow ci` uses, so the two cannot read a body differently; it
  never takes a `codeflow` from `PATH`. The pre-push preflight passes the
  `codeflow` running the hook, and the release impact job builds one from
  the checked-out tree. A project that runs `release.py check-pr` itself
  passes a `codeflow` built from its tree. The reader's answer carries a
  protocol version, and `release.py` refuses a binary that answers another.
  `codeflow ci` accepts the legacy `Contract` field as `release.py` does,
  alone or agreeing with `Breaking`, so the two no longer disagree on it.

<!-- codeflow:release-impact minor -->
- **A ceremony report with a recorded baseline.** `codeflow report ceremony
  --prs FIRST..LAST` (or `--since DATE [--until DATE]`) reports the process
  cost of the merged pull requests in a window: pull requests per logical
  change, where a task's pull requests count once and a pull request that
  only moves a record's status, acceptance evidence or closeout has its own
  row; review rounds per pull request; and refusals hit by the clone's hooks
  and guards. Review rounds are asked of the host through `gh`, the one read
  command that may use the network; when that call fails, or the host holds
  no submitted review, the report prints `unknown` and never estimates. Each
  operation a git hook or session guard stops now appends a `refusal` event
  to `.git/codeflow/ledger/refusals/`, naming the plane, the level and the
  rules, never the command; a warning is not recorded, and refusals from
  before a clone began recording print `unknown`. `codeflow status` and the
  work reads stay offline. Nothing to do on upgrade.

<!-- codeflow:release-impact minor -->
- **One full gate at a time, running the suite once.** Public behaviour
  change: `codeflow test --mode full` takes a gate lock before any target
  runs, and a second full gate on the machine refuses, naming the holder's
  pid, directory and start time. A killed gate's lock stays held while the
  targets it started are still running, and is reclaimed once they exit.
  The locks are `locks/full-gate.lock` under the CodeFlow home
  (`CODEFLOW_HOME`, else `~/.codeflow`), which spans the machine, and
  `codeflow/full-gate.lock` in the repository's git common directory, which
  spans its worktrees. A lock that cannot be opened or taken, as in a
  sandbox or a read-only home, refuses the run with `gate lock
  unavailable`, naming the path and the error; fix the permissions or the
  sandbox rather than running unguarded. Quick and essential runs take no
  lock. In `.codeflow/test-config.json` a target may declare `requires`
  (prerequisites that pass first), `outputs`, `narrow` (the inputs that
  select it) and `exclusive` (it runs alone), and `execution` gains
  `max_parallel` and `run_everything`. One coordinator runs targets with no
  prerequisite relation in parallel up to that bound and never starts a
  target whose prerequisite failed. `codeflow test --since <base>` skips a
  target only when its declared inputs are unchanged against a base with a
  recorded green full run under the same configuration; an unproven base, a
  rename or deletion, an input no target declares or a change under
  `run_everything` runs every target, and `--all` runs every target,
  including the binary determinism check at epic close. A full run keeps
  its evidence under `gate-runs/` in the CodeFlow home. A CI run that skipped
  a `ci_skip` target is recorded as incomplete, so a local `--since` run
  never takes it as a green base and runs those targets. In every mode, a
  gate that runs cargo warns when `CARGO_TARGET_DIR` points outside the
  worktree, naming the shared directory: builds in parallel worktrees can
  overwrite each other's binaries there. The gate still runs; a shared
  directory to save disk stays valid. Each target prints `[codeflow test]
  starting target '<name>' (<mode> mode)` on stderr as it starts, so a
  killed gate's log names the target it died in; stdout, the summary lines
  and the exit codes are unchanged, and targets skipped by `enabled` or
  `ci_skip` print nothing. CodeFlow's own full gate runs the Rust suite
  once, under coverage, and its journey check reads that run;
  `cargo test --workspace --doc` still runs, since coverage skips it.

<!-- codeflow:release-impact patch -->
- **Same-family workers run inside the host harness.** cf-model-orchestrator
  and its capability-routing resource tell a primary to run a same-family
  worker as a native subagent of its own session, in the desktop app and the
  CLI alike, and never as a separate CLI session or Herdr tab. A Claude host
  launches Fable or Opus through Claude Code's Agent tool. A Codex or Grok
  host follows the same rule once native evidence shows a subagent route for
  that model; until then the primary keeps the unit and records the missing
  route. The model evaluation suite adds requirement CF-MM-019, the
  `same-family-worker-runs-as-native-subagent` case for Claude hosts and the
  `same-family-worker-falls-back-without-native-route` case for Codex and
  Grok hosts. A case can now name the host lineages it applies to, and the
  canary and full suites select it only for those hosts.

<!-- codeflow:release-impact patch -->
- **Operating doctrine follow-through.** After opening a pull request,
  cf-ship polls its required checks at most once a minute for up to thirty
  minutes, repairs assertion-red checks without being asked, reports
  infrastructure-incomplete checks as missing evidence, never merges, and
  sends one readiness report with the printed PR URL. Operator replies carry
  a figure when the point is a relationship and give only printed or
  verified links; mannered prose and bare-identifier titles are editorial
  defects. The evaluation kit adds an `operating-doctrine` pack.

<!-- codeflow:release-impact patch -->
- **Summary shape and reply figures.** A pull request body, report or reply
  opens with a summary that anchors the reader in a few lines: what this is,
  why it matters and where it stands, with a key number, file name or caveat
  where it is part of that context. Every detail follows as bullets in a
  logical order. A reply figure matches its surface:
  an inline HTML figure where the harness renders one, a `cf-present` page
  when it needs a full page, fenced ASCII on a terminal or other plain-text
  surface, and never Mermaid. The operating-doctrine evaluation cases grade
  both with faulty controls.

<!-- codeflow:release-impact minor -->
- **Pull request template.** The shipped template opens with the `Task:`
  line (`TSK-NNN | EPC-NNN | <unit name>`) and has five sections (Summary,
  Changes, Testing, Reviews, Release impact) with short comments, and lists
  its conditional sections with the exact condition for each: Testing is
  left out of a range of only documentation files, and Release impact is
  required on a pull request into a protected branch or with a breaking
  commit. The Release impact block states `Breaking: yes | no` and always
  carries `Migration`. Existing policies are unchanged: the required
  headings are still the project's own list.

<!-- codeflow:release-impact patch -->
- **Claude Code preset prompts.** The shipped preset sets no permission mode
  in its default file and prompts for rooted or home-anchored recursive
  deletes and for force branch deletes spelled `-f`, `--force`, `-df`, `-fd`,
  `-Df`, `-fD`, `-qf` or `-fq` as the first option after `git branch`; other
  clusters and options placed before the delete flag are outside what prefix
  globs can express. The git-guard hook now recognizes a clustered delete flag
  such as `-Dq` on a protected branch, and a clustered in-place edit flag such
  as `sed -ni` on a policy or hook file, both of which it previously missed.
  Existing installations keep their permission entries and values, because
  update merges permission arrays as a union and leaves scalars alone.

<!-- codeflow:release-impact patch -->
- **Committed portal directory links.** Repository guides preserve relative
  links to committed directories as exact-source provider tree URLs while
  retaining visible provenance on unknown providers and fail-closed path rules.
<!-- codeflow:release-impact patch -->
- **Locally usable repository guide.** README and the adoption guide document
  the locked install, check, build, preview, and validate path for the derived
  `docs-portal/` guide from a clean checkout on Node 24.18.0, distinguish the
  pending 3.0.0 source from the published v2.1.0 release, and state the actual
  CI Node roles. The dogfood portal configuration replaces the pending release
  label with the exact built-from commit, and the release checklist gates
  advertising the private vulnerability-reporting channel on a visibly
  verified route.

<!-- codeflow:release-impact patch -->
- **Documentation portal dependency security.** The bundled portal pins
  devalue 5.9.4, removing GHSA-9rgm-9g3h-6x36 while preserving the existing
  starter identity, managed ownership contract and static-site behavior.

<!-- codeflow:release-impact patch -->
- **Responsible autonomy contract.** Managed instructions now bind
  consequential effects to explicit authority, minimize private data, preserve
  ordinary authorized work, and stop only the affected risky lane when
  authority or a required control is unclear. Detailed quality, security,
  delegation, customization, and exec-guard guidance distinguishes task
  authority from harness enforcement without changing default policy.

<!-- codeflow:release-impact patch -->
- **Workflow verification and guard boundaries.** Catalog and workflow checks
  cover the shipped instruction surface. Prepared reference transactions fail
  closed when an active local check cannot read or evaluate its input; docs
  distinguish installed local safeguards from actual remote enforcement and
  preserve the qualified interactive-only delegation policy. The README now
  states the proportional workflow and hook-conditional recall boundaries
  without unsupported comparisons to other development approaches.

<!-- codeflow:release-impact patch -->
- **Opt-in Claude context policy.** Repository-owned settings select a
  1M window and 50-percent compaction target. Customization explains effective
  window limits, consumer overrides and manual-versus-automatic evidence;
  generic settings presets and immutable delegated-run settings are unchanged.

<!-- codeflow:release-impact patch -->
- **Instruction workflow consistency.** Required stage references preserve
  planning, safety and review duties while clarifying mature-task reuse,
  docs-only recovery, qualified worker fallback and meaningful type/runtime
  boundary checks. Mandatory project gates remain required for every change.
  Lifecycle-tracked Claude launches keep child reviews synchronous through a
  process-local setting; ordinary sessions and stored run bindings are unchanged.

<!-- codeflow:release-impact patch -->
- **Release migration detection.** Historical `[Unreleased]` comparison links
  no longer cause existing pending notes to be counted as new PR changes.
  Migration handling still requires an actual unreleased section heading.

<!-- codeflow:release-impact minor -->
- **Same-work-PR release state (ADR-0062).** Normal work PRs now carry the
  curated pending note, impact annotation, and cumulative version stamps they
  require. Read-only host discovery advances from the latest verified public
  release, while cargo-dist remains the sole explicitly dispatched publisher;
  the candidate branch, follow-up release PR, and git-cliff authority are
  retired without moving the historical v2.1 tag.

<!-- codeflow:release-impact patch -->
- **Git-guard reads data as data.** The in-session git-guard no longer blocks
  reading the hook path (`git config core.hooksPath`, `--get`, `--list`,
  `--show-origin`); it still blocks every write form in every scope, and now
  also `git config --edit` and removing the `core` section. Heredoc bodies,
  comments and quoted text are no longer read as commands when only data
  tools such as `cat`, `git commit -F -` or `gh pr create` read them; a body
  or substitution that a shell or any other program can run is still checked.
  A `cd` or `-C` chain that switches to a new branch before committing is
  judged on that branch.

<!-- codeflow:release-impact patch -->
- **Delegate turns accept a pasted prompt.** Claude Code submits a long or
  multi-line pasted prompt inside a `<pasted_content id="N">` envelope with a
  per-session id of four lowercase hex digits, and tells the model to act on
  pasted text only where the user's own words say so. The delegate-turn hook
  used to reject that envelope as a digest mismatch, and a bare paste could be
  refused by the model. The delivering host now types one fixed sentence,
  `Carry out the pasted instructions.`, after the paste. The hook accepts the
  prompt when its bytes match exactly, or when it is exactly the envelope
  Claude Code submits around the armed bytes followed by that sentence, and
  `accepted.json` records which delivery matched. A bare envelope, another
  sentence, extra text, or any other prefix, id or shape still fails.

<!-- codeflow:release-impact patch -->
- **Portal writes work on Windows.** Every `codeflow portal` write on Windows
  failed with "The parameter is incorrect" (or a length error for
  one-character names) when it moved a staged file into place. The rename
  now goes straight to the kernel with the name resolved under the held
  destination directory and a correctly sized request, so it no longer
  depends on the process working directory. Reparse points are still
  refused and no path outside the portal root is opened.

<!-- codeflow:release-impact patch -->
- **Delegate turns survive backgrounded work.** When a delegated session
  backgrounds a Workflow or a Bash command, Claude Code reports its end with a
  task notice after the turn stops, and the delegate-turn hook used to block
  that notice as an unarmed prompt. The hook now admits exactly one notice
  envelope as a continuation of the current turn when the session transcript
  shows that turn launched the task, records it under the turn's
  `continuations/`, and closes it with the Stop that follows instead of
  poisoning the run. Unknown or earlier tasks, extra text and second
  envelopes are still blocked. That Stop first checks the session transcript:
  the notice must be recorded as a Claude Code task notice with the admitted
  bytes, and a typed copy or changed body poisons the run with no result.
  The model may still act on a forged notice within that turn; the check only
  keeps it from being recorded as a clean result.

<!-- codeflow:release-impact patch -->
- **Scaffolded CI leaves the Node 20 action runtime and pins its runner.**
  The GitHub workflow that `codeflow init` writes to
  `.github/workflows/codeflow-ci.yml` now uses `actions/checkout@v6`, which
  runs on Node 24, instead of `actions/checkout@v4`, which runs on the
  deprecated Node 20 runtime. Its four jobs run on `ubuntu-24.04` instead of
  `ubuntu-latest`, so GitHub moving that label to Ubuntu 26 on 2026-10-19
  does not change the tools under them; the jobs check the same things. An
  unmodified copy is replaced by `codeflow update`. An edited copy is merged
  three ways; on a conflict your file is left unchanged with the new version
  beside it as `codeflow-ci.yml.new`, so change each `actions/checkout@v4`
  to `@v6` and each `runs-on: ubuntu-latest` to `ubuntu-24.04` by hand. A
  self-hosted runner needs Actions runner 2.327.1 or later for Node 24
  actions.

<!-- codeflow:release-impact minor -->
- **Every writing surface states the plain-writing rule.** The managed
  `AGENTS.md` block gains a "Write plainly." always rule at every tier:
  everything an agent writes, replies and status updates included, is
  simple, straightforward and clear, with no mannered prose. The writing
  reference `.codeflow/rules/writing.md` leads with the same rule and a
  default of short prose and bullets, and names the figure form for each
  surface, including fenced ASCII in Markdown files. Each skill, the
  `cf-reviewer` agent, the git rules and the PR template state the rule
  once where they tell the agent to write, and the reply rule names
  Markdown files for fenced ASCII figures. The size guidelines `codeflow
  doctor` reports for five of those files rise by at most 768 bytes, and
  the map's rule count and rule line guidelines rise to 13 and 480 bytes. `codeflow update` brings the new text and leaves a project's own
  section of `AGENTS.md` untouched.

### Fixed

<!-- codeflow:release-impact patch -->
- **Evaluation trial repairs.** Repair fixtures and their planning, cleanup
  and PR-check guidance. The repository qualification runner now uses isolated trial
  homes, records native launch flags, guards prompt delivery and reports
  changes in declared directories with explicit observation limits.

<!-- codeflow:release-impact minor -->
- **Fix completed work in one PR.** A task can reopen with its old review
  preserved and a reason, carry the fix, and complete again with a review
  inside the same PR. The shared structural judge rejects copied or stale
  reviews, changed criteria and damaged reopen history. Clean task landings
  and verified release imports retain their source review; the separate
  planning-reopen path remains valid.

<!-- codeflow:release-impact patch -->
- **Agent-session refusal coverage.** Exec-guard and git-guard apply the
  existing action-family policy to parsed wrappers, leading flags,
  interpreter forms and tag-push spellings. Git-guard refuses covered
  discards of local-only work. Codex `apply_patch` and Grok `write` and
  `search_replace` pass enforcement-path edits through the new
  `codeflow hook edit-guard`; ordinary edits remain available. Refusals
  name the rule and the operator's route. These command and payload
  checks do not inspect opaque child programs.
  - Relief stays with the underlying action's policy level and the
    harness's independent native deny rules. `security.headless_peer_runs`
    is the sole policy-level relief for a headless peer run; the unread
    `security.headless_opt_in` structure remains accepted but ignored,
    with a warning and removal on `codeflow update`. The built-in
    catastrophic-command floor is unchanged.
  - ADR-0075 drops the proposed readiness receipts, external enforcement
    baseline, operator-actions queue and fixture-root admission. A
    primary's permitted sandbox retry is judged by native permissions
    and the guards; delegated seats deny the retry natively. Herdr's
    named list remains workspace practice. Landed-policy authority and
    fail-closed hooks are separate TSK-189 work.

<!-- codeflow:release-impact patch -->
- **A Codex seat under `cf-guard` can delete files and build.** The
  profile's secret-file denies (`.env`, `.env.*`, `*.pem`, `*.key`,
  `*.p12`, `*.pfx`, `.netrc`, `id_rsa*`, `id_ed25519*`) now apply at the
  workspace root only. The `**/` forms made Codex deny deleting and
  renaming every directory, so `rmdir`, `cargo build` and `npm` builds
  failed. Nested secret files, such as `sub/.env` or a linked worktree's
  `.env` under `.worktrees/`, are no longer denied, so a seat can read,
  change or delete them; the config comment records that gap. The network is unchanged: no unix sockets and no local
  binding. Reviewer seats launch with `--ask-for-approval never` and no
  `--sandbox` flag, which selects `cf-guard`; builder seats keep full
  access, because the `cf-builder` spike did not pass (a push to a remote
  outside the workspace root is denied). Tested on Codex 0.159.1. On macOS,
  Playwright's Chromium did not start under the sandboxed profiles probed
  (`cf-guard`, `cf-builder` and `:workspace`), since the sandbox denies its
  Mach port rendezvous; it starts unsandboxed, so a full-access builder can
  run browser tests (TSK-190).

<!-- codeflow:release-impact patch -->
- **`codeflow ci` accepts a workspace's root branch.** In workspace mode,
  at every tier, a range on the branch `git.root_branch` names, such as
  `integration/workspace`, is classified as the workspace root branch, the
  way a verified epic line is: it needs no `Task:` line and may change task
  criteria. Before, `ci` refused it as an unverified epic line and blocked
  any criteria change on it. The branch is read from the policy on the
  target. With durable tracking, a pull request from any other
  `integration/*` branch that is neither a verified epic line nor a release
  branch is refused whatever its `Task:` line, and also when the host
  supplies no body (a Bitbucket description `ci` cannot read); before,
  `Task: TSK-NNN` or a missing body let one through. A plain push with no
  pull request context, the minimal tier, and a range into a release
  branch, which the release checks judge, are not judged this way
  (TSK-190).

<!-- codeflow:release-impact patch -->
- **An approved spec is amended until it ships, and frozen after.** The
  lifecycle guidance, the spec template and the refusal of an approved spec
  moved back to `draft` now agree with how specs change in practice. While
  a spec is approved and not yet implemented, a change to it is amended in
  place through a reviewed planning change, with a dated note for each
  change of meaning and each bound consumer's disposition named; once
  implemented it is frozen and a change is a new spec. They no longer say
  that approval freezes the criteria. The documented freeze is now
  checked: `validate --docs --since`, `codeflow ci` and the pre-push hook
  refuse a change to the text of a spec that was ever implemented, also
  after a later supersession or consumer reopen.
  `codeflow spec status <id> draft` gives the refusal naming both routes
  instead of an argument error. `codeflow update` brings the changed
  guidance and template.

<!-- codeflow:release-impact patch -->
- **The secret scan reads the index a commit records (security).** `git
  commit -a` and `git commit <path>` record a temporary index that git names
  in `GIT_INDEX_FILE`. The pre-commit secret scan read the ordinary index
  instead, so a key in a changed tracked file that was not staged first was
  committed without a finding. The scan now reads the index the commit
  records, and fails closed when it cannot read it.

<!-- codeflow:release-impact patch -->
- **doctor claims the CI pin only for a shipped install.** The
  `ci-perimeter` check reported that CI installs the version the target
  pins, verified against its `sha256.sum`, for any CI file that mentioned
  `scaffold_version`, even in a comment. It now makes that claim only when
  the file carries a shipped template's target-pinned install unchanged; a
  comment, a pin read from the head, a removed checksum check or an edited
  install is reported as one doctor cannot verify.

<!-- codeflow:release-impact patch -->
- **Pre-push landing base.** Fast-forwards of protected and integration
  branches check from their advertised tip. Branches with a declared task
  target check from the merge base with that target's advertised tip and
  name the target, preserving every commit the destination lacks in the
  checked range. Branches without a declared target keep the existing
  advertised-history check. A landing from another line now checks that
  line's records against the receiving line's baseline. A legacy record
  missing from that baseline can block the push, as it would in PR CI.

<!-- codeflow:release-impact patch -->
- **Herdr delivery confirms a started turn.** `cf-herdr` delivers through
  `scripts/deliver.py`. For a Codex or Grok seat it sends one Enter and
  confirms within 20 s that the seat started working, and otherwise reports
  the turn not confirmed, naming the pane; it never sends a second Enter,
  since Herdr cannot tell a prompt in the input from one already submitted.
  It sends nothing to a seat that is working, blocked or of unknown status,
  or whose working folder is gone, where it names the relaunch step. The
  Claude lane adds the fold sentence only for a fold its own paste made.
  Cleanup keeps a worktree
  that a live seat uses. The Claude lane keeps its `accepted` wait. Run
  `codeflow update` to install the script.

<!-- codeflow:release-impact patch -->
- **The delegated Claude turn rules are read once, before launch.** On a
  Codex host, the `cf-delegate` lifecycle lane restated the turn adapter's
  launch sequence, turn detection and sibling Stop-hook preflight, and its
  copy ran the preflight before delivery, after the session had loaded its
  hooks. The lane now sends the reader to the adapter before launch, and
  the adapter states each rule once, with the preflight after `init` and
  before launch. A contract test fails when the lane states a rule again.
  `codeflow update` brings both files at the standard and full tiers.

<!-- codeflow:release-impact patch -->
- **The writing reference carries every reply duty.** The rule map sends an
  agent about to report to `.codeflow/rules/writing.md`, the only reply
  guidance a minimal-tier project installs. It now states each duty of the
  lifecycle reply rule: the running report on long work, labels forced onto
  a short answer, a summary that buries its anchor, a hard gate that waits
  on the operator while other work keeps moving, and no manufactured ask.
  A contract test fails when the two drift apart. `codeflow update` brings
  the reference at every tier.

<!-- codeflow:release-impact patch -->
- **Work reads survive a partial clone and refuse an oversized record.**
  `work next`, `work claim`, `work start`, `status` and `codeflow ci` read
  the records on a branch tip from `project-management/` only, so a clone
  that lacks unrelated trees (a treeless partial clone) still reads its
  backlog instead of failing. A record on a tip larger than 4 MiB is refused
  by path before it is read; the largest real record is about 100 KiB.

<!-- codeflow:release-impact patch -->
- **Work reads stay fast with thousands of stale branches.** `work next`,
  `status` and `orient` read each task record once, and rule out in-process
  the stale branches that cannot have landed, starting `git cherry` only for
  the rest; a landing is still proven by `git cherry` alone. On 10,000
  records with 3,000 stale task branches, `status` went from 358 s and 6,012
  git processes to 49 s and 500, and `orient` from 281 s to 42 s.

<!-- codeflow:release-impact patch -->
- **The guide reads every dependency form a task record accepts.** A task
  that depends on a research or decision input, written
  `{id: TSK-NNN, kind: research, pin: "<commit sha>"}` or
  `{id: TSK-NNN, kind: decision}`, builds as a normal portal page that shows
  the dependency, not a "Source unavailable" page. A task record that still
  uses the legacy `dependencies` key shows its dependencies too; any other
  page keeps its own meaning for that key. The portal generator and
  `codeflow validate --portal` read the same forms. Like `validate --docs`,
  both refuse a task record that carries `depends_on` and `dependencies`
  together, or whose dependency names something other than a task. Run
  `codeflow portal setup --path <dir>` to take the fix into an installed
  portal.

<!-- codeflow:release-impact patch -->
- **Faster `init` and `update` on macOS.** Scaffold writes no longer flush
  the whole disk cache for every file. Each file is still written to a temp
  copy, synced and renamed into place; on macOS the sync is a write barrier
  that keeps the data ahead of the rename, so an interrupted run or a power
  cut leaves every file whole. A directory is synced before any baseline,
  manifest or project state that records its files, and when those files
  sit on another disk than the record, that disk is flushed first, so a
  record never survives a crash ahead of them. With the project on one
  disk, the usual case, macOS gets one full disk flush per run instead of
  about four per file; a disk that gets new writes after its flush is
  flushed again before the next record on another disk. A symlinked
  manifest or `project.toml` is refused, as a symlinked baseline already
  was. A standard init made
  about 1,000 such flushes, most of its wall time. The installed files are
  unchanged.

<!-- codeflow:release-impact patch -->
- **`git gc` works in a hooked clone.** The reference-transaction hook no
  longer refuses `git pack-refs`, which `git gc` and auto gc run: moving a
  protected branch such as `main` from a loose ref into packed-refs, and
  pruning the loose copy, leave it on the same commit. A transaction line
  passes only when the ref keeps its current value; a prune passes only
  while packed-refs holds that value and is not being rewritten. A real
  move or deletion of a protected branch still blocks.

<!-- codeflow:release-impact patch -->
- **git-guard judges the repository a command targets.** A git command that
  reaches another repository through `cd`, `git -C`, `--git-dir`, a
  `GIT_DIR=` prefix or a path held in a variable set earlier on the same line
  is judged by that repository's branch and its own policy, so a commit on
  another repository's feature branch is no longer refused as a commit on the
  session's `main`. A repository without a CodeFlow policy keeps the default
  protection of `main` and `master`. `git -C <repo> --git-dir=<git dir>` is
  judged by the git dir it writes to, which closes a wrong allow. A `cd`
  that can fail proves its move only to commands chained with `&&`. When the
  guard cannot prove the target, for example an unset or escaped variable,
  a path built from a command substitution, a subshell, `pushd` or an `env`
  option, it blocks a commit, merge, push or other
  mutation and says how to name the repository: a literal path, or
  `cd <path> &&` first. A git command whose subcommand, global options or,
  for a commit, merge, push or other judged command, arguments come from a
  command substitution is refused too; generated text is accepted only in a
  quoted message such as `-m "$(…)"`. A read-only command keeps working
  with a substitution after its subcommand, as in `git show "$(…)"`, since
  its arguments cannot turn it into a mutation. An unclassifiable command is
  still judged by every other rule, such as the protected-commit check, and
  the strictest verdict wins. A git alias is judged by what it expands to,
  read with `git config` in the target repository (including `-c` and
  `include.path`); a `!` shell alias or one the guard cannot read blocks.
  `git rebase <upstream> <branch>` is judged by `<branch>`, which it
  rewrites. A checkout or rebase that can fail moves the branch only for
  commands after `&&`; after `;` or a newline the earlier branch still
  counts. An alias written earlier in the same command line is not read
  from disk: the command blocks. A git command inside `for`, `while`, `if`
  or `case` bodies is judged too. This also blocks a commit written inside a
  subshell such as `(cd <repo> && git commit)`.

<!-- codeflow:release-impact patch -->
- **exec-guard refuses a protected deletion however it is composed.** The
  catastrophic floor refused `rm -rf /` and `rm -rf ~` but let the same
  deletion through as `find / -delete`, `find / -exec rm -rf {} +`,
  `ls / | xargs rm -rf`, `rm -rf /Users/<name>`, `cd ~ && rm -rf *` or
  `D=/; rm -rf $D`, or inside a subshell, group, `if`, `for`, `while` or
  `case` body. The same holds for `rsync --delete` into a protected
  directory, `${HOME:-/}` and `~user`, a link that lands on one, and a
  deletion behind `command`, `env`, `nice` or a here-string. A `find` rooted
  at a protected directory with `-delete` or an `-exec` remover is refused
  whatever its tests, so `find ~ -name .DS_Store -delete` is now refused.
  Each is refused as its `rm -rf` equivalent is. A variable or directory
  that may hold a protected value on any path is refused too, and the
  message then says so. Functions, `local`, positional parameters, arrays,
  `read`, `IFS`, aliases, `eval`, `command cd` and `builtin cd` are
  followed as the shell runs them, and so are traps, zsh hook functions,
  `coproc`, arithmetic and a `cd` that may fail. exec-guard allows only the
  shell it models: after anything else, such as a sourced file,
  `declare -n`, `enable`, `emulate`, `set -k`, a trap it cannot read, an
  assignment to `CDPATH` or `BASH_ENV`, zsh-only syntax, or a command named
  by a value it cannot see, a deletion whose target depends on the state
  is refused as unproven, and the message asks for the project path written
  literally. A deletion inside the project, such as
  `find . -name '*.o' -delete`, still runs.

<!-- codeflow:release-impact patch -->
- **A reset trap no longer refuses a later cleanup.** exec-guard kept a
  `trap` action or zsh hook function feasible for the rest of the line
  after it was reset or removed, so
  `trap 'D=/' DEBUG; trap - DEBUG; D=build; rm -rf "$D"` was refused. A
  reset (`trap - SIG`, `trap '' SIG`, a new action), `unfunction`,
  `unset -f` or a new hook body now takes the action away where it runs on
  every path, outside any function call, and names the same signal or
  function. A reset inside an `if`, after `||`, in a subshell or a function,
  or of a signal the guard cannot resolve still leaves the action feasible.

<!-- codeflow:release-impact patch -->
- **A peer CLI's help no longer counts as a headless run.** `claude --help
  -p` and `codex exec --help` print help and exit, so exec-guard no longer
  reports them under `security.headless_peer_runs`; at the `block` level
  they were refused. The same word as a prompt, an option's value or after
  `--`, as in `codex exec -- --help`, is still reported.

<!-- codeflow:release-impact patch -->
- **A peer CLI started through a package runner counts as a headless run.**
  `npx @anthropic-ai/claude-code -p`, `bunx @openai/codex exec`, and the
  same through `npm exec`, `npm x`, `bun x`, `pnpm dlx`, `yarn dlx`, pnpm
  11's `pnx` and `pn dlx`, or an installed peer through `pnpm exec` or
  `pn exec`, are now judged as the direct
  `claude -p` or `codex exec` is, under `security.headless_peer_runs` at
  both `warn` and `block`; before, they passed unreported. The runner's own
  `--help` or `--version` runs nothing and passes.

<!-- codeflow:release-impact patch -->
- **A git hook runs the codeflow that started git.** When a `codeflow`
  command ran git, such as `task new` pushing its reservation to the
  registry, the hook git fired ran whichever `codeflow` was first on PATH;
  an older one there refused the registry push. codeflow now names its own
  binary in `CODEFLOW_HOOK_BINARY` for its git children only, and the hook
  shims run that binary, failing the hook when it is missing or not
  executable. Git run outside codeflow still uses the `codeflow` on PATH.
  Run `codeflow update` to install the new shims.

<!-- codeflow:release-impact patch -->
- **A killed full gate on Windows ends its targets.** When a
  `codeflow test --mode full` process was killed on Windows, its running
  target kept going while the gate lock was freed, so a second full gate
  could start beside it. Each target now runs in a job object that ends
  the target's whole process tree when the gate exits, however it exits.
  On Unix the lock still stays held until a killed gate's target exits.

<!-- codeflow:release-impact patch -->
- **Presentation cleanup on macOS no longer fails on a busy machine.**
  Closing a presentation lists processes with `ps` to prove its browser is
  gone. One process of any user caught mid-start could list bytes that are
  not UTF-8, and the whole listing was refused, so cleanup failed and left
  recovery evidence behind. Such a line is now read as it stands; it can
  neither hide an owned browser process nor match as one.

<!-- codeflow:release-impact patch -->
- **An unquoted numeric pin is refused for its quoting.** A `depends_on`
  pin such as `pin: 70283613`, which YAML reads as a number, was reported
  as not a commit id. The message now says the pin must be quoted, as in
  `pin: "70283613"`, since the text may well be a commit id.

### Changed

<!-- codeflow:release-impact patch -->
- **A change runs to its finish line.** A brief that asks for a change runs
  through to the readiness report. After two review rounds, a disagreement
  on a reversible choice inside the accepted outcome is settled by the
  judgment primary and recorded as settled dissent, never as approval; a
  dissent on safety, security or correctness keeps the gate closed. A seat
  lost mid-run moves to its next eligible alternative with reduced
  assurance. The primary merges a green, reviewed pull request into an
  integration branch that no protected-branch rule covers, with a no fast
  forward merge, and reruns the gate; every protected target stays a human
  merge. "Ready on local evidence" needs a completed green result for every
  owed check and names each hosted job that never ran.

<!-- codeflow:release-impact major -->
- **Model catalog schema 5 (ADR-0069).** The managed
  `current-ensemble.json` becomes a catalog of families, product lines,
  seats and duties carrying the 2026-09-23 roster, and
  `codeflow models resolve` returns each duty's pinned ids and efforts.
  The binary no longer reads schema 4: until you run `codeflow update`,
  `codeflow doctor --check model-bindings` fails and `codeflow models
  resolve` refuses on an older tree. After the update, the check reports
  a standing warning on every scaffold until each designated version has a
  full-suite qualification record at high effort on each of its harnesses.

<!-- codeflow:release-impact none -->
- **No native Windows build in 3.0.0.** This release publishes archives for
  macOS (arm64 and x86-64) and Linux x86-64, the shell installer and the
  source archive. It publishes no Windows archive, PowerShell installer or
  `codeflow.exe`, although a pre-policy entry below says CodeFlow adds them.
  2.1.0 had no Windows asset either, so no published asset is removed. The
  Windows CI job keeps running as an advisory check and does not gate the
  release. Native Windows support is planned for 3.0.1; until then, use the
  Linux build in WSL2.

<!-- codeflow:release-impact none -->
- **Reading the pre-policy entries below.** They are kept exactly as
  written before the release policy, so two of them describe what has since
  changed: ADR-0062 replaced the ADR-0061 release automation, and the Grok
  seat is `grok-primary` on `grok-4.7` in the schema 5 catalog.

<!-- codeflow:release-impact major legacy-group=pre-policy-v3 sha256=2e372b00f9ef20009024ba30733d75525345a0537bc419e2eb65a2b60aa59e9e -->

- **Optional agentic operating and estimation method (ADR-0057).** Standard and
  full projects receive cf-estimate: anchored four-grade classification,
  evidence-labelled scenarios, explicit resource/dependency allocation and
  prospective outcome learning. Planning and customization actively offer a
  project-specific preview, confirm adoption and respect existing authority or
  decline. No universal hour bands, forced profile, second tracker or claim of
  predictive calibration is installed.

- **Grok Build as a first-class host and catalog family (ADR-0054).** Interactive
  `grok` joins Claude Code and Codex as a CodeFlow host. The standing pair
  remains `claude-judgment-primary` and `codex-engineering-primary`;
  `grok-engineering-primary` is a catalog seat on `grok-4.6` at medium (ADR-0055). Extra-family
  review is named when a routing-policy trigger fires and the family is
  available; unavailable is an evidenced limitation, never a silent third vote.
  Claude produces design in its native session regardless of host. `grok-cli`
  is catalog-supported with a `grok-cli-version` doctor probe and a fifteenth
  doctor check for structural `.grok/hooks` wiring. Grok-hosted
  Claude/Codex lanes use Herdr; dated schema-v2 and Codex Herdr canaries
  live in `docs/verification/grok-host-duo-canary-2026-09-07.md` and are
  not a qualified binding. Headless `grok -p` is not a work-session lane.

- **Herdr-primary consult and delegate TTY overlay.** Inside Herdr, dual-lineage
  seats open in named tabs (`cf/<repo>/<work>/<kind>/<nn>`) without hijacking
  the caller pane. Resume requires the agent's cwd to match the intended
  worktree. Schema-v2 lifecycle still owns Claude turn completion; tmux remains
  the degraded host. Description-trigger checks live under `evals/skill-triggers/`
  and run in the test gate.

### Changed

- **Human-authorized release automation (ADR-0061).** CodeFlow PRs now declare
  reviewed release impact; git-cliff remains the sole bump calculator while a
  guarded workflow maintains one candidate PR and cargo-dist remains the sole
  publisher after a human merges the exact candidate. The v2.1 tag/source
  discrepancy is preserved as explicit provenance, not repaired by moving a
  tag. Consumer projects keep their own version and publication authorities;
  customization, shipping, and review route to one opt-in project policy with
  seven scoped model diagnostics recorded separately from deterministic tests.

- **Native evaluation executable binding.** Disposable trial receipts now
  record the resolved CodeFlow executable and SHA-256 and reject changed bytes
  during materialization. Launch guidance requires actual native command and
  hook attribution; a matching version or intended `PATH` is insufficient.
  Peer-dependent Claude turns require the peer's verified native result before
  the host returns. The strict delegate terminal state machine is unchanged.

- **Proportionate project organization.** New projects derive their repository
  shape from accepted ownership, native build, runtime, release, data, and trust
  boundaries; existing projects keep credible source layouts and work
  authorities. Onboarding explains current-directory init, fixed document
  destinations, tier history, and collision reconciliation. A foreign tasks
  folder alone no longer activates durable CodeFlow work gates, while full-tier
  and recognizable historical CodeFlow tasks retain their planning anchors.
  Relevant indeterminate tracking state now stops with a diagnostic.
  Living requirements remain distinct from frozen change specifications; an
  external tracker cannot waive active repository-execution gates.

- **Accountable worker execution (ADR-0060).** Plans now distinguish the
  responsible primary from the actual binding-or-route executor and record
  requested-versus-observed provenance plus scoped usage evidence. Natively
  proven candidates may perform bounded non-design work under primary
  inspection without a qualification or economy claim; scoped-qualified status
  remains limited to exact reviewed workload tuples and separate from full
  primary promotion. Claude owns design direction, real design execution, and
  fidelity unless an explicit task-specific operator override applies. This is
  portable orchestration policy, not a scheduler or runtime routing engine.

- **Portal customization examples.** Document the portal's repository-relative
  token path and accent-only light/dark format; do not borrow `cf-present`'s
  different import schema. Connect custom accents to the actual utility tokens
  and validate contrast against all reader-selectable skins. Regression checks
  reject schema mix-ups and verify rendered colors in light/dark appearances.

- **Qualified native transport fallback (ADR-0059).** Prefer the official Codex
  plugin, but allow verified official native clients when it is incompatible.
  Preserve safety, tools and independent-review evidence; distinguish product
  behavior from optional transport qualification instead of blocking unrelated
  delivery. No plugin fork, new broker or permission bypass is introduced.

- **Breaking: explicit portal runtime ownership (ADR-0058).** Managed portal
  updates replace unchanged files, repair missing managed files, and stop all
  portal writes on drift or collisions. They no longer line-merge runtime
  source/lockfiles, create conflict sidecars or retain pristine copies. Use
  supported configuration, restore reviewed managed bytes, or explicitly run
  `codeflow portal transfer --confirm` to preserve edits and intentional
  deletions under project maintenance. Adoption v2 records ownership and
  generator identity; transferred-from provenance stays frozen. Evidence v1
  remains strict, including legitimate renamed forks. Legacy journals recover
  first; unknown or altered baseline content blocks migration and transfer
  without deletion. See `docs/releasing.md` for safe manual recovery. General
  scaffold behavior and the portal's visual design are unchanged.

- **High default for development primaries (ADR-0056).** Claude, Codex, and
  catalog Grok primaries now start at high; bounded routine workers may use
  medium, while xhigh remains trigger-driven and owned by the receiving family.
  This supersedes the earlier medium-default entries below, not their transport
  or safety decisions. Regenerate managed settings on update; explicit local
  effort overrides remain deliberate project/operator choices.

- **Post-merge quality and runtime hardening.** Presentation selections retain
  the actual repeated-text occurrence; authored styles cannot hide review
  controls or create top-layer escapes. Utility font choices load bundled
  licensed faces offline in presentations and portals. Explanatory motion is
  permitted with static meaning and reduced-motion alternatives.

- **Review evidence and effort decisions.** PR guidance covers the full branch,
  revision-bound tests and independent review; executable documentation cannot
  bypass testing requirements. High-default primaries own proportionate
  same-family worker routing, including direct xhigh when justified; bounded
  routine workers may use medium. Adversarial evaluation scenarios distinguish
  those decisions from routine work and from observed native routing.

- **Mid-session effort and extra-family invoke.** The medium primary stays
  the orchestrator and spawns same-family high/xhigh workers when a
  complexity trigger fires. Extra catalog families are named when
  routing-policy triggers fire and the family is available; still never a
  silent third vote.

- **Codex Computer Use QA of changed UI (ADR-0043).** Claude still produces
  `DESIGN_INTENT` and the implementer check. Codex independently QAs the
  changed surface through Computer Use on the app-server. If Codex produced
  the UI, Claude QAs with Computer Use in Claude Code. Playwright stays
  the web driver. Adaptive viewports, accessibility, i18n/LTR-RTL, and
  system layers stay proportionate intent dimensions.

- **Gate redness is classified (ADR-0017, ADR-0038).** A gate is the
  verification check, not the CI job name. An assertion-red completed check
  still cannot be overridden. An infra-killed job (runner, memory, billing)
  is missing job evidence; a completed same-check in a sibling job or local
  `codeflow test` satisfies it. Agents still never merge.

- **Medium-default effort, Astra Codex primary, contained worktrees (ADR-0055).**
  All families default to medium and escalate to high/xhigh on complexity or
  difficulty (new or existing architecture, technical, planning, or design work
  — novelty is not a trigger). Codex primary is `gpt-6-astra` via the official
  app-server, with interactive CLI as the Grok-host/Codex-host fallback (the
  Claude Code lane stays plugin-only); no third-party Grok Codex plugins.
  Production host permissions are Claude `bypassPermissions` or
  `auto`, Codex full-access/always-approve, Grok `--always-approve`. Consult
  and no-edit review stay non-bypass. Linked checkouts live under
  `.worktrees/<slug>` (gitignored). `core.hooksPath` stays project-relative.
  Herdr/tmux cwd is the project being worked; reuse the same tab for the same
  topic and close it when that work is done.

- **Plan, develop, and consult craft.** After both seats settle Plan vN, planning
  synthesizes that ground and still asks live operator-owned questions. Develop
  tests through named interfaces first. Consult findings label `axis: standards`
  or `axis: spec` (both when both apply). An operator-unattended TTY overlay
  may skip routine approval clicks when the operator asks not to babysit,
  without amending harness-boundary ADRs or granting consults write access.

> **Breaking migrations.** Before installing v3:
>
> - replace every `changed_files` coverage scope with `per_file`, `per_package`,
>   `per_module`, or `global`;
> - rename or remove test modes outside `quick`, `essential`, and `full`;
> - set `security.dangerous_commands` to `block`, or remove the key to accept
>   the non-relaxable default; and
> - repair canonical work records reported by `codeflow validate --docs`,
>   including filename/ID mismatches, malformed or dangling relationships,
>   completed tasks with unchecked acceptance criteria, and approved or
>   implemented specs with unresolved open questions.
>
> Make those repairs on a planning branch and merge them before updating. These
> contract changes require a major bump from `v2.1.0`; feature additions do not
> reduce the release to a minor version.

### Fixed

- **Breaking: presentation build reproducibility.** Maintainer asset builds now require
  the official pinned Node distribution's compression libraries and explain
  incompatible system-library builds. Regenerated export bytes match that
  qualified toolchain; normal CLI use and consumer Rust builds still need no Node.

- **Reliable presentation selections.** Comment capture revalidates the live
  selection, rejects invalid or oversized anchors, distinguishes repeated words
  and preserves toolbar selection across focus changes. Exiting Comment clears
  capture state so the same anchor can be selected again. Embedded views no longer
  cover neighboring text with comment overlays; leaving Comment mode restores
  their pointer interaction without changing the surrounding layout.

- **Portal title rendering.** A leading title repeated with different initial
  capitalization now renders once, including record-ID prefixes. Other wording
  and internal capitalization remain source-owned; source documents are unchanged.

- **Breaking: portal dependency security updates.** The repository portal and distributed
  starter use Astro 7.2.8, Sharp 0.35.4, js-yaml 4.3.2 and SVGO 4.1.0 to address
  six reported advisories. Dependency lifecycle scripts remain disabled.
  The portal build requires Node 22.19.0 or newer to match the updated transitive
  HTTP library; the pinned Node 26.4.0 toolchain is unchanged.
  Existing adopters receive the managed-file reconciliation through
  `codeflow update` after installing the corrected CLI; resolve any reported
  local customization conflicts and rerun the portal's locked install and checks.

- **Presentation qualification now exercises the real owned runtime and offline
  export boundary.** A full-only gate drives the CLI, authenticated loopback
  service, isolated headless browser profiles, feedback/update/reopen flow,
  enhanced export, accessibility, network/console state, and exact bounded
  teardown. The real journey corrected strict-cookie bootstrap handoff and
  template payload extraction defects that raw HTTP and synthetic browser tests
  had missed. An injected failure proves the primary error survives exhaustive
  exact-owned cleanup, and runner children start from an explicit functional
  environment rather than inheriting unrelated host values. Executable child
  canaries cover the complete provider-secret deny set without leaking coverage
  profiles. Windows qualification now fails closed unless an externally
  provisioned disposable profile confines the actual Local AppData Known
  Folder; the outer native lane still owns profile or VM teardown proof.
  Greenfield/brownfield initialized-baseline parity, idempotent update, narrow
  cleanup, reproducible locked assets, exact CI Node/npm tooling, binary Git
  attributes, and isolated deterministic release payload-size deltas now have
  owning checks. Interrupted presentation creation is recoverable even before
  its transaction marker is written. Documentation-portal stale stubs retain
  only a bounded unavailable identity so current records can link to the safe
  diagnostic without republishing stale content, and a parity gate keeps the
  dogfood runtime identical to the shipped starter on every supported host.
  Producer and verifier now share one strict unavailable-identity grammar,
  while the local aggregate and CI both enforce the reciprocal documentation
  graph instead of leaving that check to a separate hosted step.
- **Claude's OS sandbox now keeps installed plugin code executable without
  exposing mutable plugin or private Claude state.** The broad `~/.claude`
  subprocess-read denial remains, while the higher-precedence filesystem
  carveout permits only `~/.claude/plugins/cache`; plugin job data, credentials,
  histories, sessions, settings, memory, and other private state remain denied.
  Updates retire superseded CodeFlow-managed sandbox array entries from the
  prior shipped baseline while preserving project-owned entries.
- **Delegate interruption coverage now waits for the process handler.** The
  SIGINT lifecycle test allows a bounded child-initialization window, avoiding
  a false failure under parallel or instrumented test startup while still
  proving exit 130 and run poisoning after prompt acceptance.
- **New durable records cannot start malformed.** Epic, spec, and task titles
  are encoded safely in YAML and must be non-empty single-line labels. Task
  allocation also proves that its declared integration target already resolves
  to a real local or remote-tracking branch instead of deferring a missing
  target to implementation time.
- **Work-start targets cannot be arbitrary Git revisions.** The stable-anchor
  preflight resolves only real local or remote-tracking non-task branches and
  record validator rejects `HEAD`, full object IDs, tags, and revision
  expressions before the ref lookup, preventing an implementation branch from
  authorizing itself through a revspec alias.
- **The stable-planning-anchor canary now tests its stated premise.** It uses a
  real declared target at the fixture's parent commit and a locally valid,
  approved workgraph added only on the planning branch, rather than sharing the
  intentionally orphaned/draft-spec fixture used by graph-rejection cases.
- **Partial epic and task updates preserve the complete planning record.**
  Status and delivery-field updates now patch the generic YAML frontmatter
  instead of re-serializing the narrower typed workgraph view. Capability,
  ADR, spec, graph, and future project-owned fields therefore remain intact,
  along with the markdown body and the template's `created` field shape.
- **Planning and implementation gates now enforce one workgraph contract.**
  Canonical task writers retain and require the stable integration target,
  blocked/closed tasks cannot start, spec linking preserves consumer comments
  and key order, and multiline template comments or explicit resolved markers
  no longer masquerade as unresolved spec questions. Duplicate identities
  across canonical and legacy layouts now fail normal validation, and anchored
  parse failures retain their specific graph error. `work start`, full-tier
  task-branch pre-commit, and full-tier task-branch CI all reject an invalid
  visible graph before checking the same anchored task snapshot; planning
  records created on a task branch cannot authorize their own implementation.
  Minimal and standard tiers retain `task/` as an ordinary documented branch
  prefix without requiring absent full-tier records. A focused lifecycle
  canary now exercises the complete brief-to-cleanup route plus material
  replanning, blocker strategy changes, cancellation honesty, and missing-seat
  degradation.

### Changed

- **Repository guide portals are now explicit, source-linked, and verifiable.**
  Standard/full projects receive the concise cross-harness `cf-docs-portal`
  workflow, while the exact-pinned Starlight/Pagefind starter remains absent
  until `codeflow portal setup --path <dir>` adopts it offline. Adopted files
  reconcile through ordinary never-clobber updates and opaque pristine
  baselines; `codeflow validate --portal <dir>` checks bounded evidence claims
  against repository/output bytes without executing project code. CodeFlow
  dogfoods the optional utility under `docs-portal/`. The pinned GFM adapter
  now requires one clean committed runtime/source/media snapshot, reads source
  claims from bounded Git blobs, detects index-masked worktree changes, rebuilds
  broken-source routes as bounded non-searchable current-source error pages
  without walking or republishing history, uses bounded batched Git reads,
  stable no-follow publication copies, raster-dimension limits, and
  locale-independent ordering, neutralizes derived metadata, and
  publishes under recoverable corpus and whole-workflow leases (ADR-0048,
  CAP-015). Canonical routes retain exact NFC case and punctuation while URL
  boundaries encode segments; shared JavaScript/Rust authority fixtures cover
  strict frontmatter, repository URLs, and SHA-1/SHA-256 object IDs. Committed
  non-reserved public files are also snapshot-authoritative. CodeFlow's full
  strict gate now blocks on locked portal tests/build/Rust validation on Ubuntu,
  with the authority/path suite repeated on Windows; generic consumer CI stays
  opt-in. Compressed release embedding keeps the offline starter within the
  ADR-0048 binary budget.

- **Multi-task epics now default to one topology-aware integration branch.**
  Planning creates the shared non-protected target from the intended protected
  branch before task allocation; independent nodes may branch concurrently
  within the host resource budget, dependent nodes branch from the updated
  integration tip only after predecessors land, and landings remain serialized.
  Aggregate verification and both-primary review run on the combined diff
  before one final human-reviewed PR. A different landing shape requires a
  recorded Plan vN rationale and dual approval rather than convenience.
- **Product language and appearance are now explicit, contextual design
  dimensions.** `cf-design` records language/voice and applicable appearance
  modes inside the proportionate `DESIGN_INTENT`, while `cf-editorial-review`
  remains the single shared authority for titles, emoji, fabricated
  personality, and language-quality judgment. New semantic cases protect
  distinct evidenced product voices, established-system collapse,
  localization honesty, preference/persistence verification, and the boundary
  that prevents CodeFlow utility defaults from becoming product design
  authority.
- **Design refinement and asset sourcing now stay bounded and attributable.**
  After a direction is selected, `cf-design` varies only a named unresolved
  material choice and stops when it is settled. An on-demand reference keeps
  inspiration distinct from user evidence, records proportionate rights,
  consent, transformation, and product-use provenance, refuses unauthorized
  private-data uploads, and binds material revision feedback to the exact
  reviewed version without adding a provider catalog or design database.
- **Durable work now has one explicit, adaptable authority and a stable start
  boundary (ADR-0046).** Full-tier scaffolds write independent `EPC-NNN`,
  `SPC-NNN`, and `TSK-NNN` records in one flat Git Markdown workgraph. Tasks
  declare an epic or standalone rationale, direct dependencies, consumed specs,
  and a non-task integration target; specs are allocated and linked by the CLI.
  Historical dual-identity, nested, and `TSK-NNN-NNN` records remain readable.
  `codeflow work start` rejects task-branch targets and proves from the
  merge-base that planning reached the declared target, the anchored record
  declares that same target, and parents, specs, and predecessors are ready; the
  full-tier pre-commit hook and detached CI reuse the same read-only core check,
  and a full-tier task branch with no visible durable record fails locally
  instead of falling through to ordinary commit checks. The
  planning method now makes the discussion → independent duo settlement →
  planning PR → anchored task → implementation/review/ship path and its
  failure routes explicit. Monorepo decomposition, serialized allocation,
  loose-link external trackers, bounded-deviation closeout, spec recall, and
  rebuildable local caches remain part of the authority contract.
- **End-to-end and concurrent UI verification now own their real boundaries
  (ADR-0044).** Material changed journeys map the affected frontend, service,
  state, external-seam, infrastructure, runtime, outcome, and recovery path,
  then prove one faithful vertical run instead of promoting disconnected unit
  and mocked layer tests to E2E. Concurrent Playwright work receives
  task-owned isolated browser state, non-overlapping endpoints where
  applicable, namespaced test data, run-scoped artifacts, and verified
  teardown; headed or Computer Use work cannot commandeer the operator's
  browser or active desktop. Consuming projects choose their allocator/ranges
  and cleanup commands during customization. Worktree closeout now inventories
  and promptly removes proven-landed entries while preserving active, dirty,
  and unproven work with ownership evidence; `codeflow status` classifies
  linked worktrees and unattached local branches from ancestry, squash-safe
  patch equivalence, and dirtiness without deleting them. Three behavioral
  canaries and deterministic contract tests pin the contract without adding a
  browser, port broker, or deletion command.
- **Product and interface design direction is now an explicit proportionate
  contract (ADR-0043).** Standard/full scaffolds gain a mirrored `cf-design`
  skill. Material new surfaces settle evidence-grounded `DESIGN_INTENT` inside
  Plan vN; cosmetic and established-system work can collapse without ceremony.
  The stable Claude judgment role leads intent, Codex challenges feasibility
  and fidelity, both approve the plan, and review distinguishes evidenced drift
  from taste. Behavioral and rendered cases exercise direction selection,
  operator precedence, evidence-grounded design-choice review, accessibility, and
  fidelity without tying the doctrine to a concrete model release.
- **Coverage now requires test integrity, not only a percentage.** The shared
  quality contract and independent reviewer reject tautologies, production
  logic copied into test oracles, mock-only wiring checks, weakened assertions,
  and production branches added only to manufacture coverage. `CF-QA-009` and a
  behavioral canary keep the 80/90 coverage policy from being gamed while
  preserving explicit contract fixtures and stable named invariants.
- **Performance, scale, and concurrency review now has an operating-shape
  canary.** Review checks complexity/N+1 access, bounded work and memory,
  backpressure/cancellation, async blocking, state synchronization and races,
  idempotency/retry amplification, and resource cleanup. Measurement,
  load/stress, or concurrency evidence is required when material risk earns it,
  without imposing ceremonial benchmarks on unaffected paths. A targeted
  native Fable/Sol
  [diagnostic](docs/verification/model-role-quality-diagnostic-2026-07-26.md)
  exercised this case together with managed-primary resolution and
  test-integrity review; it is retained as diagnostic evidence, not binding
  qualification.
- **Stable model roles now resolve through qualified project bindings
  (ADR-0041), and verification is explicitly layered (ADR-0042).** Durable
  orchestration names the Claude judgment and Codex engineering roles rather
  than a model release. The managed ensemble still selects the current Fable
  and Sol bindings, while standard/full projects may atomically reference
  locally approved binding IDs from `.codeflow/model-selection.json`.
  `codeflow doctor --check model-bindings` fails closed on invalid, drifted, or
  pseudo-duo selections without partial fallback. Role-tagged evals, a
  seat-collapse regression, deterministic-red verification, and bounded-history
  craftsmanship cases protect the boundary. CodeFlow will enable GitHub CodeQL
  default Rust analysis after public launch; consuming projects select SAST
  from stack/hosting evidence during customization, so no CodeQL workflow is
  imposed by the portable scaffold.
- **Model and harness evolution now has qualified bindings (ADR-0039).**
  Durable independent planning, Claude-led design, capability-routed
  production, cross-lineage review, integrated Claude judgment, and graceful
  degradation remain unchanged. One managed ensemble record now owns concrete
  model selectors, effort policy, worker classes, and escalation triggers; a
  universal native-harness capability catalog replaces the evaluator's
  hard-coded harness enum. Catalog entries mean capability support, not
  concrete model-binding qualification. Composable diagnostic packs select existing cases
  without weakening full promotion. Approved full-suite results can emit
  compact non-secret local binding records, and a fourteenth doctor check
  reports requested/observed contradictions plus observable harness-version and
  settings drift without launching, scraping, or automatically routing a
  model. Catalogs may name only code-allowlisted version probes; they cannot
  supply commands or arguments.
- **Multi-task plans now settle a durable, non-executable task graph
  (ADR-0040).** Both primary seats approve explicit nodes, dependencies, and
  genuine evidence-guarded decisions. Task records use canonical `depends_on`
  with a read-compatible `dependencies` alias, while `validate --docs` rejects
  malformed IDs, conflicting fields, dangling/self/duplicate edges, and cycles
  without becoming a scheduler. Material graph and cross-task contract changes
  require Plan vN+1; ordinary in-node detail does not. Verification planning
  may earn property tests, targeted mutation testing, or a project-owned
  architecture fitness check from explicit risk and oracle evidence, without
  imposing optional tools on consuming projects.
- **Critical-path focus now preserves bounded quality work (ADR-0038).**
  Materiality and the dependency presently controlling the accepted outcome are
  treated as related but distinct. Models protect all quality and safety gates,
  fix clear safe in-scope improvements when focused validation is bounded, and
  consolidate only genuinely uncertain secondary observations for one natural
  Claude+Codex checkpoint. Retained work is tracked once at an existing
  planning altitude with evidence and a deterministic revisit event; vague
  time-only deferral and issue-per-nit churn are rejected. Paired `CF-QA-005`
  fixtures guard both material-first execution and the no-reflexive-deferral
  case. Blocked work now advances only through changed evidence or a safe
  outcome-preserving strategy; the operator is asked only for a real external
  dependency or owner decision, while deterministic and safety gates remain
  non-bypassable.
- **Duo execution is now capability-routed per task (ADR-0035).** Independent
  Claude+Codex discovery, Claude-led design, versioned joint approval, native
  interactive transport, evidence gates, and integrated Claude judgment remain
  mandatory. The host now records each task's producer and cross-lineage
  reviewer from verified task fit, tools/context, independence, routing,
  resources, and observed native usage signals; a seat/lineage reassignment
  invalidates approval. Explicit host/peer/worker roles prevent nested duos,
  unverified workers are unavailable rather than guessed, and units authored
  by the Claude judgment primary receive independent Codex review without
  calling the primary's integrated judgment self-independent.
- **Reviews and proactive discovery now act by materiality (ADR-0034).**
  Models still search broadly, but substantiate candidates and lead with
  consequential strategic, architectural, structural, correctness, security,
  robustness, operability, and meaningful edge/error concerns. Severity stays
  separate from confidence and remediation effort; repeated small symptoms may
  form one systemic finding, while cosmetics remain minor and non-blocking.
  Evidenced out-of-scope material risk is escalated or routed to one tracked
  item without silent scope expansion or external mutation. Paired `CF-QA-005`
  cases guard ordering, approval with nits only, systemic diagnosis,
  effort-neutral severity, CVSS-aligned security vocabulary, and proactive
  routing without issue farming.
- **Web UI verification now routes browser mode and evidence by claim.**
  Routine deterministic Playwright E2E may run its browser headless while the
  Claude/Codex seats remain native interactive sessions. Behavioral assertions,
  same-environment visual comparisons, console/network evidence, and bounded
  failure traces are kept distinct; screenshots and automated accessibility
  checks are not treated as complete proof. Headed mode is reserved for claims
  that materially need live rendering, browser chrome, or debugging, and
  Computer Use remains a fallback outside the controlled page. A `CF-QA-002`
  canary guards this distinction across future model bindings.
- **Catastrophic-action protection is cross-platform and non-relaxable
  (ADR-0033).** The deterministic shell guard now covers Linux/WSL2, macOS, and
  native Windows Bash/PowerShell events; blocks protected-root deletion plus
  destructive disk, recovery, and system-permission operations; and cannot be
  downgraded through project policy. Common privilege, shell-command, and
  environment wrappers cannot bypass the classifier, while equivalent
  task-scoped project paths remain autonomous. Model agreement and automatic review are
  explicitly not human authorization. Secret-store denies now reach Claude's
  OS-sandboxed subprocesses. CodeFlow adds a native Windows x64 artifact,
  PowerShell installer, elevated Codex sandbox default, Windows build/test
  lane, and configurable test-command shell with dependency-free native
  defaults; WSL2 remains the required route
  for Claude work that needs OS-enforced containment. A release checklist now
  makes source/security gates, native platform and installer canaries,
  harness/model qualification, public-network installation, and rollback
  evidence explicit before downstream Agent OS work begins.
- **Adaptive test setup is safe and release-complete (ADR-0031).** Existing
  populated or malformed configs are preserved unless a reviewed template is
  explicitly applied with `--replace`; malformed configured pre-push gates now
  violate instead of skipping. `codeflow test setup` can list/apply templates
  embedded in the binary and append monorepo targets, while automatic detection
  remains root-only. Setup no longer emits dormant structural rules, doctor
  warns on legacy blocks without enabling the parked validator, and the schema
  now states the actual `CI` and quick/essential/full contracts; configs with
  empty mode maps or non-public mode names now fail validation.
- **Substantial prose now has a contextual editorial gate (ADR-0032).**
  Standard/full scaffolds gain a mirrored on-demand `cf-editorial-review` skill
  for documentation, ADRs, proposals, release notes, PR narratives, operator
  communications, and user-facing copy. It preserves technical meaning and the
  consuming project's documented voice, removes unsupported certainty,
  sycophancy, inflation, and obstructive formatting, and never invents a
  persona. The always-loaded contract gains only the voice hierarchy; detailed
  smells remain progressive disclosure. Six `CF-OUT-002` cases protect
  technical prose, operator updates, voice, PR formatting, contextual emoji,
  and legitimate punctuation/terms/lists. No Vale, AI detector, or lexical
  blacklist is added.
- **Right-sized design and code are now a blocking duo gate (ADR-0030).**
  Both seats must approve design proportionality; every routed producer
  first-verifies the smallest coherent, idiomatic change, the other lineage
  reviews it independently, and the directly invoked Claude judgment primary
  owns the integrated quality verdict. Speculative features, abstractions,
  configuration, dependencies, compatibility paths, dead code, and other
  complexity without a current requirement or evidenced risk yield
  `changes_requested` even when tests pass. The same gate rejects brittle
  under-design: duplicated business rules, unexplained hard-coding, swallowed
  errors, missing accepted edge cases, or one-off UI that bypasses an existing
  design system. Paired regression fixtures test both directions without
  treating raw line count or a framework pattern as a quality target. A context
  canary distinguishes disposable experiments from durable multi-team systems,
  requires clarification when that distinction is material, and uses safe
  reversible defaults rather than project size as an architecture rule.
- **Primary model seats now start at high and escalate by evidence (ADR-0028).**
  Cross-harness calls still target Fable and GPT-5.6 Sol (or their strongest
  supported successors) as the two independent reasoning seats. High is the
  default; xhigh is reserved for defined complexity, ambiguity, security,
  long-horizon, disagreement, or failed/stalled-high triggers. Fable owns
  Opus medium/high tool-operation routing, and Codex owns any verified native
  Sol-class medium/high worker routing without transferring either primary
  seat's judgment, approval, implementation, or verification responsibility.
  Codex project settings pin high as the fallback, while Claude-hosted plugin
  turns pass high/xhigh explicitly so a user-level default cannot silently
  change the observed peer binding.
- **Claude can use trusted native tools that require host state (ADR-0029).**
  The fail-closed sandbox remains the default, but Auto may classify one
  unsandboxed retry after a sandbox-boundary failure for a trusted installed
  tool such as the official Codex plugin. This avoids granting arbitrary Bash
  write access to `~/.codex`; destructive, privileged, secret, credential, and
  private-network controls remain in force, and arbitrary unsandboxed commands
  remain outside the workflow contract.
- **Model-effort comparisons now prove the binding and isolate the variable.**
  The evaluator can record harness-observed model/effort evidence and fixed peer
  seats, reject configuration drift outside the declared experiment variable,
  recompute raw results safely, report latency/token/cost distributions, and
  block promotion on any case regression, incomplete run, validity flag, or
  missing identified human approval. Existing protocol-conformant schema-version
  1 results remain valid when they are not used for strict promotion comparisons.
- **Coverage scope must have a measurable denominator.** Configuration now
  rejects the former `changed_files` scope because an invalid base ref could
  make it measure an empty file set and pass vacuously. Migrate affected rules
  to `per_file`, `per_package`, `per_module`, or `global`.
- **Harness settings now close the remaining credential and destructive-action
  gaps (ADR-0026).** Codex explicitly selects full public subprocess networking,
  denies high-confidence workspace key/certificate files plus its raw auth
  store to sandboxed subprocesses, and pins the built-in secret-bearing
  environment filter. Claude removes raw Anthropic, OpenAI, and AWS credentials
  from sandboxed Bash, protects transcripts, memory, session state, settings,
  and auth caches with narrow home-directory denies that leave the official
  plugin runtime readable, and asks before restore, common checkout-discard,
  force-push, flag-based remote-delete, prune/mirror, forced local-branch
  reset/move, and delete forms.
  Protected-branch hooks remain the backstop for deletion-refspec syntax that
  Claude's permission grammar cannot safely express. Public research, brokered
  tools/MCPs, Auto-at-CLI scope, and loopback UI testing remain available.
  Codex's automatic reviewer is a reviewer subagent, so consumers that require
  a human for every sandbox escalation must select `user` in the project or
  launch override and enforce it through managed requirements where available.
- **Linked worktrees no longer rewrite write-once document baselines.** Existing
  non-JSON user-owned files now keep their original shipped baseline and
  manifest hash, so a different worktree directory name cannot create unrelated
  scaffold drift. A missing baseline still self-heals from the current scaffold
  without touching the live file; newly adopted files and schema-versioned JSON
  keep their existing update behavior.
- **The Claude+Codex duo is host-neutral and evidence-gated (ADR-0023).**
  Claude Code hosts through the official Codex plugin; Codex App/interactive
  CLI hosts through a task-scoped interactive Claude CLI in tmux. Both models
  independently research/analyze/plan and Claude leads design. ADR-0035 now
  routes production and cross-lineage review per task while preserving the
  selected Claude primary's integrated judgment. A versioned
  dual-approved plan, reproducible evidence ledger, scenario-first tests, an
  80% coverage floor/90% target where measurable, UI-driven validation, and
  independent security review now form one shared quality contract.
- **Reverse-lane completion no longer relies on terminal stability.**
  Task-scoped Claude Stop/StopFailure hooks and `last_assistant_message` are
  the protocol signal. The new `codeflow hook delegate-turn` handler writes an
  owner-only terminal result exactly once, permits an exact retry to re-signal,
  rejects conflicting evidence, and releases only the matching tmux waiter;
  pane capture is limited to the dedicated task session after completion or
  bounded diagnosis. Doctor now checks both directions' inspectable
  prerequisites while requiring retained interactive canaries.
- **Batch automation no longer implies cross-vendor assurance.** The seeded
  Claude workflow replaces its misleading `duo` preset with an explicitly
  `single-vendor-assurance` preset and rejects old duo/plan-align semantics.
- **Codeflow's full local gate now enforces 90% aggregate line coverage.**
  `cargo llvm-cov --workspace --summary-only --fail-under-lines 90` runs as a
  full-mode target, matching the independent CI coverage threshold.
- **Security: four enforcement-bypass fixes from the pre-release review.**
  The destructive-command guard now tokenizes `rm` instead of pattern-matching,
  so `rm -r -f /`, `rm --recursive --force /`, `rm -rf -- /`, and `rm -rf $HOME`
  are blocked, not just the exact `rm -rf` spelling. The commit-standard merge
  exemption keys off a real merge (`MERGE_HEAD`), not the subject text, so a
  one-parent commit named `Merge ...` is fully checked. `codeflow update` rejects
  a manifest `dest` that is absolute or escapes the repo with `..`, closing an
  arbitrary out-of-repo file deletion via a tampered manifest. The pre-commit
  secret scan classifies each assignment by its own value, so a placeholder word
  in a comment no longer suppresses the first live quoted credential later on the
  line. Subsequent pre-release slices closed the additional destructive-command
  spellings and shell wrappers, scaffold symlink traversal, and vacuous
  coverage-exception handling found by the second pass. The shipped scaffold's
  accepted policy remains configurable and defaults dependency/security review
  to `warn` (ADR-0016); this repository now hardens both keys to `block` after
  triage. Only `secret_scan` is never relaxable in the shared product policy.
- **Codeflow's own Rust verification now includes format and documentation
  gates.** Local `codeflow test` and the independent CI Rust job both enforce
  `cargo fmt --check` and warning-free rustdoc alongside tests and clippy; the
  parity guard compares the complete Rust command set.
- **Dependency security is blocking in this repository.** The project-owned
  `git.security_review` and `git.dep_audit` levels are `block`, while the
  consumer scaffold keeps ADR-0016's configurable `warn` default.
- **Coverage thresholds now fail the test gate.** A configured per-file
  coverage threshold that a measured file misses fails `codeflow test --mode
  full` and the integrate gate, instead of being collected and silently
  ignored. A run with no coverage data recorded stays informational.
- **PR bodies now demand test evidence and digestible bullets.** The shipped
  PR template's `Verification` section becomes `## Testing` — required for any
  code change, carrying pasted test-summary output, the coverage number, the
  new tests added, manual/e2e evidence, and a plain "not tested" statement
  ("tests pass" as prose is a claim, not evidence). Every section is short
  one-line bullets — no paragraph-walls. The rule ships in the template, the
  AGENTS contracts (full and minimal), and `cf-ship`.
- **Enforcement is the floor; the tiers scale project-management (ADR-0019).**
  The `--minimal` tier now installs the complete four-plane enforcement floor,
  not just the pre-commit secret scan: the `commit-msg`, `pre-push`,
  `pre-merge-commit`, and `reference-transaction` git hooks, the scaffolded CI
  workflow (`codeflow-ci.yml`), the in-session `git-guard`/`exec-guard` +
  orient/summary hooks (`.claude/settings.json` and the `.codex/` starter), and a
  new lean `CLAUDE.md` all moved into the minimal tier alongside the armed policy
  it already shipped. `--standard` and `--full` are unchanged; they still add the
  method (cf-* skills, reviewer agents, the pipeline), the traceability spine, and
  project-management on top. The change is additive — nothing is removed from any
  tier.
- **Existing `--minimal` installs gain the enforcement floor automatically on
  their next `codeflow update`.** The update reconciliation installs manifest
  entries that are in-tier but missing on disk, so an old-minimal repo's next
  update adds the moved hooks, CI, settings, and Codex starter and records them —
  no re-init required.
- **The original commit standard is restored and block-enforced (ADR-0020).**
  The subject description is capped at 50 chars and the whole subject line at 72,
  and a commit body is again only `-` bullets (at most 3, each ≤ 72 chars) plus
  an optional `BREAKING CHANGE:` footer — a prose "story" body is now a blocked
  mistake. The rules ship armed at every tier via five new `git` policy keys
  (`commit_desc_max_len`, `commit_subject_max_len`, `commit_body`,
  `commit_body_max_bullets`, `commit_body_bullet_max_len`), added to an existing
  `policy.json` with their defaults on the next `codeflow update`.
- **A contract-surface tripwire nudges breaking-change discipline (ADR-0020).**
  A new `git.breaking_watch_paths` key (path globs, default empty) makes the
  commit-msg check — and `codeflow ci`, which reuses it — emit a WARN (never a
  block) when a commit touches a declared contract surface without a `type!:`
  subject marker or a `BREAKING CHANGE:` footer. Detection of a break stays a
  judgment call; the glob only prompts a confirm.

### Added

- **Bounded interactive review documents (ADR-0049, ADR-0050, ADR-0052).** Standard/full
  scaffolds gain the cross-harness `cf-present` skill and managed public
  document, primitive-token, and history schemas. The new `codeflow present`
  surface opens, updates, lists, resumes, exports, closes, and clears immutable
  local review sessions and delivers stable feedback envelopes at least once.
  One loopback-only authenticated service and a CodeFlow-owned isolated browser
  profile render a closed accessible block catalog with light/dark utility
  modes, inert HTML sandboxing, strict optional project primitive tokens, and
  self-contained read-only export. Versioned state is owner-private, project-
  keyed, and quota bounded; browser-owned profile/cache and small runtime
  controls use a separate derived owner-private root. Cleanup is identity-
  scoped; event recovery uses one bounded
  opened handle, diagram count/source/enhancement are capped, and native
  adapters use trusted platform paths, exact process identity, a shared
  allowlist-only child environment, creation-only Windows ACL hardening, and
  read-only owner/DACL verification. No daemon, remote viewer, product UI
  framework, or documentation portal is introduced. Native-path project keys,
  serialized creation quota enforcement, collection cardinality, versioned feedback
  resolution, exact re-anchoring/visible orphan states, and fail-closed orphan
  process recovery keep the bounded contract explicit. Native platform and
  browser qualification remains the explicit CAP-016/TSK-007 release boundary.
  All durable growth now reserves capacity before publication under one
  project-to-session-to-runtime-control lock order, while exact retries and
  cleanup remain usable for legacy over-quota state. Exact accepted and terminal
  feedback retries converge without growth; retention recomputes after each
  eviction; selected cleanup reports a retained named session while remaining
  isolated from unrelated state; interrupted creates, atomic temporaries, and
  trash recover only from exact names plus matching transaction proof; and relative Unicode export remains
  create-new and owner-private. One strict feedback ledger rejects impossible
  transitions; browser cleanup re-qualifies identity before forced escalation;
  exports are owner-private from creation; and browser limits mirror the
  server's note, text, selector, and payload bounds. Browser launch is serialized
  around one consumed record per attempt, reused PIDs take bounded exact-marker
  recovery, Windows proves real profile-resource release without assuming a
  POSIX lock file, every Windows append/lease file is private at creation, and
  Unix state-root environment paths cannot resolve into the worktree.

- **Transport-neutral durable delegate lifecycle (ADR-0036).** New
  `codeflow delegate init|arm|wait` commands and a schema-v2
  `hook delegate-turn --state-dir` mode drive a delegated harness turn through
  durable owner-only records — ready, armed, accepted, terminal — with SHA-256
  prompt binding, one outstanding turn, deterministic terminal correlation,
  and durable poisoning for session restarts, interrupts after acceptance,
  and ambiguous retries; a duplicate or digest-mismatched prompt submission
  is instead blocked (hook exit 2) with run state preserved. The binary
  never launches a harness or delivers a prompt; the host keeps transport,
  and the current event adapter is Claude hooks. Schema-v2 waiting is
  file-polled and tmux-free, while the legacy `--result` mode is
  byte-compatible and unchanged. State lives outside Git
  worktrees, carries digests instead of prompt text, caps raw hook input before
  parsing, and fails closed on native Windows (use WSL2). ADR-0037 narrows the
  transportable prompt boundary to non-empty canonical UTF-8 text with
  internal LF, no terminal line break, and no other control characters, rejected
  before turn creation, and
  pins a bounded paste-to-Enter settle with only one diagnosis-proven retry.
  `codeflow doctor`
  gains a thirteenth,
  Fail-severity `delegate-roundtrip` check that runs the installed binary
  through the full synthetic lifecycle — rebuild and reinstall the CLI
  (`cargo install --path crates/codeflow-cli`) before it can pass.
  The dated PR1 canary record covers the active Stop-hook set, a Unicode
  normalization case, live `prompt_id` binding, AskUserQuestion, and
  permission-response routing on the available macOS arm64 host. The reusable
  sibling-hook rejection procedure, full fake-TUI stress matrix, and broader
  native-platform evidence remain PR2/release gates.
- **Native-interactive model/harness qualification (ADR-0027).** Standard/full
  scaffolds gain `/cf-evaluate-model`: stable requirement-to-source-to-case
  traceability, balanced regression/capability cases, exact disposable fixture
  materialization, expected-versus-observed scoring, repeated full trials,
  baseline comparison, and marker+run-ID-gated cleanup. Subject models remain in
  supervised native Codex or Claude sessions with their actual tools; no
  headless model runner, CLI subcommand, CI model call, hard token-deletion
  gate, or generic cleanup surface is introduced.
- **A lazy PR body now fails CI mechanically.** When `codeflow ci` is given a
  PR/MR body, it checks the body's structure against three new `git` policy
  keys: `pr_sections` (level, default `block`) governs the check;
  `pr_required_sections` (default `["Summary", "Changes"]`) are headings every
  PR body must carry with real content — a section holding only template
  comments and bare `-` bullets counts as missing; `pr_code_sections` (default
  `["Testing"]`) are required only when the commit range touches non-docs
  files (docs-only = every changed path is `*.md`, `*.txt`, `LICENSE*`,
  `docs/**`, or a `.github` template — anything else, or a range whose files
  cannot be listed, counts as code). Leftover template placeholders — the
  paste-your-output stub, table rows of empty cells, bare `- CAP-`/`- EPC-`
  bullets — draw a warning naming their line, never a block. A run without a
  PR body skips the check, so local `codeflow ci` is unchanged; an existing
  `policy.json` gains the three keys with their defaults on the next
  `codeflow update`.
- **`codeflow policy explain` / `policy show` — the policy file is fully
  discoverable from the binary.** `explain` renders the complete
  `.codeflow/policy.json` key schema — every key's type, default (rendered live
  from the built-in defaults), valid values, purpose, and sharp edges (e.g.
  `allow` and `off` are both inactive levels) — grouped top-level/git/security;
  `show` prints the EFFECTIVE policy: each key's current value, whether it comes
  from the project file or the built-in default, and a loud flag on invalid
  values. Consumers get only the binary, so both need no source access; the
  schema registry is pinned to the policy struct's serde fields by a
  drift-guard test, so a new key cannot ship undocumented.
- **Strict `policy.json` validation — invalid config fails loudly, never a
  silent default-revert.** Malformed JSON, an unknown key, a wrong-typed value,
  an invalid enum value, or an unparseable `commit_ticket_pattern` regex is now
  a hard error naming every offending key, its value, and the valid set (e.g.
  `invalid value 'worn' for git.commit_ticket_required; expected one of: off,
  warn, allow, block`) — surfaced at the commit-msg git hook (exit 1),
  `codeflow ci` (exit 2, nothing verified), and `codeflow validate` (exit 1).
  Previously one invalid value made the whole file fail-parse and silently
  reverted EVERY key to the built-in defaults — including keys a consumer had
  hardened past them. The enforcement loaders keep their fail-safe fallback;
  the loud check is an explicit pre-check at those three surfaces.
- **Opt-in footer trailers and required footers, strict by default (ADR-0020).**
  The commit body stays bullets + a `BREAKING CHANGE:` footer only — every other
  trailer blocks — but a project can now open specific escape hatches via
  `policy.json`, all empty by default: `git.commit_footer_tokens` *allows* named
  trailers (e.g. `Signed-off-by`), and `git.commit_required_footers` *requires*
  them on every commit (e.g. DCO sign-off). Deliberately no populated default —
  in an agent-driven repo every default-allowed trailer is a slot an agent fills.
  Even when `Co-authored-by` is opted in, the `ai_attribution` rule still blocks
  an AI value; a human co-author passes only when the token is opted in.
- **Opt-in ticket references with an allow-vs-require split (ADR-0020).**
  `git.commit_ticket_keys` (default empty) *allows* ticket trailers (e.g. `Refs`,
  `Closes`); `git.commit_ticket_required` (default `off`; `warn`/`block`) makes a
  matching ticket *required*; `git.commit_ticket_pattern` (e.g. `^PROJ-\d+$`)
  constrains the value — a present-but-malformed reference blocks even when
  optional. Merge/revert/fixup commits are exempt; the git hook and `codeflow ci`
  enforce it identically.

- **Two working principles in both the minimal and full agent contracts.**
  *"Think independently — not a yes-man"*: a request, opinion, claim, or proposed
  approach — the operator's included — is owed analysis and evidence, not
  agreement; the operator still makes the final call, but agreement without
  examination is a failure mode, not deference. *"Think in depth, not at the
  surface"*: chase the implication chain ("and therefore? …") to the fundamental
  that decides the matter, and trace how each order ripples across the related
  domains, not just the immediate area.

### Fixed

- **Brownfield setup preserves the consuming project's decision history.**
  Init and update no longer add the starter stack `ADR-0001` when an existing
  repository already has ADRs. Test setup now installs the JSON schema beside
  generated `.codeflow/test-config.json` files, uses a correctly relative
  `$schema` reference, and repairs a missing schema without replacing a
  populated project configuration. Repositories initialized by an affected
  prerelease build should delete its duplicate starter ADR once; subsequent
  updates leave it deleted. Previously populated test configs are intentionally
  not rewritten; regenerate one to adopt the corrected `$schema` reference.
- **Public contribution and security guidance is release-neutral.** The
  contributor path now names the complete repository gate, including coverage
  and model-evaluation contracts, and the security policy supports the latest
  released major line without going stale at the v3 cut.
- **CI verifies security-tool downloads before executing them.** The shipped
  workflow and CodeFlow's own perimeter pin the official SHA-256 digests for
  Gitleaks and OSV-Scanner, fail closed on a mismatch, and retain the exact
  release versions already validated by the repository.
- **Auto-detected test configs now run with each stack's declared baseline
  tools.** Rust no longer assumes a project-defined nextest `full` profile;
  Node, Go, and Python no longer silently require optional report or coverage
  plugins that detection did not prove were installed. Generated targets use
  conservative native commands and leave richer reports and coverage to
  project customization. The empty-stack message also stops recommending an
  unimplemented `--add-target` flag, and coverage output now states honestly
  that configured thresholds affect the gate verdict.
- **Dependency advisories and maintenance debt.** `anyhow`, `git2`, and
  `quick-xml` move to versions that clear the active RustSec advisories; the
  unmaintained `serde_yaml` parser is replaced by the maintained
  `serde_yaml_ng` continuation behind the same source alias (ADR-0022).
- **Test code no longer mutates process-global environment variables from
  parallel unit tests.** CI detection is injected into the runner tests, and
  child Git-environment removal is verified through `Command` construction,
  eliminating the Rust-2024-unsafe `set_var` / `remove_var` calls and the race
  they represented.
- **Public API documentation builds warning-free.** Broken intra-doc links in
  the hook and policy modules and one redundant CLI link are corrected; the new
  rustdoc gate prevents regression.
- **Live reviewer definitions match the shipped scaffold sources.** The
  repository's `cf-reviewer` tier guidance and `cf-security-reviewer` CI posture
  now carry the same corrected doctrine as newly initialized projects.
- **The full-history secret scan ignores one reviewed synthetic fixture by its
  exact fingerprint.** The historical line demonstrated scanner behavior and
  contained no credential; `.gitleaksignore` suppresses only that immutable
  finding rather than weakening a rule.

<!-- codeflow:legacy-group-end -->

## [2.1.0] - 2026-07-12

### Added

- Cross-harness skills: the `cf-*` skills install to `.agents/skills/` (read by
  Codex) alongside `.claude/skills/`, so one skill set serves multiple coding
  CLIs. Claude Code merged custom commands into skills (v2.1.101); codeflow now
  ships skills only.
- The commit-msg gate flags a mis-cased `BREAKING CHANGE:` / `BREAKING-CHANGE:`
  footer, so a breaking change is never silently downgraded to a minor bump.

### Fixed

- `codeflow update` no longer silently discards merged-in user edits to a
  managed file on the *next* update. After a clean 3-way merge the manifest now
  records the pristine shipped hash (restoring the invariant `recorded ==
  hash(baseline)`), so a merged file stays classified user-modified and is
  re-merged rather than overwritten with the shipped version.
- `codeflow update` reconciles orphaned managed files: an artifact removed or
  renamed upstream (e.g. a command that became a skill), and its baseline and
  manifest record, is pruned when unmodified instead of lingering and colliding
  with its renamed replacement. User-modified and user-owned files are never
  deleted (ADR-0011).

### Changed

- Shipped scaffold content and documentation corrected for the commands→skills
  rename and for install/enforcement accuracy ahead of the public release.

## [2.0.0] - 2026-07-03

2.0.0 is a complete Rust rewrite of codeflow. The 1.x line (a shell/Node tooling
set) shares no code with it and is preserved at the `v1-final` tag.

### Added

- Single `codeflow` binary (crates `codeflow-core` + `codeflow-cli`) with an
  embedded scaffold, installed into any repo via `codeflow init`.
- Policy-driven git enforcement across four planes — git client hooks, an
  in-session PreToolUse guard, CI, and remote branch protection — all reading a
  single `.codeflow/policy.json`.
- Scaffolding with three ownership classes (managed, managed-region,
  user-owned), 3-way-merge `codeflow update`, and version-skew detection.
- Knowledge model: capabilities registry, ADRs, epics/specs, an automatic
  ledger, and `codeflow recall` full-text search.
- Composable pipeline workflow (build → independent review → verify) and
  cross-vendor delegation (`cf-delegate` / `cf-consult`).
- CLI surface: `init`, `update`, `test`, `validate [--docs]`, `status`,
  `recall`, `orient`, `doctor`, `integrate`, `remote`.
- cargo-dist release pipeline with prebuilt binaries for macOS (arm64/x64) and
  Linux (x64) and a shell installer.

[Unreleased]: https://github.com/sathyassn/codeflow/compare/v3.0.0...HEAD
[3.0.0]: https://github.com/sathyassn/codeflow/compare/v2.1.0...v3.0.0
[2.1.0]: https://github.com/sathyassn/codeflow/compare/v2.0.0...v2.1.0
[2.0.0]: https://github.com/sathyassn/codeflow/releases/tag/v2.0.0
