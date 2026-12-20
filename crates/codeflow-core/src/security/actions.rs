//! The action table: one list of the actions agent sessions are refused, for
//! all three harnesses (ADR-0075 decision 1; TSK-171).
//!
//! The table lives in `actions.json` beside this file, in the shape of the
//! design's reference table
//! (`docs/verification/evidence/permission-presets/actions.json`). From it
//! this module generates:
//!
//! - the Claude permission arrays of every shipped preset
//!   ([`ActionTable::apply_to_claude_preset`]): the read rules group by
//!   group, each group's denies followed by its `!` carve-outs, then the
//!   `Edit` denies of the enforcement paths, then each family's command
//!   rules; no `ask` array while no family asks. A carve-out narrows every
//!   rule listed before it, so the groups run from the broadest exception to
//!   none: source-name denies and their exceptions, env files and theirs,
//!   then the hard secret files, which no exception follows. This departs
//!   from the design's single block of read denies followed by every
//!   carve-out, which let `!**/*secret*.py` reopen `.env.secret.py` (review
//!   of PR 749);
//! - the task-scoped delegate settings fragment
//!   ([`ActionTable::delegate_fragment`]);
//! - the Codex rules file `.codex/rules/codeflow.rules`
//!   ([`ActionTable::codex_rules`]).
//!
//! Grok reads the Claude command rules from `.claude/settings.json`, so it
//! needs no list of its own. [`ActionTable::parity_errors`] fails a family
//! that has no entry, and no stated reason, for a harness. The shipped
//! assets are checked against this generator by the `settings_presets`
//! tests; `CODEFLOW_BLESS=1` rewrites them.

use std::fmt::Write as _;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Map, Value};

/// The embedded table.
const TABLE_JSON: &str = include_str!("actions.json");

/// The harness versions each generated rule form was qualified on. A version
/// below its floor is unqualified, not unsupported: the form may work there,
/// but nothing has shown it. `codeflow doctor` warns below a floor (TSK-173).
pub const TESTED_FLOORS: &[TestedFloor] = &[TestedFloor {
    harness: "codex-cli",
    feature: "permission profiles (`cf-guard`, `cf-builder`) with the network proxy",
    version: "0.159.1",
}];

/// One recorded tested floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestedFloor {
    /// The catalog harness id.
    pub harness: &'static str,
    /// The generated form the floor applies to.
    pub feature: &'static str,
    /// The version the form was qualified on.
    pub version: &'static str,
}

/// Whether a family's rules deny or ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    /// Refused without a prompt.
    Deny,
    /// Prompted. No shipped family asks (ADR-0075 decision 1).
    Ask,
}

/// One token of a Codex prefix pattern: a literal, or a list of
/// alternatives.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum PatternToken {
    /// One literal argument.
    Word(String),
    /// Any one of these arguments.
    AnyOf(Vec<String>),
}

/// One Codex `prefix_rule`, with the examples Codex checks when it loads the
/// rules file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodexRule {
    /// The argv prefix.
    pub pattern: Vec<PatternToken>,
    /// Commands the rule must match.
    #[serde(default, rename = "match")]
    pub matches: Vec<String>,
    /// Commands the rule must not match.
    #[serde(default)]
    pub not_match: Vec<String>,
}

/// One action family.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Family {
    /// Stable family id (`privilege`, `publish`, ...).
    pub id: String,
    /// Deny or ask.
    pub decision: Decision,
    /// Why the family is refused; the Codex justification unless
    /// `codex_why` is set.
    pub why: String,
    /// Claude permission rules (also read by Grok).
    #[serde(default)]
    pub claude: Vec<String>,
    /// Codex prefix rules.
    #[serde(default)]
    pub codex: Vec<CodexRule>,
    /// What the Codex rules leave to exec-guard, or why there are none.
    #[serde(default)]
    pub codex_note: Option<String>,
    /// The Codex justification, when it differs from `why`.
    #[serde(default)]
    pub codex_why: Option<String>,
}

/// The delegate settings deny rules.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelegateDenies {
    /// Why the fragment exists.
    pub why: String,
    /// Claude permission rules for a delegated seat.
    pub claude: Vec<String>,
}

