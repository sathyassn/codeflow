//! `codeflow init` — idempotent, non-destructive, offline scaffolding
//! (charter §3.1, §4, AC #1/#2).
//!
//! Bootstrap grace: in a directory without a repo, init runs `git init`,
//! scaffolds, writes `.codeflow/project.toml` with `policy_armed = false`,
//! makes the scaffold commit itself (hooks read the flag and stand down),
//! then arms the policy. A brand-new project's first hour hits zero policy
//! walls without any enforcement exemption mechanism.
//!
//! Idempotence: re-running init never overwrites an existing file without
//! `--force`; re-running at a higher tier installs only the missing manifest
//! entries (additive upgrade); ownership classes drive create-or-update
//! semantics per file.

use std::path::Path;

use super::assets::{read_bytes, read_text};
use super::detect::{self, CODEFLOW_HOOKS_PATH};
use super::manifest::{ManifestEntry, Ownership, RegionFormat, ScaffoldManifest, Tier};
use super::region::{self, BlockOutcome};
use super::report::{Action, Report};
use super::settings_merge::merge_settings;
use super::state::{
    guard_beneath_root, read_bytes_beneath_root, set_exec, write_file, Baseline, InstalledFile,
    InstalledManifest, ProjectState, SyncBatch, UiConfig, GIT_HOOKS_UNWIRED, GIT_HOOKS_WIRED,
    PROJECT_TOML,
};
use super::template::TemplateContext;
use super::version::check_write_version;
use super::{
    changelog, gitutil, hash, pr_template, should_skip_initial_stack_adr, ScaffoldError, Shown,
};
use crate::shown;

/// Answers to init's at-most-three questions (charter §4.1: product
/// one-liner, areas, permission preset). `None` = use the default / the
/// previously recorded value. The CLI gathers these (stdin or `--yes`);
/// the engine never prompts.
#[derive(Debug, Clone, Default)]
pub struct InitAnswers {
    pub product_one_liner: Option<String>,
    pub areas: Option<Vec<String>>,
    pub permission_preset: Option<String>,
}

/// Options for [`init`].
#[derive(Debug, Clone)]
pub struct InitOptions {
    /// Requested tier; `None` = previously recorded tier, or standard.
    pub tier: Option<Tier>,
    /// Overwrite existing files (never the default).
    pub force: bool,
    /// The running binary's version — recorded as `scaffold_version`.
    pub binary_version: String,
    pub answers: InitAnswers,
}

/// Runs init against `root`. Returns the full report; the caller prints it.
///
/// # Errors
///
/// Fails on unreadable/unwritable project state, an invalid scaffold
/// manifest, an invalid or newer existing pin, or git plumbing failures.
/// Missing individual assets are NOT
/// errors — they are skipped and warned in the report.
pub fn init(
    source: &dyn super::AssetSource,
    root: &Path,
    opts: &InitOptions,
) -> Result<Report, ScaffoldError> {
    // One run flushes each touched directory and the device once (TSK-153).
    let batch = SyncBatch::begin();
    let report = init_writes(source, root, opts)?;
    batch.finish()?;
    Ok(report)
}

