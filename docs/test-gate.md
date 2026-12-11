# Test gate selection

## Findings

Before the named-resource change (TSK-1010, base `5405cdb1b`), heavy
admission takes a shared legacy fence and a shared host lock in each lock
directory, then the first free numbered slot. Each slot records one run;
the host has a set of occupied slots, rather than one gate holder.
`GateLock` releases its admission and clears its slot record on drop.
See `gate_guard.rs`, `acquire_gate_lock` and `GateLock::drop`.

A host-exclusive target releases this process's shared host locks and
takes them exclusively, waiting within `heavy_wait_seconds`. Its drop
clears the exclusive records, releases the exclusive locks and retakes
the shared locks. A refusal to admit heavy work prints the recorded
exclusive holder; an exclusive target that exhausts its wait prints the
wait duration and lock path. Output leases lock sorted output names and
wait within `timeout_seconds`; their refusal prints the output and lease
path, without a holder. Neither path records structured wait metadata in
`run.json`. See `hold_host_exclusive_in`, `take_host_shared` and
`runner::evidence_leases`.

## Concept

Every gate run executes every eligible target of its mode, unless `--only`
limits it to named targets. No local run record earns selection credit
(ADR-0089): the records under `~/.codeflow/gate-runs` and the build folder
can be written by any process of the user, an agent session and the
candidate's own tests included, so a record cannot prove that a check
passed. Records are reports: pull requests cite their run ids, and nothing
in CodeFlow reads one to decide what runs.

## Architecture

| Control | Behavior |
|---|---|
| `--since <rev>` | Accepted and narrows nothing; the output says so |
| `--all` | Executes every eligible target; landing candidates use this control |
| `--only <targets>` | Executes named targets and their prerequisites; never creates complete gate evidence |
| `--config <path>` | Reads the targets from that file instead of `.codeflow/test-config.json`, with no fallback to it or to stack detection; evidence binds to that file's bytes. A missing path, a symbolic link, or a file that is not regular or readable is refused before any target starts. CI can use it to run a trusted copy of the config against a candidate checkout (TSK-1020) |
| No selection flags | Executes every eligible target of the mode |

### A run with no comparison base

A run without `--since` on a branch with no task (`plan/`, `chore/`), on a
detached head, or on a task with no declared target has no comparison base.
It runs every target and prints `every target: local narrowing is
unavailable, since no local run record earns selection credit (ADR-0089)`.
A run given `--since <rev>` prints the same reason after `--since <rev>
narrows nothing`. Nothing in the output recommends `--since`, because it
cannot narrow a run. An unknown, renamed or deleted path, or a changed
config digest, also runs every target.

The pre-push hook runs no quick target (TSK-449), so cite
`codeflow test --mode quick` when the pull request is made ready. A run
records its selection with an empty `skipped` list; a target CI skips
(`ci_skip`) is listed in `ci_skipped` and makes the run incomplete.

Credit can return only from a recorder whose identity no agent session and
no candidate test can use, such as an attestation made by hosted CI. A
same-user key, an ownership or mode check, or a home-directory lookup is
not such a recorder. Before 3.2.0 a passed, clean, complete full record of
the base tree could skip a content target; such a record, and any written
since, is read by nothing.

### Inputs and exit codes for target commands

Every quick, essential and full target command receives these informational
inputs. They never change CodeFlow's target selection or earn reuse credit.

| Variable | Value |
|---|---|
| `CODEFLOW_BASE` | Exact comparison commit, or `unknown` |
| `CODEFLOW_HEAD` | Exact HEAD commit at comparison time, or `unknown` when no comparison is proven |
| `CODEFLOW_CHANGED_PATHS_FILE` | Absolute path to this run's NUL-separated path file, or `unknown` when no comparison is proven |
| `CODEFLOW_LANDING_LINE` | A safe stable landing name from the carried task's committed `integration_target`, or the caller's informational environment hint when no task field is present (including on a detached candidate); otherwise `unknown` |

