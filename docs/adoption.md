# Adopting CodeFlow

## Concept

**You adopt CodeFlow by running one command at one of three tiers.**

Every tier installs the same git-discipline floor. The tier only decides how
much working method comes with it.

- Minimal suits any repository, standard suits code projects, and full suits
  programs whose work outlives sessions.
- No tier changes how strictly the floor is enforced, and no tier installs remote branch protection.
  Remote rules need the host's permissions and are your decision; `codeflow
  remote protect` applies them when you choose to, as rulesets it owns. It
  requires the checks on a branch that is up to date with its base,
  because a check tests the merge with the base as it was when the run
  started: two pull requests each green on an older base can merge and leave
  the branch red. `codeflow doctor --check remote-perimeter` reads the live
  rules back and warns when they do not require that.
- A project can start at minimal and move up later. A lower-tier request
  never removes files.

## Architecture

**The tier sets what `init` installs, and the ownership class sets what a later
`update` may change.**

- The tier is recorded in `.codeflow/project.toml`.
- Running `init` again at a higher tier is an idempotent additive upgrade. A
  lower-tier request is ignored, so the recorded tier stays active and no
  files are removed. The binary must be at least the pinned version.
- Each tier is a clean
  superset of the one below, and the enforcement floor is the same at all three
  (architecture decision record ADR-0019).
- The tier alone does not decide whether durable-work checks are active,
  because historical CodeFlow task records in an existing repository can keep
  them on.

| Tier | Adds | For |
|---|---|---|
| `--minimal` | The complete git-discipline enforcement floor: all five git hooks (`pre-commit`, `commit-msg`, `pre-push`, `pre-merge-commit`, `reference-transaction`), the continuous integration (CI) check, the in-session `git-guard` and `exec-guard` plus the orient and summary hooks (`.claude/settings.json` and the `.codex/` starter), the armed `policy.json`, `.gitignore`, and a lean `AGENTS.md` and `CLAUDE.md` | Any repo: doc-sets, config repos, small tools |
| `--standard` (default) | Everything in minimal, plus the develop-loop method (`cf-*` skills, reviewer agents, the pipeline), the six-layer `docs/` spine, the full contract, the test gate, recall capture and harness integration | Code projects |
| `--full` | Everything in standard, plus `project-management/` (epics, tasks, specs, templates) and the `validate --docs` referential lint | Programs whose work outlives sessions |

Once the files are on disk, ownership decides what a later `update` may touch.
Five classes cover every managed path.

| Class | Examples | What `update` does |
|---|---|---|
| Fully-managed | `.claude/` agents, skills; git-hook shims; CI template | Replaced if you never touched them. If you did, 3-way merged from `.codeflow/.baseline/`, with conflicts written as `.new` files plus a report |
| Managed-region | `AGENTS.md` / `CLAUDE.md` markers; `.gitignore` markers; `.claude/settings.json` codeflow keys | Only the marked region or codeflow-owned keys are rewritten; everything else is yours |
| User-owned, schema-versioned | `.codeflow/policy.json`, `.codeflow/project.toml` | Only *new* keys are added with their defaults and reported; values you set are never mutated |
| User-owned docs (write-once seeds) | all of `docs/`: product, architecture, capabilities, ADRs | Seeded once at init; `update` never mutates them, so they are yours to edit and own |
| Engine-generated | `.codeflow/manifest.json`, `.codeflow/.baseline/`, `status` / `orient` views | Rewritten by the binary; never hand-edit |

`CHANGELOG.md` and `changelog.d/` belong to no class; they are yours. The first
`init` creates them unless the top folder already holds release notes. A
`CHANGELOG.md` that is empty, or that holds only the beginning of CodeFlow's
own template, for example its heading, is completed: your text stays and the
rest is added. `init` changes no other file or folder of yours with one of
these names. Wait until any `init` has ended before you save an entry: a save
made between its last look at the file and its write is lost. `update` never
touches them, and a project set up earlier does not get them.

Where project facts live:

- `docs/product.md` describes the consuming project's purpose, users, scope
  and non-goals. It does not describe the CodeFlow CLI.
- `docs/architecture.md` describes how that project is built.
- `AGENTS.md` holds common project facts, commands and constraints.
  `CLAUDE.md` carries only Claude-specific differences.
- CodeFlow adds no competing `project.md` or `projects.md`.

Runtime autonomy and harness settings are in
[harness posture](harness-posture.md). Qualifying a new model or harness is in
[model and harness upgrades](model-upgrades.md).

## Technical

Each section below is one step, in the order a project meets them.

### Install the binary

Install the single `codeflow` binary on `PATH`, where every repository's hooks
call it.

| Release | Platforms | Assets |
|---|---|---|
| 3.1.0 and later | `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc` | A `.tar.xz` archive per macOS and Linux target, a `.zip` archive for Windows, a `.sha256` file per archive, a `sha256.sum`, a shell installer, a PowerShell installer and a source archive |
| 3.0.0 | `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu` | A `.tar.xz` archive per target, a `.sha256` file per archive, a `sha256.sum`, a shell installer and a source archive; no Windows asset |
| Before 3.0.0 | Varies by release | Check a release's asset list before pinning it |

| Path | Use it when |
|---|---|
| The shell installer | You install the latest release on macOS, on Linux or in WSL2, the preferred Windows route for Linux-native tooling or Claude sandboxing |
| The PowerShell installer | You install the latest release, 3.1.0 or later, on native Windows; Git for Windows is required |
| `cargo install --locked --path crates/codeflow-cli` | You build from a checkout and have a Rust toolchain |
| One platform archive checked against its `.sha256` file | You are pinning a version or scripting the install |

1. Pick a path from the table.
2. Run the installer on macOS or Linux:

   ```sh
   curl -fsSL https://github.com/sathyassn/codeflow/releases/latest/download/codeflow-cli-installer.sh | sh
   ```

   On native Windows, in PowerShell:

   ```powershell
   powershell -ExecutionPolicy Bypass -c "irm https://github.com/sathyassn/codeflow/releases/latest/download/codeflow-cli-installer.ps1 | iex"
   ```

   Or build from a checkout:

   ```sh
   cargo install --locked --path crates/codeflow-cli
   ```

   Or pin one archive. Substitute the version you pin and your platform's
   target (the Windows archive is a `.zip`). Each archive unpacks to a
   directory of the same name that holds the `codeflow` binary. The subshell
   stops at the first failure, before anything unchecked is extracted or
   installed. `D` must be a directory on your `PATH`:

   ```sh
   V=v3.0.0 A=codeflow-cli-aarch64-apple-darwin D="$HOME/.cargo/bin"
   B=https://github.com/sathyassn/codeflow/releases/download/$V
   (
     set -e
     mkdir -p /tmp/cf && cd /tmp/cf
     curl -fsSLO "$B/$A.tar.xz"
     curl -fsSLO "$B/$A.tar.xz.sha256"
     shasum -a 256 -c "$A.tar.xz.sha256"
     tar -xf "$A.tar.xz"
     mkdir -p "$D"
     install "$A/codeflow" "$D/"
   )
   ```

`codeflow --version` prints the version you installed.

### Adopt a new or existing repository

Run `codeflow init` from the project root at the lowest tier whose conventions
the project accepts.

1. Change to the intended project root. `init` and `update` act on the current
   directory and do not look for a Git root.
2. Inventory what exists: source and build units, deployables, release and data
   owners, instructions, docs, work tracking, hooks and CI.
3. Pick a tier. Init does not rearrange product source. It installs the fixed
   homes in the table below, and no link or config setting relocates them.
4. For an existing repository, create an adoption branch and run
   `codeflow init --minimal` or a higher tier. For a new one, run:

   ```sh
   mkdir myproject && cd myproject && git init -b main
   codeflow init --standard --yes    # scaffold; offline; sane defaults
   ```

5. Inspect every created, skipped or merged file. Init preserves existing
   content mechanically, but a skipped file or combined instruction file may
   still need reconciling by hand. Do not use `--force` to get past a collision.
6. At standard or full, run `/cf-customize`. It verifies the installed harness
   settings and tools, then walks the project's own docs, instructions,
   manifests, CI commands, policy and required Model Context Protocol (MCP)
   servers. CodeFlow never invents these facts or silently changes global
   harness settings, so review them and commit.
7. With an empty remote, push the scaffold commit yourself with the
   override, which lifts only the protected-branch rules:

   ```sh
   git remote add origin <url>
   CODEFLOW_HUMAN_OVERRIDE=1 git push -u origin main
   # the hooks read policy only from the default branch (ADR-0091)
   git remote set-head origin main
   ```

8. Start the first feature on a `feat/*` branch in a worktree and land it by
   PR, or with `codeflow integrate` when there is no remote.

| Behavior | New repository | Existing repository |
|---|---|---|
| Commit | `init` makes the `chore: scaffold codeflow standard tier` commit for you | Nothing is committed; the files wait for you to review and commit them on a branch |
| Existing files | None to protect | Never overwritten; an existing `CLAUDE.md`, `.claude/settings.json` or `.gitignore` is merged by region |
| Git hooks | Wired through `core.hooksPath`, and branch policy is armed | If `.husky/` or a custom `core.hooksPath` exists, codeflow leaves hooks alone, records `git_hooks = "unwired"`, and the report shows how to add the `pre-commit`, `commit-msg`, `pre-merge-commit`, `reference-transaction` and `pre-push` shims to your manager |

| Fixed home | Installed at |
|---|---|
| Root `AGENTS.md` and `CLAUDE.md` | Every tier |
| Documentation entry points under `docs/` | Standard and full |
| CodeFlow records and templates under `project-management/` | Full |

| Case | What to know |
|---|---|
| The scaffold commit on a new repository | The one sanctioned commit before the gates guard the repository, so the first PR meets no policy wall. The secret scan is never relaxed, even for that commit |
| Hooks in `.git/hooks`, such as those `pre-commit install` writes | Git stops running them once `init` sets `core.hooksPath`. The report names each one and moves nothing. You choose to move the check into CI or a supported hook manager, or to call it from a project-owned hooks folder, set as `core.hooksPath`, that also calls the CodeFlow shims. `update` and `codeflow doctor` repeat the report while `core.hooksPath` names CodeFlow's hooks and the files stay |
| An existing default branch that has never carried a policy, such as a hosted repository's "Initial commit" | The adoption branch is pushed through the hooks and its task completes in its own PR, with no hook skip and no direct push to the default branch. Until the policy lands there, release branches are named by the built-in pattern `integration/release-*`, as for a remote with no default branch yet. This holds only when no commit in the default branch's history has carried `.codeflow/policy.json`. A policy that was there and was removed still refuses the push: restore it through a reviewed PR. A clone that cannot prove the absence, because it is shallow, grafted, replaced or missing objects, also refuses: fetch the full history (`git fetch --unshallow`) |
| The starter ADR in an existing repository | `init` writes `docs/decisions/ADR-0001-stack-choice.md` with its `uid` and reserves ADR-0001 in the local id registry without contacting the remote. The first push publishes the reservation, so the adoption PR adds a record the registry already binds and needs no `codeflow ids admit` step. If the reservation cannot be made, the init report names that step |
| Update-ignore settings and `/cf-customize` | Update-ignore settings do not choose paths for the first scaffold, and `/cf-customize` runs after init without resolving collisions for you |
| Unrelated files in a CodeFlow record home | They can make `validate --docs` report a collision even when durable-work tracking is inactive. Resolve the conflict |
| Moving up later | Re-run `init` at `--standard`, then `--full`, when the work needs more method. Each step is additive and idempotent. |
| Where task work happens | The root checkout stays on its root branch and takes no task work, which happens in linked worktrees under `.worktrees/` |
| An umbrella repository that holds several projects, each its own repository | Uses workspace mode instead: see [workspace mode](workspace-mode.md) and `codeflow init --workspace` |

| Policy key in `.codeflow/policy.json` | Sets |
|---|---|
| `git.root_branch` | The root branch, when it is not the default branch |
| `git.root_checkout_commits` | How a commit on the root checkout on another branch is judged |
| `git.worktree_locations` | Where linked worktrees may live |

The printed report lists every file written and ends with the next step.
`codeflow doctor` shows unwired hooks and keeps a reminder visible while
scaffold sentinels remain.

### Bots, kept PR templates and release tools

`init` reports what it finds that CodeFlow's checks would otherwise break.
None of it changes a policy level.

**Dependency and release bots.** Dependabot, Renovate and release actions
open pull requests whose branch names and commit messages fail CodeFlow's
rules. Add a trusted profile per bot to `git.automation_profiles` in
`.codeflow/policy.json`:

```json
"automation_profiles": [
  {
    "name": "dependabot",
    "actors": ["dependabot[bot]"],
    "branch_pattern": "dependabot/**",
    "task": "dependency update",
    "sections": {
      "Summary": "Automated dependency update opened by Dependabot.",
      "Changes": "- the dependency bump named in the title",
      "Testing": "The full CI suite runs on this pull request.",
      "Reviews": "None: automated update, reviewed at merge.",
      "Release impact": "- Impact: patch\n- Breaking: no\n- Rationale: dependency update.\n- Migration: none"
    }
  }
]
```

| Profile rule | Behavior |
|---|---|
| When it applies | In `codeflow ci` only, when the actor the workflow passes (`--actor`) and the branch both match, and only as the target branch's policy states it, so a pull request cannot add a profile for itself |
| What it skips | Branch naming, the commit message shape rules and the pull request (PR) Summary shape (`git.pr_summary`), since the bot writes its body to its own format |
| What still runs | Tests, the secret scan, AI attribution, emoji, the dash rule, the release declaration, and PR sections at their configured level; `sections` only supplies the headings the bot body leaves out |
| Trusted actor | Only in a GitHub Actions pull request event from the same repository, and only as that event's own actor. In a local run, in another CI and on a fork pull request, the actor is `unknown` whatever `--actor` says, and no profile applies |
| `task` | Names the unit the bot's pull requests are. Every pull request needs a `Task:` line and a bot names no task record, so `codeflow ci` puts the profile's unit on that line when the bot body has none. A profile without `task` leaves every bot pull request with a finding for the missing line (`git.pr_one_task`: `block` for new projects, `warn` for existing projects whose policy omits the key). This works where durable work tracking is off (the standard and minimal tiers), where any non-empty unit name is accepted |
| Bots at the full tier | The `Task:` line must name a `TSK-NNN` or `EPC-NNN` record, or every epic a planning amendment changes (`EPC-001, EPC-002`), so a bot's unit name is refused there. A dependency update lands through a task of its own, opened by a person or an agent, whose pull request carries the bump. The bot's pull request is closed once that task lands |

**A PR template you already have.**

| Situation | Behavior |
|---|---|
| `init` finds your template | Keeps it and installs no second template; `update` never merges into it or writes a `.new` beside it |
| Its headings differ from `git.pr_required_sections` | The run records `git.pr_section_mapping` as `diagnosed` with a proposed mapping (for example `Summary -> Description`) and asks you to decide, as in the next table |

| Decision | What happens |
|---|---|
| accepted | the check reads your template's headings in place of the mapped ones |
| refused | the missing required headings are appended to your template |
| custom | you set `git.pr_required_sections` and `git.pr_code_sections` yourself in a reviewed change |

| Situation | Behavior |
|---|---|
| A pull request that changes only Markdown under `docs/` or `project-management/`, outside your product and watched contract paths and the other shared contract surfaces | Whatever the decision, it needs just Summary and Changes of your required list, under the template's headings when the mapping is accepted, and may leave out Release impact |
| A run without a terminal (`--yes`, CI) | Leaves the state `diagnosed`, and `codeflow doctor` repeats it |
| While the mapping is diagnosed | The PR-section check runs at `warn` only on a fresh install whose policy file `init` created; a `pr_sections` value already in your policy file stays in force, even when it equals the default |
| The Summary shape while diagnosed | The Summary shape check (`git.pr_summary`) runs at `warn` at most while the mapping is diagnosed, whatever `pr_sections` says; a lower `pr_summary` level stays as you set it |
| `codeflow ci` | Prints each check's effective level and where it comes from (`configured`, `shipped default` or `diagnosed`) |
| These policy edits, and the keys `codeflow update` adds | Spliced into the file as you wrote it, so no other byte changes; a policy with no `git` object gains one |
| A template reached through a symlink out of the repository | Never read or written |

**Release tools.** `release.backend` in `.codeflow/project.toml` names who owns
the version of each release unit.

| Value | Meaning |
|---|---|
| `none` (default at every tier) | CodeFlow checks only the PR's Release impact declaration (`git.pr_release_impact`, warn by default); it calculates no version |
| `external` | another tool owns versions (release-please, Changesets, semantic-release, cargo-release, GoReleaser); CodeFlow checks the declaration and `breaking_watch_paths` only |
| `codeflow` | you adopted CodeFlow's release calculator explicitly |

| Release rule | Detail |
|---|---|
| One version authority per release unit | `init`, `codeflow ci` and `doctor` say so when a release tool's configuration sits beside `none` or `codeflow` |
| A kept PR template | Keeping the PR template is not consent to a calculator |
| The calculator CodeFlow ships, `scripts/release.py` | Serves CodeFlow's own repository: one Rust workspace versioned from `Cargo.toml`, with its `CHANGELOG.md` in Keep a Changelog form. Other projects use `none` or `external` |
| The minimal tier | Installs no release process: declare each PR's Release impact in its body, and if you publish releases, let your own tool own the version and set `backend = "external"` |

### Configure test targets

Tell `codeflow test` which commands to run for each part of the project.

1. Run `codeflow test setup`. With no options it checks only root-level
   `Cargo.toml`, `package.json`, `go.mod`, `pyproject.toml` or `setup.py`
   markers and writes the detected targets into an absent or empty
   `.codeflow/test-config.json`. It does not inspect workspaces recursively or
   guess package boundaries.
2. Or start from a template, or add targets one at a time:

   ```sh
   codeflow test setup --list-templates
   codeflow test setup --template example-rust.json
   codeflow test setup --add-target
   ```

3. For a monorepo, start from `monorepo-multi-target.json` or add one target
   per package, each with its repository-relative `cwd`.
4. Review every command against the project.
5. Setup never replaces a populated or malformed config by itself. To replace
   one, run `codeflow test setup --template <name> --replace`.

`codeflow test` and `codeflow doctor --check test-config` both pass.

### Organize durable work

At the full tier, durable work lives in `project-management/` as records with
stable ids. [How work moves to main](delivery.md) covers how they reach `main`;
the table below gives the commands.

| Record or step | How |
|---|---|
| Epic (EPC) | `codeflow epic new`, in the one planning PR that breaks a brief or spec into the epic, every task with its criteria, and the edges |
| Spec (SPC) | `codeflow spec new --for <epic-or-task>`, when a contract consumers rely on must be pinned; approved once it has no open questions |
| Task (TSK) in an epic | `codeflow task new` on the epic's `plan/` branch; the record is anchored in that planning change |
| Standalone task | `codeflow task new --standalone-reason <why>` on the task's own branch; the record and the code land in the same reviewed PR |
| Start a task | `codeflow work claim TSK-NNN`, then `codeflow work start TSK-NNN` on `task/TSK-NNN-<slug>` before editing. The worktree rules (`.codeflow/rules/worktrees.md`, "Where a branch starts") say which branch it starts from and what to do when a predecessor has not landed |
| A later change of scope | One batched epic amendment on a `plan/` branch, reviewed once; a task changes only its own criteria, in its own PR, and CI prints the change for the reviewer |
| A team tracker already owns the portfolio | Link its ids in `external_refs`; do not mirror its status, specs or task trees |
| Operator feedback (FB) | `codeflow feedback new --topic <topic> --source chat "<summary>"` for feedback that sets a standing rule, declines or reorders planned work, or spans several units; `codeflow feedback status` places, closes, declines or supersedes it, and `codeflow feedback list` shows it by topic. Topics are `[feedback] topics` in `.codeflow/project.toml` |

### Update

| Motion | How | Effect |
|---|---|---|
| Upgrade the binary | Re-run an install path: the `curl \| sh` installer again, or `git pull` then `cargo install --locked --path crates/codeflow-cli`, or download the newer archive (see Install). There is no self-updater (`install-updater = false`) | Improves every repo at once, because hooks call `codeflow` from `PATH` |
| `codeflow update` per repo | Run it in the repository | Refreshes scaffold files. Until you do, every command prints a version-skew warning |

1. Upgrade the `codeflow` on `PATH` first. A binary
   older than a [new policy key](policy-reference.md#where-a-new-key-goes)
   rejects the policy file, which blocks every commit until you upgrade.
2. Run `codeflow update --plan` to see which files the update would add, change,
   delete or keep because you changed them. It writes nothing, so an agent
   session can run it. It plans only its own version and names the binary to
   use for any other.
3. Run `codeflow update` in the repository. Add `--diff <FILE>` to export the
   changes without project values (`docs/cli.md`).
4. Resolve each `<name>.new`, move it over the live file, then rerun `codeflow update`.

| Case | What `update` does |
|---|---|
| Binary older than the project's `scaffold_version` | Both `update` and a repeated `init` refuse before changing project files, including with `--force`. Install the pinned version named in the error and retry |
| Unparsable `scaffold_version` | Both commands refuse and name the value and `.codeflow/project.toml`; correct it and retry |
| Binary released before this safeguard | Can still lower the pin and replace managed files with older assets |
| Unmodified managed file | Replaced |
| Managed file you changed | 3-way merged from the baseline; anything that cannot merge is written beside it as `<name>.new` with a report entry, never clobbered or skipped. `--force` replaces instead of merging |
| Pending conflict resolution | Keep `.codeflow/.pending-update/` until update accepts the resolution. It holds pristine candidate content; the baseline and manifest always describe shipped content, never the resolved file |
| Resolved file with no `.new` | Removing the proposal confirms the live resolution, including a choice to keep the original file. Update records the saved shipped baseline. The same release reports retained customisation as `kept (user-modified)`; later changes merge from that base |
| Proposal still present or conflict markers remain | Refuses before writes, including with `--force`. Resolve the markers, move the proposal over the live file and retry |
| Unreadable pending record, or baseline or manifest hash outside the recorded old and new shipped versions | Refuses before writes. Restore the inconsistent metadata from a known-good copy and retry |
| Unmodified managed file the new version no longer ships | Removed with its baseline and manifest record, so it cannot collide with its replacement (ADR-0011), as when `.claude/commands/*` became `.claude/skills/*` |
| No longer shipped, but could hold your content: a modified managed file, a managed-region file, a user-owned file | Kept and left unmanaged, never deleted |
| No longer shipped, but codeflow did not write it, or cannot delete it: a file that was already in place with the shipped content when update or init first recorded it, a file with an open `<name>.new` proposal (the proposal stays too), a folder or link in its place, or a file the delete is refused for | Kept and left unmanaged, named once in the update's output. An update cut off before it saved its record leaves nothing a later update cannot clean up |
| Shared design module `cf-ui` (`[ui] parts` in `.codeflow/project.toml`) | Opt-in; absent `[ui]` installs nothing. Allowed parts are `skill`, `terminal` and `web`, and `init`, `update` and `update --plan` warn about any other value and install nothing; once parts are installed, they refuse it before writes, so a mistake deletes nothing. The shared look lives once under `.codeflow/ui/look/` (32 files for `skill` or `web`; `terminal.json` and `states.json` for `terminal`), web parts and board files under `.codeflow/ui/`, and font and icon licences always travel with them. Files in `.codeflow/ui/` are checksum-only with no `.codeflow/.baseline/` copy and no 3-way merge: local edits stay untouched and upstream updates write `<name>.new`. Removing a part deletes its unmodified files (once no remaining part needs them) and keeps and names modified ones |
| New `.codeflow/policy.json` key, such as those added in ADR-0007 | Inserted with its shipped default and reported; values you set are untouched |
| A `--minimal` repository initialized before the full floor moved into minimal | Gains the rest of the enforcement plane |

The version-skew warning is gone and no `.new` file remains.

**CI pins its binary too.** The scaffolded workflows install the release
named by `scaffold_version` in the target branch's `.codeflow/project.toml`.

| Pinned CI part | Behavior |
|---|---|
| Verification | The release is checked against its `sha256.sum` and the target's pinned digests (below). A mismatch fails the job and installs nothing unverified |
| Commit and PR-body standards | Run in `codeflow-policy.yml` on `pull_request_target`. GitHub runs that workflow from the default branch, so a pull request cannot edit the job that judges it |
| The judging commit | The job checks out the default branch's commit, whose pin and policy judge every pull request (ADR-0091); it fails without `.codeflow/policy.json` |
| Other events | Check the id registry in `codeflow-registry.yml`, never under a `trusted:` name |

An upgrade therefore takes two pull requests, in order:

1. Install the new binary locally, run `codeflow update --pin <version>`,
   and land the pin it raises. The target's current binary judges it, and
   the `candidate codeflow` job tests the new one.
2. On a new branch, run `codeflow update` and land its new keys and files;
   the new binary judges them.

| Case | What happens |
|---|---|
| A pull request adds policy keys before step 1 has landed | It fails with a message naming this order: the enforcing job reads the head's policy as data and fails when the pinned binary cannot read it |
| A pull request lowers the pin | The target's binary still judges it, and the job then fails |
| A branch started before the target raised its pin and kept the pin it started from | It lowers nothing and is judged by the new binary |
| A raised pin | Its release is installed separately and only tested |
| A hand-raised pin that leaves an older `[scaffold_sha256]` table | The `candidate codeflow` job fails closed and names `codeflow update --pin <version>` |
| `codeflow doctor` | Reports the version CI installs and whether it is checked against pinned digests or `sha256.sum` alone, a digest table CI would refuse, a raise alone (step 1), a lowered pin, or new policy keys or schema carried before the raise has landed, with this order |
| The git hook shims | Check the binary first and warn when it is older than they are, then run the checks it has |

The other CI templates carry the same pin:

| Other CI templates | Detail |
|---|---|
| Which ones | `.gitlab-ci.yml`, `bitbucket-pipelines.yml` and `ci-generic.sh`, in `assets/base/ci/` of the CodeFlow repository; copy the one your host needs |
| What they run | One shared script. It reads the pin from the target branch's current commit, installs that release with the same verification, and runs `codeflow ci` from a checkout of that commit, so the target's policy judges the change |

| Managed CI, 3.1.0 | What it does |
|---|---|
| Pinned release digests | `codeflow update --pin <version>` downloads the release's `sha256.sum` and its Linux and macOS archives, refuses any that does not match, and writes only `scaffold_version` and a `[scaffold_sha256]` table of one digest per platform. Once the target pins it, every installer requires the archive to match it as well as `sha256.sum`, since whoever replaces a release asset can replace `sha256.sum` too |
| A table CI cannot use | One from another version, missing the runner's platform, declared or keyed twice, written as a quoted header, an inline or dotted table or a sub-table, a table holding any line but plain `key = "value"` entries, or a state with a backslash in a header or before a line's first `=`, three quote marks in a row on any line but a full-line comment (they could open a multi-line string), a line starting with a character that is not printable ASCII (a byte-order mark or a Unicode space could hide the header), a control character other than a tab, a header or key name outside printable ASCII, or a carriage return inside a line fails the job closed, even where a value, an array element or a comment happens to match. CodeFlow writes the values it serializes so they never match; a name you wrote yourself is kept, so `--pin` refuses and doctor names the line to rewrite. Keep the plain table `--pin` writes |
| No table | The install checks `sha256.sum` alone and warns, so a fresh `codeflow init` and the pull request adding the table pass |
| Project setup hook | A project that needs its own toolchain commits `.codeflow/ci-setup.sh`. The gates job and the shared script source it under `set -eu` just before `codeflow test --strict`, so its exports reach the gate and a failing command fails the job. `codeflow update` never writes it. It is project code with the gate's authority |
| Secret scan range | A pull request scans only its own commits and a push only its pushed range, so a finding already in the base no longer fails every pull request. A weekly schedule and manual dispatch scan the full history, as do a branch-creating push and a push whose previous tip is gone; each run prints what it read. Exemptions come only from the trusted commit. To adopt: run `codeflow update`, review the merged workflow, land it on the default branch (the only place the schedule runs) and check the scheduled run appears |
| Security review levels | The `security review` job reads `git.security_review`, `git.dep_audit` and the `osv-scanner.toml` suppressions from the trusted commit (the pull request's base, or the pushed commit), so a pull request cannot lower them; osv-scanner runs with `--no-ignore`. A missing file, key or unknown value fails the job, so add a missing key by hand and land it before the 3.1.0 workflow; `codeflow update` does not restore a deleted key. `codeflow ci` names a change that lowers either key or edits the setup hook. When the `ignoreUntil` date of an `[[IgnoredVulns]]` entry has passed, the entry still applies and the job prints a warning with the `codeflow task new` line for its review, which a person runs. A new advisory, a failed or incomplete scan and an advisory whose `[[PackageOverrides]]` entry ended at its `effectiveUntil` fail the job only where one of the two keys is `block`; both ship as `warn`, which reports them |
| Project exception hook | A project that records dependency-audit exceptions in its own reviewed register commits `.codeflow/audit-exceptions.sh`, so the managed step needs no local edit. When the audit finds advisories and the trusted commit holds the hook, the step exports the trusted commit's files to a folder outside the checkout, runs the hook there with `bash` and passes only when the hook accepts every finding. Inputs: `CODEFLOW_AUDIT_FINDINGS`, a file with one finding per line (advisory id, package, version, ecosystem, lockfile, aliases, tab separated), plus `CODEFLOW_TRUSTED_SHA` and `CODEFLOW_TRUSTED_ROOT`. Exit contract: print the accepted findings unchanged, one per line; a failing exit or a line that is no finding accepts nothing, and a scan that logged any error, such as a lockfile it could not read, never reaches the hook. The hook and the register it reads come from the trusted commit, so a pull request cannot accept its own findings; the failure advice names the hook when it exists, and without it the `osv-scanner.toml` route is as before. The hook alone judges the dates in the register: a hook that drops a row at its date still fails the job that day, so change it as the example in the CI guide shows if a passed date shall only open a task. Details: `assets/base/ci/README.md` |
| `codeflow doctor --check ci-perimeter` | Names the check CI applies on the target (pinned digests or `sha256.sum` alone), a table it would refuse, a table the checkout changes, and the setup hook with its first command |

| Host | Target commit |
|---|---|
| GitLab | `CI_MERGE_REQUEST_TARGET_BRANCH_SHA` in a merged results pipeline. An ordinary merge request pipeline leaves it empty, so the job fetches `CI_MERGE_REQUEST_TARGET_BRANCH_NAME` from the merge request's project and fails when it cannot. It never uses `CI_MERGE_REQUEST_DIFF_BASE_SHA`, the diff's base, which stays behind when the target advances |
| Bitbucket | `BITBUCKET_PR_DESTINATION_COMMIT`. Atlassian does not list that variable, so when it is unset the step fetches `BITBUCKET_PR_DESTINATION_BRANCH` from `origin` and fails when it cannot. Bitbucket merges the destination branch into the working tree before the step, so `codeflow test` and `validate --docs` run on that merge while `codeflow ci` judges `BITBUCKET_COMMIT` against the target |
| `ci-generic.sh` | Its first argument; it refuses to run without one |

The pin does not defend the CI file itself:

| CI file limit | Detail |
|---|---|
| Where the job file runs from | The pull request, on a GitHub `pull_request` event and on every GitLab and Bitbucket pipeline, so a pull request that edits it can change its own install step. Only `codeflow-policy.yml` runs from the default branch |
| What you set | Require review of your CI files (`.github/workflows/`, `.gitlab-ci.yml`, `bitbucket-pipelines.yml`) and `.codeflow/` in your host's rules, for example with a code owners file and a branch rule that requires code owner review. CodeFlow does not configure those settings |

**Keys `codeflow update` adds for records and checks.** A value the project
set is kept.

| Key | Values | Effect |
|---|---|---|
| `git.work_records` | `block` or `warn` | An `off` from an unreleased build is rewritten to `warn` with a notice. In a project that already has epic, spec or task records, `update` also records `work_records_baseline` in `.codeflow/project.toml` once, as the current commit. Records whose bytes are unchanged since that commit keep the rules they were written under. A status change, a criteria change or a new record follows the status verbs' rules. A task completed before that commit, with no acceptance block, reopens with `codeflow task status <id> todo --reason <text>`, which keeps its Closeout and adds the line `- reopened: <text>` |
| `git.work_planning` | `block` or `warn`, default `warn` | The level at which `work start` and `codeflow ci` report the planning checks: a valid workgraph, a record for the task the branch carries, and that record anchored on its target. Pre-commit does not run them |
| `git.conflict_markers` | default `block` | Reported as added. The pre-commit hook and `codeflow ci` refuse an unresolved conflict marker on a line a change adds to a text file; existing lines are not judged. A file that must hold markers, such as a test fixture or a page about git, sets `conflict-marker-size` for its path in `.gitattributes` to a length its markers do not have. A team that wants a softer start sets the key to `warn` or `off` in a reviewed policy change |

**Rules of form that only warn.** From 4.3.0 these print a note in a new
project and the work goes on. The keys stand under `git` in
`.codeflow/policy.json`.

| Rule | Key | A new policy file |
|---|---|---|
| Length of the commit title | `git.commit_length`, new in 4.3.0 | does not list the key, which means `warn` |
| Shape and length of the commit body | `git.commit_body` | `warn` |
| Branch name | `git.branch_naming` | `warn` |
| Sections of a pull request | `git.pr_sections` | `warn` |
| Shape of the Summary | `git.pr_summary` | does not list the key, which means `warn` |
| Planning order | `git.work_planning` | `warn` |
| One task for each pull request | `git.pr_one_task`, new in 4.3.0 | `block` in a new file from 4.4.0; omitted in an existing file keeps `warn` |

In an existing project:

| The key in your file | What `codeflow update` does | What you can do |
|---|---|---|
| `block` | Keeps it, lists the rule and prints one command | Run `codeflow update --lighter-rules` to move all of them to `warn` |
| any other value | Keeps it | Nothing is needed |
| missing | The rule follows the new default, `warn`. The update names it with the line that sets it to `block` | Add that line to refuse. For the two new keys, first bring every binary you run and pin to 4.3.0 or later, since an older one rejects a key it does not know |

| About `codeflow update --lighter-rules` | What happens |
|---|---|
| What it changes | These keys and nothing else. It prints each line as it is afterwards, and on a second run it says that there is nothing to move |
| Your project requires a commit footer and `git.commit_format` is not `block` | It leaves `git.commit_body` at `block`, because at `warn` a commit without that footer would only warn. It says so and names the change that lets it move the key |
| The run is interrupted | The policy file is either the old one or the new one. A hard stop can leave a temporary copy beside it, named `.codeflow/.policy.json.<id>.tmp`, which you can delete |
| Somebody saves the policy file while the command runs | The command changes nothing and asks you to run it again. It looks a last time directly before it replaces the file, so only an edit saved in the instant after that look is lost |
| When the change counts | It is a policy change, so it lands as your project lands those. `codeflow ci` judges a pull request by the policy of its target branch, and the hooks judge by the policy of the default branch |

Secrets, protected branches and the test gate still refuse. The commit type,
AI attribution and emoji refuse by default (`block`), wherever their keys are
not lowered.

| `git.test_gate_on_push` from 4.4.0 | What happens |
|---|---|
| `warn` | Rules at `block` by default stop the push too; setting a rule to `warn` on the destination's default branch lowers it everywhere (commit hook, `codeflow ci` and hosted check), not only at push. |
| `off` or `allow` | At `off` or `allow`, `codeflow ci` over the pushed range still runs and its rules at `block` refuse; the release preflight does not run then. |

For a footer your project requires
(`git.commit_required_footers`), this table applies:

| A required footer from 4.3.0 | What happens when it is missing |
|---|---|
| Its level | The stricter level of `git.commit_body` and `git.commit_format` |
| Your file has no `git.commit_body` key | It is refused, so an update takes no such refusal away |
| `git.commit_body` at `warn`, `git.commit_format` at `block` | It is refused at the commit and in `codeflow ci`, where it printed a warning before |
| `git.commit_format` at `warn` or `off` | Moving `git.commit_body` to `warn` makes a missing footer warn too |
| The check before a push | Treats a missing footer as it did before 4.3.0, also in commits made before you required it |

#### Read token for `codeflow ci`

Since 4.0.0, the GitHub Actions step that runs `codeflow ci` in a private
repository needs the run's read token. The command asks the repository for its
default branch and that branch's policy, and the shipped checkouts keep no
credential.

```yaml
permissions:
  contents: read
steps:
  - name: codeflow ci
    env:
      CODEFLOW_CI_TOKEN: ${{ github.token }}
    run: codeflow ci ...
```

| Your workflow | What to do |
|---|---|
| The shipped `codeflow-policy.yml`, not edited | Nothing by hand: `codeflow update` adds the line |
| The shipped file with your own edits | Update merges the line. When it cannot, it leaves `codeflow-policy.yml.new` beside the file, and the line is missing until you take it over |
| A workflow you wrote yourself that calls `codeflow ci` | Add the line by hand; update never changes that file |

| About the token | Detail |
|---|---|
| When the line takes effect | Once it has landed on the default branch, where `codeflow-policy.yml` runs from |
| Which step gets it | Only that one. The token is sent only to the run's own repository over HTTPS and is written nowhere. No personal token or repository secret is needed |
| Without it | A private repository refuses the question, and the check stops under [`ci.destination_unavailable`](policy-reference.md#destination-lookup-failures) with "The missing input is CODEFLOW_CI_TOKEN". No policy level turns this off. A public repository answers without the token |

### Refusals and operator relief

| Question | Answer |
|---|---|
| Which policy judges an agent session | The landed policy on the remote, so a local edit cannot relax it |
| What a refusal names | The rule and the operator's route |
| How relief works | Set that rule's level in a reviewed change. Install the new binary before `codeflow update` |

Detail is in
[enforcement planes](architecture/enforcement-planes.md#in-session-guards)
and, for Codex hook trust, [harness posture](harness-posture.md).

### Rolling out CodeFlow v4 across repositories

Before you install anything, write down the version `codeflow --version`
prints; the [way back](#way-back-to-the-earlier-version) reinstalls it. Then
install the chosen v4 release and repeat this checklist in each repository.

| Step | Action |
|---|---|
| Save the starting state | Start clean. Write down the starting commit; the way back needs it. If you created the optional `.codeflow/review-notes.md`, save a private copy. The scaffold manifest excludes this file, so `codeflow update` never overwrites it. Never copy notes between repositories. |
| Refresh | For pinned CI, land the [pin update](#update) first. Run `codeflow update` on a fresh branch. Resolve `.new` proposals and rerun until clean. |
| Inspect | Review managed files, baseline and manifest together. Preserve local policy and required checks. In a private GitHub repository, check that every step that runs `codeflow ci` has its [read token](#read-token-for-codeflow-ci). Compare notes byte for byte and restore any changes before committing. |
| Verify | Run `codeflow validate --docs` and `codeflow test --mode quick`. Inspect a [shadow receipt report](cli.md#review-verdict-receipts) and confirm the CI triggers. |

#### Way back to the earlier version

These steps restore the managed files, the CI pin and the earlier binary
together.

| Keep | Until | Why |
|---|---|---|
| The newer binary | Step 4 | The hooks read the policy of the default branch, and an earlier binary can refuse a policy with newer keys |
| The update's branches | Step 5 passes | An unmerged branch can hold the only copy of the conflicts you resolved |

1. On a fresh branch from the default branch, revert in one commit what landed
   of the two pull requests:

   | Landed | Revert |
   |---|---|
   | Neither | Nothing; go to step 4 |
   | Only the pin | The pin |
   | Only the update, as in a project without pinned CI | The update |
   | The pin and the update | The update first, then the pin |

   | Landed as | Command |
   |---|---|
   | A merge commit | `git revert --no-commit -m 1 <commit>` |
   | One squashed commit | `git revert --no-commit <commit>` |
   | Several rebased commits | `git revert --no-commit <commit>` for each, newest first |

   Git refuses the next revert while a file is unmerged, so finish a conflict
   first:

   | Conflict step | How |
   |---|---|
   | Resolve | `git status` lists the files. In each one, keep every edit of later work and take back only the lines of the pull request you are reverting, then remove the markers |
   | Mark as resolved | `git add <file>`, or `git rm <file>` when the file must go |
   | Go on | When `git diff --name-only --diff-filter=U` prints nothing, run the next revert. Do not commit in between |

   After the last revert, commit once:
   `git commit -m "revert: return codeflow to <earlier-version>"`.
2. Compare the notes with your saved copy. Then check each file that the
   reverted commits changed, first of all where a revert stopped with a
   conflict. A list of changed files alone cannot show a lost edit:

   | Command | What to check |
   |---|---|
   | `git diff --name-only <commit>^1 <commit>` | Lists the files of a merge or squashed commit |
   | `git diff <starting-commit> HEAD -- <file>` | Every line it shows must come from other work that landed since the start |
   | `git log -p <starting-commit>..HEAD -- <file>` | Every edit of that other work must still be in the file |

3. Open one pull request. CI judges it with the newer binary. The GitLab,
   Bitbucket and `ci-generic.sh` jobs fail every pull request that lowers the
   pin. Keep that check in place. A person who may merge past a failed check
   reviews the diff and decides about this one pull request; an agent never
   does.
4. When it has landed, [install the archive](#install-the-binary) of the
   earlier version. One binary serves every repository on a machine, so
   first take back each repository you updated:

   | Binary | In a mixed state |
   |---|---|
   | Newer | Works in a returned repository and prints the version-skew warning |
   | Earlier | Refuses `codeflow update` in a repository with the newer pin |

5. Check with the earlier binary: `codeflow update` changes no file, and
   `codeflow doctor --check managed-drift`, `codeflow validate --docs` and
   `codeflow test --mode quick` pass.

#### Fast checks for a main-only CI setup

| Shipped workflow | When it runs |
|---|---|
| `codeflow-ci.yml`, the hosted test gate | On every pull request, including those targeting integration branches, and on every push to `main` or `master`: `essential` when a short test would run there, and `full` otherwise. While the pinned `codeflow` is older than 4.3.0, these runs use `full`. The nightly run and manual runs always use `full` |
| `codeflow-registry.yml` | Also on pushes to `integration/**` |

The next table describes a **target design** in which only pull requests into
`main` trigger hosted CI. CodeFlow ships no toggle for this design.
Keep the shipped checks in place unless your repository has reviewed and
adopted its own workflow changes.

| Where | Checks |
|---|---|
| Local | Focused tests, shadow receipt checks and the full candidate gate before proposing a merge into `main` |
| Both | Formatting, record validation and quick deterministic tests with matching tools and inputs |
| CI | Hosted test gate, secret scan, dependency audit, trusted policy, pull request metadata and provenance checks |
| At merge | Reuse green results only for unchanged trees, workflows and trusted inputs. Rerun missing or stale checks first |
| Local, optional | Mutation testing on changed logic. Inspect survivors for missing tests or equivalent behavior. Never block a merge on the score alone |

### The daily flow

```text
  codeflow orient
        |
        v
  task, branch and worktree        task/TSK-NNN-<slug>, never the root
        |
        v
  small commits                    hooks check every commit, merge, push
        |
        v
  one PR with a Task: line         codeflow ci and the test gate
        |
        v
  one review by the other lineage  material findings fixed in the same PR
        |
        v
  land on the integration line     or a human merges into main
```

1. **Orient and route.** Read the SessionStart digest, or run `codeflow orient`.
   The paths a change touches decide its entry: "Route by touched paths" in
   your `AGENTS.md` names the work that starts with `/cf-model-orchestrator`.
   Other edits go direct.
2. **Attach to a task and branch in a worktree.** Every change names a task
   before substantive work starts. Work on a
   `task/TSK-NNN-<slug>` branch, or another `{prefix}/{kebab-name}`, in a
   worktree, never on the root checkout.
3. **Commit small.** The hooks in the table below check every commit, merge and
   push. Keep `codeflow test --mode quick` and `codeflow validate --docs` green
   before push. Before review, merge the latest head of the task's declared
   target into its branch and resolve conflicts on the task branch.
4. **Open one PR for the whole task.** Its body carries a `Task:` line,
   the template sections, and the test evidence with revision and command. [How
   work moves to main](delivery.md) gives the forms of that line and says when
   Release impact is required.
5. **One review, then land.** A seat of the other model lineage reviews the
   whole change once, and a material finding is fixed in the same PR. A
   reviewed head for an integration line joins its next batch. When the PR
   targets `main`, a human merges it once the required checks are evidenced
   green. An agent's `gh pr merge` into a protected base is blocked.
6. **With no remote**, land with `codeflow integrate <branch> --into <target>`.
   A human can override the git layer for a local merge or a protected
   push with `CODEFLOW_HUMAN_OVERRIDE=1`.

| Hook | Checks |
|---|---|
| `pre-commit` | Commit on a protected branch, secret scan, and unresolved conflict markers on added lines |
| `commit-msg` | Conventional format, no AI attribution, no emoji; by default it only warns about a description over 50 characters, a subject over 72 and a body that is not short bullets (ADR-0020) |
| `pre-merge-commit`, `reference-transaction` | Protected-branch merge and ref rules; `reference-transaction` also catches fast-forward merges, `reset --hard` and `branch -D` |
| `pre-push` | Protected-branch rules, test gate; branch naming, which only warns by default |

### Related guides

| Topic | Guide |
|---|---|
| How work moves from a request to `main`: one PR per task, landing in batches, epic close, and what happens when something changes midway | [how work moves to main](delivery.md) |
| The opt-in repository guide portal, and reading this guide locally | [opt-in documentation portal](capabilities/CAP-015-opt-in-documentation-portal.md) |
| Second opinions and edit handoffs to the other model family | [delegation](delegation.md) |
| Interactive review documents for complex results | [interactive review documents](present-guide.md) |
| The record rules, stronger verification techniques and choosing a code analyzer | [duo model orchestration](capabilities/CAP-010-duo-model-orchestration.md) |
| What each of the four enforcement planes catches | [enforcement planes](architecture/enforcement-planes.md) |
| Where durable work belongs next to an external tracker | [duo model orchestration](capabilities/CAP-010-duo-model-orchestration.md) |