#[allow(clippy::too_many_lines)] // linear phase orchestration; splitting hurts legibility
fn init_writes(
    source: &dyn super::AssetSource,
    root: &Path,
    opts: &InitOptions,
) -> Result<Report, ScaffoldError> {
    // Refuse before creating directories, Git metadata or scaffold files.
    let previous = if ProjectState::exists(root) {
        Some(ProjectState::load(root)?)
    } else {
        None
    };
    if let Some(state) = &previous {
        check_write_version(&state.scaffold_version, &opts.binary_version, "init")?;
    }
    let (ui, ui_warning) = UiConfig::for_sync(root)?;

    let first_setup = changelog::is_first_setup(root, previous.as_ref())?;

    std::fs::create_dir_all(root).map_err(|e| ScaffoldError::io(root, e))?;
    let manifest = ScaffoldManifest::load(source)?;

    let was_empty = detect::is_empty_dir(root);
    let had_repo = gitutil::is_repo(root)?;
    if !had_repo {
        gitutil::init_repo(root)?;
    }
    let fresh_repo = !had_repo || !gitutil::has_commits(root)?;
    // Obtain the existing hook owner before writing scaffold state or assets.
    let hook_manager = detect::detect_hook_manager(root)?;

    // Resolve tier / answers against any previous install.
    let recorded_tier = previous.as_ref().map(|s| s.tier);
    let tier = effective_tier(recorded_tier, opts.tier);

    let preset = opts
        .answers
        .permission_preset
        .clone()
        .or_else(|| previous.as_ref().map(|s| s.permission_preset.clone()))
        // Owner autonomy posture (ADR-0008): a brand-new init with no answer
        // defaults to acceptEdits, not `default`. An existing repo keeps its
        // recorded preset (the `.or_else` above), so update never surprises.
        .unwrap_or_else(|| "acceptEdits".to_string());
    let areas = opts
        .answers
        .areas
        .clone()
        .or_else(|| previous.as_ref().map(|s| s.areas.clone()))
        .unwrap_or_else(|| vec!["core".to_string()]);
    let project_name = project_name(root);
    let one_liner = opts
        .answers
        .product_one_liner
        .clone()
        .or_else(|| previous.as_ref().map(|s| s.product_one_liner.clone()))
        .unwrap_or_else(|| project_name.clone());
    let detected = detect::detect_stack(root)?;
    let stack = if detected == "unset" {
        previous
            .as_ref()
            .map_or_else(|| detected.to_string(), |s| s.stack.clone())
    } else {
        detected.to_string()
    };

    let mut report = Report::new(shown!(
        "codeflow init ({} tier)",
        Shown::fixed(tier.as_str())
    ));
    report.warnings.extend(ui_warning);
    if was_empty {
        report.notes.push(Shown::fixed(
            "empty directory: bootstrapped a fresh repository",
        ));
    } else if !had_repo {
        report
            .notes
            .push(Shown::fixed("no git repository found: ran `git init`"));
    }
    if let (Some(recorded), Some(requested)) = (recorded_tier, opts.tier) {
        if requested < recorded {
            let recorded = Shown::fixed(recorded.as_str());
            report.notes.push(shown!(
                "tier downgrade ({} -> {}) not performed: downgrade means stop managing, never delete; staying at {}",
                recorded,
                Shown::fixed(requested.as_str()),
                recorded
            ));
        }
    }

    let ctx = build_context(
        &project_name,
        &one_liner,
        &areas,
        &stack,
        tier,
        &opts.binary_version,
    );

    // Phase 1: state on disk with policy disarmed (fresh installs) BEFORE any
    // commit, so the freshly wired hooks let the scaffold commit through.
    let mut state = ProjectState {
        schema_version: 1,
        tier,
        scaffold_version: opts.binary_version.clone(),
        stack: stack.clone(),
        areas: areas.clone(),
        policy_armed: previous.as_ref().is_some_and(|s| s.policy_armed),
        git_hooks: previous
            .as_ref()
            .map_or_else(|| GIT_HOOKS_UNWIRED.to_string(), |s| s.git_hooks.clone()),
        permission_preset: preset.clone(),
        product_one_liner: one_liner.clone(),
        // The release rule's adoption marker, kept as written when present.
        release_rules: Some(
            previous
                .as_ref()
                .and_then(|state| state.release_rules)
                .unwrap_or(1),
        ),
        // A new scaffold refuses files over the default size limit; a
        // project initialized before keeps the kind it had (TSK-323).
        file_size_rule: previous.as_ref().map_or_else(
            || Some("refuse".to_string()),
            |state| state.file_size_rule.clone(),
        ),
    };
    state.store(root)?;
    // The Outcome section's adoption marker (TSK-435): a fresh project lists
    // no record, so every record it creates must state its Outcome.
    if let Some(note) = super::update::record_outcome_marker(root)? {
        report.notes.push(note);
    }

    // Phase 2: install manifest entries for this tier + preset.
    let mut installed = InstalledManifest::load_or_default(root, &opts.binary_version)?;
    let policy_created = !root.join(".codeflow/policy.json").exists();
    let kept_template = read_text(source, "base/ci/pull_request_template.md")?
        .map(|shipped| pr_template::find_kept(root, &shipped, &installed))
        .transpose()?
        .flatten();
    let mut written: Vec<String> = vec![PROJECT_TOML.to_string()];
    for entry in &manifest.entries {
        if !entry.applies_to(tier, &preset, &ui) {
            continue;
        }
        if should_skip_initial_stack_adr(root, &entry.dest)? {
            report.file_with_notes(
                &entry.dest,
                Action::Skipped,
                vec![Shown::fixed(
                    "brownfield repository already has ADRs; starter stack decision not added",
                )],
            );
            continue;
        }
        if let Some(kept) = kept_template
            .as_ref()
            .filter(|k| entry.dest == pr_template::MANAGED_TEMPLATE && k.path != entry.dest)
        {
            report.file_with_notes(
                &entry.dest,
                Action::Skipped,
                vec![shown!(
                    "the project's PR template {} is kept; no second template installed",
                    Shown::path(&kept.path)
                )],
            );
            continue;
        }
        install_entry(
            source,
            root,
            entry,
            &ctx,
            tier,
            opts.force,
            &mut installed,
            &mut report,
            &mut written,
        )?;
    }
    // Before the installed manifest is stored: until then a stopped run counts
    // as not done, so the next one completes this step.
    if first_setup {
        changelog::seed(root, &project_name, &mut report)?;
    }
    // An existing repository commits the starter ADR in its adoption range,
    // where the id registry judges it as a new record: reserve its number
    // now, as `new` would (TSK-338). A fresh repository's scaffold commit
    // is its history's start, which a later seed reads.
    if !fresh_repo && written.iter().any(|path| path == super::INITIAL_STACK_ADR) {
        if let Some(note) = super::reserve_initial_stack_adr(root) {
            report.notes.push(note);
        }
    }

    installed.scaffold_version.clone_from(&opts.binary_version);
    installed.store(root)?;
    state.store(root)?;
    if let Some(kept) = &kept_template {
        let diagnosis = pr_template::diagnose(root, kept, policy_created)?;
        if let Some(line) = pr_template::describe(kept, &diagnosis, policy_created) {
            report.notes.push(line);
        }
        if matches!(
            diagnosis,
            pr_template::Diagnosis::Diagnosed { .. }
                | pr_template::Diagnosis::Recorded(crate::hooks::policy::MappingState::Diagnosed)
        ) {
            report.pending_pr_template = Some(kept.clone());
        }
    }
    report.notes.extend(pr_template::automation_notes(root));
    written.push(super::state::INSTALLED_MANIFEST.to_string());
    written.push(super::state::BASELINE_DIR.to_string());

    // Finalize the recorded state BEFORE the fresh-repo scaffold commit, so the
    // committed project.toml carries its FINAL policy_armed + git_hooks values
    // and the working tree matches HEAD once init returns. The hook-manager
    // check here is a pure detection (AC #2); the actual `git config
    // core.hooksPath` side effect is deferred to phase 4 (below) so the scaffold
    // commit still runs with hooks unwired and never depends on whatever
    // `codeflow` binary is on PATH honoring the gate token (charter D9). Baking
    // the values in before the commit is what stops init leaving a fresh adopter
    // with a dirty, un-committable project.toml on the just-armed protected
    // branch: a post-commit re-store would otherwise flip git_hooks and dirty
    // the file that the armed policy now refuses to let them commit.
    state.git_hooks = if hook_manager.is_none() {
        GIT_HOOKS_WIRED.to_string()
    } else {
        GIT_HOOKS_UNWIRED.to_string()
    };
    // Arm the policy. Fresh repos need the committed project.toml to carry the
    // armed state — otherwise a later `git checkout <protected-branch>` or a
    // fresh clone silently resurrects the disarmed bootstrap state. Existing
    // repos are armed for their still-uncommitted scaffold.
    let newly_armed = !state.policy_armed;
    state.policy_armed = true;
    state.store(root)?;

    // Phase 3: the scaffold commit (fresh repos only). project.toml already
    // carries its final values, so nothing dirties the tree afterward. The
    // commit is a sanctioned path: it passes via the gate-context token, and
    // hooks are still unwired at this point.
    if fresh_repo {
        // Asked on every run, so one stopped before this commit is finished.
        written.extend(changelog::own_files(root, &project_name)?);
        gitutil::add_and_commit(
            root,
            &written,
            &format!("chore: scaffold codeflow {tier} tier"),
        )?;
        report.notes.push(Shown::fixed(
            "scaffold commit created with branch policy armed",
        ));
    } else {
        report.notes.push(
            Shown::fixed("existing repository: scaffold files left uncommitted — review and commit them on a branch"),
        );
    }

    // Phase 4: apply the hook-wiring side effect, deferred from the detection
    // above so the scaffold commit ran with hooks unwired (AC #2).
    match hook_manager {
        None => {
            gitutil::config_set(root, "core.hooksPath", CODEFLOW_HOOKS_PATH)?;
            report.notes.push(shown!(
                "git hooks wired: core.hooksPath = {}",
                Shown::fixed(CODEFLOW_HOOKS_PATH)
            ));
            // Brownfield choice: hooks git ran from its own folder until now.
            if let Some(found) = detect::git_dir_hooks(root) {
                report.notes.push(found.report_note());
            }
        }
        Some(manager) => {
            let manager = match &manager {
                detect::HookManager::Husky => Shown::fixed("husky"),
                detect::HookManager::Lefthook => Shown::fixed("lefthook"),
                detect::HookManager::HooksPath(path) => {
                    shown!("core.hooksPath={}", Shown::path(path))
                }
            };
            report.notes.push(shown!(
                "existing hook manager detected ({}) — not clobbered. To enable codeflow's git gates, call the shims from your hook manager, e.g. add `\"$(git rev-parse --show-toplevel)\"/{}/pre-commit` to its pre-commit step (same for commit-msg and pre-push). Recorded git_hooks = \"unwired\"; `codeflow doctor` will surface this.",
                manager,
                Shown::fixed(CODEFLOW_HOOKS_PATH)
            ));
        }
    }

    // Harness honesty (ADR-0008): the permission preset above configures
    // Claude Code only. Codex has its own guarded workspace profile, live
    // search, public egress, and automatic approval review. Hook trust is a
    // one-time step inside codex, so this is a pointer, not a claim that it
    // has happened; `codeflow doctor --check codex` reads the trust Codex
    // records (TSK-147).
    let codex_dir = root.join(".codex");
    if codex_dir.join("hooks.json").exists() || codex_dir.join("config.toml").exists() {
        report.notes.push(
            Shown::fixed("codex harness present (.codex/): the Claude Code permission preset does not apply to codex; .codex/config.toml enables the guarded profile, public network, live search, approval_policy=never (always-approve) and no effort setting (each person sets their own), with shell startup files read only; a builder seat launches with the cf-builder overrides in the cf-model-orchestrator transport posture table, a reviewer with no --sandbox flag; in-session guards activate after one-time `/hooks` trust inside interactive codex, which `codeflow doctor --check codex` confirms (git hooks + CI enforce regardless)"),
        );
    }

    // Phase 5: for an existing repo the armed state is still uncommitted —
    // surface the arming and the branch guidance. Fresh repos already committed
    // the armed state above, so their tree is clean and needs no such note.
    if newly_armed && !fresh_repo {
        report.notes.push(Shown::fixed(
            "branch policy armed (policy_armed = true); start feature work on a feat/* branch",
        ));
    }

    if tier >= Tier::Standard {
        report.notes.push(
            Shown::fixed("next: run `/cf-customize` to reconcile this consuming project's docs/product.md, docs/architecture.md, AGENTS.md, CLAUDE.md, CI commands, harness autonomy, and required tools/MCPs; the skill verifies effective settings and live canaries before changing anything outside the repository"),
        );
    }

    Ok(report)
}

