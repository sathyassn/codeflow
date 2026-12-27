# Troubleshooting with doctor

<!-- Reference layer. Every check name, status, message and fix below is
     derived from crates/codeflow-core/src/doctor/mod.rs (CHECK_NAMES and
     check_registry) and crates/codeflow-cli/src/cmd/doctor.rs; re-derive this
     page when a check or its message changes. -->

## Concept

`codeflow doctor` runs twenty-seven health checks against a repository and the tools around it.

It is for someone whose setup misbehaves after `codeflow init`, after
`codeflow update` or after a harness change.

- Doctor only reads and probes, so it changes no file in the repository and
  fixes nothing. Each message names the fix for you to apply.
- Live account and tool access stays with the harness, where an interactive
  canary proves it.

## Architecture

The twenty-seven checks fall into six groups by the surface each one reads.

- **Git hooks, CI and host rules.** `hooks`, `ci-perimeter` and
  `remote-perimeter` read the hook subcommands of the installed binary, git's
  active hooks directory, the scaffolded CI workflow and, through `gh`, the
  host rules of the default branch. `remote-ref-protection` checks the remote
  force-update and deletion rules for every existing protected branch.
- **Each harness's wiring.** `claude`, `codex` and `grok` look for each
  harness CLI on PATH and for its project hook files. `guard-timeouts`
  reads the CodeFlow guard entries in every hook file a harness reads for
  the shipped timeout and, in Claude settings, `"onFailure": "block"`.
  `startup-files` reads
  the project's Claude settings and Codex profile for the shell startup
  class, and the `source` lines of the home's startup files. `sandbox`
  reports the text rule the exec guard applies, read from the landed
  policy the way the hook reads it, and the state root's write grants.
- **Policy and config.** `config`, `permissions`, `policy-source` and
  `adopter-fit` read the `.codeflow/` directory, including `policy.json` and
  `project.toml`, whether it is writable, and which git ref the agent guards
  read policy from. `secret-engine` reports the gitleaks binary the
  commit-time secret scan runs when the policy chooses it.
  `git-config-includes` names included Git configuration files that may be
  writable and reports a configuration it cannot verify. The operator
  inspects `git config --show-origin --includes --list` and repairs or
  secures its include paths.
- **Delegates, model bindings and network.** `delegates`, `model-bindings`,
  `delegate-roundtrip` and `network` probe the peer CLIs, the approved model
  binding records, the binary's delegate lifecycle and a lookup of github.com.
- **Repository and managed files.** `repo-integrity`, `managed-drift` and
  `id-registry` read git's repository and worktree state, the managed regions
  recorded at install and the fetched id registry refs.
- **Customization, instructions and test config.** `customization`,
  `instructions`, `reading` and `test-config` read the product, architecture
  and agent docs for scaffold placeholders, the sizes of the instruction files
  and installed skills, and the optional `.codeflow/test-config.json`.

## Technical

Doctor inspects the nearest directory at or above the current one that holds
`.git`. The checks run concurrently, and the report keeps the order below. One
failed check never hides the others. Each line starts with a status badge.

- `ok` means the check passed, or found nothing to inspect, such as a harness
  hook file that was never scaffolded.
- `warn` means something needs attention. It never changes the exit code.
- `FAIL` means the check found a broken state.

Doctor exits 0 when no check failed, with or without warnings, and 1 when any
check failed. Twelve checks can fail: `hooks`, `guard-timeouts`, `sandbox`,
`config`, `permissions`, `policy-source`, `secret-engine`, `model-bindings`,
`delegate-roundtrip`, `repo-integrity`, `id-registry` and `adopter-fit`. The
other fifteen warn at most.

- `codeflow doctor --list` prints the twenty-seven names and exits 0.
- `codeflow doctor --check <name>` runs one check. An unknown name prints an
  error to stderr and exits 1.

Each row below is one check, in the order doctor prints it.

