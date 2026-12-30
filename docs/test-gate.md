# Test gate selection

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
| `--would-run` | Names the targets a run in this mode would execute here and runs none, with exit code 3 when there is none. A disabled target never counts, and one with `ci_skip` counts only outside CI. The managed GitHub workflow asks this after the setup hook and before it chooses the short tests; an error in the answer fails the check |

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

### Where evidence is written

A run writes its record and each target's logs and report copies into
`<target>/codeflow-gate/<run id>/`, and a full run with a revision copies
that folder to `~/.codeflow/gate-runs/<repo>/<run id>/`. The record,
`run.json`, holds in `started_at` the UTC time the run started (RFC 3339;
records written before 4.4.0 have none) and lists in `outcomes` every target the run was given with its
`name`, `state` (`passed`, `failed`, `stalled`, `timed_out`,
`cleanup_incomplete`, `not_run`, `skipped_in_ci` or `skipped`) and
`duration_ms`; its `results` hold each run target's exit code and captured
output. A gate that fails before a target runs adds a `(gate)` entry with
its error and lists each scheduled target as `not_run` with that error.
Targets outside an `--only` selection are not listed. The managed
GitHub workflow uploads the record as an artifact after every gate, pass
or fail, so a hosted run's results can be read through the GitHub API. Every one of these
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

### Requiring a gate grant for full runs

A project or host can require a grant before `codeflow test --mode full`
starts. Either source turns the requirement on, and neither turns off the
other:

- `require_gate_grant = true` under `[testing]` in `.codeflow/project.toml`;
- `CODEFLOW_REQUIRE_GATE_GRANT=1` (or `true`) in the environment.

`CODEFLOW_GATE_GRANT_FILE` names the grant, by absolute path. The path is
never read from the repository. The grant is one JSON object with exactly
these fields:

```text
{ "version": 1, "mode": "full",
  "commit": "<the 40- or 64-hex HEAD commit id>",
  "expires_at": <Unix seconds> }
```

When a grant is required, the run is refused with exit 1 before it takes a
gate lock or starts a target unless all of these hold:

| Check | Refusal names |
|---|---|
| `CODEFLOW_GATE_GRANT_FILE` is set to an absolute path | the variable |
| The grant is outside the repository being gated | the path |
| It is a regular file, not a symbolic link, of at most 4096 bytes | the path and read error |
| It parses with exactly the four fields, `version` 1, `mode` `full` | the malformed or wrong field |
| `commit` equals the repository's `HEAD` commit | both commit ids |
| `expires_at` is in the future and at most 24 hours away | the age or the excess |

A requirement the gate cannot read also refuses: a project file that does
not parse, a `[testing]` value of the wrong type, or a
`CODEFLOW_REQUIRE_GATE_GRANT` value other than `1`, `true`, `0`, `false` or
empty. Quick and essential runs never read a grant, and with no
requirement a full run behaves as before.

The check binds a grant to one commit and a short lifetime; it does not
authenticate who wrote the grant. Whoever issues grants keeps them in a
folder the gated session cannot write. The check runs inside
`codeflow test`, so it governs that command only; `codeflow integrate` and
a target command run directly are outside it.

## Technical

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
| `cleanup_records_seconds` | Time allowed for the update of the run's lock records after the target ended, default 60 seconds, from 1 through 3600. It counts from the start of that update, so the steps before it never use it up |
| `cleanup_incomplete` | `warn` (default) or `block`. When the test passed, its exit status was read as 0 and its processes ended, but the record update did not finish in `cleanup_records_seconds`: `warn` keeps the target passed with the mark "clean-up not complete", which names the process group and target that are left; `block` fails the target. A failed test stays failed, and a target whose exit status was not read is "not confirmed", never passed |
| `stall_timeout_seconds` | Heavy-target inactivity window, default 300 seconds. Early stalls require valid scoped CPU accounting; otherwise the run explicitly uses its ceiling |

