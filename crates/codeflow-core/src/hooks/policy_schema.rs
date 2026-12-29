//! The `.codeflow/policy.json` key schema — one registry describing every
//! leaf key (path, kind, valid values, purpose, sharp edges), plus the strict
//! validator built on it.
//!
//! Consumers get only the binary, so the file must be fully discoverable and
//! strictly checkable from the binary alone: `codeflow policy explain` renders
//! this registry, `codeflow policy show` reads it to report effective values,
//! and [`validate_policy_file`] walks it to fail loudly on an invalid file —
//! naming the offending key, its value, and the valid set — instead of the
//! enforcement loader's silent whole-file fallback to defaults (which would
//! quietly discard a consumer's hardened configuration). Defaults are rendered
//! live from the real [`Policy::default`], never hand-maintained literals, and
//! a drift-guard test pins the registry to the serde fields both ways.
//!
//! # Where a new key goes
//!
//! One rule decides, and a test holds it (TSK-280, issue 118).
//!
//! **A new key lives in this registry and in the code default
//! ([`Policy::default`]) only.** It is not written to the shipped template
//! (`assets/base/policy.json`) or to this repository's installed policy
//! (`.codeflow/policy.json`). Give the key a note that ends with the
//! sentence "The shipped policy file does not list it, so an older binary
//! never meets the key." (`git.pr_summary` and `git.claim_remotes` carry it).
//!
//! Why: `codeflow update` inserts every template key into an adopter's
//! policy file, and a binary that does not know a key rejects the whole file
//! as unknown, which blocks every commit. The binary on `PATH` and the
//! binary a CI job pins can both be older than the one that ran `update`.
//! The two-step upgrade in `docs/adoption.md` (first raise and land the
//! pin, then run `codeflow update` on a new branch) protects an adopter who
//! follows it. This rule keeps the release that introduces a key from
//! depending on that: its template never carries the key, so `update`
//! never writes it for an older binary to reject. A key placed in the
//! template and the installed policy together also passes the
//! `repository_update_noop` test, so that test does not catch it.
//!
//! **A key may join the template and the installed policy only when the last
//! released binary already lists it**, which is after the release that
//! introduced it has published, and only when the file must carry a value
//! that differs from the code default. An adopter on an older release then
//! reaches the key through the same two-step upgrade. Most keys never need
//! to: the code default already applies when a file omits the key.
//!
//! The check is `tests/policy_key_placement.rs`. It fails when the template
//! or the installed policy names a key that the last release's pinned schema
//! (`tests/fixtures/policy-schema-last-release.tsv`: each key with its kind
//! and valid values) does not hold, or gives a known key a value of the wrong
//! kind. It also updates a fixture project at the last release and runs the
//! same check on the result. The pinned schema stands in for the released
//! validator: it does not repeat that validator's key-specific checks, so these
//! are fast unit checks only. The authority for "a project at the last
//! release still loads after `codeflow update`" is
//! `crates/codeflow-cli/tests/policy_last_release_journey.rs`, which runs a
//! binary built from the release tag. The pinned schema is refreshed from the release tag, in the
//! change that first needs the newer schema; a stale one is the safe side,
//! because it only keeps a newer key out of the template. The reader-facing copy of
//! this rule is "Where a new key goes" in `docs/policy-reference.md`.

use std::fmt;
use std::path::Path;

use serde_json::Value;

use super::policy::Policy;

/// The four accepted [`PolicyLevel`](super::PolicyLevel) spellings, in the
/// serde `lowercase` form a policy file must use.
pub const LEVEL_VALUES: [&str; 4] = ["off", "warn", "allow", "block"];

/// The [`LEVEL_VALUES`] joined for error messages and rendering.
pub const LEVEL_VALUES_TEXT: &str = "off, warn, allow, block";

/// One-paragraph legend for what each level does — `explain` prints it once
/// instead of repeating it per key.
pub const LEVEL_LEGEND: &str =
    "block = violations stop the operation; warn = violations are reported \
     and the operation proceeds; allow = explicitly permitted; off = the check \
     is not run. `allow` and `off` are BOTH inactive; only warn/block enforce.";

/// The JSON value kind of a policy leaf key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    /// An enforcement level: one of [`LEVEL_VALUES`].
    Level,
    /// A non-negative integer (`u32`).
    UInt,
    /// An array of strings.
    StringList,
    /// A free-form string.
    String,
    /// A closed enum accepting exactly the listed values.
    Enum(&'static [&'static str]),
    /// A list of automation profile objects (SPC-013 R-82).
    Profiles,
    /// The PR-section mapping object (SPC-013 R-84).
    SectionMapping,
    /// Legacy retry entries, validated for compatibility but never enforced.
    RetryEntries,
    /// Path denial declarations with explained exceptions.
    PathRules,
    /// The size or ignored-file rule object (TSK-323).
    ContentRule,
}

impl KeyKind {
    /// Short type name for rendering (`Level`, `uint`, `string list`, …).
    #[must_use]
    pub fn type_name(self) -> &'static str {
        match self {
            Self::Level => "Level",
            Self::UInt => "uint",
            Self::StringList => "string list",
            Self::String => "string",
            Self::Enum(_) => "enum",
            Self::Profiles => "profile list",
            Self::SectionMapping | Self::ContentRule => "object",
            Self::RetryEntries => "entry list",
            Self::PathRules => "path rule list",
        }
    }
}

/// Schema entry for one leaf key of `.codeflow/policy.json`.
#[derive(Debug, Clone, Copy)]
pub struct KeySpec {
    /// Dotted leaf path, e.g. `git.commit_ticket_pattern`.
    pub path: &'static str,
    /// The JSON value kind the key accepts.
    pub kind: KeyKind,
    /// Valid values / format, as consumer-facing text.
    pub valid: &'static str,
    /// One-line purpose.
    pub purpose: &'static str,
    /// Sharp edges and interdependencies; empty when there are none.
    pub notes: &'static str,
}

/// Accepted compatibility keys with no enforcement reader. This list grants
/// no behavior; it makes the absence explicit in diagnostics and the contract.
pub const UNSUPPORTED_KEYS: &[&str] = &[
    "git.direct_changes",
    "git.clean_regenerable",
    "security.script_bypass",
    "security.interpreter_scan",
    "security.enforcement_baseline",
    "security.workflow_pushes",
    "security.sandbox_retry",
    "security.sandbox_retry_allow",
];

impl KeySpec {
    /// Whether this accepted key has no implementation.
    #[must_use]
    pub fn is_unsupported(self) -> bool {
        UNSUPPORTED_KEYS.contains(&self.path)
    }
}

/// Valid-values text shared by every Level key.
const LEVEL_VALID: &str = "off | warn | allow | block";