fn effective_tier(recorded: Option<Tier>, requested: Option<Tier>) -> Tier {
    match (recorded, requested) {
        (Some(r), Some(q)) => r.max(q),
        (Some(r), None) => r,
        (None, q) => q.unwrap_or(Tier::Standard),
    }
}

fn project_name(root: &Path) -> String {
    root.canonicalize()
        .ok()
        .as_deref()
        .unwrap_or(root)
        .file_name()
        .map_or_else(
            || "project".to_string(),
            |n| crate::git::GitName::from_os_str(n).display().to_string(),
        )
}

/// Builds the substitution context shared by init and update.
pub(crate) fn build_context(
    project_name: &str,
    one_liner: &str,
    areas: &[String],
    stack: &str,
    tier: Tier,
    version: &str,
) -> TemplateContext {
    let mut ctx = TemplateContext::new();
    ctx.set("PROJECT_NAME", project_name);
    ctx.set("PROJECT_ONE_LINER", one_liner);
    ctx.set("AREAS", areas.join(", "));
    ctx.set("STACK", stack);
    ctx.set("TIER", tier.as_str());
    ctx.set("SCAFFOLD_VERSION", version);
    ctx.set("DATE", today_utc());
    // A starter record's hidden identity, written once as `new` writes one.
    ctx.set("RECORD_UID", crate::ids::new_uid());
    ctx.set(
        "WORKSPACE_ROOT_BRANCH",
        crate::root_checkout::WORKSPACE_ROOT_BRANCH,
    );
    ctx
}