`--since` resolves once to a commit. Otherwise the base is the merge base
of HEAD and the carried task's declared landing line, resolved locally.
A shallow repository, missing task or line, unreadable diff or unresolved
revision leaves the comparison unknown. An unknown comparison never offers
a path file as complete. The schema-2 `run.json` adds a `comparison` object
with `base`, `head`, `landing_line`, `proven`, `reason` and `paths_file`;
`proven: false` records the unknown case and `paths_file` is null.

A declared landing line must be a stable work target. It cannot name the
current branch or resolve to HEAD; either case leaves the comparison unknown.
Both task fields and parent environment hints export `unknown` unless they
are stable names containing only ASCII letters, digits, `/`, `-`, `_` and
`.`. Names containing `..` are rejected. This validation also applies when
the named ref does not resolve. An explicit `--since HEAD` remains a valid
comparison request.

The file is a snapshot before targets start, inside the run's own directory.
It lists repository-relative raw Git path bytes separated by NUL, including
tracked edits and nonignored untracked paths. Names have no quoting or
escaping; newlines and non-UTF-8 bytes remain literal. A reader splits on
NUL and treats each name as data, never shell code. The file is limited to
16 MiB; a larger list leaves the comparison unknown. Environment values
require exact UTF-8: an unrepresentable file-path value stays unset.

A target exits 0 to pass. Exit 77 means `skipped, not selected`; every other
exit code fails. A skip fails the gate in every mode, including `--strict`
and a protected landing gate, and leaves the run incomplete. It blocks
dependent targets and earns no pass count, report, coverage or target
evidence. The run record lists it in `not_selected` and gives its result
the status `not_selected`, distinct from a selection skip. Hosted shard
aggregation also refuses execution credit for a skipped JUnit case.

### Where evidence is written

A run writes its record and each target's logs and report copies into
`<target>/codeflow-gate/<run id>/`, and a full run with a revision copies
that folder to `~/.codeflow/gate-runs/<repo>/<run id>/`. Every one of these
writes, and the gate's lock files, walks from a held handle of a trusted
root and never follows a symbolic link or a Windows junction or other
reparse point at any component below it. The trusted roots are the
project folder (for `target/` or a relative `CARGO_TARGET_DIR`), the
parent of an absolute `CARGO_TARGET_DIR`, and the parent of the CodeFlow
home, so a link at the build-output folder or at the home itself is
refused. Point `CARGO_TARGET_DIR` or `CODEFLOW_HOME` at the real folder
rather than a link to it. The run record and every durable file are
created exclusively, so a name planted there, a link or hard link
included, is refused rather than written through; each target's logs and
report copies are replaced atomically, never written through a link. The
copy refuses a link, a pipe or other special file, and a file with more
than one name inside the run folder. A target's report is opened through
the same walk from the project or the build-output folder and must be a
regular file with one name; a report outside both is refused. The same
walk removes a nextest target's stale report before it runs and checks
that each declared producer output exists, so a link above either is
refused instead of followed. A refusal names the path and fails the gate;
nothing is written or removed outside the evidence folders.

The default full gate and both `codeflow integrate` modes execute every
target, as every run now does.
Integration refuses failures, skips and incomplete runs. Its existing exception
applies when no target is eligible to run in full mode: no config and no
detectable stack, an empty target list, or declared targets that are all disabled
or have no full mode. Both integration modes then land with the loud warning
`WARNING: no tests ran; this merge is NOT test-verified`. No target was skipped
using candidate evidence in this case. For an explicit landing
command, use `codeflow test --mode full --all` and require a complete run.
`--only` remains a partial run for split CI jobs and cannot be landing evidence
on its own. Summaries show executed and skipped counts and say "not complete"
when any target was skipped or nothing executed. Successful quick and essential
runs with no skips say "not full-gate evidence". `--strict` exits non-zero if no target executed or
a requested target was skipped. Explicit caller exclusions through `--only` or mode
membership are not skips and do not fail strict mode. In particular,
`--strict --all --only X` passes when its requested checks run successfully;
that split run remains incomplete as evidence for a full landing gate.

## Installed CI binary journey