/// The complete key schema: every leaf key the [`Policy`] structs deserialize,
/// in file order (top-level, then `git`, `security` and `guidance`). A drift-guard test
/// pins this table to the serde fields in both directions.
pub const SCHEMA: [KeySpec; 91] = [
    // ---- top-level -------------------------------------------------------
    KeySpec {
        path: "schema_version",
        kind: KeyKind::UInt,
        valid: "a non-negative integer",
        purpose: "Version of the policy.json schema.",
        notes: "The scaffold writes 1; the loader does not read or migrate on \
                it today (inert).",
    },
    // ---- git: protected branches -----------------------------------------
    KeySpec {
        path: "git.protected_branches",
        kind: KeyKind::StringList,
        valid: "an array of branch names or glob patterns (e.g. release/*)",
        purpose: "Branches every enforcement plane treats as protected.",
        notes: "Globs use the `glob` crate's syntax; read by all four planes. \
                Prefix folding: git-guard and the reference-transaction hook compare the `refs/heads/` and `refs/remotes/` prefix of a ref name with ASCII case folded, and refuse an `update-ref` or `symbolic-ref` name whose `refs/` prefix matches only that way. \
                Protected-name folding: they match a name and this list with ASCII case folded, because a case-insensitive filesystem stores `refs/heads/MAIN` as the loose ref of `main`; this fails closed, so a distinct branch such as `Main` is refused on a case-sensitive filesystem too while `main` is protected. \
                Non-ASCII local names where the directory folds: a case-insensitive filesystem (the macOS and Windows defaults) also folds some non-ASCII characters to ASCII letters (`ſ` names the same file as `s`), so where the git directory is on one, a branch name with a non-ASCII byte counts as protected and such an `update-ref` or `symbolic-ref` name is refused; on a case-sensitive git directory such names are ordinary. \
                Fetched tracking names: a fetch may still write such names under exactly `refs/remotes/` and `refs/tags/`; where the git directory folds names, the hook refuses a written ref whose name, or a directory along it, folds onto another spelling once case and Unicode normalization are ignored, and a tracking ref whose branch, the part after the longest configured `refs/remotes/<remote>/` prefix, folds onto a protected branch it does not name (under no configured remote every possible branch is judged), so a fetch of `MAIN` beside `main` or of `INTEGRATION/x` beside `integration/y` fails as a whole while `feat/MAIN` fetches. \
                Housekeeping passes: a transaction line that keeps its value, as `git pack-refs` and `git gc` write, passes. \
                Retargeted commands: the guards probe the git directory once per invocation, a probe that cannot decide counting as case-insensitive, and a command run in another repository (`-C`, `--git-dir`, `GIT_DIR`, `cd`) is judged by that repository's own probe, an unreadable one counting as case-insensitive. \
                Readiness needs the hook: that refusal is the control against a fetched alias, so on a case-insensitive filesystem readiness needs the hook installed with `local_ref_protection` at `block`; readiness and the sync allowance also read a remote-tracking ref only under the spelling git stored, listing every ref and comparing names byte for byte, which catches an alias only while the genuine ref is packed or absent. \
                Edit guard: it folds case for paths under the git directory, refuses any such path with a non-ASCII component, and refuses direct writes under `.git/refs/heads`.",
    },
    KeySpec {
        path: "git.commit_to_protected",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "A commit made directly on a protected branch.",
        notes: "A human may override the git layer with CODEFLOW_HUMAN_OVERRIDE=1.",
    },
    KeySpec {
        path: "git.push_to_protected",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "A push to a protected branch.",
        notes: "A human may override the git layer with CODEFLOW_HUMAN_OVERRIDE=1 for a \
                fast-forward push; force pushes and deletions stay refused.",
    },
    KeySpec {
        path: "git.force_push_protected",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "A force-push to a protected branch.",
        notes: "",
    },
    KeySpec {
        path: "git.force_push_unprotected",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "A force-push to a NON-protected branch.",
        notes: "The only non-strict default (allow); it sanctions the \
                durability push with --force-with-lease; set block to forbid.",
    },
    KeySpec {
        path: "git.delete_protected",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Deleting a protected branch.",
        notes: "",
    },
    KeySpec {
        path: "git.hard_reset_protected",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "A hard reset on a protected branch.",
        notes: "",
    },
    KeySpec {
        path: "git.merge_to_protected",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "A merge commit landing on a protected branch.",
        notes: "PR merge and `codeflow integrate` are the sanctioned paths; a \
                human may override the git layer with CODEFLOW_HUMAN_OVERRIDE=1.",
    },
    KeySpec {
        path: "git.pr_merge_to_protected",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "A `gh pr merge` whose base branch is protected (git-guard only).",
        notes: "",
    },
    KeySpec {
        path: "git.agent_push_refused_branches",
        kind: KeyKind::StringList,
        valid: "an array of branch names or `*` patterns (e.g. integration/*), matched as `git.protected_branches` is matched; an empty array refuses none",
        purpose: "Branches an agent never pushes: git-guard and exec-guard refuse an agent push that updates or deletes one, in any push form and whatever credential Git uses.",
        notes: "Read only from the landed policy at the remote's default \
                branch, like every guard key, so an uncommitted or \
                branch-local edit has no effect until it lands there. A \
                fixed floor stays refused whatever the list holds: the \
                default branch the policy is read at, `main` and `master`. \
                An empty list lets agents push the lines it would name \
                where the credential allows; the GitHub CLI credential \
                admission still never admits an `integration/` name. The \
                guards read a value that is not an array of non-empty \
                strings without a space or control character as the \
                default list, and \
                validation reports a value that is not an array of \
                strings. A push of every \
                branch (`--all`, `--branches`, `--mirror`, a wildcard) is \
                refused, as is a push whose destination the guard does not \
                read: `git send-pack`, `git http-push`, `git subtree push`, \
                a remote helper run by hand, and a push that leaves its \
                destination to `push.default` other than `simple` or \
                `current` or to a `remote.<name>.push` mapping. The git \
                hooks do not read the key, so the operator's own pushes are \
                unaffected. Landing a reviewed pull request with `gh pr \
                merge` is a separate rule, `git.pr_merge_to_protected`, \
                which this key does not change.",
    },
    KeySpec {
        path: "git.agent_remote_urls",
        kind: KeyKind::StringList,
        valid: "an array of remote URLs, each `https://` or a local absolute path, written exactly as `git remote get-url origin` prints it; an empty array admits none",
        purpose: "The `origin` URLs for which the guards let an agent's fetch or push use the GitHub CLI credential helper.",
        notes: "Read only from the landed policy at the remote's default \
                branch, so an uncommitted or branch-local edit, or a URL \
                set by hand with `git remote set-url`, has no effect until \
                a reviewed policy naming it lands there. `origin`'s \
                configured URL must equal an entry byte for byte: a \
                trailing slash, a missing `.git` or a change of case is a \
                different URL. Unset or empty, agents' fetches and pushes \
                that reach the helper keep the account finding. The guards \
                read a value that is not an array of non-empty strings as \
                empty, and validation reports a value that is not an array \
                of strings. The git hooks do not read the key.",
    },
    KeySpec {
        path: "git.local_ref_protection",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Any local update of a protected ref that did not come from the remote.",
        notes: "The reference-transaction backstop (ADR-0007): catches \
                fast-forward merges, reset --hard, and branch -D that classic \
                client hooks miss. In session, git-guard also refuses a forced \
                branch move aimed at a protected branch (`git branch -f`, `-M` \
                or `-C`, `git checkout -B`, `git switch -C`, `git worktree add \
                -B`, flag clusters and abbreviations included), resolving \
                `@{-N}` and `@{upstream}` in the target repository and refusing \
                one it cannot resolve or that an earlier git command on the line \
                may change.",
    },
    KeySpec {
        path: "git.hook_integrity",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Tampering with the enforcement plane itself (hooksPath flips, hook-skip envs, hook/policy writes).",
        notes: "Agent guards (ADR-0009). A write to Git's alternate object lists \
                (`objects/info/alternates`, `objects/info/http-alternates`, in the common \
                directory a linked worktree shares) refuses like a write to hooks, refs or \
                config, since an alternate store adds objects Git reads as its own; reading \
                them stays allowed. Local-edit relief never disables protection \
                of remote-tracking refs, packed-refs or Git config authority metadata. \
                git-guard refuses a `sed`, `find`, `xargs` or `parallel` that \
                can change files when its command line names an enforcement \
                path in any spelling the file system reads as one (a search \
                pattern in the command an `xargs` or `find` runs names \
                nothing), a recursive `rm` or a `chmod` or `chown` of a directory holding enforcement \
                files, and a recursive `rm`, `trash`, `find -delete` or `git \
                clean -ff` of a registered worktree, a directory holding one, or \
                a target it cannot resolve where worktrees live. exec-guard \
                refuses an interpreter (`python`, `python3`, `node`, `nodejs`, \
                `perl`, `ruby`, a version suffix included) whose inline code or \
                arguments name an enforcement path: a script's arguments, \
                every word after inline code or stdin `-`, a `--name=value` \
                option or an attached short value in a cluster (`-oFILE`, \
                `-voFILE`), and string literals in its code. It judges every \
                directory the line may run the interpreter in: the session \
                directory and every one any directory change may reach, \
                success or not. Within the modeled grammar (`cd`, `chdir`, \
                `pushd`, `popd`; the launchers `command`, `builtin`, `exec`, \
                `nohup`, `nice`, `timeout`, `stdbuf`, `time`, `env`, \
                `xargs`, `caffeinate`, `xcrun` and `ionice` with their \
                options, GNU-prefixed names such as `genv` and `gtimeout` \
                and every `env -C` spelling included; the zsh precommands \
                `noglob`, `nocorrect` and `-`; `git -C`; composed `ruby -C`; \
                `find -execdir` from every directory in the set, a file \
                start in its parent, `-path` against find's own spelling) \
                the set is exact. Anything outside it (`source`, `.`, \
                `sudo`, `env -S`, an option it does not list, or any other \
                word followed by `cd`, `chdir`, `pushd`, `popd`, or `-C` or \
                `--chdir` after an env-like word) makes the directory \
                unknown, and so does an unknown program that launches a \
                modeled launcher or an interpreter later in its words \
                (after a `--` too), and a script string an unknown program \
                is given, a `-c` or `-e` value or any quoted word (`expect \
                -c`, `osascript -e`, `ssh host '...'`), which is read as a \
                command line; `echo` and `printf` operands stay data. Resolved \
                builtin output, shell here-strings and sourced process substitutions \
                are also read as code. When an interpreter takes code from an external \
                producer the guard cannot read, or a shell or interpreter takes its code from anything other \
                than a literal argument or a heredoc body the guard reads (a \
                pipe, a here-string, a descriptor such as `/dev/stdin` or \
                `/dev/fd/N`, a process substitution, or a `-c`/`-e` value \
                holding a substitution), every word on the line is judged \
                by its trailing components. On a line where a shell \
                (`source` and `.` included) or an interpreter runs, every \
                quoted string anywhere on the line is judged as possible \
                code the same way, so a line that mixes an interpreter with \
                an unrelated quoted protected path refuses; unquoted \
                operands of other programs stay data. Quoted strings are \
                read as the shell builds them: `$'...'` decoded, adjacent \
                quoted pieces joined, and a `printf` of `%s` pieces read as \
                the value it joins. A composed text (a `printf` escape or \
                `%b`/`%q`, an `echo -e` or `print` decode, or a join of \
                on-line assignments) is resolved exactly where the guard \
                can and judged by the tail rule, and on a running line a \
                composing construct it cannot resolve refuses as \
                cannot-verify, naming it. That reading is closed-world: \
                a value is resolved only when every input is a literal \
                read exactly through a construct the guard models and the \
                result equals what bash and zsh produce; any other \
                construct feeding it is unresolved, named by its family. \
                The output of a program other than the modelled builtins is \
                outside text, judged by its trailing components as an \
                unassigned variable is, and also as if empty, the spelled \
                pieces around it joined. \
                A word is also read \
                without one surrounding `{}` pair; every known word is then judged by its trailing \
                components at the same levels: it never fails open on grammar \
                it does not understand. The model is conservative, so an odd shape like \
                `cd .claude && cd .. && python3 tool.py settings.json`, and a \
                repo-root `find . -execdir python3 lint.py notes.txt`, which \
                can really run in a hook directory, are refused. An operand \
                naming policy authority metadata refuses in every form \
                whatever the level. It \
                reads an enforcement file passed as an argument as a possible \
                write, so read one with `cat`, `jq` or `grep`, or redirect it \
                into the interpreter's stdin. An argument it cannot read (a \
                variable, a substitution, a directory after a `cd` it cannot \
                follow) refuses when its spelled part could name an enforcement \
                path or the line names one, as git-guard judges a writer's \
                operands. It also refuses a protected path that interpreter \
                code joins from several texts. A guard does not replace \
                reading a command; the OS sandbox's write denies are the backstop.",
    },
    KeySpec {
        path: "git.line_sync_interval",
        kind: KeyKind::UInt,
        valid: "days; 0 disables reminders",
        purpose: "Orient flags integration lines past this interval since their last sync or evidenced creation.",
        notes: "Unknown creation without a sync and lines with no own commits are never flagged. \
                The shipped policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.remote_query_timeout_seconds",
        kind: KeyKind::UInt,
        valid: "a whole number of seconds, at least 1; no ceiling beyond what the number can hold",
        purpose: "How long one `git ls-remote` attempt may take when the pre-push hook, `codeflow ci`, `task status` or the id sync asks a destination what it holds.",
        notes: "Default 30: GitHub answered the default-branch lookup in 11.3 s and 11.6 s, over the earlier fixed 10 s (TSK-1301). \
                A destination that does not answer in time still refuses the push or run (ci.destination_unavailable), naming the limits and the measured time. \
                The pre-push hook, `task status` and the id sync read it from the default branch's committed policy, never from a pushed head; \
                `codeflow ci` reads it from the authority its caller or range selects, as it does every rule. \
                A very large value means effectively no limit: a silent destination is then waited on until something stops the run. \
                The session guards never use it: they wait at most 10 s for each such lookup, their 20 s deadline bounds the whole command, \
                and they refuse naming `git fetch <remote>`, after which they read local refs and need no network. \
                Zero, a negative or fractional number and a value over 18446744073709551615 refuse at load. \
                The shipped policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.remote_query_attempts",
        kind: KeyKind::UInt,
        valid: "a whole number of attempts, at least 1; no ceiling beyond what the number can hold",
        purpose: "How many attempts a timed-out `git ls-remote` gets, the first included; any other failure is final at once.",
        notes: "Default 3. The worst wait is this times git.remote_query_timeout_seconds. \
                The pre-push hook, `task status` and the id sync read it from the default branch's committed policy, never from a pushed head; \
                `codeflow ci` reads it from the authority its caller or range selects, as it does every rule. \
                A very large value means effectively no limit: a silent destination is then waited on until something stops the run. \
                Zero, a negative or fractional number and a value over 18446744073709551615 refuse at load. \
                The shipped policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.remote_fetch_timeout_seconds",
        kind: KeyKind::UInt,
        valid: "a whole number of seconds, at least 1; no ceiling beyond what the number can hold",
        purpose: "How long a fetch of the objects a judge needs may take, such as the destination's default-branch tip this clone lacks, in the pre-push hook, `codeflow ci` and `task status`.",
        notes: "Default 120, the earlier fixed fetch wait. A fetch that does not finish in time refuses, naming this key. \
                The pre-push hook, `task status` and the id sync read it from the default branch's committed policy, never from a pushed head; \
                `codeflow ci` reads it from the authority its caller or range selects, as it does every rule. \
                A very large value means effectively no limit: a silent destination is then waited on until something stops the run. \
                Zero, a negative or fractional number and a value over 18446744073709551615 refuse at load. \
                The shipped policy file does not list it, so an older binary never meets the key.",
    },
    // ---- git: root checkout ----------------------------------------------
    KeySpec {
        path: "git.root_branch",
        kind: KeyKind::String,
        valid: "empty, or a valid branch name",
        purpose: "The branch the root checkout holds; empty means the repository's default branch.",
        notes: "Set it only for an umbrella repository whose root is a working \
                checkout; `codeflow init --workspace` writes the convention name.",
    },
    KeySpec {
        path: "git.root_checkout_commits",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "A commit at the root checkout on any branch other than git.root_branch.",
        notes: "Git guard applies the configured level. Git hooks apply it to \
                marked agent sessions and warn for other users. The check starts \
                after the first commit.",
    },
    KeySpec {
        path: "git.worktree_locations",
        kind: KeyKind::StringList,
        valid: "folders: relative to the root checkout, absolute, ~/..., \
                $CODEX_HOME/... or $GROK_HOME/...",
        purpose: "Where linked worktrees may live; doctor reports one outside them.",
        notes: "The default covers .worktrees and the folders the Claude \
                desktop app, Codex and Grok manage.",
    },
    KeySpec {
        path: "git.claim_remotes",
        kind: KeyKind::StringList,
        valid: "an array of configured remote names, none starting with a dash",
        purpose: "Additional remotes whose branches count as advisory work claims.",
        notes: "Origin and the target's fetch remote always count. Empty by default; \
                other remote branches are reported as information. Named remotes \
                must be configured when work claim lists their branches. The \
                shipped policy file does not list it, so an older binary never \
                meets the key.",
    },
    KeySpec {
        path: "git.branch_name_omit_words",
        kind: KeyKind::StringList,
        valid: "an array of words of lower-case letters and digits",
        purpose: "Words that work claim and epic new --integration leave out of a \
                  generated branch name.",
        notes: "A loose ref is a file named after its branch, and a sandbox can refuse \
                to read a file by its name; git then reports that ref as broken. An \
                entry matches anywhere inside a title word. The default holds the \
                words the Claude Code sandbox was probed to refuse; set the list your \
                harness needs, or an empty list to keep every word. The shipped \
                policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.required_checks",
        kind: KeyKind::StringList,
        valid: "a non-empty array of status check names, none blank",
        purpose: "Status checks a protected branch requires before merging, on a branch that is up to date with its base.",
        notes: "Defaults to the shipped CI job names: codeflow gates, secret scan, \
                security review and commit standards. `codeflow remote protect` \
                requires them, on an up-to-date branch, on each protected branch \
                other than the default branch, whose own rulesets require the \
                names its policy workflow declares; `codeflow doctor --check \
                remote-perimeter` warns when the default branch's live rules do \
                not require them. The shipped policy file does not list it, so an \
                older binary never meets the key.",
    },
    // ---- git: commit format ----------------------------------------------
    KeySpec {
        path: "git.commit_format",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "The form of a conventional commit subject (`type(scope): description`).",
        notes: "Controls the commit type, the subject form, the blank line \
                after it and the breaking-change marks. A breaking-change \
                footer without a description, or with a space before the \
                colon, warns at most. Required footers have their own check.",
    },
    KeySpec {
        path: "git.commit_length",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Level of the two title lengths, commit_desc_max_len and commit_subject_max_len.",
        notes: "Never stricter than a commit_format the file sets: at \
                commit_format warn the lengths warn at most, at off or allow \
                they are not checked. In a file without commit_format an \
                explicit level applies as written.",
    },
    KeySpec {
        path: "git.commit_types",
        kind: KeyKind::StringList,
        valid: "an array of lower-case conventional commit types",
        purpose: "The whitelist of commit types.",
        notes: "Enforced under commit_format.",
    },
    KeySpec {
        path: "git.commit_desc_max_len",
        kind: KeyKind::UInt,
        valid: "a non-negative integer (character count)",
        purpose: "Max length of the description, the text after `type(scope): `.",
        notes: "Judged at the commit_length level.",
    },
    KeySpec {
        path: "git.commit_subject_max_len",
        kind: KeyKind::UInt,
        valid: "a non-negative integer (character count)",
        purpose: "Max length of the whole subject line (git's 72-column wrap).",
        notes: "Judged at the commit_length level.",
    },
    // ---- git: commit body / footers / tickets -----------------------------
    KeySpec {
        path: "git.commit_body",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Shape of the commit body: only `- ` bullets, blank lines, and sanctioned footers.",
        notes: "Defaults to warn; set block to refuse. Governs the bullet \
                caps, footer tokens and ticket trailers; off/allow disables \
                them and the required footers. \
                Merge/revert/fixup/squash commits are exempt.",
    },
    KeySpec {
        path: "git.commit_body_max_bullets",
        kind: KeyKind::UInt,
        valid: "a non-negative integer",
        purpose: "Max number of `- ` bullets allowed in a commit body.",
        notes: "Enforced under commit_body.",
    },
    KeySpec {
        path: "git.commit_body_bullet_max_len",
        kind: KeyKind::UInt,
        valid: "a non-negative integer (character count, including the `- ` marker)",
        purpose: "Max length of a single commit-body bullet line.",
        notes: "Enforced under commit_body.",
    },
    KeySpec {
        path: "git.commit_body_exempt_commits",
        kind: KeyKind::StringList,
        valid: "an array of 40 lowercase hex commit SHAs; absent by default",
        purpose: "Reviewed historical commit SHAs exempt from the commit_body check in pre-push and `codeflow ci` (TSK-1665).",
        notes: "Read from the policy authority (the destination's default branch tip), \
                never from a pushed head. Never applies to pending new commits at \
                commit-msg. Every other commit rule still runs on exempt commits. \
                The shipped policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.commit_footer_tokens",
        kind: KeyKind::StringList,
        valid: "an array of exact, case-sensitive trailer tokens (e.g. Signed-off-by)",
        purpose: "Footer trailers ALLOWED (optional) beyond the always-allowed BREAKING CHANGE:.",
        notes: "Unioned with commit_required_footers and commit_ticket_keys \
                into the sanctioned-footer set; enforced under commit_body.",
    },
    KeySpec {
        path: "git.commit_required_footers",
        kind: KeyKind::StringList,
        valid: "an array of exact, case-sensitive trailer tokens (e.g. Signed-off-by)",
        purpose: "Footer trailers that MUST appear on every non-exempt commit (e.g. DCO).",
        notes: "A required token is implicitly allowed; while commit_body is \
                active, a commit missing one is a finding at the stricter \
                level of commit_body and commit_format, and a refusal when \
                the file has no commit_body key.",
    },
    KeySpec {
        path: "git.commit_ticket_keys",
        kind: KeyKind::StringList,
        valid: "an array of exact, case-sensitive trailer tokens (e.g. Refs, Closes)",
        purpose: "Ticket-reference trailer tokens the project recognizes.",
        notes: "EMPTY = the ticket feature is off and a `Refs:` line is a \
                commit_body finding \
                unless listed in commit_footer_tokens; non-empty allows these \
                tokens and arms commit_ticket_required.",
    },
    KeySpec {
        path: "git.commit_ticket_required",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Whether a matching ticket-reference trailer is REQUIRED on every commit.",
        notes: "Only meaningful when commit_ticket_keys is non-empty; `allow` \
                behaves like `off` here (inactive); use warn or block to \
                require. Merge/revert/fixup/squash commits are exempt.",
    },
    KeySpec {
        path: "git.commit_ticket_pattern",
        kind: KeyKind::String,
        valid: "a regular expression, e.g. ^PROJ-\\d+$ (empty = no format check)",
        purpose: "Regex a present ticket trailer's value must match.",
        notes: "Strictly validated: an unparseable pattern is a loud error at \
                the commit-msg hook, `codeflow ci`, and `codeflow validate` \
                (at enforcement time it would silently fail open).",
    },
    // ---- git: breaking-change tripwire ------------------------------------
    KeySpec {
        path: "git.breaking_watch_paths",
        kind: KeyKind::StringList,
        valid: "an array of path globs (the `glob` crate's syntax)",
        purpose: "Declared contract surfaces: an unmarked commit touching one draws a WARN.",
        notes: "Warn-only, never blocks, whatever the levels say; empty = no \
                tripwire. The nudge asks for a `type!:` marker or a BREAKING \
                CHANGE: footer.",
    },
    // ---- git: hygiene ------------------------------------------------------
    KeySpec {
        path: "git.ai_attribution",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "AI attribution (Co-Authored-By AI trailers, \"Generated with\", robot emoji) in commits and PR bodies.",
        notes: "Defaults to warn; set block to refuse. An unreadable \
                --body-file on gh pr create or gh pr edit follows the \
                strongest active level among git.ai_attribution, \
                git.commit_emoji and git.policy_characters. \
                It only warns where every active one is warn. The hosted \
                policy check reads the body itself and fails when it cannot \
                read it, whatever these levels; a body it can read is judged \
                by these levels there too, so at warn it only warns.",
    },
    KeySpec {
        path: "git.commit_emoji",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Emoji in commit subjects and PR bodies.",
        notes: "Defaults to warn; set block to refuse. An unreadable \
                --body-file on gh pr create or gh pr edit follows the \
                strongest active level among git.ai_attribution, \
                git.commit_emoji and git.policy_characters. \
                It only warns where every active one is warn. The hosted \
                policy check reads the body itself and fails when it cannot \
                read it, whatever these levels; a body it can read is judged \
                by these levels there too, so at warn it only warns.",
    },
    KeySpec {
        path: "git.policy_characters",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "En and em dashes (U+2013, U+2014) in commit messages, PR bodies, and lines a ci range adds under the written-content trees (ADR-0067).",
        notes: "Defaults to warn: a writing guideline review and evaluation \
                judge; set block to enforce it. Judges new text only: \
                `codeflow ci` checks lines the range adds under docs/, \
                project-management/ and the skill trees, so existing bytes are \
                grandfathered, and skips a file whose bytes are exactly the \
                whole-file managed asset this binary ships for that path. \
                An unreadable --body-file on gh pr create or gh pr edit \
                follows the strongest active level among git.ai_attribution, \
                git.commit_emoji and git.policy_characters. \
                It only warns where every active one is warn. The hosted \
                policy check reads the body itself and fails when it cannot \
                read it, whatever these levels; a body it can read is judged \
                by these levels there too, so at warn it only warns.",
    },
    // ---- git: PR-body structure --------------------------------------------
    KeySpec {
        path: "git.pr_sections",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Required sections in the PR/MR body: the structure check `codeflow ci` runs on a provided PR body.",
        notes: "Defaults to warn; set block to refuse. Governs \
                pr_required_sections and pr_code_sections; off/allow \
                disables both. PR events require a non-empty body; local/push runs without one skip. \
                Presentation and template-remnant checks always warn, never block.",
    },
    KeySpec {
        path: "git.pr_release_impact",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Generic Release impact fields and breaking commit floor in PR bodies.",
        notes: "Defaults to warn independently of pr_sections. Extra project fields are allowed; this check does not calculate versions or require release automation.",
    },
    KeySpec {
        path: "git.pr_summary",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "The shape of the PR body's Summary: one prose paragraph that anchors the reader, then a list or table, then at most one closing paragraph (ADR-0071).",
        notes: "Defaults to warn independently of pr_sections; set block to \
                refuse. Judges the visible \
                blocks of the one Summary section, never a word or sentence \
                count; HTML comments and the `Task:` line are skipped, and a \
                code block, quote, heading or HTML block in the Summary fails. \
                Runs at most at warn while a kept PR template is diagnosed, and \
                a trusted automation profile skips it. The shipped policy file \
                does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.pr_one_task",
        kind: KeyKind::Enum(&["block", "warn"]),
        valid: "block | warn",
        purpose: "One pull request names one task: the level of the finding for more than one `Task:` line or task id, a line that differs from the task the branch carries, or another new task record than its own.",
        notes: "Task line form warns, and block, which existing policies may \
                still contain, only warns since 4.4.0. A pull request whose \
                class cannot be worked out is judged as code, the strictest \
                class. \
                The checks use the branch's task or the first named task. \
                A secret-scan exemption still requires a valid Task line.",
    },
    KeySpec {
        path: "git.pr_breaking_level",
        kind: KeyKind::Enum(&["patch", "minor", "major"]),
        valid: "patch | minor | major",
        purpose: "Minimum impact level permitted for Breaking: yes in the project's release policy.",
        notes: "Defaults to major. Pre-1.0 projects explicitly choose their level, commonly minor. Breaking commit markers floor Impact at this level.",
    },
    KeySpec {
        path: "git.pr_required_sections",
        kind: KeyKind::StringList,
        valid: "an array of heading names without the leading ## (e.g. Summary)",
        purpose: "Headings every PR body must carry, matched case-insensitively at ##/### depth.",
        notes: "A present-but-empty section (only HTML comments and bare `-` \
                bullets) counts as missing; enforced under pr_sections. Fresh \
                installs also list Reviews and Release impact; without this key \
                the built-in default stays Summary and Changes.",
    },
    KeySpec {
        path: "git.pr_code_sections",
        kind: KeyKind::StringList,
        valid: "an array of heading names without the leading ## (e.g. Testing)",
        purpose: "Headings required only when the commit range touches non-docs files.",
        notes: "Docs-only = every changed path is *.md, *.txt, LICENSE*, \
                docs/**, or a .github template; anything else, or a range \
                whose files could not be resolved, counts as code. Enforced \
                under pr_sections.",
    },
    KeySpec {
        path: "git.pr_body_max_words",
        kind: KeyKind::UInt,
        valid: "a non-negative integer (a word count); 0 turns the warning off",
        purpose: "The words a PR body may hold before `codeflow ci` warns (TSK-228, TSK-267), counted as a reader sees them with HTML comments left out.",
        notes: "Advisory at every level under pr_sections being active; never \
                a blocking finding. The warning names the count, the limit and \
                the three largest `##` sections. The shipped policy file does \
                not list it, so an older binary never meets the key.",
    },
    // ---- git: work records -------------------------------------------------
    KeySpec {
        path: "git.work_records",
        kind: KeyKind::Enum(&["block", "warn"]),
        valid: "block | warn",
        purpose: "Level of CI's evidence check for tasks serving an epic journey.",
        notes: "At block a stale review stops task completion, and an adopter-facing change without a journey criterion stops the pull request; at warn both only warn. Invalid transitions block at both levels. Missing Blocker or cancellation prose warns. The key has no `off`: the strict validator rejects any other value, and these checks never switch off. Taking an acceptance criterion out of a task needs a reason in the pull request body (`work.criteria_removal`): without one it warns, and blocks at every level where the target's record marks the criterion `(must)`. Taking the mark off warns. A task the branch adds itself is free, and a planning amendment keeps its own rules.",
    },
    KeySpec {
        path: "git.work_planning",
        kind: KeyKind::Enum(&["block", "warn"]),
        valid: "block | warn",
        purpose: "Level of the planning checks run once per task at `work start` and in `codeflow ci`, on any work prefix: a valid visible workgraph, a task record for the branch's task, and that record anchored on its target.",
        notes: "Defaults to warn; set block to refuse. There is no `off`: \
                with work tracking on, the checks always \
                run. Pre-commit does not repeat them. An undeterminable \
                tracking state and pull request classification block \
                whatever this says. `codeflow update` keeps the value a \
                project set.",
    },
    // ---- git: adopter fit ----------------------------------------------------
    KeySpec {
        path: "git.automation_profiles",
        kind: KeyKind::Profiles,
        valid: "an array of {name, actors: [actor or app id], branch_pattern, sections: {heading: content}, task: optional task line}",
        purpose: "Trusted bots whose pull requests skip branch naming, the commit message shape rules and the PR Summary shape (SPC-013 R-82).",
        notes: "Applies in `codeflow ci` only when the actor the workflow passes \
                and the head branch both match, read from the target side of \
                the range. Locally and on fork pull requests the actor is \
                `unknown` and nothing applies. Tests, the secret scan, AI \
                attribution, emoji, policy characters, PR sections and the \
                release declaration still run at their configured level; \
                `sections` only supplies content for headings the bot body omits.",
    },
    KeySpec {
        path: "git.pr_section_mapping",
        kind: KeyKind::SectionMapping,
        valid: "{state: diagnosed | accepted | refused | custom, headings: {required heading: template heading}, decided: YYYY-MM-DD or none}",
        purpose: "The decision about a kept PR template whose headings differ from pr_required_sections (SPC-013 R-84).",
        notes: "Absent by default. `init` and `update` write `diagnosed` with a \
                proposed mapping; `accepted` checks the mapped headings, \
                `refused` and `custom` check pr_required_sections. While \
                diagnosed the check runs at warn only when init created the \
                policy file without a pr_sections key; a pr_sections key in \
                the file always wins (R-115).",
    },
    KeySpec {
        path: "git.product_paths",
        kind: KeyKind::StringList,
        valid: "an array of path globs (e.g. src/**)",
        purpose: "The project's product code extends the adopter-facing paths requiring a journey criterion (SPC-013 R-114); every PR names its task or epic (R-70).",
        notes: "`codeflow init` writes the default for the detected stack and \
                `codeflow update` adds it once; a value the project sets is \
                kept. Absent, the binary assumes the stack default. The shared \
                adopter-facing paths continue to require journey coverage.",
    },
    KeySpec {
        path: "git.document_indexes",
        kind: KeyKind::StringList,
        valid: "an array of exact repository-relative documentation files (.md, .mdx, .rst or .adoc; case-insensitive extension), without globs or dot components",
        purpose: "Document index files a planning amendment may update alongside records and plans.",
        notes: "Empty by default. Declare the files in a prior task pull request. \
                The hosted check reads the target policy. On a re-push of a \
                plan/ branch, pre-push can fall back to the earlier pushed tip; \
                with an advertised work target it judges from the merge base \
                with that target. The hosted check enforces the target-policy \
                boundary. A declaration is a reviewed policy change on the \
                target and must not name a file a harness or build tool loads. \
                Product and watched paths, hidden paths and non-regular files \
                stay excluded. Index file names beginning AGENT., AGENTS., \
                CLAUDE., GEMINI., WARP., QWEN. or CRUSH., and SKILL.md, \
                CONVENTIONS.md and llms*.md, are excluded without case. A file \
                name stem containing a tilde followed by a digit is refused \
                as a possible short-name alias. Root AGENTS.md keeps its \
                separate project-section exception. The shipped policy file \
                omits this key.",
    },
    KeySpec {
        path: "git.direct_changes",
        kind: KeyKind::Enum(&["allow", "forbid"]),
        valid: "allow | forbid",
        purpose: "Not supported, has no effect. Retired compatibility key; accepted and ignored.",
        notes: "Every pull request names its task or epic (R-70), regardless of this retained key.",
    },
    KeySpec {
        path: "git.release_branch_pattern",
        kind: KeyKind::String,
        valid: "a branch glob (e.g. release/*); absent means integration/release-*",
        purpose: "Names release branches, whose ranges are judged commit by commit where each change was introduced (SPC-013 R-120).",
        notes: "Read only from the policy at the default target's tip at the \
                destination, so a pushed branch or a pull request cannot set \
                its own scope; a change takes effect once it lands on the \
                default target. A default target with no policy uses the \
                built-in pattern only when no commit in its history has \
                carried one (a first adoption); a removed policy, or history \
                that cannot prove the absence, refuses. A pattern that could \
                match a protected branch \
                or an epic line name (`integration/EPC-*`) is refused, so the \
                default target and epic lines keep their own rules.",
    },
    KeySpec {
        path: "git.import_authority_settled_before",
        kind: KeyKind::String,
        valid: "40 lowercase hex commit SHA on the default target's first-parent history; absent by default",
        purpose: "Marks historical default-branch completions at or before this SHA as settled when synced into an integration line (TSK-1605).",
        notes: "Read only from the policy at the trusted default tip, never from \
                the receiving branch or head. Absent by default for adopters. \
                Exact blob matching (a merge's second parent included), \
                owned-path checks, clean remerge, and home history checks \
                still run; completions landing after this SHA still undergo \
                full completion proof.",
    },
    KeySpec {
        path: "git.branch_naming",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Branch names must match `{prefix}/{kebab-name}` with a sanctioned prefix.",
        notes: "Defaults to warn; set block to refuse. Protected branches \
                are exempt (governed by the protection \
                rules, not naming); prefixes come from branch_prefixes.",
    },
    KeySpec {
        path: "git.branch_prefixes",
        kind: KeyKind::StringList,
        valid: "an array of prefixes, each ending with `/` (e.g. feat/)",
        purpose: "The sanctioned branch-name prefixes.",
        notes: "A prefix missing its trailing `/` never matches a \
                `{prefix}/{name}` branch.",
    },
    // ---- git: gates --------------------------------------------------------
    KeySpec {
        path: "git.path_policy", kind: KeyKind::Level, valid: LEVEL_VALID,
        purpose: "Refuse blocked names and protected prefixes in staged changes and introduced commits.",
        notes: "Reads landed policy for pre-commit and target policy for CI. Off removes only this gate; the secret scan remains separate. The shipped policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.blocked_names", kind: KeyKind::PathRules,
        valid: "strings or {pattern, except_under: [root-relative prefix], reason}",
        purpose: "Block final-component globs or component sequences at any depth.",
        notes: "Shipped names remain when omitted; use a narrow explained except_under on the default branch to allow a fixture. Patterns and paths use NFC and ASCII case folding. Root exceptions waive a whole rule and doctor names them. Deletions pass with a history note. The shipped policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.protected_paths", kind: KeyKind::PathRules,
        valid: "{prefix, allow: [{path, reason}]} entries",
        purpose: "Refuse every change under root-anchored component prefixes.",
        notes: "Exceptions come only from the default branch at one commit; a working copy adds denials only, and line-only or branch-only exceptions discharge nothing. Gate inputs and every .gitignore are exempt. Symlinks are judged without following them. The shipped policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.ignored_files", kind: KeyKind::ContentRule,
        valid: "{level: off | warn | allow | block, allow: [{path, reason}]}",
        purpose: "Report or refuse a new or changed file that the policy authority's .gitignore files exclude.",
        notes: "Absent means level warn. Read with the policy and the .gitignore files of the authority's tree, never the working tree or the change: a .gitignore edit in the change admits nothing, and a tracked file is still judged. Matching follows git, with ASCII case ignored. An allow entry names a root-relative prefix with a reason. Gate inputs are never judged. The shipped policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.max_file_bytes", kind: KeyKind::ContentRule,
        valid: "{limit: bytes, at least 1 (default 10485760), except_under: [root-relative directory]}",
        purpose: "Refuse a new or changed file larger than the limit; one over 1 MiB warns.",
        notes: "Absent: a file over 1 MiB warns and one over 10 MiB is refused where the authority's project settings hold file_size_rule, which a fresh `codeflow init` writes; elsewhere, as in a project `codeflow update` brought forward, both are report lines. Setting either field opts in and replaces that part of the default; except_under exempts files beneath a directory, never one named file. Sizes are of the blob git records, so a Git LFS path is sized by its pointer. A refusal names the admission routes. Gate inputs are never judged. The shipped policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "git.secret_scan",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Pre-commit scan for staged secrets and .env files.",
        notes: "Never suspended by bootstrap grace, but off/allow HERE does \
                disable the scan (it is policy, not hardcoded); leave at block. \
                A merge Git concludes itself runs no pre-commit, so commit-msg \
                scans it when Git passes MERGE_MSG; a commit-msg message file \
                other than MERGE_MSG or COMMIT_EDITMSG is refused at this level.",
    },
    KeySpec {
        path: "git.secret_scan_engine",
        kind: KeyKind::Enum(&["builtin", "gitleaks"]),
        valid: "builtin | gitleaks",
        purpose: "The engine the commit-time secret scan runs beside the built-in patterns.",
        notes: "builtin runs the built-in patterns only. gitleaks also runs the gitleaks \
                release the managed CI scan pins over the staged diff, after the built-in \
                patterns, reading the working tree's .gitleaksignore and .gitleaks.toml. \
                A gitleaks binary that is missing, not the pinned version or not the \
                pinned checksum is a finding at the git.secret_scan level, so at block it \
                refuses the commit; `codeflow doctor --check secret-engine` reports where \
                it looked. The hook never downloads it. \
                The shipped policy file does not list it, so an older binary \
                never meets the key.",
    },
    KeySpec {
        path: "git.secret_scan_inline_allow",
        kind: KeyKind::Enum(&["trusted", "never"]),
        valid: "trusted | never",
        purpose: "Inline gitleaks:allow handling in the managed CI secret scan.",
        notes: "Read from the trusted commit (the pull request base, or the pushed \
                commit). Missing means trusted: only allows on commits it already \
                holds count. With never, every inline allow is ignored; other \
                trusted exemptions still apply. A pull request's head-only policy \
                change cannot change its own scan. This key does not affect the pre-commit scan. \
                The shipped policy file does not list it, so an older binary \
                never meets the key.",
    },
    KeySpec {
        path: "git.conflict_markers",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Unresolved conflict markers on the lines a change adds to a text file, in the pre-commit hook and `codeflow ci` (TSK-170).",
        notes: "Defaults to block. Only added lines are judged. A separator \
                line counts only between an opening and a closing marker, so \
                a Markdown heading underline passes. A file that must hold \
                markers sets `conflict-marker-size` for its path in \
                .gitattributes to a length its markers do not have. \
                Suspended by bootstrap grace.",
    },
    KeySpec {
        path: "git.changelog_standard",
        kind: KeyKind::Enum(&["off", "warn", "block"]),
        valid: "off | warn | block",
        purpose: "Whether `codeflow ci` checks what a change adds to CHANGELOG.md by the changelog standard (TSK-1773).",
        notes: "Defaults to off. Judged are a version the change adds or \
                alters and an entry the old changelog did not hold; released \
                text keeps its form. At block, a new version without a date, \
                a link or a summary, a wrong group, a double or misplaced \
                version and a changed CHANGELOG-ARCHIVE.md are refused. \
                Wording, a heading in another form and notes in changelog.d/ \
                only warn. Set it to warn until the first version by the \
                standard is released. Every codeflow that reads this policy, \
                the one CI installs included, must know the key first. \
                The shipped policy file does not list it, so an older binary \
                never meets the key.",
    },
    KeySpec {
        path: "git.test_gate_on_push",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Run the push set before a push (pre-push hook).",
        notes: "The push set runs `codeflow ci` over each pushed range, which \
                includes the conflict-marker check, and the release preflight \
                where the project adopted it. It runs no `codeflow validate \
                --docs` (`codeflow ci` checks the work graph) and no \
                test-config target, so a push never waits for a heavy run; \
                cite `codeflow test --mode quick` when the pull request \
                is made ready. Tag and other non-branch pushes are outside the \
                push set. Local-config tampering is outside the hook threat \
                model; hosted CI checks the pushed commit.",
    },
    KeySpec {
        path: "git.security_review",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "The umbrella gate for the CI security-review job.",
        notes: "Ships at warn (ADR-0016); harden to block when ready.",
    },
    KeySpec {
        path: "git.dep_audit",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "The dependency-audit gate in CI.",
        notes: "Ships at warn (ADR-0016); harden to block when ready.",
    },
    KeySpec {
        path: "git.discard_uncommitted",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Commands in an agent session that discard locally unique uncommitted work (ADR-0075).",
        notes: "Default block. The in-session guard judges it; a human \
                terminal and the git hooks are unaffected. A `git branch` \
                listing runs with quoted patterns and with quoted generated \
                values for its filters, `--sort` and `--format` (`git branch \
                -a --list '*344*'`, `git branch --contains \"$(git rev-parse \
                HEAD)\"`). A force delete still needs branch names the guard \
                can resolve, and an unquoted brace group in a discard command \
                refuses, since the shell can expand it into an option such as \
                `-D`.",
    },
    KeySpec {
        path: "git.other_checkout_writes",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "A file edit in an agent session that lands in another checkout of the same repository.",
        notes: "Default warn: the edit is made and named; set block to refuse it. \
                edit-guard judges the file tools of Claude Code, Codex \
                and Grok. The shipped policy file does not list it, so an older \
                binary never meets the key.",
    },
    KeySpec {
        path: "git.clean_regenerable",
        kind: KeyKind::StringList,
        valid: "an array of directory paths, each ending with `/`",
        purpose: "Not supported, has no effect. Accepted only for compatibility with older policy files.",
        notes: "No enforcement code reads this key. Existing guard rules apply independently of its value.",
    },
    // ---- security ----------------------------------------------------------
    KeySpec {
        path: "security.dangerous_commands",
        kind: KeyKind::Enum(&["block"]),
        valid: "block",
        purpose: "Destructive commands the exec-guard catches (rm -rf on system paths, dd to devices, mkfs, fork bombs).",
        notes: "Non-relaxable safety floor: stale or hand-edited weaker values \
                are ignored by enforcement and rejected by validation.",
    },
    KeySpec {
        path: "security.privilege_escalation",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Privilege escalation the exec-guard catches (Unix sudo/su/doas/pkexec, Windows gsudo/runas/elevated PowerShell, LD_PRELOAD/PATH injection).",
        notes: "Default block (ADR-0075 D5): the presets deny the plain forms \
                without a prompt, the guard refuses the wrapped ones, and the \
                operator runs privileged commands. `codeflow update` moves a \
                project still at the old warn default to block.",
    },
    KeySpec {
        path: "security.headless_peer_runs",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Headless peer runs the exec-guard catches (claude -p, codex exec, grok -p); peer seats run interactively (cf-delegate).",
        notes: "Default block (ADR-0075 D4): a project that needs a headless \
                run sets security.headless_peer_runs to warn or off. `codeflow \
                update` moves a project still at the old warn default to block.",
    },
    KeySpec {
        path: "security.process_kill",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Commands the exec-guard catches that end programs by name or pattern (pkill, killall, kill given numbers from pgrep, pidof, xargs or a variable), which can end the programs of every other session of the same account.",
        notes: "Default warn, also when the key is absent: the command runs and is named; set block to refuse it. The shipped policy file does not list it, so an older binary never meets the key. Allowed at every level: kill with literal process numbers, kill -0 (signal 0 ends nothing) with a literal number, or a stored one after --, and pkill -P with a literal parent number. A line the guard cannot read for certain is judged like a match. The setting never lifts a destructive-command or protected-path refusal (TSK-1830). The rule covers the command forms it recognizes, not every way to end a program: it looks at the command line, not into a script file, and launchctl and systemctl are not part of it. A binary older than the rule refuses a policy file that names the key, so update the codeflow binary on every machine first, then set the key.",
    },
    KeySpec {
        path: "security.script_bypass",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Not supported, has no effect. Accepted only for compatibility with older policy files.",
        notes: "There is no enforcement reader. Hooks warn when this key is present. Update removes a prior shipped value and keeps an edited value.",
    },
    KeySpec {
        path: "security.text_guard",
        kind: KeyKind::Enum(&["strict", "relaxed"]),
        valid: "strict | relaxed",
        purpose: "Which text rule the exec-guard applies to shell calls (TSK-397): `strict` adds the strict rule to every call; `relaxed` applies the line's rule by the operator's choice and verifies no sandbox.",
        notes: "Default strict, also when the key is absent. `relaxed` is honoured only from the remote-tracking refs as last fetched (the remote's default branch, the one policy authority since TSK-1077): plain refs under `refs/remotes/<remote>/`, a remote `HEAD` that stays there, and no ref file that is a symbolic link. It is never honoured from a working copy, a local branch or tag, or a repository without a remote; a Claude Code call also needs it in the session project's policy. Those refs are local state that a process able to write `.git` can set; the guard does not authenticate them. The strict rule's refusals block whatever `git.hook_integrity` says. Under `relaxed`, a recognized marked retry (`dangerouslyDisableSandbox`) and every call on native Windows still take the strict rule. `codeflow doctor --check sandbox` shows the rule and the ref it was read from. The shipped policy file does not list it, so an older binary never meets the key.",
    },
    KeySpec {
        path: "security.outward_actions",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Publishing, releases, tag pushes and account changes in spellings the preset rules cannot match (ADR-0075).",
        notes: "Default block. The account finding on the GitHub CLI credential helper (`gh auth git-credential`) is skipped for a fetch from `origin` or a push of a work branch in the closed forms the enforcement-planes architecture lists under \"Agent fetch and push\" (TSK-1479). Outside that admission, a fetch or pull that would start any program refuses; the policy reference lists what any agent fetch may do (TSK-1680).",
    },
    KeySpec {
        path: "security.interpreter_scan",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Not supported, has no effect. Accepted only for compatibility with older policy files.",
        notes: "No enforcement code reads this key. Existing guard rules apply independently of its value.",
    },
    KeySpec {
        path: "security.secret_reads",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Shell reads of the secret stores the presets deny to the file tools (ADR-0075).",
        notes: "Default block.",
    },
    KeySpec {
        path: "security.enforcement_baseline",
        kind: KeyKind::Level,
        valid: LEVEL_VALID,
        purpose: "Not supported, has no effect. Accepted only for compatibility with older policy files.",
        notes: "No enforcement code reads this key. Existing guard rules apply independently of its value.",
    },
    KeySpec {
        path: "security.workflow_pushes",
        kind: KeyKind::Enum(&["queue", "allow"]),
        valid: "queue | allow",
        purpose: "Not supported, has no effect. Accepted only for compatibility with older policy files.",
        notes: "No enforcement code reads this key. Existing guard rules apply independently of its value.",
    },
    KeySpec {
        path: "security.sandbox_retry",
        kind: KeyKind::Enum(&["allowlist", "block"]),
        valid: "allowlist | block",
        purpose: "Not supported, has no effect. Accepted only for compatibility with older policy files.",
        notes: "There is no enforcement reader. Hooks warn when this key is present. Update removes a prior shipped value and keeps an edited value.",
    },
    KeySpec {
        path: "security.sandbox_retry_allow",
        kind: KeyKind::RetryEntries,
        valid: "an array of entry objects, each naming its `program`",
        purpose: "Not supported, has no effect. Accepted only for compatibility with older policy files.",
        notes: "There is no enforcement reader. Hooks warn when this key is present. Update removes a prior shipped value and keeps an edited value.",
    },
    // ---- guidance ----------------------------------------------------------
    KeySpec {
        path: "guidance.prompt_reminders",
        kind: KeyKind::Enum(&["off", "allow", "warn"]),
        valid: "off | allow | warn",
        purpose: "The one-line rule reminder the prompt hook adds when a prompt asks for a duration, a status or a complex explanation.",
        notes: "Advisory only: warn adds the line, off and allow add nothing; \
                block is refused because a reminder never stops a prompt.",
    },
];