/// One ordered group of Claude read rules: its denies, then the `!`
/// carve-outs that narrow them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadGroup {
    /// Why the group sits where it does.
    pub why: String,
    /// `Read(...)` denies.
    pub denies: Vec<String>,
    /// `Read(!...)` carve-outs; they narrow this group and every earlier one.
    pub carveouts: Vec<String>,
}

/// The whole action table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionTable {
    /// What the table is.
    #[serde(rename = "_about")]
    pub about: String,
    /// The refused action families.
    pub families: Vec<Family>,
    /// Claude read rules of secret files and Claude's private state, in the
    /// order they are emitted.
    pub claude_read_groups: Vec<ReadGroup>,
    /// Claude `Edit(...)` denies of the enforcement paths.
    pub claude_edit_denies: Vec<String>,
    /// Credential variables the Claude sandbox removes from every command.
    pub sandbox_env_denies: Vec<String>,
    /// Secret stores the Claude sandbox denies to every subprocess.
    pub sandbox_read_denies: Vec<String>,
    /// The shell startup class (issue 86, TSK-242).
    pub startup_paths: StartupPaths,
    /// The shell state a harness or terminal tool saves for its later
    /// commands (TSK-1461), in the same shape as the startup class. The
    /// guards judge it in a pass of their own, not with the startup class.
    pub saved_state_paths: StartupPaths,
    /// The default user and system git configuration files (TSK-242), in
    /// the same shape as the startup class.
    pub git_config_paths: StartupPaths,
    /// The delegate settings fragment.
    pub delegate_denies: DelegateDenies,
}

/// A class of protected paths the presets generate denies from (TSK-242):
/// the shell startup files and the files that run commands when a shell or
/// terminal starts, the shell state a harness saves for its later commands
/// (TSK-1461), and the default user and system git configuration files. An
/// entry ending in `/` is a directory and everything below it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartupPaths {
    /// Why the class exists.
    pub why: String,
    /// Paths relative to the home directory.
    pub home: Vec<String>,
    /// Absolute system paths.
    pub absolute: Vec<String>,
    /// File names protected in every directory.
    #[serde(default)]
    pub anywhere: Vec<String>,
}

impl StartupPaths {
    /// The Claude `Edit(...)` denies of the class: `~/` for the home
    /// entries, `//` for the absolute ones and `//**/` for a name in every
    /// directory, with `/**` after a directory.
    #[must_use]
    pub fn claude_edit_denies(&self) -> Vec<String> {
        let dir = |entry: &str| {
            entry
                .strip_suffix('/')
                .map_or_else(|| entry.to_string(), |d| format!("{d}/**"))
        };
        self.home
            .iter()
            .map(|e| format!("Edit(~/{})", dir(e)))
            .chain(self.absolute.iter().map(|e| format!("Edit(/{})", dir(e))))
            .chain(self.anywhere.iter().map(|e| format!("Edit(//**/{e})")))
            .collect()
    }

    /// The Claude sandbox `denyWrite` entries of the class: the home and
    /// absolute entries as plain paths, since the Linux sandbox skips an
    /// entry with a wildcard. The names protected in every directory have
    /// no plain path; their `Edit(//**/...)` deny covers them on macOS.
    #[must_use]
    pub fn sandbox_write_denies(&self) -> Vec<String> {
        self.home
            .iter()
            .map(|e| format!("~/{}", e.trim_end_matches('/')))
            .chain(
                self.absolute
                    .iter()
                    .map(|e| e.trim_end_matches('/').to_string()),
            )
            .collect()
    }
}