The CI pin journey in `crates/codeflow-cli/tests/ci_pin.rs` archives the
candidate executable in a local release fixture with `sha256.sum`. It runs
the managed workflow's install script against that fixture through `file://`,
checks the registered installation directory, and logs the installed path
and SHA-256 digest. Its identity test compares that digest with the candidate.
The archive uses the installer's Linux asset layout and the test host's
native executable format.

The journey runs the authority checkout's own install and verdict steps.
The install runs after every head exists, and the verdict step finds
`codeflow` only in the directory the install registered. Each head commit
subject carries a value fresh for the run, so its subject and sha differ
in every run. Each case is proved by its own evidence:

- A valid head passes, and the verdict names its head and the authority
  commit.
- A head that lowers its pin to a published 1.0.0 release, a different
  executable, would install that executable if its pin were read. The
  installed file's digest is the candidate's and not the 1.0.0
  executable's.
- A head that replaces the workflow with an always-green one leaves the
  executed install and verdict scripts byte for byte the shipped
  workflow's. The verdict reports the head's workflow edit, which the
  forged step cannot print.
- A head that turns `commit_format` off would pass its invalid subject
  with itself as the authority. The authority's refusal names that
  subject and the authority commit, with the base or the head checked
  out.

Two substitution cases replace the installed file after a passing run. An
executable that prints the expected version and approves everything passes
the old version-only check and fails every case. An executable that copies
the head and authority from its arguments and prints a fixed commit-format
refusal fails, because its refusal cannot name the run's fresh subject
(TSK-365).

## Technical

### Named host resources and wait evidence

A target can declare `shared_resources: ["port:4700", "browser-cache"]`
alongside `host_exclusive`. Equal names serialize across gates and
repositories sharing the CodeFlow home. Names are case-sensitive labels
of 1 to 128 ASCII letters, digits, dots, underscores, colons or hyphens,
starting with a letter or digit. Duplicate names are ignored.

The target takes its names in a fixed order across the host and repository
lock folders. It waits up to `--wait-seconds`, whose default is zero, then
is reported not run. Unrelated names and other heavy gates continue under
the existing capacity admission. `host_exclusive` retains its existing
behavior. On Unix, a target inherits its named leases so a surviving
target keeps them after its controller ends.

Each `shared-<sha256>.record` beside its name lock contains the declared
name and the holder record. Names are hashed into filenames; they are never
interpreted as paths. An unreadable or unwritable name record refuses the
target with the cause.
The OS lock establishes ownership. A released target can leave a stale
record, which the next owner replaces under the lock.

Version-2 `run.json` records add an optional `wait` object for contended or refused
host admission, host-exclusive targets, named resources and output leases.
It contains `wait_started` and `acquired` as Unix seconds, `seconds_waited`
as a duration, and `holder: {pid, worktree, mode}`. `acquired` is null on
refusal. An unreadable or missing holder is the explicit string
`holder unknown`; an untrusted holder directory is null. When several
waits occur, `wait.events` retains every event; the enclosing fields
describe the first recorded event. Successful uncontended runs omit `wait`.
Refusal messages include the holder and request time. A gate refused
before targets start also writes a failed, incomplete local `run.json`.
These optional fields leave the existing schema-version-2 fields intact.

### Target configuration

The config is `.codeflow/test-config.json`; its editor schema is
`.codeflow/test-config.schema.json`. Existing configurations remain valid and
continue executing their targets until their dependencies are declared.

| Target field | Meaning |
|---|---|
| `narrow` | Tracked input globs; empty declarations or patterns with no tracked match cannot establish equality |
| `input_class` | `content`, `history`, `remote`, `time` or `external`; omitted means unclassified. Recorded only; no class is skipped (ADR-0089) |
| `evidence.tools` | A map from tool names to executable-and-argument arrays that report identity, such as `["rustc", "--version", "--verbose"]` |
| `evidence.environment` | A map of all relevant inherited or configured variable names to the classifications below |
| `evidence.environment_complete` | `true` records an audit of the command and everything it invokes; `false` always executes |
| `evidence.membership` | An executable-and-argument array that reports test membership, or `[]` when no membership applies |
| `evidence.covers_modes` | Other modes, `quick` or `essential`, covered by this target's full command. The command must be identical; matching membership and other dependencies are still required |
| `requires` and `outputs` | Producer relationships and their output files. A missing or changed producer output executes the consumer and its prerequisites |
| `timeout_seconds` | Base deadline, default 600 seconds. Heavy targets have a ceiling four times this value; light targets retain a fixed deadline |
| `cleanup_grace_seconds` | Time allowed after a target stops for termination, reaping and pipe draining, default 5 seconds, from 1 through 3600. On Unix a supervised process group still running at half this time is killed; on Windows the target's job is terminated when it stops. Cleanup that does not finish is a non-pass |
| `stall_timeout_seconds` | Heavy-target inactivity window, default 300 seconds. Early stalls require valid scoped CPU accounting; otherwise the run explicitly uses its ceiling |