/// The full schema, for callers that render or validate it.
#[must_use]
pub fn schema() -> &'static [KeySpec] {
    &SCHEMA
}

/// Find one key's spec by its dotted leaf path.
#[must_use]
pub fn spec_for(path: &str) -> Option<&'static KeySpec> {
    SCHEMA.iter().find(|s| s.path == path)
}

/// [`Policy::default`] serialized to JSON — the live source `explain`/`show`
/// render defaults from (never a hand-maintained literal, so it cannot drift).
///
/// # Panics
/// Never in practice: `Policy` serializes infallibly to a JSON object.
#[must_use]
pub fn default_policy_value() -> Value {
    serde_json::to_value(Policy::default()).expect("Policy serializes to JSON")
}

/// Look up a dotted leaf path (e.g. `git.commit_format`) in a policy JSON value.
#[must_use]
pub fn lookup<'v>(root: &'v Value, path: &str) -> Option<&'v Value> {
    path.split('.').try_fold(root, Value::get)
}

/// Render a JSON value for display: bare strings (`block`), `""` for the empty
/// string, compact JSON for everything else (`["main","master"]`, `50`).
#[must_use]
pub fn render_value(v: &Value) -> String {
    match v {
        Value::String(s) if s.is_empty() => "\"\"".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Leniently parse policy-file text to a JSON value — for display callers
/// (`codeflow policy show`) that render what the file says even when it is
/// invalid. `None` when the text is not JSON at all.
#[must_use]
pub fn parse_lenient(data: &str) -> Option<Value> {
    serde_json::from_str(data).ok()
}

/// One invalid finding in a policy file: the offending key (dotted leaf path,
/// or `policy.json` for file-level problems) and the full human-readable
/// message naming the offending value and the valid set/format.
#[derive(Debug, Clone)]
pub struct PolicyError {
    /// The offending key's dotted path, or `policy.json` for file-level errors.
    pub key: String,
    /// The complete message, e.g. `invalid value 'worn' for
    /// git.commit_ticket_required; expected one of: off, warn, allow, block`.
    pub message: String,
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl PolicyError {
    fn file(message: impl Into<String>) -> Self {
        Self {
            key: "policy.json".to_string(),
            message: message.into(),
        }
    }

    fn invalid_value(path: &str, value: &Value, expected: &str) -> Self {
        Self {
            key: path.to_string(),
            message: format!(
                "invalid value {} for {path}; expected {expected}",
                show_value(value)
            ),
        }
    }
}

/// Render a JSON value for an error message: a string as `'value'`, else its JSON.
fn show_value(v: &Value) -> String {
    match v {
        // A policy value is checkout content, shown escaped (TSK-388).
        Value::String(s) => format!("'{}'", crate::git::display_text(s)),
        other => other.to_string(),
    }
}

/// Keys removed from the policy schema that an older file may still carry:
/// `(key, why)`. Validation accepts them, [`deprecation_warnings`] names
/// them, and `codeflow update` deletes them.
pub const DEPRECATED_KEYS: &[(&str, &str)] = &[
    (
        "human_authorization",
        "it accepted only \"none\" and changed nothing (removed in TSK-137, ADR-0009 amendment)",
    ),
    (
        "security.headless_opt_in",
        "it never changed enforcement; security.headless_peer_runs is the sole policy level for headless runs (TSK-188)",
    ),
];

fn deprecated_key(key: &str) -> Option<&'static str> {
    DEPRECATED_KEYS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, why)| *why)
}