/// Whether a normalized lockfile path (ASCII lowercase parent segments and
/// filename with `.lock` extension) names a known ephemeral runtime or setup
/// lockfile rather than an arbitrary user or package-manager lockfile (such as
/// `Cargo.lock`, `pixi.lock`, `rebar.lock`, or `stack.yaml.lock`).
fn is_known_ephemeral_lockfile(parent_segments: &[&str], filename_lower: &str) -> bool {
    // Git lockfiles under `.git/` (`.git/config.lock`, `.git/index.lock`,
    // `.git/HEAD.lock`, `.git/refs/heads/main.lock`, `.git/*.lock`, etc.).
    if parent_segments.contains(&".git") {
        return true;
    }
    // CodeFlow runtime lockfiles under `.codeflow/` (such as
    // `.codeflow/.docs-portal.lock` or `~/.codeflow/locks/full-gate.lock`).
    if parent_segments.contains(&".codeflow") {
        return true;
    }
    // CodeFlow/agent ephemeral setup locks (such as
    // `agent-push-identity.setup.lock` or `*.setup.lock`).
    filename_lower.ends_with(".setup.lock")
}

/// Strip leading and trailing ASCII space, tab, CR and LF bytes without
/// touching non-ASCII characters.
fn trim_ascii_blanks(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut end = bytes.len();
    while start < end && matches!(bytes[start], b' ' | b'\t' | b'\r' | b'\n') {
        start += 1;
    }
    while end > start && matches!(bytes[end - 1], b' ' | b'\t' | b'\r' | b'\n') {
        end -= 1;
    }
    &text[start..end]
}

/// Normalize a sandbox or permission path spelling for ephemeral-file checks:
/// strip ASCII blanks around it, convert backslashes to forward slashes, drop
/// any trailing `/**` or `/`, and fold ASCII case.
fn normalize_sandbox_path(path: &str) -> String {
    let mut normalized = trim_ascii_blanks(path).replace('\\', "/");
    while let Some(prefix) = normalized.strip_suffix("/**") {
        normalized = prefix.to_string();
    }
    while let Some(prefix) = normalized.strip_suffix('/') {
        normalized = prefix.to_string();
    }
    normalized.to_ascii_lowercase()
}

/// Whether a sandbox path (such as a `sandbox.filesystem.denyWrite` entry)
/// targets the ephemeral `.git/config.lock` file.
///
/// On Linux, Claude Code's `bwrap` sandbox creates and unlinks a zero-byte
/// placeholder file for every missing `denyWrite` path on each Bash call.
/// When concurrent sessions run in linked worktrees sharing one common `.git`
/// directory, listing `.git/config.lock` (such as `/**/.git/config.lock` or
/// `./.git/config.lock`) causes placeholder create/unlink races that break
/// `bwrap` startup (TSK-1746).
#[must_use]
pub fn is_ephemeral_git_config_lock_path(path: &str) -> bool {
    let lower = normalize_sandbox_path(path);
    lower == ".git/config.lock" || lower.ends_with("/.git/config.lock")
}

/// Whether a sandbox path names a known ephemeral non-existent lock or
/// temporary file that can trigger Linux `bwrap` placeholder create/unlink
/// races across linked worktrees (TSK-1746):
/// - Git lockfiles (`.git/**/*.lock`, `.git/config.lock`, `.git/index.lock`, etc.)
/// - CodeFlow/agent ephemeral runtime or setup locks (`.codeflow/**/*.lock`,
///   `*.setup.lock` such as `agent-push-identity.setup.lock`)
/// - Ephemeral temporary files (`*.tmp`, such as `write.tmp`)
///
/// Arbitrary repository or package-manager lockfiles (such as `Cargo.lock`,
/// `pixi.lock`, `rebar.lock`, or `stack.yaml.lock`) return `false` and are
/// never stripped automatically.
#[must_use]
pub fn is_ephemeral_bwrap_placeholder_path(path: &str) -> bool {
    if is_ephemeral_git_config_lock_path(path) {
        return true;
    }
    let lower = normalize_sandbox_path(path);
    if lower.is_empty() {
        return false;
    }
    let segments: Vec<&str> = lower.split('/').filter(|seg| !seg.is_empty()).collect();
    let Some(&filename) = segments.last() else {
        return false;
    };
    if std::path::Path::new(filename)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tmp"))
    {
        return true;
    }
    if std::path::Path::new(filename)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lock"))
    {
        let parent_segments = &segments[..segments.len().saturating_sub(1)];
        return is_known_ephemeral_lockfile(parent_segments, filename);
    }
    false
}