A top-level `guards` list maps path globs to the commands that run the tests
guarding those paths, each rule as `{"paths": [...], "tests": [...]}`.
`codeflow test guards` reads the change from its comparison base to the
working tree (the merge base of `HEAD` with the task's line, or
`--since <rev>`), prints each touched path's guarding tests and each path no
rule covers as unguarded, and lists the targets the `narrow` and
`input_class` declarations would select in a mode. No run applies that
selection while ADR-0089 stands: a deletion, rename, `run_everything` path
or undeclared path would select every target, and a target that is not
`content` class, or declares no inputs, would always run.

`timeout_seconds` and `stall_timeout_seconds` accept integers from 1 through 4611686018427386 seconds.
The loader and schema reject zero, fractional values and values beyond that
bound. A stall window greater than the ceiling is valid; the ceiling wins.
New stdout/stderr or increasing scoped CPU counts as activity. Process
existence alone does not. Repeating logs and computing loops cannot extend
the absolute ceiling. Every five minutes an unfinished heavy target prints
tests done (or unknown) and CPU state; these gate-generated lines do not
refresh its activity deadline.

Windows uses its target job's cumulative CPU accounting. Linux creates a
fresh per-target cgroup only within existing writable cgroup v2 delegation,
placing the launch child there before workload execution. Its CPU counter
covers short-lived and auto-reaped work. Early stalls use that accounting
without an additional containment launcher. If the group becomes unpopulated,
a population notification occurs while the launch child remains live, or that
child leaves its group, the run reports the anomaly and uses ceiling-only
monitoring. Unreadable accounting does the same. Tests are assumed not to
migrate cgroups; an undetected migration can cause a false stall, which fails
the gate. No delegation is provisioned and no host configuration changes.
Without delegation the status says `early stall unavailable: no delegated
cgroup`. macOS is ceiling-only, an accepted 4.0.0 limitation reported as
`early stall unavailable: macOS complete descendant accounting unavailable`.
Without a cgroup, Unix confirmation uses the direct child's exit, watcher
completion and pipe EOF. An uninterruptible group member with closed pipes
can outlive those observations; this is a pre-existing known limit, not a
claim of complete kernel accounting.

A stall reports `stalled: no progress for N s (workers W of M)`. The ceiling
reports `timed out at the ceiling after S s`. Both fail the gate with target
exit 124; dependents retain the prerequisite's stall or timeout cause.
An exit first observed after the ceiling cannot pass. Termination and pipe
collection have a cleanup grace, `cleanup_grace_seconds`, default five
seconds, including a descendant that keeps a pipe open. On Unix, at half the
grace a supervised group that has not ended is killed by the gate itself, so a
slow watcher on a loaded host cannot turn a passing target into a failure. On
Windows the target's job is terminated when the target stops. Incomplete cleanup remains a failure. Target summaries
and saved `result.json` reports retain monitoring mode, deadline cause and
`termination_unconfirmed`. Once membership or population evidence becomes
uncertain, a direct-child exit, closed pipes and an empty original group do
not prove escaped descendants ended. The run retains that uncertainty and
fails with unconfirmed termination. CPU-counter unavailability alone is a
separate ceiling fallback.