/// A rendered manifest asset: UTF-8 text or raw binary bytes.
pub(crate) enum RenderedAsset {
    Text(String),
    Binary(Vec<u8>),
}

/// Renders an entry's asset as either text or binary bytes. `None` (with a
/// report line) when the asset is missing — parallel asset authoring must not
/// break init or update.
pub(crate) fn render_entry_asset(
    source: &dyn super::AssetSource,
    entry: &ManifestEntry,
    ctx: &TemplateContext,
    report: &mut Report,
) -> Result<Option<RenderedAsset>, ScaffoldError> {
    let asset_path = entry.asset_path();
    let Some(bytes) = read_bytes(source, &asset_path)? else {
        report.file_with_notes(
            &entry.dest,
            Action::MissingAsset,
            vec![shown!(
                "asset {} not shipped in this build",
                Shown::path(&asset_path)
            )],
        );
        report.warnings.push(shown!(
            "asset {} missing (not authored yet) — {} skipped",
            Shown::path(&asset_path),
            Shown::path(&entry.dest)
        ));
        return Ok(None);
    };
    if entry.binary
        || (entry.ownership == Ownership::Managed
            && !entry.template
            && entry.dest != POLICY_DEST
            && !super::update::is_plain_text(&bytes))
    {
        return Ok(Some(RenderedAsset::Binary(bytes)));
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        ScaffoldError::invalid(
            shown!("asset {}", Shown::path(&asset_path)),
            Shown::fixed("not valid UTF-8"),
        )
    })?;
    let rendered = if entry.template {
        ctx.substitute(&text)
    } else {
        text
    };
    if entry.dest == POLICY_DEST {
        return Ok(Some(RenderedAsset::Text(with_stack_product_paths(
            &rendered,
            ctx.get("STACK").unwrap_or_default(),
        ))));
    }
    Ok(Some(RenderedAsset::Text(rendered)))
}

