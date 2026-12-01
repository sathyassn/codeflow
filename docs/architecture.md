# CodeFlow architecture

<!-- HOW layer. Updated only inside the ship flow, in the same PR as the code,
     when an ADR declares architecture impact. Link to decisions by ADR id;
     never duplicate their content here.
     When an area outgrows this file, graduate it to docs/architecture/<area>.md
     and leave a one-line pointer behind. -->

## Concept

This repository has three areas, and two of them ship inside the one
`codeflow` binary.

The engine is the Rust code, the scaffold is the `assets/` tree a consumer
receives, and the docs describe both. Because the repository is its own first
consumer, the scaffold it ships is the scaffold it runs under. Each surface,
from scaffold to present, is a command of the same binary, never a separate
service.

## Architecture

A three-crate Cargo workspace builds one binary with the scaffold and the
presentation renderer embedded.

```text
  codeflow <command>
        |
        v
  codeflow-cli        main.rs (clap) -> cmd/ handler; embedded.rs
        |
        +--> codeflow-core
        |
        +--> codeflow-present
```

The binary holds all three crates and the embedded `assets/` tree.

- `codeflow-core` owns the discipline engine and `codeflow-present` owns
  bounded local review sessions.
- `codeflow-cli` is a thin dispatcher: `main.rs` is the clap command
  surface over every subcommand, most a small handler in `cmd/` that calls
  into core, while `init` and `update` dispatch inline in `main.rs` to the
  scaffold module. The [command reference](cli.md) lists each subcommand and
  flag, generated from those clap definitions.
- `embedded.rs` embeds `assets/` via rust-embed; debug builds read `assets/`
  from disk for instant scaffold iteration.

Enforcement is structural rather than a module of that dispatcher: four planes
read one policy source, `.codeflow/policy.json`. That area has its own page,
[enforcement planes](architecture/enforcement-planes.md).

## Technical

Each command passes through the crates in the same order; the tables below are
the per-area depth.

### engine: `crates/codeflow-core` + `crates/codeflow-cli` + `crates/codeflow-present`

Core modules grouped by responsibility.

| Area | Modules | What it owns |
|---|---|---|
| Scaffold | `scaffold/` | `init`, `update`, the manifest, 3-way merge, and the ownership classes below, sourced from the rust-embed asset provider |
| Enforcement | `hooks/`, `security/`, `git/`, `delegate.rs`, `integrate.rs`, `remote.rs`, `root_checkout.rs` | the `git-guard`, `exec-guard` and `edit-guard` PreToolUse handlers and the git-client hook stages, the exec guard's text-rule selection, strict unless the landed policy relaxes it (`hooks/sandbox_state.rs`, ADR-0088), the dual-mode `delegate-turn` adapter (the legacy `--result` record-and-signal mode plus the transport-neutral delegate lifecycle state machine in `delegate.rs`, architecture decision record ADR-0036), the secret scanner, git conflict detection and CI wait, the flock-guarded `integrate` primitive with its gate-context token, the GitHub remote-protect adapter, and the root checkout's root branch, the actor read from harness markers, and workspace mode (ADR-0074) |
| Records and knowledge | `models/`, `ledger/`, `workgraph/`, `validate/`, `capability.rs`, `recall.rs`, `registry.rs` | frontmatter models, the JSONL ledger, the work graph, `validate` and its `--docs` referential-integrity lint, including structural task dependency identity, reference and cycle checks, the capability registry parser, full-text search (FTS5) recall, and the cross-repo registry |
| Support | `doctor/`, `settings/`, `status.rs`, `testing/`, `file_lock.rs`, `error.rs`, `reading.rs` | the doctor check table (27 checks: hooks, claude, codex, grok, guard-timeouts, startup-files, sandbox, git-config-includes, config, permissions, policy-source, secret-engine, network, delegates, model-bindings, delegate-roundtrip, repo-integrity, ci-perimeter, remote-perimeter, remote-ref-protection, managed-drift, customization, instructions, reading, test-config, id-registry, adopter-fit), the progressive reading map (`reading.rs`: the per-task reading chain, the conditional reads and their triggers, the orphan check and the advisory size guidelines with their bases (ADR-0083), shared with `artifact_budget_contract`), including bidirectional delegate readiness (Codex auth and Model Context Protocol (MCP) servers, Claude MCP, and Herdr with tmux as the last fallback, the Codex plugin reported only as an optional fallback (ADR-0077); live interactive canaries remain outside the binary) and a sentinel-based consuming-project customization nudge, structured settings merge, generated status views, the test-gate engine, path flock, and pruned error types |