/// Whether a sandbox path targets `.git/config` itself (an existing file
/// bind-mounted read-only without creating a placeholder), rather than an
/// ephemeral lock file.
#[must_use]
pub fn is_git_config_deny_write_path(path: &str) -> bool {
    let lower = normalize_sandbox_path(path);
    lower == ".git/config" || lower.ends_with("/.git/config")
}

/// Whether a Claude `Edit(...)` or `Write(...)` deny rule targets the
/// ephemeral `.git/config.lock` file.
#[must_use]
pub fn is_ephemeral_git_config_lock_permission(rule: &str) -> bool {
    edit_or_write_rule_path(rule).is_some_and(is_ephemeral_git_config_lock_path)
}

/// Whether a Claude `Edit(...)` or `Write(...)` deny rule targets an ephemeral
/// lock or temporary file that Claude Code's Linux `bwrap` sandbox would turn
/// into a zero-byte placeholder (TSK-1746).
#[must_use]
pub fn is_ephemeral_bwrap_placeholder_permission(rule: &str) -> bool {
    edit_or_write_rule_path(rule).is_some_and(is_ephemeral_bwrap_placeholder_path)
}

/// Whether a Claude `Edit(...)` deny rule protects `.git/config`.
#[must_use]
pub fn is_git_config_edit_deny_permission(rule: &str) -> bool {
    let trimmed = trim_ascii_blanks(rule);
    let Some(inner) = trimmed
        .strip_prefix("Edit(")
        .and_then(|r| r.strip_suffix(')'))
    else {
        return false;
    };
    if trim_ascii_blanks(inner).starts_with('!') {
        return false;
    }
    is_git_config_deny_write_path(inner)
}

/// Extract the non-carveout path inside `Edit(...)` or `Write(...)`.
fn edit_or_write_rule_path(rule: &str) -> Option<&str> {
    let trimmed = trim_ascii_blanks(rule);
    let inner = trimmed
        .strip_prefix("Edit(")
        .or_else(|| trimmed.strip_prefix("Write("))
        .and_then(|rest| rest.strip_suffix(')'))?;
    if trim_ascii_blanks(inner).starts_with('!') {
        return None;
    }
    Some(inner)
}

/// The Claude sandbox `denyWrite` spelling of an `Edit(...)` deny: `~/` stays
/// under the home, `//` is an absolute path, `/` (the permission-rule
/// spelling of the project root) becomes `./`, and a trailing `/**` names
/// the directory itself. `None` for a pattern with no plain path
/// (`//**/name`), since the Linux sandbox skips an entry with a wildcard,
/// and `None` for ephemeral lock or temporary files (TSK-1746).
#[must_use]
pub fn edit_deny_write_path(rule: &str) -> Option<String> {
    let inner = rule.strip_prefix("Edit(")?.strip_suffix(')')?;
    let inner = inner.strip_suffix("/**").unwrap_or(inner);
    if inner.contains(['*', '?', '[', '{']) {
        return None;
    }
    let path = if let Some(rest) = inner.strip_prefix("~/") {
        format!("~/{rest}")
    } else if let Some(rest) = inner.strip_prefix("//") {
        format!("/{rest}")
    } else {
        format!("./{}", inner.strip_prefix('/')?)
    };
    (!is_ephemeral_bwrap_placeholder_path(&path)).then_some(path)
}

/// The embedded action table, parsed once.
///
/// # Panics
///
/// Never for a shipped build: the embedded table is checked by the unit
/// tests below.
#[must_use]
pub fn table() -> &'static ActionTable {
    static TABLE: OnceLock<ActionTable> = OnceLock::new();
    TABLE.get_or_init(|| ActionTable::parse(TABLE_JSON).expect("embedded actions.json parses"))
}

impl ActionTable {
    /// Parse a table from JSON text.
    ///
    /// # Errors
    ///
    /// Returns the parse error for text that is not a table.
    pub fn parse(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// One line per family that lacks rules, and a stated reason, for a
    /// harness. Grok reads the Claude rules, so Claude entries are required;
    /// Codex needs rules or a `codex_note`.
    #[must_use]
    pub fn parity_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for family in &self.families {
            if family.claude.is_empty() {
                errors.push(format!("{}: no Claude entries", family.id));
            }
            if family.codex.is_empty() && family.codex_note.is_none() {
                errors.push(format!("{}: no Codex entries and no reason", family.id));
            }
        }
        errors
    }