/// One warning per deprecated or unsupported control key present in `<root>/.codeflow/policy.json`.
/// An absent or unreadable file gives none; [`validate_policy`] reports that.
#[must_use]
pub fn deprecation_warnings(root: &Path) -> Vec<crate::remedy::Finding> {
    let Ok(data) = std::fs::read_to_string(root.join(".codeflow").join("policy.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&data) else {
        return Vec::new();
    };
    let mut warnings: Vec<_> = DEPRECATED_KEYS
        .iter()
        .filter(|(key, _)| {
            value
                .pointer(&format!("/{}", key.replace('.', "/")))
                .is_some()
        })
        .map(|(key, why)| {
            crate::remedy::Finding::new(
                format!("policy key {key} is deprecated and ignored: {why}"),
                crate::remedy::POLICY_DEPRECATED.with(&[("key", key)]),
            )
        })
        .collect();
    if value.pointer("/git/direct_changes").is_some() {
        warnings.push(crate::remedy::Finding::new(
            "policy key git.direct_changes is retired and ignored; every PR names its task or epic",
            crate::remedy::POLICY_DEPRECATED.with(&[("key", "git.direct_changes")]),
        ));
    }
    warnings.extend(unsupported_control_warnings(&value));
    warnings
}

/// Claim an unsupported-key diagnostic before printing it. Repeated policy
/// loads and multiple reporting paths share this process-wide set. Collection
/// and validation stay pure, and a later load can still report a different key.
/// Other diagnostic text is not deduplicated here.
#[must_use]
pub fn first_unsupported_warning(text: &str) -> bool {
    static REPORTED: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    if !text.starts_with("policy key ") || !text.ends_with(" is not supported, has no effect") {
        return true;
    }
    REPORTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(text.to_string())
}

/// Compatibility diagnostics for controls with no enforcement reader.
#[must_use]
pub fn unsupported_control_warnings(value: &Value) -> Vec<crate::remedy::Finding> {
    unsupported_control_paths(value)
        .into_iter()
        .map(|path| {
            crate::remedy::Finding::new(
                format!("policy key {path} is not supported, has no effect"),
                crate::remedy::POLICY_UNSUPPORTED.with(&[("key", path)]),
            )
        })
        .collect()
}

/// The schema paths of the unsupported controls `value` sets: each a key
/// `CodeFlow` defines, never one the project wrote.
#[must_use]
pub fn unsupported_control_paths(value: &Value) -> Vec<&'static str> {
    schema()
        .iter()
        .filter(|spec| {
            spec.path.contains('.') && spec.path != "git.direct_changes" && spec.is_unsupported()
        })
        .filter(|spec| lookup(value, spec.path).is_some())
        .map(|spec| spec.path)
        .collect()
}