| Check | What it reads | Fail or warn means | Fix |
|---|---|---|---|
| `hooks` | Asks the `codeflow` on PATH for its hook contract (`git-hook capabilities` must print `hooks 3`) and to answer `--help` for eight hook subcommands (`hook git-guard`, `hook session-orient`, `hook session-summary` and the five `git-hook` stages), then compares git's active hooks directory with `.codeflow/git-hooks` | Fail: `codeflow` is not on PATH, is older than hook contract 3, or a listed subcommand did not answer. Warn: `core.hooksPath` is absolute, the shims are not git's active hooks (often a fresh clone), or init recorded `git_hooks = "unwired"` because another hook manager owns the hooks | Install the binary on PATH ([adoption](adoption.md)). Run a listed subcommand with `--help` to see its error. For the wiring warnings run `git config core.hooksPath .codeflow/git-hooks`, or with another manager call the `.codeflow/git-hooks/` shims from its stages |
| `claude` | Whether the `claude` CLI is on PATH | Warn: not found, so the Claude-layer hooks are inactive. Git hooks and CI still enforce | Put the `claude` CLI on PATH if you use Claude Code. Without it the warning is expected |
| `codex` | `.codex/hooks.json`, whether `codex` is on PATH, and the hook trust Codex records in its own state | Warn when Codex runs fewer than all the hooks, because one is untrusted, changed or disabled. Note when all are trusted and enabled (configured; a live run is not verified), or when the trust could not be read, such as in a linked worktree. Ok when the file is absent | Once, run `/hooks` inside interactive Codex and approve and enable the CodeFlow hooks; the check then reports a note |
| `grok` | Any `.grok/hooks/*.json` file, whether `grok` is on PATH, Grok's folder trust store, and the CodeFlow hook commands in the hook files Grok reads. It also reads the answer the exec-guard in doctor's own process gives a fixed canary dangerous command under the catastrophic-command floor, with no policy or repository read | Warn when Grok does not trust the folder or cannot read its trust store, when a CodeFlow hook command carries a `$` Grok skips, or when the shipped shell guard does not refuse the canary with exit 2, a reason and Grok's deny answer. Note when the folder is trusted or folder trust is off (configured; a live run is not verified). A customised shell guard handler is reported unverified and never run. Where PATH resolves `codeflow` is reported, never run. Ok when no hook file exists | Once, run `/hooks-trust` in Grok, or start it with `--trust`, so the project hooks load; the check then reports a note. For a hook command, follow the printed step: `codeflow update`, resolving any `.new` file it writes, or a hand edit of a file update does not rewrite, for the reason doctor names. With stale files of both kinds, take both steps. For a missing shell guard that update would not bind again, add the guard group doctor quotes to `.grok/hooks/codeflow.json` |
| `guard-timeouts` | The CodeFlow guard hook entries (git-guard, exec-guard and edit-guard) in `.claude/settings.json`, `.claude/settings.local.json`, `.grok/hooks/*.json` and `.codex/hooks.json` | Warn when a guard entry has no `timeout`, a timeout other than the shipped 30 seconds, or, in Claude settings, no `"onFailure": "block"`, since a guard that does not answer in time can then let the tool call through. Ok otherwise; when Grok or Codex hook files hold guards, the message says those harnesses have no fail-closed setting, so a guard that cannot reach its own 20 second deadline fails open there after the timeout. Fail when a hook file cannot be read or parsed | Run `codeflow update`, resolving any `.new` file it writes in favour of the shipped fields. Set the fields by hand in a file update does not manage, such as `.claude/settings.local.json`. Codex asks you to approve a changed hook again in `/hooks` |
| `startup-files` | The shell startup class (issue 86), the saved shell state of Claude Code, Codex and herdr-core (TSK-1461) and the default git configuration files in `.claude/settings.json` (the `Edit` denies and the sandbox `denyWrite` entries) and in the profile `.codex/config.toml` selects and in `cf-builder`, read through `extends` with the nearest entry winning, as listed rules; whether the Claude settings send Claude Code's native edit tools to edit-guard; whether `ZDOTDIR`, `XDG_CONFIG_HOME` or a harness setting moves a startup or saved-state folder from its default, or names a saved-state file outside it; then the `source` and `.` lines of `~/.bashrc`, `~/.bash_profile`, `~/.profile`, `~/.zshenv`, `~/.zprofile` and `~/.zshrc`, each read once up to 256 KiB and never followed | Warn: a settings file is absent, unreadable or lacks entries of the class, or the Codex config selects another profile, sets `sandbox_mode`, or lets the selected profile or `cf-builder` write a class path or a path above or below one, in any spelling of the home, so that harness's sandbox does not deny every startup write. Warn: the Claude settings send a native edit tool to no edit-guard hook. Warn: `ZDOTDIR`, `XDG_CONFIG_HOME` or a harness setting moves a folder or is relative, or names a saved-state file outside the default folder, so the startup files and saved shell state there have no generated deny. Warn: a startup file sources a literal path outside the class, or a path the check cannot read (a variable other than `$HOME`, a glob or a substitution), where an agent could plant a definition no rule protects. This check never fails doctor, and it cannot observe whether a harness enforces the rules it lists | For the settings, run `codeflow update`, resolving any `.new` file it writes. For a write grant in a profile, remove it from `.codex/config.toml`. For a moved directory, add deny rules for it to the harness settings yourself, or set the variable back to its default. All findings print together. For a sourced file, move what the named line sources into a protected startup path such as `~/.zsh/`, `~/.bashrc.d/` or `~/.config/fish/conf.d/`, or inline it |
| `sandbox` | The text rule the exec guard applies (ADR-0088), through the function the hook uses, for a session started at the project root; the policy; the CodeFlow state root against the project, the temporary directory and every Claude settings layer's `allowWrite` and `additionalDirectories` | Fail: the policy cannot be read, or a Claude write grant reaches the state root. Note: `text rule: strict` with the reason, or `text rule: relaxed by operator choice, not verified` with the ref it was read from, which is the remote-tracking state as last fetched; either way, the level each kind of finding takes; Codex and Grok write grants are not checked | Nothing for the strict rule. To relax it, the operator lands `security.text_guard: relaxed` in `.codeflow/policy.json` on every protected ref the hook reads, then fetches; a `relaxed` in the working copy, a local branch or tag, or a repository without a remote is not honoured |
| `config` | Every `.json` file under `.codeflow/`, parsed recursively | Warn: `.codeflow/` does not exist. Fail: a listed file does not parse, or the directory could not be scanned | Run `codeflow init` when the directory is missing. Repair the JSON in each listed file |
| `permissions` | The owner write bit on `.codeflow/`, on Unix only, then whether this process can write the directories essential and full gates write outside the worktree: the lock directories (`locks/` under the CodeFlow home and `codeflow/` under the git common directory) and `gate-runs/` under the CodeFlow home. Says so when it runs inside the Claude Code sandbox (`SANDBOX_RUNTIME` set). Also reports what the `cf-builder` and `cf-guard` profiles in `.codex/config.toml` grant on `~/.codeflow/locks` and `~/.codeflow/gate-runs`, following `extends` and counting a grant on a covering folder; that report reads configuration and never changes the result. Inside a Codex seat (`CODEX_SANDBOX` set), an unwritable `gate-runs/` is reported with the words "only a full gate copies its record there, so quick and essential gates are not stopped (a grant on it is the operator's decision)", and the check adds the builder seat's limits, which begin "shipped defaults, not measured for this seat": the seat can write its worktree, commit, push branches, claim a task, take the gate lock folders and run `codeflow reserve`, quick and essential gates, and cannot write the shared git config file or `~/.codeflow/gate-runs` (only a full run copies its record there). The seat can take a heavy-run slot under its `~/.codeflow/locks` grant, and a full gate that keeps its evidence runs outside the seat (issue 254) | Fail: `.codeflow/` is not writable. Warn: a named gate directory is not writable, so essential and full gates, heavy quick targets and `codeflow reserve` refuse with `gate lock unavailable` before taking a heavy-run slot, or a gate fails to keep its evidence | Give the owner write permission on `.codeflow/`. For a gate directory, inside the Claude sandbox the operator adds `~/.codeflow/locks` to `sandbox.filesystem.allowWrite` (the shipped presets allow it, and `codeflow update` adds it). No preset grants `~/.codeflow/gate-runs`, so a full gate that keeps its evidence runs outside the sandbox, in the operator's terminal or as an approved unsandboxed run; a builder completing its own full run is a separate approved task (issue 254). Inside a Codex seat (`CODEX_SANDBOX` set), a review seat writes neither folder by design, so `codeflow reserve` and quick-mode heavy targets run in a builder seat relaunched with the builder launch in cf-model-orchestrator's `resources/routing/transport.md`; `codeflow doctor --preflight` checks that launch |
| `policy-source` | Where the agent guards read `.codeflow/policy.json` and `.codeflow/project.toml`: the remote's default branch as last fetched, named by `refs/remotes/<remote>/HEAD`, at one commit; `HEAD` (or the working copy on an unborn `HEAD`) only for initialization, a remote that advertises no refs, or local only, no remote. It never fetches; with no tracking refs it asks the remote whether it has any | Fail: the source cannot be read, such as several remotes without an `origin`, an unset remote HEAD or one that names no tracking branch, a dangling remote HEAD (except a missing `integration/` line while `refs/remotes/<remote>/main` names a commit, which reads `main` labelled as a fallback), or no tracking refs for a remote that has refs. Ok names the authority ref and its commit, or the labelled state, and any local policy drift | Run `git fetch`. For an unset remote HEAD, the operator runs `git remote set-head <remote> -a` ([enforcement planes](architecture/enforcement-planes.md#in-session-guards)) |
| `secret-engine` | `git.secret_scan_engine` and `git.secret_scan` in the effective policy; with `gitleaks`, the absolute folders on PATH in order, the first `gitleaks` found, its SHA-256, and its version when the checksum is the pinned one. It runs only a binary whose checksum matches | Fail at `block`, warn at `warn`: no binary is pinned for this platform, gitleaks is not on PATH, the file found is not the pinned binary (it is never run), or the pinned binary reports another version. Ok with `builtin`, with the scan off, or with the pinned binary; each message names the folders searched and the pin | Download the gitleaks 8.30.1 release archive for this platform, check it against the release's checksums file and put its binary on PATH; a package manager's build has another checksum. Or set `git.secret_scan_engine` back to `builtin` ([policy reference](policy-reference.md#the-commit-time-gitleaks-engine)) |
| `network` | Whether `host` is on PATH, then a two-second lookup of github.com. When `SANDBOX_RUNTIME` is set, as in the Claude Code sandbox, which has no direct DNS and carries traffic through its proxy, an HTTPS request to github.com with `curl` instead, which passes only on an HTTP 2xx or 3xx answer | Warn: the probe tool is missing so the probe was skipped, or the probe failed; the message quotes the error or the HTTP status, such as a 403 from a proxy that refuses the host | Nothing is required. Install the probe tool to enable the probe, or restore the connection |
| `delegates` | `codex` and `claude` on PATH, `codex login status`, `codex mcp list`, `claude mcp list`, `claude plugin list --json` for an enabled `codex@openai-codex` plugin, and `tmux` on PATH | Warn: cross-vendor delegation is partly unavailable. It is optional, and the message lists each gap | Apply the step each gap names: `codex login`, run the named list command, install `codex@openai-codex` in Claude Code and run `/codex:setup`, or put the missing tool on PATH. Then confirm access with an interactive canary, since status output alone does not prove it. When `SANDBOX_RUNTIME` is set, the presets deny sandboxed commands the Codex auth file, so a failed `codex login status` that does not say it is signed out is a note that quotes the failure and leaves the sign-in unconfirmed: run `codeflow doctor --check delegates` outside the sandbox to check it. An explicit "Not logged in" is a sign-in to fix there too |
| `model-bindings` | Approved binding records in `~/.codeflow/qualified-bindings/` (or under `CODEFLOW_HOME`), `.codeflow/model-selection.json`, each harness's version probe and the recorded settings digests. It also lists the managed worker routes without launching a model | Fail: a binding record or the project selection is invalid, or a selected binding drifted, in which case no override applies. Warn: a binding that is not selected drifted, or a harness version has no external probe. Ok with no local bindings | Requalify a drifted binding with `/cf-evaluate-model`, or correct `.codeflow/model-selection.json`. Leave that file absent or empty to use the shipped ensemble ([model upgrades](model-upgrades.md)) |
| `delegate-roundtrip` | Drives the `codeflow` on PATH through a synthetic delegate lifecycle (init, ready, arm, accepted, terminal) in a private temporary directory outside the repository, removed afterwards | Fail: `codeflow` is not on PATH, the temporary workspace could not be created, or a lifecycle stage failed. The message names the stage | Install the current `codeflow` build on PATH and rerun. The check passes only against an installed build that has the lifecycle ([capabilities](capabilities.md)) |
| `repo-integrity` | `git rev-parse --is-bare-repository`, the `.git` entry, and `git worktree list` against the protected branches in `policy.json`; opens each loose ref, reflog and tracked file | Fail: `core.bare=true` on a repository that has a working tree, or a protected branch is checked out in a linked worktree. Warn: a loose ref this process is refused, which git reports as broken (`bad ref`, `bad object`, a `HEAD` of zeros, every file staged as new) though the repository is intact outside the sandbox. A refused reflog or tracked file is named without a warning | Run `git config core.bare false`. Switch the named worktree to its feature branch. For a refused local branch, outside the sandbox, rename it with `git branch -m <old> <new>`; a refused remote-tracking ref or tag is not renamed |
| `ci-perimeter` | The CI workflow recorded at install, by default `.github/workflows/codeflow-ci.yml` | Warn: its Install codeflow step is still the shipped placeholder, so the CI test and validate gates fail red and enforce nothing. Ok when no workflow exists | Replace the placeholder step with the release installer or a from-source build |
| `remote-perimeter` | Through `gh`, the GitHub `origin`'s default branch: the rules its rulesets apply (`gh api repos/<owner>/<repo>/rules/branches/<branch>`), its classic protection and the bypass lists of the rules that require checks, against `git.required_checks`; every repository ruleset, the `codeflow-authority` environment and the default branch's workflows | Fail: "codeflow authority checks" or "codeflow line checks" lists a bypass actor, a recovery window left open. Warn: the branch requires no checks, no rule that requires checks requires the branch to be up to date, a name in `git.required_checks` is not required, or every rule that requires a listed name, or the up-to-date setting, lets administrators or listed actors bypass it; classic protection does not bind administrators; with `--profile`, the owned rulesets differ from the profile; a line rule is not strict or no rule requires a pull request on the lines; an `authority:` check is accepted from GitHub Actions; the authority environment admits more than the default branch or a second job references it; a foreign ruleset requires a name no workflow on the default branch produces. Note: no GitHub `origin`, no `gh`, a policy file that does not parse, a `git.required_checks` list the schema refuses (empty, a blank name or the wrong type) or a misspelt key in its place, or the host rules, the classic protection or a bypass list that decides the answer cannot be read. Only a 404 counts as no classic protection; any other failure to read it is a note unless the rulesets alone meet the policy. A schema error on another key does not stop the check; doctor names it beside the answer | Run `codeflow remote protect`, or have the repository owner turn on "Require branches to be up to date before merging" with the named checks. Without it, two pull requests each green on an older base can merge and leave the branch red. A failure closes with `codeflow remote protect`; a foreign ruleset is retired on the host ([remote protection](policy-reference.md#remote-protection)) |
| `remote-ref-protection` | Through `gh`, every existing GitHub branch matching `git.protected_branches`, its effective force-update and deletion rules, and the bypass actors; classic protection also needs administrator enforcement | Warn: either control is missing or cannot be verified, including an unreadable branch list, unsupported host or unavailable `gh`. Each affected branch is named, or the configured patterns when branches cannot be listed. Verified protection produces no warning | Run `codeflow remote protect`, or have the owner block force updates and deletions in the host settings with no bypass actors; run this check again |
| `managed-drift` | Each managed-region file in `.codeflow/manifest.json`, hashing the block between its codeflow markers against the recorded hash | Warn: a listed region was edited inside its markers, and the next `codeflow update` will regenerate it and lose the edit | Move the edit outside the markers, where the content is project-owned |
| `customization` | `docs/product.md` and `docs/architecture.md` for scaffold placeholders such as `{{PRODUCT_PURPOSE}}`, and `AGENTS.md` for its placeholder comment | Warn: a listed file still holds a placeholder, or one of the two docs is missing. Ok when neither doc exists, as on the minimal tier | Run `/cf-customize` |
| `instructions` | The `AGENTS.md` chain Codex loads for each directory that holds one, from the root down to that directory, against Codex's instruction limit: `project_doc_max_bytes` from the project's `.codex/config.toml` when set, else 32 KiB | Warn: a chain is over the limit, so Codex cuts its end, where the project section lives. Ok when there is no `AGENTS.md` | Move project detail out of the project section of `AGENTS.md` into files it points at, or raise `project_doc_max_bytes` in `.codex/config.toml` |
| `reading` | The kernel (the managed block of `AGENTS.md`) and the per-task reading chain of the installed shipped skills in bytes, each shipped skill and agent body and the always-loaded instruction set (`CLAUDE.md` with its imports, or `AGENTS.md`) in lines, against advisory guidelines (ADR-0083) or the project's `[reading]` values in `.codeflow/project.toml`; each shipped description against the API's 1,024-character limit | Note: a measure is above its advisory guideline; the note states the basis. Warn: a description is over the API limit, or the `[reading]` section does not read. Fail: `AGENTS.md`, the skill tree, `.codex/config.toml`, the always-loaded instructions or a shipped agent file exists but cannot be read, and the message names it. A size is never a failure: it is a note or a pass, and within every number the check passes and states them. The chain is information when the installed skills' read edges differ from the map this binary ships | Move detail in the named file or skill behind a trigger (an index entry or a conditional read), never cutting a duty; shorten a long description; repair the named `[reading]` key |
| `test-config` | `.codeflow/test-config.json`, through the test engine's own health checks: schema, each target's `cwd`, command parsing, paths, globs, coverage transforms and runner probes | Warn: a listed sub-check warned or failed. This check never fails doctor. Ok when the file is absent | Correct the named entries in `.codeflow/test-config.json`, or replace it with `codeflow test setup --template <name> --replace`, then run `codeflow test` |
| `id-registry` | The shared id registry on the fetched refs, when durable work tracking is on; it never fetches | Fail: the registry cannot be read or shows damage. Warn: an id no ref can place, tracking state that cannot be read, or a registry without host rules (reduced assurance). Ok when tracking is off | Resolve each finding named (`codeflow ids admit` registers an unplaced id, `codeflow ids retarget <id>` renumbers a collision), then confirm with `codeflow ids check`. Run `codeflow remote protect` to apply the host rules |
| `adopter-fit` | The effective `git.pr_sections` level and its origin, a kept PR template's pending mapping decision, and the `[release] backend` in `.codeflow/project.toml` against the release tools found | Fail: the release backend is invalid or unreadable. Warn: a mapping decision is pending, policy provenance does not parse, or the backend and a detected release tool disagree | Record the decision in `git.pr_section_mapping.decided` (accepted, refused or custom), or set `[release] backend` to the one version authority the project uses, then rerun `codeflow doctor --check adopter-fit` |

### Heavy work shares the host

Heavy runs share the host by capacity; none waits for another. Essential
and full gates, heavy quick targets and `codeflow reserve` each take one
free slot in both lock folders for the run: `locks/` under the CodeFlow
home, which spans repositories, and `codeflow/` under the git common
directory, which spans a repository's worktrees. Slot `n` is
`full-gate-<n>.lock`, from 1 up, with its record `full-gate-<n>.record`
beside it. Each run also holds the folder's `host.lock` shared, and
`full-gate.lock` shared as the fence for older binaries (see "Older
CodeFlow binaries on the same machine" below). Gates in several worktrees
and projects run at once.
A folder has no fixed number of slots: a run that finds every slot busy
creates the next one.
`gate lock unavailable` means a folder or lock cannot be opened or a record
cannot be read or written; `codeflow doctor --check permissions` names the
paths to repair.

The busy slots tell a run how many heavy runs share the host. The host has
a job budget: its logical cores, lowered to its available memory divided by
1 GiB per job, or `execution.host_jobs` when the project sets it. A run
uses its `execution.worker_budget`, capped at the host budget (else the
whole budget), while the active runs fit the budget at that width; the
first run on an idle host is held to the budget too. A run that finds more runs active
starts at once with the budget divided among them, at least one job, and
prints `N heavy runs share this host's J jobs; this run uses K`. The
count is divided among the run's concurrent heavy targets through
`CARGO_BUILD_JOBS` and `NEXTEST_TEST_THREADS`. A target with `heavy`
unset is capped the same way but does not wait for a share: when the heavy
targets hold every job, it starts with one.

A target that cannot share the host, such as a timing-sensitive one,
declares `"host_exclusive": true`. It starts only when no other heavy run
holds the host: it takes `host.lock` exclusively, after the other targets
of its own run end. While it runs, other heavy runs and reserves wait up to
`--wait-seconds` (default zero), then refuse naming it; the target itself waits for other runs up to the same
bound, then is reported not run. On Unix the target's watcher holds the
same exclusive lock, so a host-exclusive target that outlives a killed
gate keeps other heavy runs out until its process group exits. A run under
`codeflow reserve` cannot run a host-exclusive target. Nothing else runs
alone.

The rest of the host's sharing rules, by what you are doing:

| Situation | Rule |
|---|---|
| Two runs share a build output folder, such as two gates in one worktree | They would write the same report or coverage file: nextest fixes its JUnit path in its profile, cargo-llvm-cov merges every profile file in its target folder, and a configured report is written wherever the target's command writes it. So a target with such an output holds a lease on it (`codeflow-gate/leases/` under the build output) from before its command starts until its report is saved in the run folder. The other run's same target waits for it; other targets run at once |
| Classing quick targets | Declare `"heavy": true` on quick targets that compile or run substantial parallel work, or `"heavy": false` for light checks. Undeclared targets in a configured quick mode use `execution.quick_default_class`, which accepts `"light"` (the default) or `"heavy"`. An explicit target declaration takes precedence. When there are no quick targets and quick falls back to essential, undeclared targets are heavy. Light targets take no slot |
| Reading the holders | `codeflow test --lock-status` reads the holders of the host lock, the fence and each slot without taking a lock, changing a record or starting a target. A killed gate can leave a stale record; the next run that takes that slot reclaims it. A free slot whose record names a live target group counts as busy, so a target that outlived its gate still counts as a run and keeps a host-exclusive target out |
| A direct heavy command | `codeflow reserve -- cargo build` takes a slot the same way. It hands its programs a number of jobs through their environment: a quarter of the processors, at least one, so several commands fit on the host. `--jobs 6` hands over another number; one above what a heavy run gets is lowered to that. cargo, nextest and Go read it from `CARGO_BUILD_JOBS`, `NEXTEST_TEST_THREADS` and `GOMAXPROCS`, and a smaller number you have set there stays. It is not an upper limit: a program's own option, such as `cargo build --jobs 8` or a `-p` for Go on the command line or in `GOFLAGS`, and the settings of `codeflow test` go before it. The line before the start says what is handed over. `--wait-seconds` bounds the wait for a host-exclusive target, and `--timeout-seconds` sets the command deadline. Arguments after `--` reach the executable unchanged. The wrapper ends its command's process group when it exits or is killed. Use the worktree's own Cargo target directory |

On Unix, `codeflow reserve -- codeflow test --mode quick` runs the quick
run's heavy targets under the reserve's slot. The reserve hands its lock
descriptors only when the command is the same executable file as the
running `codeflow` (same device and inode after resolving links, whether
named by path or found on `PATH`); any other program, including one that
is only named `codeflow`, gets none. The receiving `codeflow` makes them
close-on-exec so no target or daemon keeps them, and uses them only after
the OS lock shows they are the holder's own; a value set any other way
falls back to ordinary admission in a slot of its own. The nested run also
takes `host.lock` shared as any heavy run does, so it refuses while a
host-exclusive target runs, and an unreadable slot record refuses it. The nested run adds
its targets' process groups to the holder's record and leaves those still
running there when it ends, so a target that survives a killed nested run
keeps the slot busy until it exits. Each rewrite of a slot's record holds
the OS lock of the record lock beside it (`full-gate-1.record.lock` for
slot 1) from read to rename, so the reserve and the nested run never drop a
group line the other just added. If that lock cannot be taken within five
seconds, the record is left as it is and the gate reports it; a rewrite
never runs without the lock. Full and essential gates under a reserve take a slot of
their own. On Windows a nested quick run takes a slot of its own.

`execution.worker_budget`, when configured, divides workers among ready
heavy targets and records their Cargo, nextest, Rust-test and shell-oracle
counts. A heavy target can set `workers` to wait until that many workers
are free; when its run's budget is lower, it runs at the budget. Otherwise
it shares the available workers with other ready heavy targets.
Light targets can run beside them. Omit the budget to retain tool
defaults. This repository sets nine workers and gives clippy a separate
`target/clippy` directory; its binary build waits for the all-target build.
Each Cargo producer takes the full budget to avoid package-cache and
build-directory waits; light checks still run beside it.

Direct commands outside the wrapper and other applications also
consume resources that the job budget does not see. Declared heavy targets
and reserved commands end their process groups when the controller exits.
On Unix, other targets can outlive a killed gate; their slot counts as
busy until they end.

#### Older CodeFlow binaries on the same machine

A 3.1 gate, or a 4.0 line build from before TSK-1145, locks
`full-gate.lock` exclusively and runs alone. Every 4.0 run holds it shared
for its whole life, in both lock folders, before it takes a slot, so the
two never run at the same time, in either order.

| Situation | What happens |
|---|---|
| An older gate starts while a 4.0 run is active | It refuses, as it refuses beside another older gate; an older 4.0 line build told to wait waits instead |
| A 3.1 gate names the holder | It reads the text inside `full-gate.lock`. 4.0 runs never write it, so the 3.1 gate says the holder has not recorded itself, or names a killed 3.1 gate that left its record there |
| An older 4.0 line build names the holder | It reads `full-gate.record`, which names the last admitted 4.0 run. That run may have ended, since no release rewrites the record |
| You want to see what is recorded | Run `codeflow test --lock-status` with a 4.0 binary, or read the slot records `full-gate-<n>.record`: they show the recorded slots and target groups, and the line for `full-gate.lock` says it is the last recorded holder. The stale name goes away when an older gate next gets the lock, once no 4.0 run is active: a 3.1 gate replaces the text inside `full-gate.lock`, and an older 4.0 line build replaces `full-gate.record` |
| A 4.0 run starts while an older gate is active | It refuses at once with `an older CodeFlow binary's gate is running on this machine`, naming the last recorded holder. It takes no slot, starts nothing and does not wait; run it again when that gate ends |
| Targets a killed older gate started still run | A 4.0 run refuses the same way and names their process groups, since they run alone as their gate did |
| A 4.0 run cannot open or lock `full-gate.lock` for any other reason | It refuses with `gate lock unavailable`, naming the file |

The hold lasts as long as the targets of the run that took it:

| Case | Effect on older gates |
|---|---|
| Unix: every target of an admitted 4.0 run | Inherits the run's shared hold on `full-gate.lock`, so older gates stay out while any process of the target that kept it runs: after the gate ends, after it is killed, and for grandchildren too |
| Unix: a heavy quick target or a command under `codeflow reserve` | Its process group is killed when its run ends or is killed, and the run's watcher keeps the hold until no process of that group is left, or until a read of their states confirms that every one left is a zombie |
| Windows | A target and all its descendants end when the gate exits or is killed (a job object). A watcher process outside the job holds `full-gate.lock` shared as well and releases it only once the job has no process left and each of those processes has finished exiting, so older gates stay out until the whole tree has ended (TSK-1318, TSK-1317). A process of the job that the watcher cannot open keeps the hold until its process ID names no process. The watcher ignores the gate's Ctrl+C and console close. If a process in the job cannot end, the gate reports `process-tree termination unconfirmed` after the target's cleanup grace and goes on, and the watcher keeps the hold until the job is empty. If that watcher is itself killed first, as by `taskkill /T` or the end of a job that holds the gate, the hold frees with the gate |
| A daemon that closes the descriptors it inherited | It does not keep the hold, so an older gate can start beside it |
| A daemon that keeps them, such as a build cache server a target starts | Older gates stay out until it exits; new runs are not affected. Stop the daemon to let an older gate in |
| A target that unlocks the inherited descriptor itself | The hold ends for every process sharing it |
| A lock folder on NFS | Linux emulates this lock with per-process locks, so the hold ends with the gate even while its targets run |

Upgrading from an earlier 4.0 line build:

| Case | What to do |
|---|---|
| A build that includes TSK-1145 but not this change | It is not fenced out: when it finds `full-gate.lock` busy it takes a later slot, so it runs beside this version. Let every run of such a build end, or rebuild it from a line that has this change, before running this version on the machine. No released version is such a build |
| Lock files and records such a build left | No cleanup: `full-gate.lock`, `full-gate.record` and the slot files are read as they are. Stale records are reclaimed, a run of that build still holding a slot from 1 up counts as a run, and one holding `full-gate.lock` itself is treated as an older gate |

### Fix a failing check

Work one check at a time, starting with the `FAIL` lines.

1. Run `codeflow doctor` from inside the repository, or run one check with
   `codeflow doctor --check <name>`.
2. Read the message after the check name. It says what the check found and,
   for most checks, the command that fixes it.
3. Apply that fix, or the one in the table above.
4. Rerun the same check with `codeflow doctor --check <name>`.

The fix worked when that check prints `ok`, or when a full run exits 0 with no
`FAIL` line. After a completed trust step the `codex` and `grok` checks
report a note, since doctor cannot see a live harness run.

## A commit is refused by the gitleaks engine

With `git.secret_scan_engine: gitleaks`, a commit can be refused for three
reasons.

- **`git.secret_scan_engine`: the engine cannot run.** The message says
  what was found and names the pin. Run `codeflow doctor --check
  secret-engine` to see the folders searched and the checksum found, install
  the pinned release binary as its row above says, then commit again. At
  `warn` the commit goes ahead with the built-in patterns only.
- **`git.secret_scan`: a possible secret, named by its gitleaks rule.**
  Reword or remove the line, or unstage the file. For a file that is a known
  false positive, such as a list of file digests recorded under their path
  names, allowlist its path in `.gitleaks.toml`, which the hook and the CI
  scan both read. A `.gitleaksignore` fingerprint from CI names a commit, so
  it never covers a staged finding ([policy
  reference](policy-reference.md#the-commit-time-gitleaks-engine)).
  An inline `gitleaks:allow` comment on a staged line does not exempt it.
  For a value inside a file that also needs scanning, allowlist the field
  rather than the path; see [Narrow gitleaks allowlists](#narrow-gitleaks-allowlists).
- **`git.secret_scan`: the staged secret scan is incomplete.** gitleaks
  failed or wrote an error, a git it ran did not exit with 0, the scan's
  private folder or git's trace was replaced while it ran, its report could not be read, a
  staged path holds a backslash, double quote or control character that
  gitleaks cannot read, or git is older than 2.41 and cannot stop a
  `.gitattributes` entry from hiding staged lines, a repository with a promisor remote (a partial clone) is on git older than 2.46 or its setting cannot be read, or a partial clone is missing an object the staged diff needs. The message names which; rename the path, upgrade git or
  fix the cause, then commit again.

A merge Git concludes itself is scanned in `commit-msg`, since Git runs no
`pre-commit` for it. The refusal then appears while `git merge` runs; fix the
merge driver or resolve the merge by hand, and the hand-concluded commit is
scanned in `pre-commit`.

### Narrow gitleaks allowlists

gitleaks' `generic-api-key` rule fires when a field name holds a keyword
such as `access`, `api` or `key` and the value looks random. Three common
false positives, and the narrowest allowlist for each:

| Shape | Example | What the allowlist matches |
|---|---|---|
| A keyword inside an ordinary word in UI copy | `Accessible routes: …` | A match that starts with the word `Accessible` or `Accessibility` |
| An API operation id field | `"apiOp": "…"` | A match that starts with the field name `apiOp` |
| The `key` field of a generated index | `"key": "…"` in `reference-index.json` | A match that starts with `key`, in that file only |

```toml
[[allowlists]]
description = "UI copy: the rule keyword access inside the word Accessible"
regexTarget = "match"
regexes = ['''(?i)^accessib(?:le|ility)\b''']

[[allowlists]]
description = "API operation ids: an apiOp field names an operation"
regexTarget = "match"
regexes = ['''^apiOp["']?\s*[:=]''']

[[allowlists]]
description = "Generated reference index: its key field is an entry id"
condition = "AND"
paths = ['''(?:^|/)reference-index\.json$''']
regexTarget = "match"
regexes = ['''^key["']?\s*:''']
```

Each block matches the start of gitleaks' matched text, so a credential
field beside it is still a finding: `accessible_token = …`, `"apiKey": …`
and `"sessionKey": …` in the same file, and `"key": …` in any other file.
Add only the blocks your project needs, with the file name of your own
index, to `.gitleaks.toml` under its `[extend]` section. The hook reads the
working tree's copy at once. The managed CI scan reads the copy on the
target branch, so land the allowlist change before the change it exempts.

The built-in patterns need no allowlist for dotted message-catalog keys: a
quoted value under a credential-named field is not a finding when it is a
message-catalog key such as `landing.ask.a.password` under `password`
([policy reference](policy-reference.md#the-built-in-secret-patterns)).

## A cancelled standalone task has no planning anchor

If a standalone task was cancelled before its record reached the target,
record the decision in a `plan/` pull request. On the task branch, run
`codeflow task status TSK-NNN cancelled --reason <why> --scope <where it went>`.
Cut the planning branch from the target and copy only the cancelled record
onto it, retaining the Closeout's `- cancelled:` and `- scope:` lines. Set
`Task: TSK-NNN` in the PR body. The range must stay inside
`project-management/`; it must not bring the abandoned product commits.

`codeflow ci` and pre-push accept this planning amendment without a
`codeflow work start` claim and report its task under `no epic`. This route
requires the record to be absent from the merge-base. An active task still
uses its own task branch and `work start`; a record already on the target
uses the ordinary task status route. A push has no `Task:` line yet, so
pre-push refuses only a new cancelled record without its reason or scope,
or a path a planning amendment cannot carry; the pull request check judges
the rest.

## A blocked task refuses its own pull request

`work.stable_planning_anchor: task TSK-NNN is blocked` means the target
still records the task as blocked and this range does not unblock it. When
the Blocker is resolved, run `codeflow task status TSK-NNN todo` on the
task branch, commit the record, and run `codeflow work start TSK-NNN`;
`codeflow ci` then judges the task as `todo` and shows the removed Blocker.
An open `depends_on` predecessor still refuses the task.

## A task waits on an open dependency

`work.stable_planning_anchor: task TSK-NNN depends on TSK-MMM, whose
anchored status is ... not complete` means the target still records the
edge and its predecessor is open. Admission reads the edges from the
merge-base, so committing the task's record again on the task branch does
not change the result. One of these routes clears it:

- Wait until the predecessor is complete on the target, merge the target
  into the task branch, then run `codeflow work start TSK-NNN`.
- Remove or narrow the edge first. For a standalone task, open a pull
  request whose only change is the task's own record, and within it only
  `depends_on`: drop an edge, turn a code edge into a `research` or
  `decision` edge with a `pin`, or add the missing `pin` of such an edge.
  `codeflow ci` admits that range without requiring the target's
  dependency edges to be met, since it starts no work. Once it lands,
  merge the target into the task branch and run `codeflow work start
  TSK-NNN`. An epic task changes its edges through the epic's planning
  amendment.

A range that changes the edges and anything else, code or another file or
another field of the record, is judged against the target's edges and
stays refused.

`work.records: status ... is refused at commit ...` names the one commit
whose status step is illegal; change status with `codeflow task status`,
one legal step per commit. `status history cannot be read` names its cause
and the step that repairs it: fetch full history for a shallow clone,
fetch or repair the object store for a missing object, or fix the record
version for an unparsable one.

## A push is blocked by a quick target

A `git.test_gate_on_push` failure names each failed target and its cause:
an exit code, a timeout with its limit, a termination signal on Unix, or a
runner error. Run `codeflow test --mode quick` to reproduce the failure,
then fix the named target before pushing again. Light targets use the fixed
`timeout_seconds` value in `.codeflow/test-config.json`, default 600 seconds.
Heavy targets use a ceiling four times that base and a separate
`stall_timeout_seconds` window, default 300 seconds. New output or increasing
scoped CPU counts as activity. A silent computing test can exceed the stall
window while a silent idle target stalls when accounting is complete.

`early stall unavailable` means the run uses the ceiling. Linux needs existing
writable cgroup v2 delegation and placement before workload execution for
early stalls; no delegation is set up automatically. An unexpected population
transition, an unpopulated group with a live child, changed launch-child
membership or unreadable accounting selects the ceiling. macOS is ceiling-only in 4.0.0. The monitoring reason is
retained in the summary and run report. Five-minute progress lines show tests
done or unknown and CPU state without extending the deadline. Check this
evidence before increasing a limit.

`stalled: no progress for N s (workers W of M)` and `timed out at the ceiling
after S s` both fail, with exit 124. Dependents name the prerequisite's cause.
Cleanup has a grace, `cleanup_grace_seconds`, default five seconds; the gate
kills a supervised group still running at half of it. An open descendant pipe or unconfirmed
termination cannot turn a timeout into a pass. The run report retains
`termination_unconfirmed` for the allocation/lease consumer (TSK-1279).
A target that reads "ok, clean-up not complete" passed, but the run's lock
records were not updated within `cleanup_records_seconds` (default 60); check
the disk load, and raise that limit or set `cleanup_incomplete` to `block` in
`.codeflow/test-config.json` (TSK-1812).

If all target commands pass but tracked files change during the gate, the
block names those files. Review and commit the intended generated changes,
then rerun the gate on the resulting checkout. A gate error names the error
itself, including failures that occur after the configuration has loaded.

## Every command is refused because the policy authority is unresolved

The guards read policy from the remote's default branch. When
`refs/remotes/origin/HEAD` is unset or unreadable they refuse commands and
edits, naming the ref. Read-only git (`git status`, `log`, `diff`, `show`,
`rev-parse` and the other commands in the
[policy reference](policy-reference.md#read-only-git-while-the-policy-authority-is-unresolved))
still passes, so you can inspect the repository. To clear it, the operator
runs `git remote set-head origin -a`, or `git fetch origin` on git 2.48 or
later; `codeflow doctor --check policy-source` shows the state.

When `refs/remotes/origin/HEAD` names an integration line that is no longer
in the tracking refs, such as an epic line deleted after it landed, the
guards fall back to `refs/remotes/origin/main` only when `main` directly
names a readable commit (TSK-1678). They name the source as a fallback and
do not honour `security.text_guard: relaxed` meanwhile; if `main` is
missing, symbolic, or unreadable, they still refuse. Clear it the same way:
`git fetch origin`, and `git remote set-head origin -a` when origin no
longer has the line.