    fn family_rules(&self, decision: Decision) -> Vec<String> {
        self.families
            .iter()
            .filter(|family| family.decision == decision)
            .flat_map(|family| family.claude.iter().cloned())
            .collect()
    }

    /// Every Claude `Read(...)` deny, in emitted order.
    #[must_use]
    pub fn claude_read_denies(&self) -> Vec<String> {
        self.claude_read_groups
            .iter()
            .flat_map(|group| group.denies.iter().cloned())
            .collect()
    }

    /// Every Claude `Read(!...)` carve-out, in emitted order.
    #[must_use]
    pub fn claude_read_carveouts(&self) -> Vec<String> {
        self.claude_read_groups
            .iter()
            .flat_map(|group| group.carveouts.iter().cloned())
            .collect()
    }

    /// The Claude `permissions.deny` array, in its required order: the read
    /// groups (each group's denies, then its carve-outs), the `Edit` denies
    /// of the enforcement paths, the shell startup class, the saved shell
    /// state and the default git configuration files, then the families.
    #[must_use]
    pub fn claude_deny(&self) -> Vec<String> {
        self.claude_read_groups
            .iter()
            .flat_map(|group| group.denies.iter().chain(&group.carveouts))
            .chain(&self.claude_edit_denies)
            .cloned()
            .chain(self.startup_paths.claude_edit_denies())
            .chain(self.saved_state_paths.claude_edit_denies())
            .chain(self.git_config_paths.claude_edit_denies())
            .chain(self.family_rules(Decision::Deny))
            .collect()
    }

    /// The Claude `permissions.ask` array; empty for the shipped table.
    #[must_use]
    pub fn claude_ask(&self) -> Vec<String> {
        self.family_rules(Decision::Ask)
    }

    /// Write the generated arrays into a Claude settings preset: replace
    /// `permissions.deny`, drop `permissions.ask` when no family asks, and
    /// add the table's sandbox credential and store denies to the preset's
    /// own lists. Every other key is left as it is.
    pub fn apply_to_claude_preset(&self, preset: &mut Value) {
        let Some(root) = preset.as_object_mut() else {
            return;
        };
        let permissions = object_at(root, "permissions");
        let ask = self.claude_ask();
        if ask.is_empty() {
            permissions.remove("ask");
        } else {
            permissions.insert("ask".to_string(), strings(ask));
        }
        permissions.insert("deny".to_string(), strings(self.claude_deny()));

        let sandbox = object_at(root, "sandbox");
        let credentials = object_at(sandbox, "credentials");
        let env_vars = array_at(credentials, "envVars");
        for name in &self.sandbox_env_denies {
            let listed = env_vars
                .iter()
                .any(|entry| entry.get("name").and_then(Value::as_str) == Some(name.as_str()));
            if !listed {
                env_vars.push(serde_json::json!({"name": name, "mode": "deny"}));
            }
        }
        let filesystem = object_at(sandbox, "filesystem");
        let deny_read = array_at(filesystem, "denyRead");
        for path in &self.sandbox_read_denies {
            let path = Value::String(path.clone());
            if !deny_read.contains(&path) {
                deny_read.push(path);
            }
        }
        let deny_write = array_at(filesystem, "denyWrite");
        // Strip any pre-existing ephemeral lock/tmp path so presets never carry
        // a Linux bwrap placeholder hazard (TSK-1746).
        deny_write.retain(|entry| {
            !entry
                .as_str()
                .is_some_and(is_ephemeral_bwrap_placeholder_path)
        });
        // The enforcement paths as explicit `denyWrite` entries (TSK-397
        // design D, H-4), so the floor does not rest on the `Edit(...)`
        // mirror alone and doctor can read it.
        for path in self
            .claude_edit_denies
            .iter()
            .filter_map(|rule| edit_deny_write_path(rule))
            .chain(self.startup_paths.sandbox_write_denies())
            .chain(self.saved_state_paths.sandbox_write_denies())
            .chain(self.git_config_paths.sandbox_write_denies())
        {
            if is_ephemeral_bwrap_placeholder_path(&path) {
                continue;
            }
            let path = Value::String(path);
            if !deny_write.contains(&path) {
                deny_write.push(path);
            }
        }
    }