Three hook-plane mechanisms have their own rules:

| Mechanism | Rule |
|---|---|
| Composed deletion (TSK-141) | The shell plane reads it as scoped shell. Each variable, positional parameter and the working directory carry every value they may hold through subshells, branches, loops and function calls, and the deletion is refused when any of them reaches a protected location. The reader is closed-world; its module doc lists the grammar it models, traps and zsh hook functions included. Anything else in command position or between commands makes the state unknown: a sourced file, a name reference, an unmodelled builtin or option, zsh-only syntax, or a command named by an unknown value. A deletion that depends on it is refused as unproven |
| `session-orient` on `UserPromptSubmit` (TSK-128) | The advisory entry reads the payload's event. After a compaction, resume or fork it adds the kernel guidance block; for a prompt that asks for a duration, a status or a complex explanation it adds one rule line (`hooks/guidance.rs`). Contract 3 refuses an older binary on either event. The guards never pass through it. Grok Build ignores these events' output, so it wires only the guards |
| Git-hook shim (SPC-013 R-85) | Runs the `codeflow` binary whose command started git: that command names itself in `CODEFLOW_HOOK_BINARY` for its git children only, and the shim fails when the named binary is missing or not executable. Git run outside codeflow uses the `codeflow` on PATH; the shim refuses the operation, prints repair instructions and exits 1 when there is none or the binary is too old |

The test gate evaluates file and aggregate coverage rules through one verdict.