/// Renders a text entry's asset (used by tests that inspect text templates).
#[cfg(test)]
pub(crate) fn render_entry(
    source: &dyn super::AssetSource,
    entry: &ManifestEntry,
    ctx: &TemplateContext,
    report: &mut Report,
) -> Result<Option<String>, ScaffoldError> {
    match render_entry_asset(source, entry, ctx, report)? {
        Some(RenderedAsset::Text(text)) => Ok(Some(text)),
        Some(RenderedAsset::Binary(_)) => Err(ScaffoldError::invalid(
            Shown::fixed("binary asset"),
            Shown::fixed("expected text asset"),
        )),
        None => Ok(None),
    }
}

const POLICY_DEST: &str = ".codeflow/policy.json";

/// Write the stack's default `git.product_paths` into the shipped policy, as
/// the first key of `git`, unless the shipped policy already names it. The
/// same rendered text is the default `update` compares against, so an
/// existing install gains the key once and keeps any value it sets.
fn with_stack_product_paths(policy: &str, stack: &str) -> String {
    const GIT_OPEN: &str = "\n  \"git\": {\n";
    if policy.contains("\"product_paths\"") {
        return policy.to_string();
    }
    let Some(at) = policy.find(GIT_OPEN) else {
        return policy.to_string();
    };
    let globs = crate::workgraph::classify::stack_product_paths(stack)
        .iter()
        .map(|glob| format!("\"{glob}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let split = at + GIT_OPEN.len();
    format!(
        "{}    \"product_paths\": [{globs}],\n{}",
        &policy[..split],
        &policy[split..]
    )
}

fn record(installed: &mut InstalledManifest, entry: &ManifestEntry, sha256: String) {
    installed.files.insert(
        entry.dest.clone(),
        InstalledFile {
            src: entry.src.clone(),
            ownership: entry.ownership,
            sha256,
            exec: entry.exec,
        },
    );
}

fn write_dest(root: &Path, entry: &ManifestEntry, content: &str) -> Result<(), ScaffoldError> {
    write_dest_bytes(root, entry, content.as_bytes())
}

fn write_dest_bytes(
    root: &Path,
    entry: &ManifestEntry,
    content: &[u8],
) -> Result<(), ScaffoldError> {
    // Beneath-root, no-follow: refuses a leaf or ancestor symlink so init never
    // writes (or sets exec) through a link pre-planted in the target directory.
    let path = guard_beneath_root(root, Path::new(&entry.dest))?;
    write_file(&path, content)?;
    if entry.exec {
        set_exec(&path, true)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn install_entry(
    source: &dyn super::AssetSource,
    root: &Path,
    entry: &ManifestEntry,
    ctx: &TemplateContext,
    _tier: Tier,
    force: bool,
    installed: &mut InstalledManifest,
    report: &mut Report,
    written: &mut Vec<String>,
) -> Result<(), ScaffoldError> {
    // Refuse an entry whose on-disk dest traverses a symlink (leaf or ancestor):
    // a pre-planted link would otherwise let the write below escape the target
    // directory. Reported, never silent.
    if let Err(e) = guard_beneath_root(root, Path::new(&entry.dest)) {
        report.file_with_notes(&entry.dest, Action::Skipped, vec![Shown::from(&e)]);
        return Ok(());
    }
    let Some(asset) = render_entry_asset(source, entry, ctx, report)? else {
        return Ok(());
    };
    let dest_path = root.join(&entry.dest);
    let exists = super::path_exists(&dest_path)?;
    let version = ctx.get("SCAFFOLD_VERSION").unwrap_or("0");

    match entry.ownership {
        Ownership::Managed | Ownership::UserOwned => {
            let rendered_bytes: &[u8] = match &asset {
                RenderedAsset::Text(text) => text.as_bytes(),
                RenderedAsset::Binary(bytes) => bytes.as_slice(),
            };
            let keep_baseline = entry.ownership == Ownership::UserOwned
                || (entry.uses_three_way_merge() && matches!(asset, RenderedAsset::Text(_)));
            if !exists || force {
                write_dest_bytes(root, entry, rendered_bytes)?;
                record(installed, entry, hash::sha256_hex(rendered_bytes));
                if keep_baseline {
                    Baseline::write_bytes(root, &entry.dest, rendered_bytes)?;
                } else {
                    Baseline::remove(root, &entry.dest)?;
                }
                written.push(entry.dest.clone());
                report.file(
                    &entry.dest,
                    if exists {
                        Action::Forced
                    } else {
                        Action::Created
                    },
                );
                return Ok(());
            }
            // Exists, no force: never overwrite. Report precisely why.
            let current = read_bytes_beneath_root(root, &entry.dest)?.unwrap_or_default();
            let recorded = installed.files.get(&entry.dest);
            let note = match (entry.ownership, recorded) {
                (Ownership::UserOwned, _) => {
                    // Make sure update has a shipped-default baseline to diff.
                    if Baseline::read_bytes(root, &entry.dest)?.is_none() {
                        Baseline::write_bytes(root, &entry.dest, rendered_bytes)?;
                    }
                    if recorded.is_none() {
                        record(installed, entry, hash::sha256_hex(rendered_bytes));
                    }
                    Shown::fixed("user-owned: existing file left untouched")
                }
                (_, Some(rec)) if rec.sha256 == hash::sha256_hex(&current) => {
                    if current == rendered_bytes {
                        report.file(&entry.dest, Action::Unchanged);
                        return Ok(());
                    }
                    Shown::fixed("newer shipped version available — run `codeflow update`")
                }
                (_, Some(_)) => {
                    if keep_baseline {
                        Shown::fixed("locally modified — run `codeflow update` to 3-way merge")
                    } else {
                        Shown::fixed("locally modified — run `codeflow update`")
                    }
                }
                (_, None) => {
                    if current == rendered_bytes {
                        // Identical content, no installed record. Two distinct
                        // cases, told apart by the baseline (only codeflow
                        // writes `.codeflow/.baseline/`): a matching baseline
                        // means an earlier init wrote this file but never got
                        // to record it (interrupted mid-run) — the file did
                        // NOT pre-exist as a user file, so this run completes
                        // its creation. No baseline means a genuinely
                        // pre-existing user file: adopt it as managed.
                        let written_by_codeflow = keep_baseline
                            && Baseline::read_bytes(root, &entry.dest)?
                                .is_some_and(|b| b == rendered_bytes);
                        record(installed, entry, hash::sha256_hex(&current));
                        if keep_baseline {
                            Baseline::write_bytes(root, &entry.dest, rendered_bytes)?;
                        } else {
                            Baseline::remove(root, &entry.dest)?;
                        }
                        if written_by_codeflow {
                            written.push(entry.dest.clone());
                            report.file_with_notes(
                                &entry.dest,
                                Action::Created,
                                vec![Shown::fixed(
                                    "written by an earlier interrupted init — record completed",
                                )],
                            );
                        } else {
                            // Init did not write it, so no later update
                            // deletes it when it is no longer shipped.
                            installed.preexisting.insert(entry.dest.clone());
                            report.file_with_notes(
                                &entry.dest,
                                Action::Unchanged,
                                vec![Shown::fixed("identical existing file adopted as managed")],
                            );
                        }
                        return Ok(());
                    }
                    Shown::fixed("exists and is not codeflow-managed — left untouched (--force to overwrite)")
                }
            };
            report.file_with_notes(&entry.dest, Action::Skipped, vec![note]);
        }
        Ownership::ManagedRegion => {
            let RenderedAsset::Text(rendered) = asset else {
                return Err(ScaffoldError::ManifestInvalid(Shown::fixed(
                    "binary entry cannot use managed-region ownership",
                )));
            };
            match entry.region.unwrap_or(RegionFormat::Markdown) {
                RegionFormat::Json => {
                    if !exists || force {
                        write_dest(root, entry, &rendered)?;
                        record(installed, entry, hash::sha256_hex(rendered.as_bytes()));
                        Baseline::write(root, &entry.dest, &rendered)?;
                        written.push(entry.dest.clone());
                        report.file(
                            &entry.dest,
                            if exists {
                                Action::Forced
                            } else {
                                Action::Created
                            },
                        );
                        return Ok(());
                    }
                    let current = std::fs::read_to_string(&dest_path)
                        .map_err(|e| ScaffoldError::io(&dest_path, e))?;
                    let mut lines = vec![];
                    let merged = merge_settings(&current, &rendered, &mut lines)?;
                    record(installed, entry, hash::sha256_hex(rendered.as_bytes()));
                    Baseline::write(root, &entry.dest, &rendered)?;
                    if merged == current {
                        report.file(&entry.dest, Action::Unchanged);
                    } else {
                        write_dest(root, entry, &merged)?;
                        written.push(entry.dest.clone());
                        report.file_with_notes(&entry.dest, Action::Merged, lines);
                    }
                }
                format @ (RegionFormat::Markdown | RegionFormat::Hash) => {
                    let block = region::extract_block(&rendered, format)
                        .unwrap_or_else(|| region::wrap_block(&rendered, format, version));
                    record(installed, entry, hash::sha256_hex(block.as_bytes()));
                    Baseline::write(root, &entry.dest, &block)?;
                    if !exists || force {
                        // Fresh file: ship the full rendered asset when it carries
                        // its own markers, else just the wrapped block.
                        let content = if region::extract_block(&rendered, format).is_some() {
                            rendered.clone()
                        } else {
                            format!("{block}\n")
                        };
                        write_dest(root, entry, &content)?;
                        written.push(entry.dest.clone());
                        report.file(
                            &entry.dest,
                            if exists {
                                Action::Forced
                            } else {
                                Action::Created
                            },
                        );
                        return Ok(());
                    }
                    let current = std::fs::read_to_string(&dest_path)
                        .map_err(|e| ScaffoldError::io(&dest_path, e))?;
                    let (next, outcome) = region::upsert_block(&current, &block, format);
                    match outcome {
                        BlockOutcome::Unchanged => report.file(&entry.dest, Action::Unchanged),
                        BlockOutcome::Replaced => {
                            write_dest(root, entry, &next)?;
                            written.push(entry.dest.clone());
                            report.file_with_notes(
                                &entry.dest,
                                Action::Changed,
                                vec![Shown::fixed(
                                    "managed block updated; content outside markers untouched",
                                )],
                            );
                        }
                        BlockOutcome::Appended => {
                            write_dest(root, entry, &next)?;
                            written.push(entry.dest.clone());
                            report.file_with_notes(
                                &entry.dest,
                                Action::Merged,
                                vec![Shown::fixed("codeflow block appended to existing file")],
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Today as `YYYY-MM-DD` (UTC), no chrono dependency.
pub(crate) fn today_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    #[allow(clippy::cast_possible_wrap)]
    let days = (secs / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Howard Hinnant's `civil_from_days` (public-domain algorithm).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_policy_gains_the_stack_product_paths_once() {
        let shipped = include_str!("../../../../assets/base/policy.json");
        for stack in ["rust", "node", "python", "unset"] {
            let rendered = with_stack_product_paths(shipped, stack);
            let value: serde_json::Value = serde_json::from_str(&rendered).unwrap();
            let expected: Vec<&str> =
                crate::workgraph::classify::stack_product_paths(stack).to_vec();
            assert_eq!(value["git"]["product_paths"], serde_json::json!(expected));
            assert!(crate::hooks::policy_schema::validate_policy_str(&rendered).is_ok());
            assert_eq!(with_stack_product_paths(&rendered, "node"), rendered);
        }
    }

    #[test]
    fn civil_date_known_values() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1)); // 2024-01-01
    }

    #[test]
    fn tier_resolution() {
        assert_eq!(effective_tier(None, None), Tier::Standard);
        assert_eq!(effective_tier(None, Some(Tier::Minimal)), Tier::Minimal);
        assert_eq!(
            effective_tier(Some(Tier::Standard), Some(Tier::Minimal)),
            Tier::Standard,
            "downgrade ignored"
        );
        assert_eq!(
            effective_tier(Some(Tier::Minimal), Some(Tier::Full)),
            Tier::Full
        );
    }

    /// Renders the AGENTS.md entry the shipped manifest selects at `tier`.
    fn render_shipped_agents(tier: Tier) -> String {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let source = crate::scaffold::DirSource::new(root);
        let manifest = ScaffoldManifest::load(&source).expect("shipped manifest loads");
        let entry = manifest
            .entries
            .iter()
            .find(|e| e.dest == "AGENTS.md" && e.applies(tier, "default"))
            .expect("an AGENTS.md entry for this tier");
        let ctx = build_context(
            "demo",
            "one liner",
            &["core".to_string()],
            "rust",
            tier,
            "9.9.9",
        );
        let mut report = Report::new(Shown::fixed("test"));
        render_entry(&source, entry, &ctx, &mut report)
            .expect("render succeeds")
            .expect("AGENTS.md asset is present")
    }

    #[test]
    fn minimal_agents_is_tier_honest() {
        // A minimal repo installs no project-management/ and no /cf-* skills, so
        // its rendered AGENTS.md must not advertise machinery its tier never
        // installed. The full tier still does — the split is honest both ways.
        let minimal = render_shipped_agents(Tier::Minimal);
        assert!(
            !minimal.contains("project-management/"),
            "minimal AGENTS.md must not reference project-management/:\n{minimal}"
        );
        assert!(
            !minimal.contains("/cf-plan"),
            "minimal AGENTS.md must not reference /cf-plan:\n{minimal}"
        );

        let full = render_shipped_agents(Tier::Full);
        assert!(
            full.contains("project-management/") && full.contains("/cf-plan"),
            "full AGENTS.md still advertises the full method"
        );
    }
}