    /// The settings fragment `codeflow delegate init` writes into a
    /// delegated Claude seat's task-scoped `--settings` file.
    #[must_use]
    pub fn delegate_fragment(&self) -> Value {
        serde_json::json!({"permissions": {"deny": self.delegate_denies.claude}})
    }

    /// The Codex rules file: one `forbidden` `prefix_rule` per Codex entry,
    /// with the examples Codex checks when it loads the file.
    #[must_use]
    pub fn codex_rules(&self) -> String {
        let mut out = String::from(
            "# CodeFlow command rules for Codex, generated from actions.json.\n\
             # Loaded only when the project `.codex/` layer is trusted. `forbidden`\n\
             # refuses without prompting under every approval policy and sandbox,\n\
             # including danger-full-access (codex-rs core/src/exec_policy.rs:393-404,\n\
             # unified_exec/process_manager.rs:1479-1504 at 4fd5745e).\n",
        );
        for family in &self.families {
            let why = family.codex_why.as_deref().unwrap_or(&family.why);
            for rule in &family.codex {
                let pattern: Vec<String> = rule
                    .pattern
                    .iter()
                    .map(|token| match token {
                        PatternToken::Word(word) => starlark_string(word),
                        PatternToken::AnyOf(words) => starlark_list(words),
                    })
                    .collect();
                let _ = write!(
                    out,
                    "\nprefix_rule(\n    pattern = [{}],\n    decision = \"forbidden\",\n    justification = {},\n",
                    pattern.join(", "),
                    starlark_string(why)
                );
                if !rule.matches.is_empty() {
                    let _ = writeln!(out, "    match = {},", starlark_list(&rule.matches));
                }
                if !rule.not_match.is_empty() {
                    let _ = writeln!(out, "    not_match = {},", starlark_list(&rule.not_match));
                }
                out.push_str(")\n");
            }
        }
        out
    }
}

/// A JSON string literal, which Starlark reads as the same string.
fn starlark_string(text: &str) -> String {
    Value::String(text.to_string()).to_string()
}

fn starlark_list(words: &[String]) -> String {
    let items: Vec<String> = words.iter().map(|word| starlark_string(word)).collect();
    format!("[{}]", items.join(", "))
}

fn strings(items: Vec<String>) -> Value {
    Value::Array(items.into_iter().map(Value::String).collect())
}

/// The object under `key`, created when absent and replaced when not an
/// object (a preset is generated, never an adopter's file).
fn object_at<'m>(map: &'m mut Map<String, Value>, key: &str) -> &'m mut Map<String, Value> {
    let slot = map
        .entry(key.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !slot.is_object() {
        *slot = Value::Object(Map::new());
    }
    slot.as_object_mut().expect("just made an object")
}

