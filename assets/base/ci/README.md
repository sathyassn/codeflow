# CI templates — one binary, thin wrappers

The verification checks live in the **`codeflow` binary**, not in the CI files.
`codeflow ci` verifies a commit range and branch name against
`.codeflow/policy.json` — commit format, no-AI-attribution, no-emoji,
breaking-change footer, branch naming, and PR/MR body structure and release
claims, reusing the exact same functions the
git-client hooks and the Claude git-guard use. That makes the binary the
**single source of truth**: the CI plane can no longer drift from the hooks the
way inline shell regex did (CodeFlow ADR-0017).

Every file in this directory is therefore a **thin wrapper**: install the
`codeflow` binary the target pins, then run

```text
codeflow ci && codeflow test --strict && codeflow validate --docs
```

with the project's own setup hook, when it has one, sourced just before
`codeflow test` (see [Project setup hook](#project-setup-hook)).

Each wrapper only differs in how it discovers the commit range and branch, which
it reads from that platform's CI variables (`codeflow ci` auto-detects them):

| File | Platform | Range source (verified variables) |
|---|---|---|
| `codeflow-ci.yml` | GitHub Actions | `github.event.pull_request.base.sha` / `.head.sha` / `.head.ref`, body via `CODEFLOW_PR_BODY` |
| `.gitlab-ci.yml` | GitLab CI | target: `CI_MERGE_REQUEST_TARGET_BRANCH_SHA`, else `CI_MERGE_REQUEST_TARGET_BRANCH_NAME` fetched from the merge request's project; `CI_COMMIT_SHA`, `CI_MERGE_REQUEST_SOURCE_BRANCH_NAME`, body via `CI_MERGE_REQUEST_DESCRIPTION` |
| `bitbucket-pipelines.yml` | Bitbucket Pipelines | target: `BITBUCKET_PR_DESTINATION_COMMIT`, else `BITBUCKET_PR_DESTINATION_BRANCH` fetched from `origin`; `BITBUCKET_COMMIT`, `BITBUCKET_BRANCH` (supply the body via `CODEFLOW_PR_BODY` or `--pr-body-file`) |
| `ci-generic.sh` | anything with a working tree and full history (Makefile, other CI) | the target commit as `$1` (required) and the head as `$2` (default `HEAD`), or `BASE`/`HEAD` env; body via `CODEFLOW_PR_BODY` |

The GitLab, Bitbucket and generic wrappers pass the target and head to
`codeflow ci` explicitly. `ci-generic.sh` refuses to run without the target
commit: it never guesses it, because a pin read from the change itself would
let the change choose the binary that judges it.

## PR body checks

On recognized GitHub PR and GitLab MR events, a missing or empty body draws a
warning under the default `git.pr_sections: warn` policy, as a missing section
does; a project that sets `block` refuses both. Local and push runs can omit
it. Bitbucket's [default variables](https://support.atlassian.com/bitbucket-cloud/docs/variables-and-secrets/)
include a PR ID but no description channel. Without `CODEFLOW_PR_BODY`, its
copy-in wrapper warns that body checks were skipped and explains how to supply
one. A project-owned retrieval step can export that variable or pass
`--pr-body-file`. An explicitly empty body is judged like a missing one.

The parser recognizes unindented ATX headings outside closed HTML block
containers, keeps nested evidence, and rejects duplicate required sections at
the preferred depth. Inline HTML in prose, such as `Vec<String>`, never hides a
heading. A block container that never closes hides nothing: later headings
still count, and a warning names the unclosed tag. Depth two takes precedence
over same-name depth-three subsections; setext underlines do not end a section.
Fresh installs require Summary, Changes, Reviews and Release impact, plus
Testing for ranges that touch code. Without an explicit list, the built-in
default stays Summary and Changes. An update keeps your section lists and
every level you set to `block`. It names each rule of form that could be
lighter now, and `codeflow update --lighter-rules` moves them. The PR template
ships at minimal, standard and full tiers through the usual managed-file merge.

Presentation warnings cover an HTML block that never closes, a Testing
section with no `Not tested:` line, template remnants, and a body over 1,000
words. The word count is what a reader sees: HTML comments are left out and
fenced blocks and tables count. The length warning names the count, the
limit and the three largest `##` sections, and asks for the body to be
rewritten to its final state with records linked instead of copied. They are
advisory and follow `pr_sections`; off/allow disables them. The length
warning has no policy key of its own and never blocks, at any `pr_sections`
level.

`git.pr_summary` defaults to warn independently. It checks the shape of the
one Summary section: one prose paragraph, then a list or a table, then at
most one closing paragraph. Only visible blocks count, so text in an HTML
comment never supplies the lead or the list, and a heading, code block,
quote or HTML block in the Summary is a finding. It judges shape, never a
word or sentence count. It runs at warn at most while a kept PR template is
diagnosed, a trusted automation profile skips it, and a project raises it to
block in its policy file. The shipped policy file does not list the key, so an older binary never
meets it; a project that sets it runs codeflow 3.1.0 or later locally and in
CI.

`git.pr_release_impact` defaults to warn independently. It checks Impact
(none/patch/minor/major), Breaking (yes/no), Rationale and Migration, allowing
extra project fields. Value tokens are case-insensitive. Breaking yes requires
Impact at or above `git.pr_breaking_level` (default major) and substantive
migration guidance. A breaking commit marker requires both Breaking yes and
that impact floor. Pre-1.0 projects declare their own minimum breaking level. No release calculator, changelog, task tracker or language
is assumed. Upgrade the local and CI binaries before committing the new keys
from `codeflow update`: an older binary fails every `codeflow ci` run with exit
2 and `unknown key git.pr_release_impact`.

## What `codeflow init` scaffolds

`codeflow init` scaffolds the **GitHub** workflow (`codeflow-ci.yml`) today. The
other files here are **available to copy in** for GitLab, Bitbucket, or a generic
runner — copy the one you need to your repo root (`.gitlab-ci.yml`,
`bitbucket-pipelines.yml`) or your scripts dir (`ci-generic.sh`).

> **Follow-up:** a `codeflow init` platform picker (scaffold the right wrapper
> per host) and wiring the alt templates into `scaffold-manifest.toml` are
> deferred — for now they ship as available files only.

## The pinned install

`codeflow-ci.yml` and `codeflow-policy.yml` install
the `codeflow` release named by `scaffold_version` in the target branch's
`.codeflow/project.toml`. The release's own `sha256.sum` only proves the
download was not corrupted: anyone who can replace a release asset can
replace that file too. So the project pins the reviewed archive digests
beside the version, in a `[scaffold_sha256]` table that
`codeflow update --pin <version>` writes:

```toml
[scaffold_sha256]
aarch64-apple-darwin = "<sha256>"
version = "3.1.0"
x86_64-apple-darwin = "<sha256>"
x86_64-unknown-linux-gnu = "<sha256>"
```

`codeflow update --pin` downloads the release's `sha256.sum` and every
archive, refuses any archive that does not match its entry, a malformed
version and a lowered pin, and then writes only `scaffold_version` and the
table; review the digests in the pull request that lands them. When the
target pins the table, every installer requires its `version` to equal
`scaffold_version` and the archive to match the digest for the runner's
platform, and still checks `sha256.sum`; a table left from another version,
a missing entry or a different digest fails the job, even when the release's
`sha256.sum` was replaced to match. The installers read the table line by
line and accept only the form `--pin` writes: inside the table, plain
`key = "value"` lines (no dots in the key, no escapes in the value), blank
lines and comments. Anything else fails the job rather than reading as no
table: another line in the table, a table declared twice, a key listed
twice, the table written as a quoted header, an inline or dotted table or a
sub-table, a backslash in a header or before a line's first `=` anywhere
(an escaped name or key: an escape for one letter could spell the table's
name), or three quote marks in a row (`"""` or `'''`) on any line but a
full-line comment, since a multi-line string's lines could read as a table
or an entry, or a line whose first character after spaces and tabs is not
printable ASCII (the installers read bytes, in the C locale, so a byte-order
mark or a Unicode space in front of the header would hide it), a control
character other than a tab anywhere (a NUL included), a header or key name
with a character outside printable ASCII, or a carriage return anywhere but
just before a line feed (awk would read the lines it separates as one).
These rules also catch a one-line value, an array element on
its own line or a trailing comment that happens to match; nothing else
outside the table counts. CodeFlow writes every value it serializes so it
never trips them: a string that needs escapes goes on one line with every
quote and backslash escaped, and an array whose elements could match goes on
its key's line. A name the project wrote (a key outside printable ASCII, say)
is kept as written, so `codeflow update --pin` refuses to pin over a line
the installers would refuse, and doctor names that line to rewrite. A project that
has never pinned a table is checked against `sha256.sum` alone, and the job
says so in a warning. `codeflow doctor --check ci-perimeter` names the check
CI applies, read from the target since CI reads the table there, and says
when the checkout changes the table. Requiring the
table there would leave a fresh `codeflow init`, and the first upgrade that
adds it, unable to pass, since the target they are judged by has no table
yet. A missing checksum file, a missing entry or a mismatch fails the job;
nothing unverified is installed. The verdict job, `commit standards`,
runs on `pull_request_target`, which takes the workflow from the
default branch for every pull request whatever it targets. It checks that
the run is for the default branch, checks out exactly that commit
(`github.sha`), so the default branch's pin and policy apply to a pull
request into a line too (ADR-0091), fetches the pull request's base and head
only as git data, and asserts after every step that the checkout has not
moved, and it refuses when that commit has no `.codeflow/policy.json`.
Push, schedule and dispatch runs only check the id registry, in their own
workflow, `codeflow-registry.yml`, under the name `registry check`: a
workflow those events start creates no check under a `trusted:` name, not
even a skipped one, which GitHub would count as passing.

The GitLab, Bitbucket and generic wrappers run one shared script (the text
between the `codeflow pinned run` markers is the same in all three). It reads
the pin from the target branch's current commit (on GitLab the merged
results pipeline's `CI_MERGE_REQUEST_TARGET_BRANCH_SHA`, otherwise the target
branch fetched from the merge request's project, never the diff base
`CI_MERGE_REQUEST_DIFF_BASE_SHA`; on Bitbucket
`BITBUCKET_PR_DESTINATION_COMMIT`, otherwise the destination branch fetched
from `origin`, failing when it cannot; or the generic script's first
argument),
installs that release with the same digest and checksum verification, and runs
`codeflow ci` from a checkout of the target, so the target's policy judges
the head as git data; `codeflow test` and `validate --docs` run on the head
with the same binary. When the head raises the pin, the head's release is
installed separately and only tested (`--version`, `validate --docs`). When
the head lowers it, the target's binary still judges the change and the job
then fails; a head that kept the pin it branched from lowers nothing. An upgrade takes two pull requests, in order: raise only
`scaffold_version` and its digests (`codeflow update --pin <version>`, with
any 3.1.0 or later binary), land it, then run `codeflow update` with the new
binary; a head that carries new policy keys before the raise lands fails
with a message naming that order. A hand-raised `scaffold_version` that
leaves an older table behind fails closed in the candidate job, which
names the `codeflow update --pin` that fixes it.

The 3.1.0 secret scan reads only a pull request's own commits, so a
finding already on another branch no longer fails it; the weekly
full-history scan reports it instead, and GitHub runs that schedule only
from the default branch. To adopt it, run `codeflow update`, review the
workflow it merges with your own edits, land it on the default branch, and
check that the scheduled run appears in the Actions tab.

A Bitbucket pull request pipeline "merges the destination branch into your
working branch before it runs"
([pipeline start conditions](https://support.atlassian.com/bitbucket-cloud/docs/pipeline-start-conditions/)),
so there `codeflow test` and `validate --docs` run on that merge, while
`codeflow ci` judges `BITBUCKET_COMMIT`, the source commit, against the
target.

On GitLab and Bitbucket the job file runs from the merge or pull request
itself, as a GitHub `pull_request` workflow does, so a change can edit its
own install step. The pin does not defend that edit: require review of the
CI file and `.codeflow/` in the host's rules.

## Temporary folders

Every template keeps what it downloads and checks out in temporary folders it
makes itself, and removes them when the step or script ends: after a pass, a
failure, or a hangup, interrupt or terminate signal from the runner. It never
removes a folder it did not make. A self-hosted runner therefore keeps
nothing from these jobs; a job killed outright (`SIGKILL`) removes nothing.

| Template | Where its folders go |
|---|---|
| The install steps of `codeflow-ci.yml` and `codeflow-policy.yml` | `$RUNNER_TEMP`, else `$TMPDIR`, else `/tmp` |
| The `gitleaks` and dependency audit steps of `codeflow-ci.yml` | `$RUNNER_TEMP`; the gitleaks report and log stay there for the runner to empty |
| `.gitlab-ci.yml`, `bitbucket-pipelines.yml` and `ci-generic.sh` | One folder under `$TMPDIR`, else `/tmp`, holding the release download, the binaries and the target checkout |

The shared run names `$TMPDIR` itself because macOS's `mktemp -d` ignores it.
A signal that arrives before the target checkout exists ends the run with
status 129, 130 or 143; one that arrives during the project setup hook ends
it through the "ended before codeflow test ran" check.

## Timeouts and superseded runs

A job with no `timeout-minutes` runs for up to GitHub's default six hours
when a step stalls, and holds a runner while it does. The `secret scan` and
`security review` jobs stop after 30 minutes and the enforcing `commit
standards` job after 20; a timed-out job fails, never passes. The `gates`
job has no cap, because it runs your own suite, whose length only you know;
add one to your copy when you know it (`codeflow update` keeps your edit).

`codeflow-policy.yml` runs once per pull request event, and a push followed
by a body edit sends two events seconds apart. No event cancels or replaces a
run: the workflow sets `cancel-in-progress: false` and `queue: max`, so every
pending run in the pull request's concurrency group waits its turn and
finishes, and the push's required "commit standards" check ends completed,
never cancelled. `cancel-in-progress: false` alone does not do this: the
default queue holds one pending run and cancels it when a newer run arrives.
`codeflow-registry.yml` has no concurrency group, so a registry check is
never replaced by a newer event.

The event pins the head and the base commit: the job fetches both as data
and refuses a head that is not the event's. Only the body comes from the API,
read when the run executes (the job's token gains `pull-requests: read` and
stays read-only), so a queued run can judge a newer body than its event. The
body is written to a file in the runner's temp directory and given to
`codeflow ci` with `--pr-body-file`, never through `env:` or an argument,
because the runner prints a step's `env:` values; the log carries only the
body's sha256 digest. After the checks the run reads the pull request a
second time. That last read fails the run, with its own message, when the
head, the base branch or the body differs from what the run judged, and
fails closed when the read fails. The run queued by the change decides. The
base commit is not compared, since a push to the base branch fires no pull
request event.

Limits:

- A concurrency group queues at most 100 runs. A run that arrives past that
  is cancelled, so the newest push fails closed until someone re-runs the
  check.
- A change made after the last read and before the run ends is not seen by
  that run. The run that change queued judges it.
- Each run makes two reads of the pull request on the job's shared token,
  which counts against the repository's API rate limit.
- `queue` is a 2026 key. actionlint releases up to 1.7.12 reject it as an
  unexpected key; ignore that message in `.github/actionlint.yml` and keep the
  key. Check your linter's release notes before upgrading it.
- Concurrency groups are shared across the repository, so any workflow that
  names the same group can cancel a run of this check by using
  `cancel-in-progress: true`. Cancelling a running job, or the run for a new
  head, fails closed, since a cancelled check never passes. A pending run
  cancelled before its job starts may leave no check at all, so an earlier
  pass on the same head can stand for a body that run never judged. Requiring
  approval to run workflows from outside
  collaborators (the repository's Actions settings) limits who can start such
  a workflow.

## Checkout credentials and private repositories

Every shipped checkout sets `persist-credentials: false`, so no token stays
in the checkout's git config for a later step or for repository code to
read. A step that still needs the repository over the network gets the
run's token for itself:

- The fetch steps in `codeflow-policy.yml` and `codeflow-registry.yml` read
  `${{ github.token }}` into their own environment and hand it to git as a
  header scoped to this repository's URL, through git's configuration
  environment, masked in the log. Nothing is written to git config or a
  file, and the header ends with the step.
- The `codeflow ci` step in `codeflow-policy.yml` gets the token as
  `CODEFLOW_CI_TOKEN`. `codeflow ci` asks the destination for its default
  branch and that branch's policy, which decide release scope, and on a
  private repository that lookup needs read access. It sends the token
  only when the destination is this run's own repository
  (`GITHUB_SERVER_URL`/`GITHUB_REPOSITORY`, which no earlier step can
  change) over HTTPS, follows no redirect with it, never writes it, and
  removes it from its own environment before starting any process.
- The job keeps `permissions: contents: read` (plus `pull-requests: read`
  for the body step). No personal access token, App key or repository
  secret is used; GitHub issues the token for the run and it expires when
  the job ends.

When the token is missing, rejected or lacks read access, the lookup fails
closed: `codeflow ci` names the missing input and never takes the default
branch from the event, an environment value or a flag. A fork pull request
on a private repository that gets no token fails the same way.

## Reading a hosted gate's results

The job log prints one line per target and a target's captured output only
when it failed. After `codeflow test`, the GitHub gates job uploads the
gate's run record, `target/codeflow-gate/<run id>/run.json` (or under a
`CARGO_TARGET_DIR` the setup hook wrote to `GITHUB_ENV`), as the artifact
`codeflow-gate-<job>-attempt-<n>`, kept for 7 days. Its `outcomes` list
names every target the run was given with its state and duration, failed,
unrun and skipped ones included, and its `results` hold each target's
captured output. The upload runs whether the gate passed or failed, never
changes the job's result, and only warns when no record was written, for
example when the install failed. Read it through the API:

```sh
gh api repos/<owner>/<repo>/actions/runs/<run id>/artifacts --jq '.artifacts[].name'
gh run download <run id> -n codeflow-gate-gates-attempt-1
jq '.outcomes' */run.json
```

The record holds whatever the targets print, and anyone who can read the
repository's Actions runs can download it, as they can read the job log. A
target that prints a credential puts it in the record, where GitHub's log
masking does not reach. Classify such a variable as `sensitive` in the
target's `evidence.environment` in `.codeflow/test-config.json`; the gate
then redacts its value from the captured output before the record is
written.

## Project setup hook

The gate runs on the runner's default toolchain unless the project sets up
its own. A project that needs a toolchain of its own (a Node version with
corepack and a frozen install, a pinned Python, a service) commits
`.codeflow/ci-setup.sh`. The GitHub gates job and the shared pinned run of
the GitLab, Bitbucket and generic wrappers source it after installing
codeflow and just before `codeflow test --strict`, so the managed file stays
managed and the gate runs once, on the project's toolchain:

- It is sourced (`. ./.codeflow/ci-setup.sh`) under `set -eu`, so write POSIX
  sh. On GitHub it runs in a shell of its own, which hands only its exported
  variables to the gate; in the other scripts it runs in the gate's shell.
  Variables it exports and `PATH` changes reach `codeflow test`, but on GitHub
  a `umask` or `ulimit` does not; there it may also write `GITHUB_PATH`
  or `GITHUB_ENV`. A `cd` in it does not move the gate.
- A failing command fails the job before the gate runs. An `exit` in it,
  even `exit 0`, fails the job too, since the gate never ran. In the GitLab,
  Bitbucket and generic scripts that holds only while the hook leaves the
  script's `EXIT` trap in place; a hook that replaces that trap and then
  exits can end the job green there, because it shares the gate's shell
  (below).
- It cannot skip the gate by accident: the gate runs the `codeflow` binary
  found before the hook, from the folder the hook started in, and `set -eu`
  holds again once the hook returns, so a `codeflow` function, a `PATH`
  entry or `set +e` in it leaves the gate running. In the GitLab,
  Bitbucket and generic scripts the exit trap is set again once the hook
  returns too, so an `EXIT` trap the hook sets does not run; remove the
  hook's own temporary files before it returns.
  On GitHub an `EXIT` trap of the hook runs before the gate, so it must not
  stop a service or remove a file that the tests need.
- It is not a security boundary. In the GitLab, Bitbucket and generic
  scripts it shares the gate's shell, and everywhere it runs with the
  gate's authority, as the CI file does, which a change can also edit,
  so a hook written to defeat the gate can. Review it as you would the CI
  file: `codeflow ci` in the enforcing policy job names a change that adds,
  edits or removes it, and you can protect `.codeflow/` and the CI file with
  required review. It runs in the gates job, never in the secret-scan job,
  the security review or the enforcing policy job, and in the shared run
  only after the lowered-pin refusal and the target's `codeflow ci`, which
  it cannot undo. Every enforcement level and exemption those jobs use comes
  from the trusted commit, out of its reach.
- The project owns it. `codeflow update` never writes, merges or removes
  it, and `codeflow doctor --check ci-perimeter` says whether it exists,
  whether the CI file sources it, and its first command; doctor does not
  audit what it does.

## Security review levels

The GitHub `security review` job reads `git.security_review` and
`git.dep_audit` from the trusted commit: the pull request's base, or the
pushed commit on a push. A pull request cannot lower the level that judges
it, and `codeflow ci` names a change that lowers or removes either key so
its reviewer sees it. The job fails when the policy file is missing at that
commit, when either key is missing or unreadable, or when a value is not
`block`, `warn` or `off`. The `osv-scanner.toml` suppressions come from the
trusted commit too, and osv-scanner runs with `--no-ignore`, so a
`.gitignore` the change edits cannot hide a lockfile. The verdict comes
from osv-scanner's exit status, so a file path in its output cannot turn
an advisory into a pass, and a lockfile it cannot read is a scan error. A
new suppression takes effect once its own pull request lands. In `block` mode, an advisory
that already blocks every pull request is cleared by fixing the dependency,
or by an administrator merging the suppression's pull request over the
failing check, which branch protection records; review alone does not turn
a required check green.

Since 3.1.0 a policy without both keys fails this job. Because the job reads
the keys from the base, land them first under your current workflow, then
land the 3.1.0 workflow; keys added alongside it are not on the base yet.
Add a missing key by hand: `codeflow update` adds the keys only to a policy
from before 3.0.0 and does not restore a key a later policy deleted. A first CodeFlow adoption has no policy on its base, so its security
review fails until the policy lands; merge that pull request over the
failing check, or land the policy alone first.

### When the date of an exception has passed

A passed review date does not stop the job. The job prints a warning with the
line that opens a task to review the exception, and a person runs that line.

What stops the job depends on your own levels. A new advisory, and a scan that
failed or is incomplete, fail it only where `git.dep_audit` or
`git.security_review` is `block`. Both ship as `warn`, which reports them and
lets the job pass.

| Where the date is | Who judges it | What happens when it has passed |
|---|---|---|
| `ignoreUntil` of an `[[IgnoredVulns]]` entry in `osv-scanner.toml` | the managed GitHub `security review` step | The entry still applies. The step prints a warning with the `codeflow task new` line, due 14 days after the date |
| `effectiveUntil` of a `[[PackageOverrides]]` entry | osv-scanner | The entry ends and its advisories fail the job at `block`, as before: it covers a whole package, so it would also hide new advisories |
| a date column in your own register | your `.codeflow/audit-exceptions.sh` | What your hook does; the example below keeps the row and prints the line |

- The step prints the line and opens nothing itself: the job holds a
  read-only token and runs on code from pull requests. Every pull request
  and push shows the warning until the date is renewed or the entry removed,
  and so does the scheduled run, weekly in the shipped workflow.
- The step reads the file as TOML. It carries an entry on only when the
  entry's `ignoreUntil` is a TOML date on a line of its own, with or without
  quotes around the key, and its `id`
  starts with a letter or digit and holds only letters, digits, `.`, `_`, `:`
  and `-`. It changes nothing in
  any other entry, or in a file that is not valid TOML: osv-scanner judges
  those. It finds the key `ignoreUntil` only when it is written in plain
  letters, with or without quotes, not with a Unicode escape.
- The GitLab, Bitbucket and generic wrappers run osv-scanner only as an
  add-on you run yourself, so a passed `ignoreUntil` still ends an entry
  there.

## Project exception hook

A project that records dependency-audit exceptions in its own reviewed
register, with an owner, a review date and a reason per row, commits
`.codeflow/audit-exceptions.sh` instead of editing the managed step. The
hook is optional, project-owned, and never written by `codeflow update`. It
runs in the GitHub `security review` job after the managed audit, only when
the audit finds advisories, and may accept findings that a trusted file
records.

- **Trusted commit only.** The step reads the hook from the trusted commit
  (the pull request's base, or the pushed commit) and exports that commit's
  files to a folder outside the checkout. The hook runs there with `bash`,
  so a path it reads, such as `docs/dependency-register.csv`, is the trusted
  commit's copy. A pull request that adds or changes the hook or the
  register is judged by the base, and takes effect once it lands; the step
  prints a notice when the change holds a hook the trusted commit does not.
  A hook that is not a regular file on the trusted commit fails the job.
- **Inputs.** The working folder is the exported trusted commit.
  `CODEFLOW_AUDIT_FINDINGS` is the path of a file with one finding per line,
  tab separated: advisory id, package, version, ecosystem, lockfile path,
  and the advisory's aliases joined by commas. `CODEFLOW_TRUSTED_SHA` is the
  trusted commit and `CODEFLOW_TRUSTED_ROOT` is the exported folder. The
  scan runs with `--verbosity error --format json` when the trusted commit
  holds the hook, so its log holds only errors.
- **Exit contract.** The hook prints the findings it accepts to standard
  output, one per line, copied unchanged from the findings file. Exit 0 with
  those lines is a verdict; any other exit status makes the hook accept
  nothing, as does a printed line that is not a finding. The step passes
  when every finding is accepted and lists each as `accepted by the project
  exception hook: <finding>`; otherwise it lists the rest as `not accepted:
  <finding>` and applies the policy level as before (`block` fails, `warn`
  reports). The hook runs only when osv-scanner exits 1 for advisories and
  logged no error. osv-scanner exits 1 even when it could not read a
  lockfile, so any logged error means the scan may be incomplete: the hook
  is not run, the logged errors are printed, and the policy level applies as
  if nothing were accepted.
- **Advice.** When the trusted commit holds the hook, the failure message
  tells the reader to accept a justified finding through it. Without the
  hook, the message and the `osv-scanner.toml` route are as in 3.1.0, and
  the `osv-scanner.toml` suppressions still come from the trusted commit.
- **Match on the advisory, not the path.** The lockfile path is chosen by
  the change under test. Key a register row on the advisory id, package and
  version, and compare its review date in the hook.

Example: accept the advisories that a register row names by id, package and
version together (`docs/dependency-register.tsv`, tab separated, columns id,
package, version, owner, review date as `YYYY-MM-DD`, reason).

- A row whose review date has passed still accepts its advisory, and the
  hook prints the line that opens the task to review it. A person runs that
  line.
- A row accepts nothing when its review date is missing or is no day of the
  calendar. The same holds when its id does not start with a letter or digit,
  or holds anything but letters, digits, `.`, `_`, `:` and `-`. Two rows for
  the same finding accept nothing. The hook names the rows when a finding
  meets them.

```sh
today=$(date -u +%Y-%m-%d)
LC_ALL=C awk -F'\t' -v today="$today" '
  function on_calendar(text,  part, days) {
    if (text !~ /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]$/) return 0
    split(text, part, "-")
    if (part[2] < 1 || part[2] > 12) return 0
    days = substr("312831303130313130313031", part[2] * 2 - 1, 2) + 0
    if (part[2] == 2 && (part[1] % 4 == 0 && part[1] % 100 != 0 || part[1] % 400 == 0)) days = 29
    return part[3] >= 1 && part[3] <= days
  }
  { key = $1 FS $2 FS $3 }
  NR == FNR {
    row[key] = count[key]++ ? row[key] " and " FNR : FNR
    due[key] = $5
    next
  }
  !(key in count) { next }
  count[key] > 1 {
    note[key] = "rows " row[key] " of " ARGV[1] " name the same finding; none of them counts"
    next
  }
  $1 !~ /^[A-Za-z0-9][A-Za-z0-9._:-]*$/ {
    note[key] = "row " row[key] " of " ARGV[1] " holds an id with other characters; it accepts nothing"
    next
  }
  !on_calendar(due[key]) {
    note[key] = "row " row[key] " of " ARGV[1] " has no review date of the calendar (YYYY-MM-DD); it accepts nothing"
    next
  }
  {
    print
    if (due[key] < today)
      note[key] = "the review date " due[key] " of the exception for " $1 " has passed; the exception still applies. A person runs this line to open the task that reviews it: codeflow task new --standalone-reason \"dependency exception past its review date\" \"Review the exception for " $1 ", due since " due[key] "\""
  }
  END { for (key in note) print "::warning::" note[key] > "/dev/stderr" }
' docs/dependency-register.tsv "$CODEFLOW_AUDIT_FINDINGS"
```

The hook's standard output holds only accepted findings, so a note goes to
standard error, which the job log shows. A hook you wrote yourself keeps its
own rule: where it drops a row at its date, the advisory is judged at your
level again from that day, until you change the hook on your default branch.

Only the GitHub workflow runs the hook. The GitLab, Bitbucket and generic
wrappers carry the audit only as an optional add-on you run yourself.

## Two planes, deliberately

`codeflow ci` is the **portable, host-agnostic** verification plane. The
separate **remote branch-protection** plane (`codeflow remote`) stays
host-API-specific because branch protection is configured through each host's
API — see CodeFlow ADR-0017.

A pull request's checks test the merge of its branch with the base as it was
when the run started, and a later landing does not run them again. Two pull
requests each green on an older base can therefore both merge and leave the
base red. Close that on the host: `codeflow remote protect` writes rulesets
it owns that require the checks on a branch that is up to date with its
base, and `codeflow doctor --check remote-perimeter` warns when the live
rules do not. Without that host rule, whoever merges updates the branch from
the base and waits for the fresh run first.

`remote protect` writes three rulesets on GitHub, by name:

- "codeflow authority updates" on the default branch: only the
  administrator role (`--profile solo-administrator`, the default) or the
  maintain role (`--profile independent-review`) moves it.
- "codeflow authority checks" on the default branch: a pull request with
  the profile's approvals, and strict checks pinned to the identity that
  must produce them: the GitHub App given by `--check-app <id>` for the
  `authority:` names (Mode A), else GitHub Actions for the `trusted:` names
  (Mode B). No force push, no deletion, no bypass. Mode B is a lower
  tier: it does not close forgery by a later producer, since a workflow
  that runs after the verdict job can still produce a `trusted:` check;
  only Mode A, the App authority, closes it.
- "codeflow line checks" on the integration lines (`--lines`, default
  `integration/**`): a pull request, the `trusted:` names and the test
  verdicts pinned to GitHub Actions and strict, no force push, no deletion,
  no bypass, and line creation left open.

It never writes a ruleset with another name, and an update never lowers an
approval count, removes a rule or widens a bypass list; reducing a rule is
an administrator's edit on the host. It refuses the checks rulesets until
the default branch's `codeflow-policy.yml` declares the trusted verdicts
(`commit standards`, and `trusted: release impact` where it declares it).
An older ruleset that requires `commit standards` or `secret scan` can stay,
since the shipped workflows still produce both. `doctor` names any ruleset
that requires a name no workflow on the default branch produces; retire
that one on the host. The Mode A App and environment setup, the enablement order and the
recovery window are in the policy reference's "Remote protection" section.

## Optional external add-ons

### Landing a reviewed false-positive exemption

When an integration line's scan needs a new fingerprint in `.gitleaksignore`,
land that fingerprint on the trusted base first in a separate pull request.
`codeflow ci` classifies a range that adds or modifies only the root `.gitleaksignore`
as a **secret-scan exemption** when its body names one existing epic or task:
`Task: EPC-NNN` or `Task: TSK-NNN`. A task branch still names its own task.
This class permits a predecessor that is incomplete at the planning anchor,
so work completed only on the integration line does not block the exemption.
Adding any other path keeps the range out of the class. The ignore file
remains outside planning amendments.
The head entry must be a regular file. Deletions, type changes and mode
changes do not qualify: such a range naming a task stays ordinary tracked
work with its dependency check, and one naming an epic is refused.

Commit standards, record and body checks, the secret scan and security review
still apply. The repository's existing approval requirements, including
code-owner review where configured, also apply; classification changes no
protection setting and grants no approval. The scanner reads the base's
exemptions, so the new fingerprint cannot suppress a finding in its own pull
request. Once the exemption lands, rerun the integration line's scan.

Reviewers must verify that each added or changed entry uses `<commit>:<path>:<rule>:<line>`,
that its commit is already on the named epic's integration line or task's
branch, and that a linked review establishes the finding as a false positive.
Refuse entries without a commit: they cover that location in every later
commit.

### Scanner configuration

The GitHub workflow also runs two pinned external tools; add them to any wrapper
as extra steps when your stack warrants:

- **gitleaks** scans for secrets. The GitHub workflow passes resolved commit ids
  and a final `--` in `--log-opts`, so a tracked path named `HEAD` cannot
  change the scan. A change scans its own commits; a schedule scans the
  full history reachable from its resolved head.
  A wrapper can run `gitleaks detect --source . --redact --no-banner --exit-code 1 --log-opts "<base-sha>..<head-sha> --"` with resolved commit ids.
  The GitHub workflow reads every exemption from the trusted commit: the
  pull request's base, or the pushed commit on a push. A pull request
  cannot exempt the leak it adds, so a new exemption takes effect once its
  own pull request merges. The step deletes the checkout's
  `.gitleaksignore`, `.gitleaks.toml` and `.gitleaks.json` and gives
  gitleaks the trusted commit's copies, choosing your configuration as
  gitleaks does (`GITLEAKS_CONFIG`, `GITLEAKS_CONFIG_TOML`, a
  `.gitleaks.json` beside `.gitleaks.toml`, `.gitleaks.toml`, else its
  default rules). A file your configuration extends by `[extend] path`, and
  a `GITLEAKS_CONFIG` file in the repository, come from the trusted commit
  too; the step fails when that commit does not hold the file, and refuses
  an absolute path into the checkout. An inline `gitleaks:allow` comment
  counts only on a commit the trusted commit already holds by default
  (`git.secret_scan_inline_allow = "trusted"`). Setting that key to `"never"`
  in the trusted commit's `.codeflow/policy.json` ignores every inline allow.
  Other trusted exemptions, including `.gitleaksignore` and configuration
  allowlists, still apply. A pull request's policy change cannot change its
  own scan. A missing policy or key uses `"trusted"`; a malformed policy or
  value fails closed. This key affects the managed GitHub scan only. It is
  absent from the shipped policy to keep older binaries able to read it;
  upgrade and land the binary and CI pin before adding it. The step fails
  before it scans when the trusted commit is not in the checkout, and it
  downloads gitleaks under the runner's temp directory. Nothing from the
  checkout runs or steers the scan: its Python helpers run isolated (they
  need Python 3.11 or later), git reads `.gitattributes` from the trusted
  commit (git 2.41 or later), and no step before the scan runs code from
  the checkout, since such a step could set the scan's environment. Add
  any new step to that job after the scan. If you customised the workflow
  before this release and the secret-scan job runs a step of yours before
  the gitleaks step, `codeflow update` keeps it through the merge and warns
  about it on every run: move it after the gitleaks step or into another
  job. Update recognises the scan step by its shipped name, `gitleaks`,
  with `TRUSTED_SHA` in its env; if you renamed it, update cannot check the
  order and says on every run that the job's step order needs your review.
  gitleaks reads only the commits the event brings: on a pull request,
  those the pull request merged into its base holds and the base does not;
  on a push, those the pushed commit holds and the previous tip did not. A
  finding already in the base's history, or on another branch, is not the
  change's to fix, so it no longer fails every pull request. The workflow
  also runs weekly and on manual dispatch (the gates job stays off the
  schedule); those runs, a push that creates the branch and a push whose
  previous tip is not in the checkout read the whole history of HEAD, so
  every commit on the default branch is scanned once as it arrives and
  again each week. The step prints which history it read, and a range that
  changes no file passes with nothing to scan. Every scan includes what
  each merge adds beyond its automatic result, files whose type changes and
  files git judges binary, which gitleaks' default history scan leaves out.
  No run reads a branch or tag that HEAD does not reach, so an unrelated
  ref can neither fail this scan nor hide a leak from it; a
  repository-wide audit of every ref needs a scan of its own. The refusals below check
  only the commits a pull request brings, those HEAD holds and the trusted
  commit does not; on a push that range is empty, since the pushed commit
  is the trusted commit, so a push scan reads its history without them.
  In those commits, git cannot show what an octopus merge adds, so the
  step refuses one; merge the branches one at a time. It also refuses a path with a
  backslash, a double quote or a control character that one of those
  commits changes, or that either side of a merge among them changes,
  since gitleaks cannot read such names reliably. Each refusal names the
  commit and the refs that hold it. Renaming the file in a later commit
  leaves the name in the earlier one, so rewrite the pull request's
  commits, or rebase onto the base when the change is on the base's side.
  Names with spaces or non-ASCII letters pass. The scan pins git's patch
  format, so git configuration on the runner, such as `diff.noprefix`,
  cannot move a finding to another path. Older remerge scans could record
  `<commit>:b/<path>:<rule>:<line>` for a conflicted merge's unprefixed file.
  The step diagnoses that legacy fingerprint only when the commit is
  readable with exactly two parents, the prefixed path is absent and the
  unprefixed path exists.
  It prints the exact replacement for review, leaving the ignore file and
  its exemptions unchanged. An existing `b/` path and an unreadable commit
  receive distinct messages; neither is called legacy. A one-parent commit
  also gets its own message without replacement advice. Review the finding
  and land the replacement through the normal reviewed exemption path.
  A head-only exemption cannot authorize itself on a pull request. The
  diagnostic checks at most 64 KiB and 50 candidates within five seconds,
  then warns to review the remainder manually; gitleaks still reads the
  complete trusted ignore file. It then drops one
  known false positive from the report: the security-stage prose CodeFlow
  3.0.0 seeded on line 209 of `.claude/workflows/pipeline.workflow.js` and
  its baseline copy, which the `generic-api-key` rule mistakes for a key.
  Only a `generic-api-key` finding whose value and matched text are exactly
  that prose, in one of those two paths, is dropped; every other finding
  fails the job, as does a scan that logs an error or reads no commit. A
  wrapper that runs gitleaks on the change's own checkout reads the
  change's own exemptions; read them from the target branch instead. A
  wrapper that runs gitleaks itself on a repository scaffolded by 3.0.0 can
  allow the same prose in its own configuration.
  With no `.gitleaks.toml` yet, create one that keeps the default rules:

  ```toml
  [extend]
  useDefault = true

  [[allowlists]]
  description = "CodeFlow 3.0.0 seeded pipeline workflow: security-stage prose, not a credential"
  condition = "AND"
  paths = ['''^(?:\.codeflow/\.baseline/)?\.claude/workflows/pipeline\.workflow\.js$''']
  regexTarget = "match"
  regexes = ['''^authz gaps, vulnerable[/]malicious $''']
  ```

  With a `.gitleaks.toml` already, add only the `[[allowlists]]` block to
  that file; leave its `[extend]` section as it is.
- **osv-scanner** — dependency/supply-chain audit: `osv-scanner scan -r --no-ignore .`
  (`--no-ignore`, so a `.gitignore` the change edits cannot hide a lockfile)