| Test-gate rule | Behavior |
|---|---|
| `changed_files` rules | rejected at config load, because standalone test runs have no explicit comparison base (ADR-0021); silently evaluating an empty set is not a supported degradation |
| child output | stdout and stderr are drained into bounded tail buffers, with truncation recorded on each target result |
| setup | an adapter over the same typed config boundary: root-only detection, release-embedded templates, and explicit target append all use the deterministic writer and colocated schema |
| automatic setup | may fill an absent or empty config but never replaces populated or malformed project intent |
| target relations | a target may declare the targets it `requires`, the `outputs` it produces, the `narrow` inputs that alone select it, `exclusive` when no other target of its run may run beside it, and `host_exclusive` when no other heavy run on the host may either; the runner schedules producers and prerequisites first and runs targets with no producer and consumer relation in parallel up to `max_parallel`; heavy runs share the host through slot files (`full-gate-<n>.lock`, from 1 up) held beside a shared `host.lock` and a shared `full-gate.lock`, the fence that keeps older binaries' gates out, each sized to the host's job budget (`execution.host_jobs`, else cores lowered by available memory); a dependent of a red target reports "not run: prerequisite failed", and a missing or cyclic `requires` fails the run before any target starts |
| candidate tree | named only after the producers ran; the run fails when generation changed what Git tracks for a file (bytes, kind, owner execute bit) or added or removed a tracked path. Other permission bits (owner read and write, group and other, setuid, setgid, sticky) are not compared, so the check does not enforce filesystem permission safety; [capabilities](capabilities.md) lists this and the inherited limits |
| change-aware selection | every run executes every eligible target unless `--only` limits it: no local run record earns selection credit, since an agent session or the candidate's tests can write any of them (ADR-0089, which supersedes the credit in ADR-0085). `--since` is accepted and narrows nothing. Integration refuses incomplete gates. The [test-gate reference](test-gate.md) defines the declarations and what a record holds |
| result artifact | records the Git tree ID separately from the tracked snapshot digest, per-target command and mode, before/after input and dependency evidence, and explicit skipped targets; environment values are redacted from artifacts. A full run copies its record to `~/.codeflow/gate-runs/<repo>/<run-id>/`, outside any worktree, through anchored walks that refuse links, junctions, hard links and special files on both sides (TSK-1044). A run with a skip is never complete |
| CodeFlow's own full gate | runs the Rust suite once, instrumented (`cargo llvm-cov nextest` with a 90% aggregate line floor), and its journey check reads that run's results by exact test name; the doctest target still runs, and on GitHub the Windows jobs' raw steps re-run the suite independently of the runner: one job builds it once into a nextest archive, twelve partitions split by measured duration run that archive, and one journey job reads their results together and checks that each test ran in exactly one partition, while the Python release journey runs beside them; one `windows` verdict passes only when the build, the other Windows checks, every partition and both journey jobs passed (TSK-265). A push to main whose tree a green pull request run already tested skips the gate and Windows jobs, and both verdicts pass by naming that run, unless the push changes a build cache input (the CI workflow included) or main lacks the present part's apt cache for the current runner image; then every job runs, so main's caches stay current (`scripts/ci-reuse.py`). On GitHub the Linux full gate runs as four parallel `codeflow test --only` parts and two coverage shards behind one `codeflow gates` verdict (TSK-203, TSK-270): each shard runs the instrumented suite on the tests `scripts/coverage-shards.py` gives it by measured duration, and a report job adds up the shards' counters, counts lines as llvm-cov does (`scripts/coverage-merge.py`, which first reproduces llvm-cov's count for each shard), applies the same 90% floor, reads the journeys from the shards' results and checks that each test ran in exactly one shard; the Python journeys run in the checks part |

[CI suites](releasing.md#where-ci-suites-run).

Delegation has two engine surfaces: the legacy `delegate-turn --result`
adapter, and the transport-neutral delegate lifecycle in `delegate.rs`, surfaced
as `codeflow delegate init|arm|wait` and `hook delegate-turn`. Its states and
invariants are on the [delegation page](delegation.md); the rationale is
ADR-0036 and ADR-0037.

A Claude Code task notice for work the turn backgrounded is admitted as a
continuation of that turn when the session transcript shows the turn launched
the task.

- Its record keeps the notice's `prompt_id` and byte digest.
- The Stop that closes it writes a result only after the transcript proves the
  prompt was a native task notice with those bytes. A typed copy poisons the
  run.
- The model may still act on a forged notice within that turn. The check keeps
  it from being recorded as a clean result.

Records follow the Markdown-truth design.

| Records contract | Detail |
|---|---|
| authority | markdown plus YAML frontmatter is the source of truth, the JSONL ledger is the append-only event log, and a SQLite full-text search cache is rebuildable, with no database-as-authority and no embeddings |
| store | core reads through a `RecordStore` trait with a `MarkdownStore` implementation |
| layout | the flat, independently allocated stable-ID layout `project-management/{epics/EPC-NNN.md,specs/SPC-NNN.md,tasks/TSK-NNN.md}` |
| layout reader | one shared layout enumerator keeps the store, docs validator, and recall index on that contract; specs are indexed as project-management recall sources |
| writes | every record write, delete and folder creation the record commands make under `project-management/` and `docs/` goes through one helper (`crates/codeflow-core/src/contained.rs`), which opens each component from the repository root without following a symbolic link, junction or other reparse point and refuses the operation, naming the component, when it finds one. The feedback commands use it too. The creating verbs (`epic new`, `task new`, `spec new`, `adr new`, `feedback new`, follow-ups, `ids retarget`) create a record exclusively; `MarkdownStore`'s create replaces a file, as it always has. A replaced record keeps its Unix permission bits. The docs portal's transaction I/O uses the same helper; scaffold writes keep their own guard (`guard_beneath_root`), and an output path the operator names, such as `update --diff-out`, is not a record write. The module comment states the limits: held handles stop an ancestor swap after the walk, a moved held folder stays the anchor, and hard links and Unix mounts are not isolated |
| relationships | frontmatter owns them: tasks point to an epic or carry a standalone rationale, tasks name direct predecessors, and consuming epics or tasks link specs. Task records carry an `integration_target` and `depends_on` metadata |
| recall | walks source trees without following directory symlinks and applies depth and count budgets; encoded path bytes are index identity while lossy paths are display-only |
| id registry | ids come from a shared registry (ADR-0072, SPC-013): the data branch `codeflow/registry` on the authority remote holds one file per issued id, `ids/<KIND>/<N>.toml`, binding the number to the record's hidden `uid`. `epic new`, `spec new` and `task new` fetch the branch without force, take one more than the highest id ever added in its history or present on any ref, push the new file without force (the host's tip check is the compare-and-swap; a moved tip is retried at most five times), then create the record with that `uid`. Offline, the reservation is a pending local commit that `ids sync` publishes |
| id registry module | `codeflow_core::ids` owns the protocol, the ledger of the registry's history (append-only rule, current and repaired damage, typed restore), the record inventory on every ref, seeding with provenance, and the read-only judgements: `ids check`, the merge rule that binds every added record to its `uid`, and a uniqueness scan over all refs that holds even without a registry |
| id registry enforcement | pre-push and git-guard refuse deletion, force and non-additive ranges on the registry; the enforcing CI job, `commit standards`, runs on `pull_request_target` (the registry step of the `codeflow-policy` workflow, from the default branch) and checks out the default branch at the run's one commit for every pull request, whatever it targets (ADR-0091); push, schedule and dispatch runs check the registry in their own workflow, `codeflow-registry`, under their own name, `registry check`, so they create no trusted verdict check; `remote protect` applies the branch's data profile; `doctor` reports damage, unplaced ids and host assurance. Claims stay advisory (ADR-0072) |
| coordination state | the clone's common git directory holds CodeFlow's coordination working state (`codeflow/coord/`, ADR-0086): one append-only event log of follow-ups, lanes, streams and coordinator events with one sequence, overwritten liveness files, reserved counters, a stable lock and the instance UUID, beside the ledger, locks and registry state. It is an aid, never a control: no gate, hook, CI check or landing reads it, and it never writes a record. Field reference: `docs/coordination-ledger.md` |
| ledger compaction | syncs the directory after installing the merged base and again after deleting fragments, so crash ordering preserves the base |
| documentation validation | checks the non-executable structural graph for well-formed IDs, filenames, references, duplicates, parent/standalone exclusivity, spec readiness, self-edges, and cycles |
| `work start` preflight | read-only; it proves the task and its applicable graph at the merge-base with the declared target, or at HEAD for a standalone task whose record arrives in its own PR (ADR-0076); a code predecessor that is reviewed but not complete is accepted only through a tip pin (`--on TSK-NNN@<sha>`), reviewed directly or followed only by changes to its own record's status and Closeout, and CI still requires it complete at the merge-base when the task lands. The CLI and detached CI share the structural core of that check; only `work start` applies the start gate (status, Blocker, awaiting selection), so CI admits a standalone record that arrives complete with a valid acceptance block |
| out of scope | scheduling and status mutation remain Plan and native-harness concerns (ADR-0040, ADR-0046) |

Judging parent and ancestry reads use `workgraph::history` (TSK-287):

| History read | Rule |
|---|---|
| Reported `cannot verify` | grafts, every ref under a replacement prefix and graph caches inconsistent with commit objects |
| Allowed | ordinary monolithic and split graphs, including in alternates |
| Snapshot | each read-only judgment takes one metadata snapshot, discarded on return |
| Shallow boundaries | walks refuse reached common/private shallow boundaries; a boundary hidden below a range base does not truncate it |
| Spawned queries | require full history, disable commit-graphs and clear repository/object-store redirects; relative graft and shallow overrides resolve in the query directory |
| Landing inventory | retains branches whose history cannot be verified |
| Display-only reads | counted exceptions in `history_read_scan.rs` |

The [history-read sweep](https://github.com/sathyassn/codeflow/blob/main/docs/verification/tsk-287-history-reads.md)
lists guarded callers, graph checks and limits.

Three areas outgrew this file and are graduated, with the pointer left behind:

- Interactive presentation (`codeflow-present`, ADR-0049, ADR-0050,
  ADR-0052): [architecture/present.md](architecture/present.md).
- The four enforcement planes:
  [architecture/enforcement-planes.md](architecture/enforcement-planes.md).
- The shared design system:
  [architecture/utility-presentation.md](architecture/utility-presentation.md).

The runtime posture each harness receives, including the Codex permission
profile and Claude's credential mask, is in
[harness posture](harness-posture.md).

#### Text from the operating system and git

Names, paths and process text that the operating system or git supplies are
bytes, and valid UTF-8 is not promised (issue 79). One layer and one rule
cover the engine.

The layer is `codeflow_core::git::GitName` (`git/name.rs`): the exact bytes of
a ref, branch, remote, worktree, path or tree entry, read once where the name
enters (git2 `*_bytes` accessors, NUL-separated git output, `OsStr` bytes).

| View | Use | On a name that is not UTF-8 |
|---|---|---|
| `bytes()`, `starts_with`, `joined`, a map keyed by `GitName` | comparing, keying, prefix tests, building a path | exact, never lossy |
| `rule_text()` | a rule that needs text (a glob, a task prefix, a config key, a record path) | returns an error that carries the display form, so the read refuses |
| `display()` | output: messages, logs, advice; `display_text()` for a name held as text | escapes invalid bytes and controls as `\xNN`, Default_Ignorable and separator characters as `\u{NNNN}` (not combining marks), and `\` as `\\`; not comparable |
| `display_output()`, `display_json()`, `display_message()`, `display_line()`, `display_path()`, `display_relay()` | printed lines, JSON, message fields, one-line fields and paths, relayed program output | the same escapes, keeping line breaks, tabs and backslashes; JSON writes `\uXXXX`; a message indents its further lines; a field or path escapes its line breaks too; relayed output indents every line; a writer outside the print macros escapes its own fields |
| `display_print()`, `TextBlock`, `term_write!`, `print_block!` | one print call, a terminal writer, a multi-line report | each print call and each `writeln!` into a `TextBlock` indents its further lines that are not already indented, so an interpolated line break cannot start a line at column 0; the caller owns each call's first bytes and starts a line that could begin with checkout text with a fixed label; a report built as a `TextBlock`, or JSON as `TextBlock::json`, prints through a block printer as it stands |
| `os_path()` | a file system path | exact on Unix; refuses where the name cannot be one |
| `storage_key()` | a key that is persisted or put in a map of text | valid text as is, else a lossy form, a NUL and hex: no two names share a key |

The CLI, core and present print macros, the CLI's terminal writers and its
returned errors pass `display_print()`; JSON passes `display_json()`;
message fields pass `display_message()`. Panic and clap output are not
covered.

The rule:

- **A value that is compared or used in a decision is never decoded lossily.**
  A lossy spelling can equal a different valid name (an invalid byte and a real
  U+FFFD both read as U+FFFD). Decisions use the bytes, or `rule_text()`, or
  refuse. Lossy decoding is for display only, and goes through `display()`.
- **Refuse where a wrong value would change a security or identity decision**,
  and say why in a comment at that site, starting "OS text rule" or "Kept
  strict". Refuse and do not skip: a name the check cannot read is work or
  authority it cannot prove (a policy source ref, a remote name, a worktree
  name, a state directory written into a hook command). Where leaving a name
  out only keeps it (cleanup advice, a waiver offered for a branch), it is
  left out and not guessed.
- **A name that only matches a name this tool generates is skipped.** A
  directory entry tested against a UUID or a nonce-suffixed temporary name is
  not one of ours when it is not valid UTF-8, because every generated name is
  ASCII, so the scan moves on.
- **A glob on a name read from disk matches bytes.** In the C locale `?` and
  `[..]` consume one byte, but the lossy spelling holds one character for a
  run of bytes, so it cannot rule such a name out. The deletion guard treats a
  glob with `?`, `[` or `\` that meets a name that is not UTF-8 as unproven,
  and `find -name` keeps such a name as a candidate. A pattern of literals and
  `*` is answered by the lossy spelling as the bytes would answer it. These are
  the two listed matcher exceptions in the scan.
- **Plumbing answers keep names exact.** The id registry's git runner reads text
  answers strictly and name lists as bytes: a name that is not UTF-8 becomes its
  storage key, which no record or registry path equals. A renumber refuses,
  before any write, when a tracked file it reads for links (under `docs/` or a
  record root) has a name that is not UTF-8, because the contained walk
  addresses names as text. Where a platform cannot hold a name (native
  Windows), the key alone stands for the entry.
- **Tree walks read names as bytes.** git2's `Tree::walk` stops with an error
  at a directory whose name is not UTF-8; `git::walk_tree` reads the entries
  as bytes. A record path is valid text, so a path that is not UTF-8 is not a
  record, and a tree under it is never read as one.
- **The hook plane keeps branch text.** A branch that is not valid UTF-8 reads
  as one sentinel name that is always protected, so a guard fails closed, and
  the exact name is kept for display.
- **Decision inputs must be obtained successfully.** File, environment, Git,
  metadata and parse errors refuse, or produce a named unproven result that
  the caller consumes as refusal. They cannot become absent, empty, default,
  skipped or fallback values. The same rule applies when a size or capability
  limit prevents reading an input. Genuine optional absence remains distinct
  from a failed read. JSON, TOML, Markdown and blobs retain their format
  contracts; a read or parse failure names the input and refuses its decision.
- **The grammar's reader removes framing once.** Downstream consumers retain
  already-decoded quote, backslash, LF and NUL content. Idempotent separator
  rules remain separate from delimiter removal. Native environment bytes
  remain `OsString` until a consumer requires text or constructs a path.

A source scan (`crates/codeflow-core/tests/name_decode_scan.rs`) parses every
production source with `syn` and fails on a new `from_utf8_lossy`,
`to_string_lossy` or git2 text accessor (`shorthand`, `symbolic_target`,
`name()` in a file that uses git2) outside the layer, unless it is listed with
the reason it never feeds a decision. The list is keyed by file, enclosing
item and call, with a count, and a stale entry fails. Its decision-input pass
also covers obtaining-to-absent chains, discarded errors, Unicode whitespace
and framing removal. Closed reason tags distinguish separator grammars from
framing readers; `FRAMING_OWNERS` names the latter. An `unproven` row names the
caller that refuses its result. The scan does not resolve types or prove data
flow, so wrapper return types and errors carried through local variables need
a caller audit and site regressions (a collision, refusal or whole-path fixture).

The pre-push and reference-transaction stdin reads are strict by an earlier
decision that the `remedy_clearing` tests pin.

### scaffold: `assets/`

- `assets/base/` holds the shipped scaffold: the AGENTS.md and CLAUDE.md
  templates rendered from the `rule-map.toml` kernel by `scaffold::rule_map`,
  the `.codeflow/rules/` references, the `claude/` artifacts, `policy.json`,
  git-hook shims, docs and pm templates.
- `assets/docs-portal/` holds the optional portal starter.

Each area below is owned by an accepted decision. The mirrored skills and the
capability registry carry the operating detail.

| Area | Owning ADR(s) | Consequence |
|---|---|---|
| Ownership classes | ADR-0011, ADR-0019, ADR-0090 | Fully-managed files (agents, skills, hook shims, CI) refresh by a byte compare and 3-way merge against the shipped base: the committed `.codeflow/.baseline/` copy and the manifest hash until TSK-1087 lands, then the release bases the binary carries and the sparse pack `.codeflow/bases/` (ADR-0090, `SPC-015`); managed-region files (AGENTS.md markers, settings.json codeflow-prefixed keys) touch only their region; schema-versioned user config additively gains new keys with their defaults and never mutates a value you set, while the write-once `docs/` seeds are laid once at init and never touched again. `scaffold-manifest.toml` is the update contract |
| Duo orchestration (`cf-model-orchestrator`) | ADR-0030, ADR-0035, ADR-0041, ADR-0056, ADR-0060 | The stage-aware, harness-neutral entry for routed work in standard/full, decided by touched paths as the root map states; primaries default to high effort and obtain xhigh on trigger without restarting; linked checkouts live under `.worktrees/`; each actual executor first-verifies its unit, the responsible primary accepts it, and a different lineage reviews it independently |
| Optional estimation (`cf-estimate`) | ADR-0057, ADR-0079, ADR-0096 | Shipped to standard/full as progressive disclosure (capability CAP-017); adoption is project-owned `.codeflow/estimate.json`, forecasts and actuals live under the project's existing planning authority, and none of it is scaffold-managed. Two read-only verbs: `estimate check` verifies a supplied allocation, and `estimate outcomes` derives completed tasks' timings from git and compares them with the frozen forecasts. A project may adopt the time-box profile: each planned task carries a band by rubric grade, frozen at breakdown, as a stop rule beside the forecasts, never a gate. Minimal receives no method files |
| Design direction (`cf-design`) | ADR-0043, ADR-0051 | Material product, UX, interaction or visual work records a proportionate `DESIGN_INTENT` inside the epic's planning change; the qualified Claude judgment role leads intent and owns design implementation and fidelity; refinement after selection stays bounded to one named unresolved choice, and no second design database appears |
| Editorial quality (`cf-editorial-review`) | ADR-0032 | Substantial prose loads the mirrored skill rather than expanding the always-loaded contract; truth and policy outrank philosophy, voice and requested tone, and the Claude judgment primary owns the final contextual verdict |
| Task graphs and verification strength | ADR-0040 | A multi-task plan settles one acyclic graph whose guards represent genuine decisions; property tests, targeted mutation testing and architecture fitness checks are earned from risk and oracle evidence, and CodeFlow never becomes a task scheduler |
| Review materiality | ADR-0034 | Substantiated material and systemic findings precede cosmetics, evidence confidence stays distinct from severity, security keeps its Common Vulnerability Scoring System (CVSS) vocabulary, and out-of-scope material risk is routed without silent scope expansion |
| Critical-path stewardship | ADR-0038, ADR-0017 | The current critical path never licenses weaker quality, testing, security, review, documentation or recovery; escalation is reserved for a true external dependency or an intent-level choice; a gate is the check, not the CI job name, and a completed same-check in a sibling job or local run satisfies it |
| Runtime autonomy and settings | ADR-0025, ADR-0026, ADR-0028, ADR-0039, ADR-0060 | Claude's project settings are a fail-closed sandbox with file secret denies and exact raw model/cloud environment denies; a failed sandboxed command may request an auto-classified unsandboxed retry only for a trusted installed tool that needs host state, and arbitrary bypass stays outside the contract. The plan records the responsible primary separately from the actual executor. Detail: [harness posture](harness-posture.md) |
| Model and harness qualification (`cf-evaluate-model`) | ADR-0027 | A new model, harness, permission profile or material instruction revision is qualified over fresh one-commit disposable repositories in supervised native interactive sessions; no engine model router, headless peer runner, CI model call or general cleanup command is added. Detail: [model and harness upgrades](model-upgrades.md) |
| Binding facts versus durable doctrine | ADR-0039, ADR-0041, ADR-0054, ADR-0069 | `current-ensemble.json` is the schema 5 model catalog: families, product lines with ordered versions and pinned ids, seats with their designations, duties with their participants, effort floors and triggers. `codeflow models resolve` is the one read-only command that turns it into a duty's participants, pinned ids, efforts and obligations, or names the open participant; it launches nothing. For the cross-family reviews (`independent-plan`, `unit-review`, `body-review`, `design-and-editorial-review`) it lists every eligible seat outside the author's family in preference order, Codex first, then Grok, says the author lineage is required when `--author` is absent, and reports reduced assurance only when no other-family seat has an eligible version; Grok fills no build or design duty (ADR-0075 D3), and `computer-use-qa` stays with Codex and Claude because no Grok harness in the catalog can run it. `routing-policy.json` and `harnesses.json` own the fast-changing triggers and capability catalog while the orchestrator keeps stable role duties; a consuming project maps a stable role to an approved binding ID in `.codeflow/model-selection.json`, an absent or empty file keeps the managed catalog, and doctor fails closed on a malformed, missing, ineligible, unsupported, drifted or lineage-collapsing override. Schema 2 of that file may also name a later line of the design owner seat as a design co-owner or consultant, which counts only as committed on the task's integration target and gives the engine-owned `design-approval` duty, and standing extra-family reviews by area (ADR-0069 note of 2026-10-04). Interactive Grok Build is a first-class host; Hermes (an outer coordinator, not a native CodeFlow host) normally delegates the whole repository task |
| Layered code verification | ADR-0042 | Project-owned deterministic lanes cover the applicable syntax/style, software composition analysis (SCA), source and data flow, taint, secret and architecture rules while the two primary lineages review intent and semantics; a deterministic red result blocks regardless of model agreement, and consuming projects choose their own analyzer or record the residual risk |
| Whole-flow and UI isolation | ADR-0044 | Each material changed journey records one faithful vertical run across its applicable changed boundaries; concurrent UI tasks receive isolated browser state, non-overlapping endpoints, namespaced data, run-scoped artifacts and verified teardown; `codeflow status` reports removable, dirty and unproven resources and never deletes |
| Session review CLI (`codeflow present`) | ADR-0049, ADR-0050, ADR-0052 | Agents author this session's catalog document and the runtime owns chrome and the Comment tool; it is neither a documentation portal nor a clone of the design-exploration board |
| Documentation portal bundle | ADR-0048, ADR-0058 | A separate managed bundle, absent until `codeflow portal setup --path <dir>` adopts it and records its root, release, hashes and ownership in `.codeflow/docs-portal.json`; the exact-pinned Node adapter is the sole author of disposable pages, twins, `llms.txt` and evidence from one clean committed snapshot; drift, collisions and edited retirement stop every portal write; `codeflow validate --portal` re-derives the byte claims without executing project code |
| Utility presentation system | ADR-0053, ADR-0063 | One shared design system of tokens, type roles, altitude grammar, and stage grammar backs both `cf-present` and the portal, with a contract test failing the build on token drift |

### docs: `docs/`

The six-layer knowledge model this file belongs to. The decision records live
in `docs/decisions/` and are listed on the [decision map](decision-map.md).