/// Strictly validate `<root>/.codeflow/policy.json`. See [`validate_policy_file`].
///
/// # Errors
/// Every invalid finding, each naming the key, the offending value, and the
/// valid set/format.
pub fn validate_policy(root: &Path) -> Result<(), Vec<PolicyError>> {
    validate_policy_file(&root.join(".codeflow").join("policy.json"))
}

/// Strictly validate a policy file against the schema registry, collecting
/// EVERY finding: malformed JSON, unknown keys, wrong-typed values, invalid
/// enum values, and an unparseable `commit_ticket_pattern` regex. An ABSENT
/// file is not an error — the built-in strict defaults apply; a PRESENT but
/// invalid file is a loud error, never a silent fallback to defaults (which
/// would quietly discard the consumer's intended configuration). Surfaced by
/// the commit-msg git hook, `codeflow ci`, and `codeflow validate`.
///
/// # Errors
/// One [`PolicyError`] per finding, each naming the key, the offending value,
/// and the valid set/format.
pub fn validate_policy_file(path: &Path) -> Result<(), Vec<PolicyError>> {
    match super::policy::optional_text(path) {
        Ok(Some(data)) => validate_policy_str(&data),
        Ok(None) => Ok(()),
        Err(e) => Err(vec![PolicyError::file(format!(
            "policy.json exists but cannot be read: {e}"
        ))]),
    }
}