Group-record bookkeeping shares the remaining cleanup deadline across its
mutex and all record locks. Deferred filesystem work is not joined after
that deadline; an unconfirmed write remains a cleanup failure. Missed writes
leave stale records conservatively; a late completion cannot turn the result
into a pass. Related task TSK-1279 retains allocation and lease
for an unconfirmed target until termination is confirmed or the gate exits.

Tool and membership probes run in the target's working directory with its
configured environment. Their output is hashed for equality. Commands that
use Git history, remote state, time or other external sources declare that
input class and always run. File extensions alone do not establish a content
audit. Declared inputs include scripts, configuration and every file read
transitively by the check.

| Environment classification | Recorded evidence |
|---|---|
| `audited_non_secret` | A digest; this classification explicitly permits equality evidence that can be tested against guessed values |
| `fingerprint` or `sensitive` | HMAC-SHA256 under an owner-only key in the CodeFlow home, outside every repository and run record |
| `unclassified` | No equality evidence; the record names the missing classification |

Environment equality evidence never stores raw values. A missing safe key
leaves the fingerprint out of the record. Key creation currently requires Unix ownership and permission
checks; native Windows records no fingerprint for sensitive dependencies. The key is
never copied into gate evidence. A variable supplied through target `env`
also needs a classification. Gate-generated environment inputs, such as the
run ID and start time, have no stable identity in a record.

Only non-empty values classified as `fingerprint` or `sensitive` suppress
raw child progress and are redacted from captured output and gate-owned report
copies. This includes configured `env` entries with those classifications.
Audited non-secret and unclassified values are left unchanged. Redaction covers
the following exact forms:

- Literal values and JSON string contents, including ASCII-only `\uXXXX`,
  HTML-safe `\uXXXX` for `&<>` with an optional escaped apostrophe, Unicode-escaped
  quotes, and every character encoded as `\uXXXX`.
- XML text entities, quoted attribute entities with a raw apostrophe or
  `&apos;`, `&#39;` or `&#x27;`, and decimal or hexadecimal numeric references
  for every character, XML text (`&<>`), XML attributes (`&<>"`) or HTML
  attributes (`&<>"'`), optionally including non-ASCII characters.
  Hexadecimal digits may be upper- or lower-case.
- URL percent encoding with `/` escaped or safe, upper- or lower-case hex
  digits, spaces as `%20` or `+`, and those forms percent-encoded a second time.
- Standard and URL-safe base64, with padding.

The gate never rewrites the tool's source report. Protection of that report and
other transformations are the producing tool's duty. Gate start and completion
messages remain visible.

The fields above are recorded as evidence in each run's record; they no
longer remove a target from any run (ADR-0089).

The evidence fields are recorded in
[ADR-0085](decisions/ADR-0085-gate-selection-requires-evidence-for-the-exact-c.md);
the withdrawal of selection credit in
[ADR-0089](decisions/ADR-0089-local-gate-runs-earn-no-selection-credit.md).

### Coverage rules and their defaults

A full run reads each target's coverage artifact and judges it by rules.
The rules come from one of two places:

```
target has a coverage block?
  no  -> nothing is measured; while defaults.coverage is not empty and the
         target is a test target, one warning names it and the missing
         producer, and its verdict is unchanged
  yes -> block sets rules?
           yes -> its own rules alone
           no  -> the rules in defaults.coverage, marked
                  "(rules from defaults.coverage)"; with empty defaults
                  the block only collects
```

- Defaults carry rules only. The producer, meaning the artifact's format
  and path and the full-mode command that writes it, is always the
  target's own `coverage` block.
- Inherited rules enforce exactly as a target's own rules do: a shortfall
  fails the gate, and so does a missing or unreadable artifact.
- A test target is one whose `runner` names a test runner (anything but
  `custom`) or that declares a test `report`.
- A `changed_files` rule needs a comparison base that standalone
  `codeflow test` lacks, so the loader refuses one in a target's own rules
  and in defaults that a target would inherit. The explicit-base changed-line
  report below supplies the separate per-line contract (ADR-0103).
- Quick and essential runs measure no coverage, so neither the rules nor
  the warning apply there.

### Changed-line coverage