fn array_at<'m>(map: &'m mut Map<String, Value>, key: &str) -> &'m mut Vec<Value> {
    let slot = map
        .entry(key.to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !slot.is_array() {
        *slot = Value::Array(Vec::new());
    }
    slot.as_array_mut().expect("just made an array")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_table_parses_and_has_parity() {
        let table = table();
        assert!(!table.families.is_empty());
        assert_eq!(table.parity_errors(), Vec::<String>::new());
    }

    #[test]
    fn the_shipped_families_are_the_decided_ones_and_all_deny() {
        let ids: Vec<&str> = table().families.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "privilege",
                "publish",
                "release",
                "account",
                "keychain",
                "persistence"
            ]
        );
        assert!(table()
            .families
            .iter()
            .all(|family| family.decision == Decision::Deny));
        assert!(table().claude_ask().is_empty());
    }

    #[test]
    fn parity_fails_a_family_without_entries_or_reason() {
        let mut table = table().clone();
        table.families[0].codex.clear();
        table.families[0].codex_note = None;
        table.families[1].claude.clear();
        let errors = table.parity_errors();
        assert_eq!(
            errors,
            [
                "privilege: no Codex entries and no reason",
                "publish: no Claude entries"
            ]
        );
        let mut noted = table.clone();
        noted.families[0].codex_note = Some("left to exec-guard".to_string());
        assert_eq!(noted.parity_errors(), ["publish: no Claude entries"]);
    }

    #[test]
    fn every_carveout_follows_its_group_and_no_exception_follows_the_hard_denies() {
        let groups = &table().claude_read_groups;
        for group in groups {
            assert!(!group.denies.is_empty(), "{}", group.why);
            assert!(group.carveouts.iter().all(|r| r.starts_with("Read(!")));
            assert!(group
                .denies
                .iter()
                .all(|r| r.starts_with("Read(") && !r.starts_with("Read(!")));
        }
        let last = groups.last().unwrap();
        assert!(last.carveouts.is_empty(), "the hard denies come last");
        let deny = table().claude_deny();
        let last_carveout = deny.iter().rposition(|r| r.starts_with("Read(!")).unwrap();
        for rule in &last.denies {
            let at = deny.iter().position(|r| r == rule).unwrap();
            assert!(at > last_carveout, "{rule} precedes an exception");
        }
        assert!(deny.iter().all(|rule| !rule.starts_with("Write(")));
    }

    #[test]
    fn an_ask_family_generates_an_ask_array() {
        let mut table = table().clone();
        table.families[4].decision = Decision::Ask;
        let mut preset = serde_json::json!({"permissions": {"allow": []}});
        table.apply_to_claude_preset(&mut preset);
        let ask = preset["permissions"]["ask"].as_array().unwrap();
        assert_eq!(ask.len(), table.families[4].claude.len());
        assert!(!preset["permissions"]["deny"]
            .as_array()
            .unwrap()
            .iter()
            .any(|rule| ask.contains(rule)));
    }

    #[test]
    fn ephemeral_bwrap_placeholder_paths_are_detected_without_touching_git_config_or_package_locks()
    {
        for hazardous in [
            "/**/.git/config.lock",
            "./.git/config.lock",
            ".git/config.lock",
            "/.git/config.lock",
            "**/.git/config.lock",
            "/repo/.git/config.lock",
            r".\.git\config.lock",
            "/**/.git/CONFIG.LOCK",
            "/**/.git/index.lock",
            "./.git/HEAD.lock",
            "/**/.git/refs/heads/main.lock",
            "/**/.git/*.lock",
            "/**/write.tmp",
            "./.git/write.tmp",
            "./.git/config.tmp",
            "./state.tmp",
            ".codeflow/.docs-portal.lock",
            "~/.codeflow/locks/full-gate.lock",
            "/**/agent-push-identity.setup.lock",
            "./agent-push-identity.setup.lock",
        ] {
            assert!(
                is_ephemeral_bwrap_placeholder_path(hazardous),
                "expected ephemeral hazard: {hazardous}"
            );
        }
        for git_config_lock in [
            "/**/.git/config.lock",
            "./.git/config.lock",
            ".git/config.lock",
            "/.git/config.lock",
            r".\.git\config.lock",
        ] {
            assert!(
                is_ephemeral_git_config_lock_path(git_config_lock),
                "expected .git/config.lock match: {git_config_lock}"
            );
        }
        for safe in [
            "./.git/config",
            "/**/.git/config",
            ".git/config",
            "/.git/config",
            "./.git/hooks",
            "~/.gitconfig",
            "~/.config/git/config",
            "./Cargo.lock",
            "**/yarn.lock",
            "./uv.lock",
            "./poetry.lock",
            "./Gemfile.lock",
            "./flake.lock",
            "./pixi.lock",
            "**/pixi.lock",
            "./rebar.lock",
            "./stack.yaml.lock",
            "./custom-user.lock",
            "./src/not.git/config",
            "./src/not.git/config.lock",
        ] {
            assert!(
                !is_ephemeral_bwrap_placeholder_path(safe),
                "expected safe path: {safe}"
            );
        }
        assert!(is_git_config_deny_write_path("./.git/config"));
        assert!(is_git_config_deny_write_path("/**/.git/config"));
        assert!(!is_git_config_deny_write_path("/**/.git/config.lock"));
        assert!(is_ephemeral_git_config_lock_permission(
            "Edit(/**/.git/config.lock)"
        ));
        assert!(is_ephemeral_git_config_lock_permission(
            "Edit(/.git/config.lock)"
        ));
        assert!(is_ephemeral_bwrap_placeholder_permission(
            "Write(./.git/write.tmp)"
        ));
        assert!(!is_ephemeral_bwrap_placeholder_permission(
            "Edit(/.git/config)"
        ));
        assert!(!is_ephemeral_bwrap_placeholder_permission(
            "Read(/**/.git/config.lock)"
        ));
        assert!(is_git_config_edit_deny_permission("Edit(/.git/config)"));
        assert!(is_git_config_edit_deny_permission("Edit(/**/.git/config)"));
        assert!(!is_git_config_edit_deny_permission(
            "Edit(/.git/config.lock)"
        ));
        assert_eq!(edit_deny_write_path("Edit(/.git/config.lock)"), None);
        assert_eq!(edit_deny_write_path("Edit(/.git/write.tmp)"), None);
        assert_eq!(
            edit_deny_write_path("Edit(/.git/config)"),
            Some("./.git/config".to_string())
        );
    }

    #[test]
    fn action_table_protects_git_config_and_never_emits_ephemeral_locks() {
        let mut preset = serde_json::json!({
            "permissions": {"allow": []},
            "sandbox": {
                "filesystem": {
                    "denyWrite": ["/**/.git/config.lock", "./.git/config.lock", "/**/write.tmp"]
                }
            }
        });
        table().apply_to_claude_preset(&mut preset);
        let deny = preset["permissions"]["deny"].as_array().unwrap();
        assert!(deny.iter().any(|r| r == "Edit(/.git/config)"));
        assert!(deny.iter().all(|r| !r
            .as_str()
            .is_some_and(is_ephemeral_bwrap_placeholder_permission)));
        let deny_write = preset["sandbox"]["filesystem"]["denyWrite"]
            .as_array()
            .unwrap();
        assert!(deny_write.iter().any(|p| p == "./.git/config"));
        assert!(deny_write
            .iter()
            .all(|p| !p.as_str().is_some_and(is_ephemeral_bwrap_placeholder_path)));
    }

    #[test]
    fn user_package_lockfiles_like_pixi_lock_are_preserved_while_git_config_lock_is_stripped() {
        let mut preset = serde_json::json!({
            "permissions": {"allow": []},
            "sandbox": {
                "filesystem": {
                    "denyWrite": [
                        "./pixi.lock",
                        "./rebar.lock",
                        "./stack.yaml.lock",
                        "/**/.git/config.lock",
                        "./.git/config.lock",
                        "/**/agent-push-identity.setup.lock"
                    ]
                }
            }
        });
        table().apply_to_claude_preset(&mut preset);
        let deny_write = preset["sandbox"]["filesystem"]["denyWrite"]
            .as_array()
            .unwrap();
        assert!(
            deny_write.iter().any(|p| p == "./pixi.lock"),
            "user lockfile pixi.lock must be preserved: {deny_write:?}"
        );
        assert!(
            deny_write.iter().any(|p| p == "./rebar.lock"),
            "user lockfile rebar.lock must be preserved: {deny_write:?}"
        );
        assert!(
            deny_write.iter().any(|p| p == "./stack.yaml.lock"),
            "user lockfile stack.yaml.lock must be preserved: {deny_write:?}"
        );
        assert!(
            !deny_write
                .iter()
                .any(|p| p == "/**/.git/config.lock" || p == "./.git/config.lock"),
            ".git/config.lock must be stripped: {deny_write:?}"
        );
        assert!(
            !deny_write
                .iter()
                .any(|p| p == "/**/agent-push-identity.setup.lock"),
            "agent setup lock must be stripped: {deny_write:?}"
        );
        assert!(deny_write.iter().any(|p| p == "./.git/config"));
    }
}