/// The schema-driven strict validator behind [`validate_policy_file`]. Walks
/// every key the file carries against [`SCHEMA`]; a final strict deserialize
/// is the backstop for anything the walk does not model (so a file the
/// enforcement loader would silently default away can never validate clean).
///
/// # Errors
/// One [`PolicyError`] per finding.
pub fn validate_policy_str(data: &str) -> Result<(), Vec<PolicyError>> {
    let root: Value = match serde_json::from_str(data) {
        Ok(v) => v,
        Err(e) => {
            return Err(vec![PolicyError::file(format!(
                "policy.json is not valid JSON: {e}"
            ))]);
        }
    };
    let Some(obj) = root.as_object() else {
        return Err(vec![PolicyError::file("policy.json must be a JSON object")]);
    };

    let mut errors = Vec::new();
    for (key, value) in obj {
        if deprecated_key(key).is_some() {
            continue;
        }
        match key.as_str() {
            // The two object sections: walk their leaves with the prefix.
            section @ ("git" | "security" | "guidance") => match value.as_object() {
                Some(section_obj) => {
                    for (leaf, leaf_value) in section_obj {
                        validate_leaf(&format!("{section}.{leaf}"), leaf_value, &mut errors);
                    }
                }
                None => errors.push(PolicyError::invalid_value(section, value, "a JSON object")),
            },
            _ => validate_leaf(key, value, &mut errors),
        }
    }

    release_pattern_errors(obj, &mut errors);
    settled_before_errors(obj, &mut errors);
    commit_body_exempt_commits_errors(obj, &mut errors);

    // Backstop: catch anything the schema walk did not model (a structural
    // error, or a registry gap) rather than let the enforcement loader
    // silently default the file away.
    if errors.is_empty() {
        if let Err(e) = serde_json::from_str::<Policy>(data) {
            errors.push(PolicyError::file(format!(
                "policy.json is invalid at line {} column {} (parse or type error; value omitted)",
                e.line(),
                e.column(),
            )));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Refuse a `git.release_branch_pattern` that is not a glob or that could
/// name the default target or an epic line (SPC-013 R-120), judged against
/// the file's protected branches, or the defaults when it sets none.
fn release_pattern_errors(obj: &serde_json::Map<String, Value>, errors: &mut Vec<PolicyError>) {
    let git = obj.get("git").and_then(Value::as_object);
    let Some(pattern) = git
        .and_then(|git| git.get("release_branch_pattern"))
        .and_then(Value::as_str)
    else {
        return;
    };
    let protected: Vec<String> = git
        .and_then(|git| git.get("protected_branches"))
        .and_then(Value::as_array)
        .map_or_else(
            || Policy::default().git.protected_branches,
            |items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            },
        );
    if let Some(problem) = crate::workgraph::release_line::pattern_problem(pattern, &protected) {
        errors.push(PolicyError {
            key: "git.release_branch_pattern".to_string(),
            message: format!("invalid value '{pattern}' for git.release_branch_pattern; {problem}"),
        });
    }
}

/// Refuse a `git.import_authority_settled_before` value that is not an exact
/// 40 lowercase hex commit SHA (TSK-1605).
fn settled_before_errors(obj: &serde_json::Map<String, Value>, errors: &mut Vec<PolicyError>) {
    let Some(sha) = obj
        .get("git")
        .and_then(Value::as_object)
        .and_then(|git| git.get("import_authority_settled_before"))
        .and_then(Value::as_str)
    else {
        return;
    };
    let valid = sha.len() == 40 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !valid {
        errors.push(PolicyError {
            key: "git.import_authority_settled_before".to_string(),
            message: format!(
                "invalid value '{sha}' for git.import_authority_settled_before; expected 40 lowercase hex digits"
            ),
        });
    }
}

/// Refuse any `git.commit_body_exempt_commits` entry that is not an exact
/// 40 lowercase hex commit SHA (TSK-1665). Never echo the submitted value in
/// the error message, in case a secret or arbitrary text was placed there.
fn commit_body_exempt_commits_errors(
    obj: &serde_json::Map<String, Value>,
    errors: &mut Vec<PolicyError>,
) {
    let Some(entries) = obj
        .get("git")
        .and_then(Value::as_object)
        .and_then(|git| git.get("commit_body_exempt_commits"))
        .and_then(Value::as_array)
    else {
        return;
    };
    for (index, entry) in entries.iter().enumerate() {
        let Some(sha) = entry.as_str() else {
            errors.push(PolicyError {
                key: "git.commit_body_exempt_commits".to_string(),
                message: format!(
                    "invalid entry at index {index} in git.commit_body_exempt_commits; expected a 40-lowercase-hex string"
                ),
            });
            continue;
        };
        let valid = sha.len() == 40 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !valid {
            errors.push(PolicyError {
                key: "git.commit_body_exempt_commits".to_string(),
                message: format!(
                    "invalid entry at index {index} in git.commit_body_exempt_commits; expected 40 lowercase hex digits"
                ),
            });
        }
    }
}

/// Each `git.branch_name_omit_words` entry must be one lower-case word, since
/// a title is matched one lower-case word at a time.
fn validate_branch_name_omit_words(path: &str, value: &Value, errors: &mut Vec<PolicyError>) {
    for entry in value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let is_word = !entry.is_empty()
            && entry
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        if !is_word {
            errors.push(PolicyError {
                key: path.to_string(),
                message: format!("invalid word '{entry}' in {path}; use lower-case letters and digits only, because a title is matched one lower-case word at a time"),
            });
        }
    }
}

/// The value checks for the root-checkout keys that their kind alone does
/// not catch: `git.root_branch` must be a branch name, and each
/// `git.worktree_locations` entry must be a folder `doctor` can expand.
fn validate_root_checkout_key(path: &str, value: &Value, errors: &mut Vec<PolicyError>) {
    match path {
        "git.document_indexes" => {
            for entry in value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !crate::workgraph::classify::valid_document_index(entry) {
                    errors.push(PolicyError {
                        key: path.to_string(),
                        message: format!("invalid path {entry:?} in {path}; use an exact repository-relative documentation file (.md, .mdx, .rst or .adoc; case-insensitive extension), excluding instruction names, without globs, backslashes or dot components"),
                    });
                }
            }
        }
        "git.root_branch" => {
            if let Some(s) = value.as_str() {
                if !s.is_empty() && !crate::root_checkout::is_valid_branch_name(s) {
                    errors.push(PolicyError {
                        key: path.to_string(),
                        message: format!(
                            "invalid value '{s}' for {path}; not a valid branch name (empty \
                             means the default branch)"
                        ),
                    });
                }
            }
        }
        "git.claim_remotes" => {
            for entry in value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if entry.starts_with('-') || !git2::Remote::is_valid_name(entry) {
                    errors.push(PolicyError {
                        key: path.to_string(),
                        message: format!("invalid remote '{entry}' in {path}; use a remote name that does not start with a dash"),
                    });
                }
            }
        }
        "git.branch_name_omit_words" => validate_branch_name_omit_words(path, value, errors),
        "git.required_checks" => {
            let entries = value.as_array().map_or(&[][..], Vec::as_slice);
            if value.is_array() && entries.is_empty() {
                errors.push(PolicyError {
                    key: path.to_string(),
                    message: format!(
                        "{path} is empty, so a protected branch would require no check; \
                         name at least one check, or remove the key for the shipped CI job names"
                    ),
                });
            }
            for entry in entries.iter().filter_map(Value::as_str) {
                if entry.trim().is_empty() {
                    errors.push(PolicyError {
                        key: path.to_string(),
                        message: format!(
                            "blank check name in {path}; name each check as its CI job reports it"
                        ),
                    });
                }
            }
        }
        "git.worktree_locations" => {
            for entry in value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !crate::root_checkout::is_valid_location(entry) {
                    errors.push(PolicyError {
                        key: path.to_string(),
                        message: format!(
                            "invalid entry '{entry}' in {path}; use a folder relative to the \
                             root checkout, an absolute folder, ~/..., $CODEX_HOME/... or \
                             $GROK_HOME/..."
                        ),
                    });
                }
            }
        }
        _ => {}
    }
}

/// Validate one leaf `path`/`value` pair against its [`KeySpec`]; a path the
/// schema does not know is an unknown-key error.
fn validate_leaf(path: &str, value: &Value, errors: &mut Vec<PolicyError>) {
    if deprecated_key(path).is_some() {
        return;
    }
    validate_root_checkout_key(path, value, errors);
    let Some(spec) = spec_for(path) else {
        errors.push(PolicyError {
            key: path.to_string(),
            message: format!(
                "unknown key {path}; not a policy key (see `codeflow policy explain` for the full schema)"
            ),
        });
        return;
    };
    match spec.kind {
        KeyKind::Level => {
            if !value.as_str().is_some_and(|s| LEVEL_VALUES.contains(&s)) {
                errors.push(PolicyError::invalid_value(
                    path,
                    value,
                    &format!("one of: {LEVEL_VALUES_TEXT}"),
                ));
            }
        }
        KeyKind::UInt => {
            if let Some(limit) = super::limits::for_key(path) {
                // A declared limit (TSK-1301): its own bounds, up to u64.
                if value
                    .as_u64()
                    .is_none_or(|n| n < limit.min || limit.max.is_some_and(|max| n > max))
                {
                    errors.push(PolicyError::invalid_value(
                        path,
                        value,
                        &super::limits::bounds_text(limit),
                    ));
                }
            } else if value.as_u64().is_none_or(|n| u32::try_from(n).is_err()) {
                errors.push(PolicyError::invalid_value(
                    path,
                    value,
                    "a non-negative integer",
                ));
            }
        }
        KeyKind::StringList => {
            if path == "git.commit_body_exempt_commits" {
                if !value.is_array() {
                    errors.push(PolicyError {
                        key: path.to_string(),
                        message: "invalid value for git.commit_body_exempt_commits; expected an array of 40-lowercase-hex strings".to_string(),
                    });
                }
            } else if !value
                .as_array()
                .is_some_and(|a| a.iter().all(Value::is_string))
            {
                errors.push(PolicyError::invalid_value(
                    path,
                    value,
                    "an array of strings",
                ));
            }
        }
        KeyKind::String => match value.as_str() {
            Some(s) => {
                // The one string key is a regex; an unparseable pattern would
                // silently disable the format check at enforcement time.
                if path == "git.commit_ticket_pattern" && !s.is_empty() {
                    if let Err(e) = regex::Regex::new(s) {
                        // regex's Display is a multi-line caret diagram; the
                        // last line ("error: unclosed group") is the reason.
                        let reason = e
                            .to_string()
                            .lines()
                            .last()
                            .unwrap_or_default()
                            .trim_start_matches("error: ")
                            .to_string();
                        errors.push(PolicyError {
                            key: path.to_string(),
                            message: format!(
                                "invalid value '{s}' for {path}; not a valid regular expression ({reason})"
                            ),
                        });
                    }
                }
            }
            None => errors.push(PolicyError::invalid_value(path, value, "a string")),
        },
        KeyKind::Profiles => validate_profiles(path, value, errors),
        KeyKind::SectionMapping => validate_mapping(path, value, errors),
        KeyKind::RetryEntries => validate_retry_entries(path, value, errors),
        KeyKind::PathRules => validate_path_rules(path, value, errors),
        KeyKind::ContentRule => validate_content_rule(path, value, errors),
        KeyKind::Enum(values) => {
            if !value.as_str().is_some_and(|s| values.contains(&s)) {
                errors.push(PolicyError::invalid_value(
                    path,
                    value,
                    &format!("one of: {}", values.join(", ")),
                ));
            }
        }
    }
}

fn validate_path_rules(path: &str, value: &Value, errors: &mut Vec<PolicyError>) {
    let parsed = if path == "git.blocked_names" {
        serde_json::from_value(value.clone()).map(|blocked_names| super::policy::GitPolicy {
            blocked_names,
            ..Default::default()
        })
    } else {
        serde_json::from_value(value.clone()).map(|protected_paths| super::policy::GitPolicy {
            protected_paths,
            ..Default::default()
        })
    };
    if let Err(error) = parsed
        .map_err(|e| e.to_string())
        .and_then(|git| super::path_policy::PathPolicy::from_git(&git))
    {
        nested_error(errors, path, &error);
    }
}

fn validate_content_rule(path: &str, value: &Value, errors: &mut Vec<PolicyError>) {
    let checked = if path == "git.ignored_files" {
        serde_json::from_value::<super::path_policy::IgnoredFiles>(value.clone())
            .map_err(|e| e.to_string())
            .and_then(|rule| rule.allowed().map(drop))
    } else {
        serde_json::from_value::<super::path_policy::MaxFileBytes>(value.clone())
            .map_err(|e| e.to_string())
            .and_then(|rule| rule.resolved().map(drop))
    };
    if let Err(error) = checked {
        nested_error(errors, path, &error);
    }
}

/// The two-step upgrade message (R-113) when the policy names keys this
/// binary does not know: the head added keys the target's pinned binary
/// cannot read. `None` when no error is an unknown key.
#[must_use]
pub fn upgrade_order_hint(errors: &[PolicyError], binary_version: &str) -> Option<String> {
    errors
        .iter()
        .any(|e| e.message.starts_with("unknown key"))
        .then(|| {
            format!(
                "this policy names keys codeflow {binary_version} cannot read. Upgrades take two pull requests, in order: first raise only `scaffold_version` in .codeflow/project.toml (the pinned CI binary; `codeflow update --pin <version>` also pins its release digests) and land it; then run `codeflow update` on a new branch, so the new binary judges the new keys"
            )
        })
}

/// Push one finding for a nested policy value.
fn nested_error(errors: &mut Vec<PolicyError>, path: &str, message: &str) {
    errors.push(PolicyError {
        key: path.to_string(),
        message: format!("invalid {path}: {message}"),
    });
}

/// `true` for an object whose values are all strings.
fn string_map(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|m| m.values().all(Value::is_string))
}

/// Validate `git.automation_profiles`: every entry an object with a
/// non-empty `name`, a non-empty `actors` list of non-empty strings, a valid
/// non-empty `branch_pattern` glob, an optional `sections` map of heading to
/// content, an optional non-empty `task` unit name, and no other field. A
/// malformed profile would otherwise be
/// dropped by the loader and its bot would fail, or worse, a typo would read
/// as a wider pattern.
fn validate_profiles(path: &str, value: &Value, errors: &mut Vec<PolicyError>) {
    let Some(list) = value.as_array() else {
        errors.push(PolicyError::invalid_value(
            path,
            value,
            "an array of profile objects",
        ));
        return;
    };
    for (i, profile) in list.iter().enumerate() {
        let at = format!("{path}[{i}]");
        let Some(obj) = profile.as_object() else {
            nested_error(errors, &at, "expected an object");
            continue;
        };
        for key in obj.keys() {
            if !matches!(
                key.as_str(),
                "name" | "actors" | "branch_pattern" | "sections" | "task"
            ) {
                nested_error(
                    errors,
                    &at,
                    &format!(
                        "unknown field `{key}`; expected name, actors, branch_pattern, sections, task"
                    ),
                );
            }
        }
        if obj
            .get("task")
            .is_some_and(|task| task.as_str().is_none_or(|t| t.trim().is_empty()))
        {
            nested_error(
                errors,
                &at,
                "`task` must be a non-empty string when present",
            );
        }
        if obj
            .get("name")
            .and_then(Value::as_str)
            .is_none_or(|n| n.trim().is_empty())
        {
            nested_error(errors, &at, "`name` must be a non-empty string");
        }
        let actors_ok = obj
            .get("actors")
            .and_then(Value::as_array)
            .is_some_and(|a| {
                !a.is_empty()
                    && a.iter().all(|x| {
                        x.as_str().is_some_and(|s| {
                            !s.trim().is_empty() && s != super::policy::UNKNOWN_ACTOR
                        })
                    })
            });
        if !actors_ok {
            nested_error(
                errors,
                &at,
                "`actors` must be a non-empty array of actor names or app ids (not `unknown`)",
            );
        }
        match obj.get("branch_pattern").and_then(Value::as_str) {
            Some(p) if !p.trim().is_empty() && p.trim() != "*" && p.trim() != "**" => {
                if let Err(e) = glob::Pattern::new(p) {
                    nested_error(
                        errors,
                        &at,
                        &format!("`branch_pattern` is not a valid glob ({e})"),
                    );
                }
            }
            _ => nested_error(
                errors,
                &at,
                "`branch_pattern` must be a glob narrower than `*`, such as `dependabot/*`",
            ),
        }
        if let Some(sections) = obj.get("sections") {
            if !string_map(sections) {
                nested_error(
                    errors,
                    &at,
                    "`sections` must map each heading to its content as strings",
                );
            }
        }
    }
}

/// Validate the legacy entry shape without claiming a working retry control.
/// Each entry must be an object naming a non-empty `program`.
fn validate_retry_entries(path: &str, value: &Value, errors: &mut Vec<PolicyError>) {
    let Some(list) = value.as_array() else {
        errors.push(PolicyError::invalid_value(
            path,
            value,
            "an array of entry objects",
        ));
        return;
    };
    for (i, entry) in list.iter().enumerate() {
        let program_ok = entry
            .get("program")
            .and_then(Value::as_str)
            .is_some_and(|p| !p.trim().is_empty());
        if !program_ok {
            nested_error(
                errors,
                &format!("{path}[{i}]"),
                "expected an object with a non-empty `program`",
            );
        }
    }
}