`timeout_seconds` and `stall_timeout_seconds` accept integers from 1 through 4611686018427386 seconds.
The loader and schema reject zero, fractional values and values beyond that
bound. A stall window greater than the ceiling is valid; the ceiling wins.
New stdout/stderr or increasing scoped CPU counts as activity. Process
existence alone does not. Repeating logs and computing loops cannot extend
the absolute ceiling. Every five minutes an unfinished heavy target prints
tests done (or unknown) and CPU state; these gate-generated lines do not
refresh its activity deadline.

A limit has to be at least twice the longest measured time. When a target ends
by itself and used more than half its limit, the run prints
`warning: target '<name>' ran for N s and its limit is M s` with the
`timeout_seconds` that clears it. The run judges the time it has just measured
and reads no earlier record. The verdict and the exit code do not change.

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

### The push set

The `pre-push` hook runs the push set: `codeflow ci` over the pushed range,
and the release preflight where the project adopted it. It runs no test-config
target and no `codeflow validate --docs`, so a push is a backup; cite
`codeflow test --mode quick` when the pull request is made ready. It is
controlled by `git.test_gate_on_push`, which this repository sets to `block`:

| `git.test_gate_on_push` from 4.4.0 | What happens |
|---|---|
| `warn` | Rules at `block` by default stop the push too; setting a rule to `warn` on the destination's default branch lowers it everywhere (commit hook, `codeflow ci` and hosted check), not only at push. |
| `off` or `allow` | At `off` or `allow`, `codeflow ci` over the pushed range still runs and its rules at `block` refuse; the release preflight does not run then. |

- The range is bound to what is pushed.
- An existing protected or `integration/` branch starts at its advertised tip.
- A branch with a declared target starts at the merge base with that target's
  advertised tip, read from the task record.
- The hook names what it left to CI, such as an unresolved range.

### Reporting checks and test runs

- `codeflow report checks` reads the same refusals ledger as `codeflow report
  ceremony` (default: last 14 days, or `--since` and optional `--until`) and
  aggregates existing local gate test run records (`target/codeflow-gate` and
  `~/.codeflow/gate-runs`), deduplicated by `run_id`. For each rule, ordered
  most frequent first, it reports stop counts, whether stops came from a hook
  or a guard, and repeats of the same rule within ten minutes. Harm prevented,
  last real find and whether a stop was right are always shown as `not known`.
  `--json` emits the versioned `checks/v1` document, where every unjudged or
  never-recorded value (including stop counts when recording never began, and
  test run counts and time when no record exists) is `"not known"` in the field
  itself and only `window.until` may be `null`. The command is read-only,
  uses no network, never prints command text, paths or messages from the log,
  reports empty logs, recording that began inside the window and broken lines
  in words, and exits 0 regardless of what it finds.
  - `--json` is valid JSON for every value: a hidden character in a rule or a
    plane is written as a JSON `\u` escape.
  - Only the marker that recording began dates the start of the refusals
    log for this report. A log with refusals but no marker reports
    `partial`, with `recording_since` `"not known"`, and its counts are a
    floor. `codeflow report ceremony` keeps dating the log from its
    earliest valid event.
  - A refusal whose rules are missing or damaged counts as a stop under the
    rule `rule not named`.
  - Each ledger file is read only when it is a regular file of at most
    64 MiB, never through a link and never waiting on a pipe or device;
    otherwise the log is reported unreadable. A line that is not valid UTF-8
    counts as one broken line and the rest is read.
  - The day of a test run is the `started_at` time the gate writes into
    `run.json`, never the file's time. A record without a valid
    `started_at` (older records, a broken value or a time in the future) is
    left out and counted in `test_runs.day_not_known`.
  - A run with a verdict but no target durations makes the time
    `"not known"`, in the total and in its mode's `duration_ms`.
  - A `--since` or `--until` that is no calendar date, or lies outside 1970
    to 9999, is refused with a message that names it (exit 2).