`scripts/changed-coverage.py report` measures the added executable lines of
an explicit base-to-head diff. It states an 80% floor and 90% target, names
each measured line, and exits 1 below the floor. It does not alter the
aggregate gate's 90% floor or the targets selected by `codeflow test`.

The caller resolves both commits and supplies a zero-context diff and a
NUL-separated inventory of added, copied, modified, renamed or type-changed
head paths. Git's `--find-renames` must be used for both. Deleted files have
no head lines. Pure renames and deletion-only edits add no lines to measure.
A missing coverage file, an empty diff for a changed code path, or added code
with no mapped executable line fails with its cause. Headers alone do not
establish a changed set. Rust (`.rs`) is the default source scope; each
`--code-suffix` argument declares another producer's source scope explicitly.

| Caller | Comparison base | Result without a usable base |
|---|---|---|
| Pull request | event `pull_request.base.sha`; head is the tested merge checkout (`github.sha`) | Fail |
| Push | event `before`; head is event `after` | Fail, including a new branch's zero base |
| Local | explicitly supplied `--since`, resolved and passed as `--base` | No supplied base prints `unavailable: no comparison base`; nothing enforced. An invalid supplied base fails |

The report never invokes git and never infers a base. Caller-side resolution
must fail before reporting when the supplied commit is unavailable. The
TSK-1190 environment hints are informational; `unknown` is not a base and a
changed-path list does not replace the line diff. ADR-0089's selection rule
still holds.

A standalone no-base report needs no shard identity or coverage input:

```sh
python3 -B scripts/changed-coverage.py report --event local
```

It still validates the project's exemption list. A report with a comparison
base also requires the tested `--head`, `--run` and `--attempt` identifiers.

The `bind` subcommand records the tested revision, run, attempt, target,
shard number/count, format, source root and SHA-256 of the coverage file.
The consumer compares that binding with its expected inputs and the
`rust-coverage` target and coverage shard plan. A failed, stale, duplicate,
missing or unexpected shard, a digest mismatch or a mismatched roster fails.
These bindings identify bytes and attempts; they do not authenticate reports
produced by head code. The hosted job results remain necessary evidence.
LCOV `DA`, Cobertura class line records and llvm-cov function regions supply
per-line hits. The aggregate merger retains its own existing counting rules.

`.codeflow/coverage-exemptions.json` is the sole changed-line exemption list.
Its version is `1`; each entry in `exemptions` requires an exact normalized
`path`, `owner`, `reason` and `remove_when`. Empty fields, unknown fields,
duplicates, traversal and non-normalized paths are refused. The report prints
each applied exemption. The list is validated even when a local run has no
comparison base.

The operator patch under `scripts/operator/TSK-1261/` adds the report to the
coverage report job and pins its steps in the parity checker. It reports in
the Actions run summary and leaves coverage placement unchanged. Once the
line takes the planned CI-placement sync, pull requests into integration
lines have no coverage run and no changed-line report. Drafts likewise have
no coverage run. Scheduled and manual runs keep aggregate coverage without
inventing a changed-line comparison base.

### Coverage setup

`codeflow test setup` writes a coverage block for each target it detects,
only when it creates the config. The detected target's full command runs
the stack's producer, and the block sets no rules:

| Stack | Producer | Artifact |
|---|---|---|
| Rust (`cargo`) | cargo-llvm-cov | `target/lcov.info` (lcov) |
| Python (`pytest`) | coverage.py | `coverage.xml` (cobertura) |
| Node (`vitest`) | `@vitest/coverage-v8` | `coverage/lcov.info` (lcov) |
| Node (`jest`) | Jest's own coverage | `coverage/lcov.info` (lcov) |
| Go | `go test -coverprofile` | `coverage.out` (go-cover) |

cargo-llvm-cov does not create its output's folder; cargo creates
`target/` for its build while `CARGO_TARGET_DIR` is unset, so with that
variable pointing elsewhere, move the Rust path and `--output-path` under
it. `codeflow update` never rewrites the test config, and the gate's own
detection for a project with no config keeps the plain test commands. A
full gate cannot pass until the producer its full command runs is
installed, so `codeflow doctor` prints one line naming a missing producer
and the command that installs it.