fn validate_mapping(path: &str, value: &Value, errors: &mut Vec<PolicyError>) {
    let Some(obj) = value.as_object() else {
        errors.push(PolicyError::invalid_value(path, value, "an object"));
        return;
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "state" | "headings" | "decided") {
            nested_error(
                errors,
                path,
                &format!("unknown field `{key}`; expected state, headings, decided"),
            );
        }
    }
    if !obj
        .get("state")
        .and_then(Value::as_str)
        .is_some_and(|s| matches!(s, "diagnosed" | "accepted" | "refused" | "custom"))
    {
        nested_error(
            errors,
            path,
            "`state` must be one of: diagnosed, accepted, refused, custom",
        );
    }
    if let Some(headings) = obj.get("headings") {
        if !string_map(headings) {
            nested_error(
                errors,
                path,
                "`headings` must map each required heading to the template heading",
            );
        }
    }
    if let Some(decided) = obj.get("decided") {
        let ok = decided.as_str().is_some_and(|d| {
            d == "none"
                || (d.len() == 10
                    && d.bytes().enumerate().all(|(i, b)| {
                        if i == 4 || i == 7 {
                            b == b'-'
                        } else {
                            b.is_ascii_digit()
                        }
                    }))
        });
        if !ok {
            nested_error(
                errors,
                path,
                "`decided` must be `none` or a YYYY-MM-DD date",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automation_profile_schema_names_the_task_field() {
        assert!(schema()
            .iter()
            .find(|key| key.path == "git.automation_profiles")
            .unwrap()
            .valid
            .contains("task"));
    }

    /// A key's notes never promise a level its values do not take:
    /// `git.work_records` takes only block and warn, so its notes may not
    /// say that an `off` level was added.
    #[test]
    fn notes_promise_no_off_level_a_key_does_not_take() {
        for key in schema() {
            if let KeyKind::Enum(values) = key.kind {
                if !values.contains(&"off") {
                    assert!(
                        !key.notes.contains("adds off"),
                        "{}: {}",
                        key.path,
                        key.notes
                    );
                }
            }
        }
    }

    /// Collect every dotted leaf path in a serialized policy JSON object.
    fn leaf_paths(value: &Value, prefix: &str, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                for (k, v) in map {
                    let path = if prefix.is_empty() {
                        k.clone()
                    } else {
                        format!("{prefix}.{k}")
                    };
                    leaf_paths(v, &path, out);
                }
            }
            _ => out.push(prefix.to_string()),
        }
    }

    #[test]
    fn test_schema_covers_every_policy_leaf_both_ways() {
        // Keys that are absent by default serialize nothing; they are still
        // schema keys the file may carry.
        const OPTIONAL: [&str; 15] = [
            "security.text_guard",
            "security.process_kill",
            "git.pr_section_mapping",
            "git.ignored_files",
            "git.max_file_bytes",
            "git.release_branch_pattern",
            "git.clean_regenerable",
            "git.import_authority_settled_before",
            "git.commit_body_exempt_commits",
            "security.interpreter_scan",
            "security.enforcement_baseline",
            "security.workflow_pushes",
            "security.script_bypass",
            "security.sandbox_retry",
            "security.sandbox_retry_allow",
        ];
        // The drift guard: every leaf the default Policy serializes must be in
        // the schema, and every schema path must be a real serde leaf — a new
        // field (or a renamed one) fails this test until the registry follows.
        let mut struct_paths = Vec::new();
        leaf_paths(&default_policy_value(), "", &mut struct_paths);
        let schema_paths: Vec<&str> = SCHEMA.iter().map(|s| s.path).collect();
        for p in &struct_paths {
            assert!(
                schema_paths.contains(&p.as_str()),
                "policy field {p} is missing from the schema registry"
            );
        }
        for p in &schema_paths {
            assert!(
                OPTIONAL.contains(p) || struct_paths.iter().any(|s| s == p),
                "schema registry lists {p}, which is not a policy field"
            );
        }
        assert_eq!(
            struct_paths.len() + OPTIONAL.len(),
            SCHEMA.len(),
            "one spec per leaf"
        );
    }

    #[test]
    fn test_defaults_render_from_the_real_default_impl() {
        let defaults = default_policy_value();
        let get = |p: &str| render_value(lookup(&defaults, p).expect(p));
        assert_eq!(get("git.commit_format"), "warn");
        assert_eq!(get("git.force_push_unprotected"), "allow");
        assert_eq!(get("git.commit_desc_max_len"), "50");
        assert_eq!(get("git.commit_ticket_pattern"), "\"\"");
        assert_eq!(get("git.protected_branches"), r#"["main","master"]"#);
    }

    #[test]
    fn test_validate_absent_file_ok_and_shipped_asset_clean() {
        // An absent file is not an error (built-in defaults apply)...
        let dir = tempfile::tempdir().unwrap();
        assert!(validate_policy(dir.path()).is_ok());
        // ...and the shipped scaffold asset validates cleanly.
        let asset = include_str!("../../../../assets/base/policy.json");
        assert!(validate_policy_str(asset).is_ok());
    }

    #[test]
    fn test_validate_bad_level_names_key_value_and_options() {
        // The headline case: a typo'd level must ERROR naming the key, the
        // offending value, and the four valid values — never silently revert
        // the whole file to defaults.
        let errs = validate_policy_str(r#"{"git":{"commit_ticket_required":"worn"}}"#).unwrap_err();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].key, "git.commit_ticket_required");
        assert!(errs[0].message.contains("'worn'"), "{}", errs[0]);
        assert!(
            errs[0].message.contains("off, warn, allow, block"),
            "{}",
            errs[0]
        );
    }

    #[test]
    fn document_index_policy_refuses_patterns_and_non_documentation_entries() {
        for path in [
            "Cargo.toml",
            "Makefile",
            "docs/**",
            "WARP.md",
            "CMakeLists.txt",
            "requirements-dev.txt",
            "constraints.txt",
            "llms.txt",
            "CONVENTIONS.md",
            "skills/example/SKILL.md",
            "LLMS-full.MD",
            "AGENTS~1.MD",
        ] {
            let policy = serde_json::json!({"git": {"document_indexes": [path]}});
            let errors = validate_policy_str(&policy.to_string()).unwrap_err();
            assert!(
                errors.iter().any(|error| {
                    error.key == "git.document_indexes" && error.message.contains("invalid path")
                }),
                "{path}: {errors:?}"
            );
        }
        validate_policy_str(r#"{"git":{"document_indexes":["index.MD"]}}"#).unwrap();
    }

    #[test]
    fn claim_remotes_policy_accepts_names_and_rejects_invalid_values() {
        assert_eq!(
            default_policy_value()["git"]["claim_remotes"],
            serde_json::json!([])
        );
        for list in ["[]", r#"["archive","team/mirror"]"#] {
            let text = format!(r#"{{"git":{{"claim_remotes":{list}}}}}"#);
            validate_policy_str(&text).unwrap();
            let policy: Policy = serde_json::from_str(&text).unwrap();
            assert_eq!(
                serde_json::to_value(policy).unwrap()["git"]["claim_remotes"],
                serde_json::from_str::<Value>(list).unwrap()
            );
        }
        for list in [
            r#""archive""#,
            "[1]",
            r#"[""]"#,
            r#"["--upload-pack=bad"]"#,
            r#"["bad name"]"#,
        ] {
            let text = format!(r#"{{"git":{{"claim_remotes":{list}}}}}"#);
            let errors = validate_policy_str(&text).unwrap_err();
            assert!(
                errors.iter().all(|error| error.key == "git.claim_remotes"),
                "{errors:?}"
            );
        }
    }

    /// TSK-1301: the remote query keys default to their declared values,
    /// accept any whole number from 1 up to what a u64 holds, and refuse
    /// every other value in the validator and in the loader, naming the key.
    #[test]
    fn remote_query_keys_accept_whole_numbers_from_one_and_refuse_the_rest() {
        let defaults = default_policy_value();
        assert_eq!(defaults["git"]["remote_query_timeout_seconds"], 30);
        assert_eq!(defaults["git"]["remote_query_attempts"], 3);
        assert_eq!(defaults["git"]["remote_fetch_timeout_seconds"], 120);
        for key in [
            "remote_query_timeout_seconds",
            "remote_query_attempts",
            "remote_fetch_timeout_seconds",
        ] {
            for value in ["1", "2", "600", "4294967296", "18446744073709551615"] {
                let text = format!(r#"{{"git":{{"{key}":{value}}}}}"#);
                assert!(validate_policy_str(&text).is_ok(), "{text}");
                let policy: Policy = serde_json::from_str(&text).unwrap();
                let read = serde_json::to_value(&policy.git).unwrap()[key].clone();
                assert_eq!(read.to_string(), value, "{text}");
            }
            for value in [
                "0",
                "-1",
                "1.5",
                "30.0",
                "1e3",
                "18446744073709551616",
                "\"30\"",
                "null",
                "true",
            ] {
                let text = format!(r#"{{"git":{{"{key}":{value}}}}}"#);
                let errors = validate_policy_str(&text).unwrap_err();
                assert!(
                    errors
                        .iter()
                        .any(|error| error.message.contains(&format!("git.{key}"))),
                    "{text}: {errors:?}"
                );
                let loaded = serde_json::from_str::<Policy>(&text)
                    .unwrap_err()
                    .to_string();
                assert!(loaded.contains(&format!("git.{key}")), "{text}: {loaded}");
            }
        }
    }

    #[test]
    fn branch_name_omit_words_accepts_words_and_rejects_what_a_word_cannot_match() {
        assert_eq!(
            default_policy_value()["git"]["branch_name_omit_words"],
            serde_json::json!(["secret", "credentials"])
        );
        for list in ["[]", r#"["vault","key2"]"#] {
            let text = format!(r#"{{"git":{{"branch_name_omit_words":{list}}}}}"#);
            validate_policy_str(&text).unwrap();
            let policy: Policy = serde_json::from_str(&text).unwrap();
            assert_eq!(
                serde_json::to_value(policy).unwrap()["git"]["branch_name_omit_words"],
                serde_json::from_str::<Value>(list).unwrap()
            );
        }
        for list in [
            r#""secret""#,
            "[1]",
            r#"[""]"#,
            r#"["Secret"]"#,
            r#"["api-key"]"#,
            r#"["a word"]"#,
        ] {
            let text = format!(r#"{{"git":{{"branch_name_omit_words":{list}}}}}"#);
            let errors = validate_policy_str(&text).unwrap_err();
            assert!(
                errors
                    .iter()
                    .all(|error| error.key == "git.branch_name_omit_words"),
                "{errors:?}"
            );
        }
    }

    #[test]
    fn line_sync_interval_accepts_days_and_defaults_off() {
        assert_eq!(default_policy_value()["git"]["line_sync_interval"], 0);
        for value in ["0", "7", "4294967295"] {
            let text = format!(r#"{{"git":{{"line_sync_interval":{value}}}}}"#);
            assert!(validate_policy_str(&text).is_ok(), "{text}");
        }
        for value in ["-1", "1.5", "4294967296", "\"7d\"", "null"] {
            let text = format!(r#"{{"git":{{"line_sync_interval":{value}}}}}"#);
            assert!(validate_policy_str(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn required_checks_default_to_the_shipped_ci_jobs_and_refuse_bad_lists() {
        // Absent, the key validates and yields the four shipped job names.
        let text = r#"{"git":{"protected_branches":["main"]}}"#;
        validate_policy_str(text).unwrap();
        let policy: Policy = serde_json::from_str(text).unwrap();
        assert_eq!(
            policy.git.required_checks,
            [
                "codeflow gates",
                "secret scan",
                "security review",
                "commit standards"
            ]
        );
        // A set list replaces the default.
        let text = r#"{"git":{"required_checks":["build","windows"]}}"#;
        validate_policy_str(text).unwrap();
        let policy: Policy = serde_json::from_str(text).unwrap();
        assert_eq!(policy.git.required_checks, ["build", "windows"]);
        // A non-string entry, a bare string, an empty list and a blank name
        // are refused under the key.
        for list in [r#""build""#, "[1]", r#"["build", 2]"#, "[]", r#"[" "]"#] {
            let text = format!(r#"{{"git":{{"required_checks":{list}}}}}"#);
            let errors = validate_policy_str(&text).unwrap_err();
            assert!(
                !errors.is_empty() && errors.iter().all(|e| e.key == "git.required_checks"),
                "{list}: {errors:?}"
            );
        }
    }

    #[test]
    fn test_validate_unknown_keys_error() {
        let errs =
            validate_policy_str(r#"{"git":{"commit_tikcet_required":"block"}}"#).unwrap_err();
        assert!(errs[0]
            .message
            .contains("unknown key git.commit_tikcet_required"));
        let errs = validate_policy_str(r#"{"gti":{}}"#).unwrap_err();
        assert!(errs[0].message.contains("unknown key gti"));
    }

    #[test]
    fn test_validate_bad_ticket_regex_errors() {
        // At enforcement time an unparseable pattern silently fails open; the
        // strict validator makes it loud instead.
        let errs = validate_policy_str(r#"{"git":{"commit_ticket_pattern":"("}}"#).unwrap_err();
        assert_eq!(errs[0].key, "git.commit_ticket_pattern");
        assert!(
            errs[0].message.contains("regular expression"),
            "{}",
            errs[0]
        );
    }

    #[test]
    fn test_validate_wrong_types_name_key() {
        let errs = validate_policy_str(r#"{"git":{"commit_desc_max_len":"fifty"}}"#).unwrap_err();
        assert!(errs[0].message.contains("git.commit_desc_max_len"));
        assert!(errs[0].message.contains("non-negative integer"));
        let errs =
            validate_policy_str(r#"{"git":{"commit_footer_tokens":"Signed-off-by"}}"#).unwrap_err();
        assert!(errs[0].message.contains("array of strings"));
        let errs = validate_policy_str(r#"{"git":[]}"#).unwrap_err();
        assert!(errs[0].message.contains("expected a JSON object"));
        let errs =
            validate_policy_str(r#"{"security":{"dangerous_commands":"nope"}}"#).unwrap_err();
        assert_eq!(errs[0].key, "security.dangerous_commands");
    }

    #[test]
    fn test_conflict_markers_takes_every_level_and_refuses_others() {
        // TSK-170 AC-5.
        for level in ["block", "warn", "allow", "off"] {
            let json = format!(r#"{{"git":{{"conflict_markers":"{level}"}}}}"#);
            assert!(validate_policy_str(&json).is_ok(), "{level}");
        }
        let errs = validate_policy_str(r#"{"git":{"conflict_markers":"strict"}}"#).unwrap_err();
        assert_eq!(errs[0].key, "git.conflict_markers");
    }

    #[test]
    fn test_work_planning_accepts_block_or_warn_and_refuses_off() {
        for level in ["block", "warn"] {
            let json = format!(r#"{{"git":{{"work_planning":"{level}"}}}}"#);
            assert!(validate_policy_str(&json).is_ok(), "{level}");
        }
        for level in ["off", "allow"] {
            let json = format!(r#"{{"git":{{"work_planning":"{level}"}}}}"#);
            let errs = validate_policy_str(&json).unwrap_err();
            assert_eq!(errs[0].key, "git.work_planning");
        }
        let mut git = super::super::policy::GitPolicy::default();
        assert_eq!(git.work_planning_level(), super::super::PolicyLevel::Warn);
        git.work_planning = super::super::PolicyLevel::Off;
        assert_eq!(git.work_planning_level(), super::super::PolicyLevel::Block);
        git.work_planning = super::super::PolicyLevel::Block;
        assert_eq!(git.work_planning_level(), super::super::PolicyLevel::Block);
        git.work_planning = super::super::PolicyLevel::Warn;
        assert_eq!(git.work_planning_level(), super::super::PolicyLevel::Warn);
    }

    #[test]
    fn test_work_records_accepts_block_or_warn_and_refuses_off() {
        for level in ["block", "warn"] {
            let json = format!(r#"{{"git":{{"work_records":"{level}"}}}}"#);
            assert!(validate_policy_str(&json).is_ok(), "{level}");
        }
        for level in ["off", "allow", "blok"] {
            let json = format!(r#"{{"git":{{"work_records":"{level}"}}}}"#);
            let errs = validate_policy_str(&json).unwrap_err();
            assert_eq!(errs[0].key, "git.work_records");
            assert!(errs[0].message.contains("block, warn"), "{}", errs[0]);
        }
        let mut git = super::super::policy::GitPolicy::default();
        assert_eq!(git.work_records_level(), super::super::PolicyLevel::Block);
        git.work_records = super::super::PolicyLevel::Off;
        assert_eq!(git.work_records_level(), super::super::PolicyLevel::Block);
        git.work_records = super::super::PolicyLevel::Warn;
        assert_eq!(git.work_records_level(), super::super::PolicyLevel::Warn);
    }

    #[test]
    fn test_deprecated_human_authorization_validates_and_warns_once() {
        assert!(validate_policy_str(r#"{"human_authorization":"none"}"#).is_ok());
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".codeflow")).unwrap();
        std::fs::write(
            dir.path().join(".codeflow/policy.json"),
            r#"{"human_authorization":"none","git":{}}"#,
        )
        .unwrap();
        assert!(validate_policy(dir.path()).is_ok());
        let warnings = deprecation_warnings(dir.path());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0]
            .text
            .contains("human_authorization is deprecated"));
        assert!(
            warnings[0].remedy.contains("codeflow update"),
            "{}",
            warnings[0]
        );
        std::fs::write(dir.path().join(".codeflow/policy.json"), r#"{"git":{}}"#).unwrap();
        assert!(deprecation_warnings(dir.path()).is_empty());
    }

    #[test]
    fn upgrade_hint_names_the_two_step_order_for_unknown_keys_only() {
        let errs = validate_policy_str(r#"{"git":{"future_key":"block"}}"#).unwrap_err();
        let hint = upgrade_order_hint(&errs, "3.0.0").unwrap();
        assert!(hint.contains("two pull requests"));
        assert!(hint.contains("scaffold_version"));
        let errs = validate_policy_str(r#"{"git":{"commit_format":"worn"}}"#).unwrap_err();
        assert!(upgrade_order_hint(&errs, "3.0.0").is_none());
    }

    #[test]
    fn retired_headless_opt_in_validates_warns_and_never_relaxes() {
        let data = r#"{"security":{"headless_opt_in":{"families":["codex"],"reason":"CI"}}}"#;
        assert!(validate_policy_str(data).is_ok());
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".codeflow")).unwrap();
        std::fs::write(dir.path().join(".codeflow/policy.json"), data).unwrap();
        let warnings = deprecation_warnings(dir.path());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0]
            .text
            .contains("security.headless_opt_in is deprecated and ignored"));
        assert!(warnings[0].text.contains("security.headless_peer_runs"));
        let policy: Policy = serde_json::from_str(data).unwrap();
        assert!(
            super::super::exec_guard::evaluate("codex exec task", &policy.security)
                .iter()
                .any(|v| v.rule == "security.headless_peer_runs"
                    && v.level == super::super::PolicyLevel::Block)
        );
        for level in ["block", "warn", "off"] {
            assert!(validate_policy_str(&format!(
                r#"{{"security":{{"headless_peer_runs":"{level}"}}}}"#
            ))
            .is_ok());
        }
    }

    #[test]
    fn test_new_security_keys_validate_their_values() {
        for ok in [
            r#"{"security": {"workflow_pushes": "allow", "sandbox_retry": "block"}}"#,
            r#"{"security": {"sandbox_retry_allow": [{"program": "node"}]}}"#,
            r#"{"git": {"discard_uncommitted": "warn", "clean_regenerable": ["out/"]}}"#,
        ] {
            assert!(validate_policy_str(ok).is_ok(), "{ok}");
        }
        for bad in [
            r#"{"security": {"workflow_pushes": "block"}}"#,
            r#"{"security": {"sandbox_retry": "allow"}}"#,
            r#"{"security": {"sandbox_retry_allow": [{"script": "x"}]}}"#,
            r#"{"security": {"outward_actions": "deny"}}"#,
        ] {
            assert!(validate_policy_str(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn test_automation_profiles_and_mapping_validate() {
        let ok = r#"{"git":{"automation_profiles":[{"name":"dependabot","actors":["dependabot[bot]"],"branch_pattern":"dependabot/*","sections":{"Testing":"CI runs the full suite."}}],"pr_section_mapping":{"state":"accepted","headings":{"Summary":"What"},"decided":"2026-09-26"}}}"#;
        assert!(
            validate_policy_str(ok).is_ok(),
            "{:?}",
            validate_policy_str(ok)
        );
        let policy: Policy = serde_json::from_str(ok).unwrap();
        assert_eq!(policy.git.automation_profiles.len(), 1);
        assert!(policy.git.pr_section_mapping.is_some());

        for bad in [
            r#"{"git":{"automation_profiles":{}}}"#,
            r#"{"git":{"automation_profiles":[{"name":"x","actors":[],"branch_pattern":"bot/*"}]}}"#,
            r#"{"git":{"automation_profiles":[{"name":"x","actors":["unknown"],"branch_pattern":"bot/*"}]}}"#,
            r#"{"git":{"automation_profiles":[{"name":"x","actors":["b"],"branch_pattern":"*"}]}}"#,
            r#"{"git":{"automation_profiles":[{"name":"x","actors":["b"],"branch_pattern":"bot/*","level":"off"}]}}"#,
            r#"{"git":{"automation_profiles":[{"name":"x","actors":["b"],"branch_pattern":"bot/*","sections":{"Testing":1}}]}}"#,
            r#"{"git":{"pr_section_mapping":{"state":"maybe"}}}"#,
            r#"{"git":{"pr_section_mapping":{"state":"accepted","decided":"yesterday"}}}"#,
            r#"{"git":{"pr_section_mapping":{"state":"accepted","extra":true}}}"#,
        ] {
            let errs = validate_policy_str(bad).expect_err(bad);
            assert!(
                errs[0].key.starts_with("git.automation_profiles")
                    || errs[0].key.starts_with("git.pr_section_mapping"),
                "{bad}: {errs:?}"
            );
        }
    }

    #[test]
    fn test_validate_rejects_weakening_catastrophic_floor() {
        for level in ["off", "warn", "allow"] {
            let json = format!(r#"{{"security":{{"dangerous_commands":"{level}"}}}}"#);
            let errs = validate_policy_str(&json).unwrap_err();
            assert_eq!(errs[0].key, "security.dangerous_commands");
            assert!(errs[0].message.contains("block"), "{}", errs[0]);
        }
    }

    #[test]
    fn test_validate_collects_every_error_not_just_the_first() {
        let errs = validate_policy_str(
            r#"{"git":{"commit_format":"blok","commit_desc_max_len":-1,"nope":true}}"#,
        )
        .unwrap_err();
        assert_eq!(errs.len(), 3, "{errs:?}");
    }

    #[test]
    fn test_validate_malformed_json_and_non_object() {
        let errs = validate_policy_str("{ not json").unwrap_err();
        assert!(errs[0].message.contains("not valid JSON"));
        let errs = validate_policy_str("[1,2]").unwrap_err();
        assert!(errs[0].message.contains("must be a JSON object"));
    }

    #[test]
    fn test_validate_valid_opt_in_config_ok() {
        let json = r#"{"schema_version":1,"git":{"commit_footer_tokens":["Signed-off-by"],
            "commit_ticket_keys":["Refs"],"commit_ticket_required":"block",
            "commit_ticket_pattern":"^PROJ-\\d+$"}}"#;
        assert!(validate_policy_str(json).is_ok());
    }

    #[test]
    fn test_validate_commit_body_exempt_commits() {
        let valid = r#"{"schema_version":1,"git":{"commit_body_exempt_commits":["0123456789abcdef0123456789abcdef01234567"]}}"#;
        assert!(
            validate_policy_str(valid).is_ok(),
            "valid 40-hex exempt SHA must validate: {:?}",
            validate_policy_str(valid)
        );

        let empty = r#"{"schema_version":1,"git":{"commit_body_exempt_commits":[]}}"#;
        assert!(validate_policy_str(empty).is_ok());

        for bad in [
            r#"{"schema_version":1,"git":{"commit_body_exempt_commits":["short"]}}"#,
            r#"{"schema_version":1,"git":{"commit_body_exempt_commits":["0123456789ABCDEF0123456789abcdef01234567"]}}"#,
            r#"{"schema_version":1,"git":{"commit_body_exempt_commits":["0123456789abcdef0123456789abcdef0123456g"]}}"#,
            r#"{"schema_version":1,"git":{"commit_body_exempt_commits":[""]}}"#,
            r#"{"schema_version":1,"git":{"commit_body_exempt_commits":[42]}}"#,
            r#"{"schema_version":1,"git":{"commit_body_exempt_commits":"not-an-array"}}"#,
        ] {
            let errs = validate_policy_str(bad).expect_err(bad);
            assert!(
                errs.iter()
                    .any(|e| e.key == "git.commit_body_exempt_commits"),
                "{bad}: {errs:?}"
            );
        }
    }

    #[test]
    fn test_validate_commit_body_exempt_commits_never_echoes_rejected_values() {
        let secret_str = "example_secret_token_must_not_be_echoed_98765";
        let secret_obj_val = "example_secret_obj_value_must_not_be_echoed";
        let json = format!(
            r#"{{"schema_version":1,"git":{{"commit_body_exempt_commits":["{secret_str}",{{"token":"{secret_obj_val}"}}]}}}}"#
        );
        let errs = validate_policy_str(&json).expect_err("invalid entries must fail");
        assert!(
            errs.iter().any(|e| e.key == "git.commit_body_exempt_commits"
                && e.message.contains("index 0")),
            "expected index 0 error: {errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.key == "git.commit_body_exempt_commits"
                && e.message.contains("index 1")),
            "expected index 1 error: {errs:?}"
        );
        for err in &errs {
            assert!(
                !err.message.contains(secret_str) && !err.message.contains(secret_obj_val),
                "rejected value leaked in error message: {}",
                err.message
            );
        }
    }

    #[test]
    fn test_validate_duplicate_commit_body_exempt_commits_never_echoes_earlier_string() {
        let earlier_secret = "example_duplicate_key_secret_must_not_be_echoed_54321";
        let json = format!(
            r#"{{"schema_version":1,"git":{{"commit_body_exempt_commits":"{earlier_secret}","commit_body_exempt_commits":["0123456789abcdef0123456789abcdef01234567"]}}}}"#
        );
        let errs = validate_policy_str(&json).expect_err("duplicate key must fail");
        assert!(
            errs.iter()
                .any(|e| e.message.contains("policy.json is invalid")),
            "expected redacted fallback parse error: {errs:?}"
        );
        for err in &errs {
            assert!(
                !err.message.contains(earlier_secret),
                "earlier duplicate-key string leaked in error message: {}",
                err.message
            );
        }
    }
}
