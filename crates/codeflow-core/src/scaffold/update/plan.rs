//! `codeflow update --plan`: what an update would add, change, delete and
//! keep, with nothing written.
//!
//! The plan takes the same decisions as the update, from the same functions,
//! and collects each write as the content a path would have. A path is then
//! listed by comparing that content with the disk, so a write that changes
//! nothing is no line. Nothing here calls a function that writes. The tests
//! compare each plan with what the update after it did.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::{
    hash, is_plain_text, kept_proposal_note, managed_no_merge_step, managed_step,
    merge_json_region, orphan_step, orphans, outcome_marker, pending, pr_template, record,
    record_found, render_entry_asset, skip_note, strip_init_only_policy_keys, synced_json,
    update_context, work_records_baseline, ManagedNoMergeStep, ManagedStep, OrphanStep,
    PendingResolution, RenderedAsset, KEPT_MODIFIED_ORPHAN, KEPT_NOT_A_FILE_ORPHAN,
    KEPT_PREEXISTING_ORPHAN, KEPT_UNOWNED_ORPHAN,
};
use crate::scaffold::manifest::{ManifestEntry, Ownership, RegionFormat, ScaffoldManifest};
use crate::scaffold::state::{
    guard_beneath_root, read_beneath_root, read_bytes_beneath_root, Baseline, InstalledManifest,
    ProjectState, ScaffoldConfig, UiConfig, BASELINE_DIR, INSTALLED_MANIFEST, PROJECT_TOML,
};
use crate::scaffold::template::TemplateContext;
use crate::scaffold::version::{check_write_version, is_older, is_parseable};
use crate::scaffold::{
    assets, path_exists, portal, region, Action, AssetSource, Report, ScaffoldError, Shown,
};
use crate::shown;

/// The first release whose binary has `--plan`.
const FIRST_RELEASE: &str = "4.4.0";

const POLICY: &str = ".codeflow/policy.json";

/// What the update does with one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanAction {
    Add,
    Change,
    Delete,
    /// The project changed the file, so the update leaves it as it is.
    Kept,
}

impl PlanAction {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Change => "change",
            Self::Delete => "delete",
            Self::Kept => "kept",
        }
    }
}

/// One path of the plan, relative to the project's top folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedPath {
    pub path: String,
    pub action: PlanAction,
    /// Why, where the action alone does not say it.
    pub reason: Option<Shown>,
}

impl PlannedPath {
    /// Whether `CodeFlow` keeps this file for itself, unlike the files the
    /// project works with.
    #[must_use]
    pub fn is_record(&self) -> bool {
        [INSTALLED_MANIFEST, PROJECT_TOML, portal::STATE_PATH].contains(&self.path.as_str())
            || [BASELINE_DIR, pending::PENDING_DIR, portal::BASELINE_ROOT]
                .iter()
                .any(|folder| Path::new(&self.path).starts_with(folder))
    }

    fn shown_path(&self) -> Shown {
        Shown::path(&self.path)
    }
}

/// The plan of one update.
#[derive(Debug, Clone)]
pub struct Plan {
    from: Shown,
    to: Shown,
    /// Every path that changes or is kept: the project's files first, then
    /// `CodeFlow`'s own records, each by name.
    pub paths: Vec<PlannedPath>,
    /// Files the update looks at and leaves as they are.
    pub unchanged: usize,
    /// Files the update skips by the project's choice (`[scaffold] ignore`)
    /// or because the project has its own.
    pub ignored: usize,
    /// What the update would warn about before it writes.
    pub warnings: Vec<Shown>,
}

impl Plan {
    #[must_use]
    pub fn count(&self, action: PlanAction) -> usize {
        self.paths
            .iter()
            .filter(|path| path.action == action)
            .count()
    }

    fn counts(&self) -> [(&'static str, usize); 6] {
        let of = |action: PlanAction| (action.label(), self.count(action));
        [
            of(PlanAction::Add),
            of(PlanAction::Change),
            of(PlanAction::Delete),
            of(PlanAction::Kept),
            ("unchanged", self.unchanged),
            ("ignored", self.ignored),
        ]
    }

    /// The plan for people: one line for each path, the counts last.
    #[must_use]
    pub fn lines(&self) -> Vec<Shown> {
        let mut lines = vec![shown!(
            "codeflow update --plan ({} -> {}): nothing was written",
            self.from,
            self.to
        )];
        lines.extend(
            self.warnings
                .iter()
                .map(|warning| shown!("warning: {}", warning)),
        );
        for (heading, records) in [("files:", false), ("CodeFlow's own records:", true)] {
            let mut group = self
                .paths
                .iter()
                .filter(|path| path.is_record() == records)
                .peekable();
            if group.peek().is_none() {
                continue;
            }
            lines.push(Shown::fixed(heading));
            lines.extend(group.map(|path| {
                shown!(
                    "  {:<6}  {}{}",
                    Shown::fixed(path.action.label()),
                    path.shown_path(),
                    path.reason
                        .as_ref()
                        .map(|reason| shown!("  ({})", reason))
                        .unwrap_or_default()
                )
            }));
        }
        lines.push(Shown::join(
            self.counts()
                .map(|(name, count)| shown!("{} {}", Shown::count(count), Shown::fixed(name))),
            ", ",
        ));
        lines
    }

    /// The plan for scripts: one JSON document on one line.
    #[must_use]
    pub fn json(&self) -> Shown {
        let paths = self.paths.iter().map(|path| {
            shown!(
                "{{\"path\":{},\"action\":\"{}\",\"group\":\"{}\"{}}}",
                path.shown_path().quoted(),
                Shown::fixed(path.action.label()),
                Shown::fixed(if path.is_record() {
                    "codeflow"
                } else {
                    "project"
                }),
                path.reason
                    .as_ref()
                    .map(|reason| shown!(",\"reason\":{}", reason.quoted()))
                    .unwrap_or_default()
            )
        });
        let counts = self
            .counts()
            .map(|(name, count)| shown!("\"{}\":{}", Shown::fixed(name), Shown::count(count)));
        shown!(
            "{{\"schema_version\":1,\"from\":{},\"to\":{},\"paths\":[{}],\"counts\":{{{}}}{}}}",
            self.from.quoted(),
            self.to.quoted(),
            Shown::join(paths, ","),
            Shown::join(counts, ","),
            if self.warnings.is_empty() {
                Shown::default()
            } else {
                shown!(
                    ",\"warnings\":[{}]",
                    Shown::join(self.warnings.iter().map(Shown::quoted), ",")
                )
            }
        )
    }
}

/// Why this binary cannot plan an update to `asked`, naming the binary that
/// can; `None` when `asked` is its own version.
#[must_use]
pub fn other_version(asked: &str, binary: &str) -> Option<Shown> {
    if asked == binary {
        return None;
    }
    if !is_parseable(asked) {
        return Some(Shown::fixed(
            "--to does not read as MAJOR.MINOR.PATCH with an optional -prerelease and +build; nothing was written",
        ));
    }
    let way = if is_older(asked, FIRST_RELEASE) == Ok(true) {
        shown!(
            "no binary before {} has --plan, so use the codeflow binary of {} or later and plan its own version",
            Shown::version(FIRST_RELEASE),
            Shown::version(FIRST_RELEASE)
        )
    } else {
        shown!(
            "use the codeflow {} binary and run this command with it",
            Shown::version(asked)
        )
    };
    Some(shown!(
        "no plan for {}: this binary is {} and carries only the files of its own version; {}. Nothing was downloaded or written",
        Shown::version(asked),
        Shown::version(binary),
        way
    ))
}

/// Plans what [`super::update`] without `--force`, and the adopted portal's
/// update after it, would do in this project. Writes nothing and takes no
/// lock.
///
/// # Errors
///
/// What stops the update before its first write, or a file the plan needs
/// that cannot be read: never a plan with a part missing.
pub fn plan(
    source: &dyn AssetSource,
    root: &Path,
    binary_version: &str,
) -> Result<Plan, ScaffoldError> {
    let mut state = ProjectState::load(root)?;
    check_write_version(&state.scaffold_version, binary_version, "update --plan")?;
    let from = Shown::version(&state.scaffold_version);
    let ignore = ScaffoldConfig::load(root)?;
    let (ui, ui_warning) = UiConfig::for_sync(root)?;
    let manifest = ScaffoldManifest::load(source)?;
    let mut planner = Planner {
        root,
        installed: InstalledManifest::load_or_default(root, &state.scaffold_version)?,
        content: BTreeMap::new(),
        kept: BTreeMap::new(),
        reasons: BTreeMap::new(),
        seen: BTreeSet::new(),
        ignored: BTreeSet::new(),
    };
    for (dest, pending) in
        super::resolved_conflicts(root, &manifest, &state, &ignore, &ui, &planner.installed)?
    {
        if let Some(file) = planner.installed.files.get_mut(&dest) {
            file.sha256.clone_from(&pending.new_sha256);
        }
        if let Some(shipped) = pending.shipped {
            planner.write(&Baseline::rel(&dest), shipped);
        }
        planner.remove(&pending::path(&dest));
    }

    let ctx = update_context(root, &state, binary_version);
    let kept_template = assets::read_text(source, "base/ci/pull_request_template.md")?
        .map(|shipped| pr_template::find_kept(root, &shipped, &planner.installed))
        .transpose()?
        .flatten();
    for entry in &manifest.entries {
        if !entry.applies_to(state.tier, &state.permission_preset, &ui) {
            continue;
        }
        let Some(note) = skip_note(root, entry, &ignore, kept_template.as_ref())? else {
            planner.entry(source, entry, &ctx)?;
            continue;
        };
        match kept_template
            .as_ref()
            .filter(|_| !ignore.is_ignored(&entry.dest))
        {
            Some(kept) if entry.dest == pr_template::MANAGED_TEMPLATE => {
                planner.keep(&kept.path, note);
            }
            _ => {
                planner.ignored.insert(entry.dest.clone());
            }
        }
    }
    planner.orphans(&manifest, &ignore, &ui)?;
    if let Some(kept) = &kept_template {
        if let Some(policy) = planner.read(POLICY)? {
            if let (_, Some(edited)) = pr_template::diagnosed(&policy, kept, false)? {
                planner.write(POLICY, edited);
            }
        }
    }

    planner.installed.scaffold_version = binary_version.to_string();
    let installed = planner.installed.text()?;
    planner.write(INSTALLED_MANIFEST, installed);
    state.scaffold_version = binary_version.to_string();
    // The release rule's adoption marker, as `update` writes it.
    state.mark_release_adopted();
    let mut text = state.next_text(root)?;
    if let Some((next, _)) = work_records_baseline(root, Some(&text))? {
        text = next;
    }
    if let Some((next, _)) = outcome_marker(root, Some(&text))? {
        text = next;
    }
    planner.write(PROJECT_TOML, text);

    let portal = portal::plan_adopted_portal(source, root)?;
    let mut plan = planner.finish(from, Shown::version(binary_version), portal)?;
    plan.warnings.extend(ui_warning);
    Ok(plan)
}

/// The state of the project as the update would leave it, built up in the
/// order of the update.
struct Planner<'a> {
    root: &'a Path,
    installed: InstalledManifest,
    /// The content a path would have; `None` when it would be removed.
    content: BTreeMap<String, Option<Vec<u8>>>,
    kept: BTreeMap<String, Shown>,
    reasons: BTreeMap<String, Shown>,
    seen: BTreeSet<String>,
    ignored: BTreeSet<String>,
}

impl Planner<'_> {
    fn write(&mut self, path: &str, content: impl Into<Vec<u8>>) {
        self.content.insert(path.to_string(), Some(content.into()));
    }

    fn remove(&mut self, path: &str) {
        self.content.insert(path.to_string(), None);
    }

    fn keep(&mut self, path: &str, reason: Shown) {
        self.kept.insert(path.to_string(), reason);
    }

    fn because(&mut self, path: &str, reason: &'static str) {
        self.reasons.insert(path.to_string(), Shown::fixed(reason));
    }

    /// The text at `path` as the steps so far leave it.
    fn read(&self, path: &str) -> Result<Option<String>, ScaffoldError> {
        match self.content.get(path) {
            Some(None) => Ok(None),
            Some(Some(bytes)) => String::from_utf8(bytes.clone()).map(Some).map_err(|_| {
                ScaffoldError::invalid(
                    Shown::fixed("planned content"),
                    Shown::fixed("it is not UTF-8 text"),
                )
            }),
            None => read_beneath_root(self.root, path),
        }
    }

    /// The raw bytes at `path` as the steps so far leave it.
    fn read_bytes(&self, path: &str) -> Result<Option<Vec<u8>>, ScaffoldError> {
        match self.content.get(path) {
            Some(None) => Ok(None),
            Some(Some(bytes)) => Ok(Some(bytes.clone())),
            None => read_bytes_beneath_root(self.root, path),
        }
    }

    /// The shipped text becomes the entry's baseline and record.
    fn adopt(&mut self, entry: &ManifestEntry, shipped: &str) {
        self.adopt_bytes(entry, shipped.as_bytes());
    }

    /// The shipped bytes become the entry's baseline and record.
    fn adopt_bytes(&mut self, entry: &ManifestEntry, shipped: &[u8]) {
        record(&mut self.installed, entry, hash::sha256_hex(shipped));
        self.write(&Baseline::rel(&entry.dest), shipped.to_vec());
    }

    /// The shipped bytes become the entry's record only (no baseline copy).
    fn adopt_no_baseline(&mut self, entry: &ManifestEntry, shipped: &[u8]) {
        record(&mut self.installed, entry, hash::sha256_hex(shipped));
        self.remove(&Baseline::rel(&entry.dest));
    }

    /// A file found with the shipped text: recorded as `update` records it
    /// (marked as found when it had no record), with its baseline.
    fn found(&mut self, entry: &ManifestEntry, shipped: &str) {
        record_found(
            &mut self.installed,
            entry,
            hash::sha256_hex(shipped.as_bytes()),
        );
        self.write(&Baseline::rel(&entry.dest), shipped.as_bytes().to_vec());
    }

    /// A file found with the shipped bytes, with no baseline copy.
    fn found_no_baseline(&mut self, entry: &ManifestEntry, shipped: &[u8]) {
        record_found(&mut self.installed, entry, hash::sha256_hex(shipped));
        self.remove(&Baseline::rel(&entry.dest));
    }

    /// One shipped file, by the arms of `update_entry`.
    #[allow(clippy::too_many_lines)]
    fn entry(
        &mut self,
        source: &dyn AssetSource,
        entry: &ManifestEntry,
        ctx: &TemplateContext,
    ) -> Result<(), ScaffoldError> {
        let dest = entry.dest.as_str();
        if let Err(error) = guard_beneath_root(self.root, Path::new(dest)) {
            self.keep(dest, Shown::from(&error));
            return Ok(());
        }
        let Some(asset) = render_entry_asset(source, entry, ctx, &mut Report::default())? else {
            return Ok(());
        };
        self.seen.insert(dest.to_string());
        if let RenderedAsset::Binary(shipped) = asset {
            match entry.ownership {
                Ownership::Managed => {
                    let current = self.read_bytes(dest)?;
                    self.managed_no_merge(entry, current.as_deref(), &shipped)?;
                }
                Ownership::UserOwned => {
                    let current = self.read_bytes(dest)?;
                    let baseline = self.read_bytes(&Baseline::rel(dest))?;
                    match current {
                        None => {
                            self.adopt_bytes(entry, &shipped);
                            self.write(dest, shipped);
                        }
                        Some(_) => {
                            if baseline.is_none() || !self.installed.files.contains_key(dest) {
                                self.adopt_bytes(entry, &shipped);
                            }
                        }
                    }
                }
                Ownership::ManagedRegion => {
                    return Err(ScaffoldError::ManifestInvalid(Shown::fixed(
                        "binary entry cannot use managed-region ownership",
                    )));
                }
            }
            return Ok(());
        }
        let RenderedAsset::Text(rendered) = asset else {
            unreachable!("binary arm returned above");
        };
        match entry.ownership {
            Ownership::Managed => {
                let current_bytes = self.read_bytes(dest)?;
                if !entry.uses_three_way_merge() {
                    self.managed_no_merge(entry, current_bytes.as_deref(), rendered.as_bytes())?;
                    return Ok(());
                }
                let base_bytes = self.read_bytes(&Baseline::rel(dest))?;
                if current_bytes.as_deref().is_some_and(|b| !is_plain_text(b))
                    || base_bytes.as_deref().is_some_and(|b| !is_plain_text(b))
                {
                    self.managed_no_merge(entry, current_bytes.as_deref(), rendered.as_bytes())?;
                } else {
                    let current =
                        current_bytes.map(|b| String::from_utf8(b).expect("verified UTF-8"));
                    let base = base_bytes.map(|b| String::from_utf8(b).expect("verified UTF-8"));
                    self.managed(entry, current.as_deref(), &rendered, base.as_deref())?;
                }
            }
            Ownership::ManagedRegion => {
                let current = self.read(dest)?;
                let format = entry.region.unwrap_or(RegionFormat::Markdown);
                if format == RegionFormat::Json {
                    let previous = self.read(&Baseline::rel(dest))?;
                    self.adopt(entry, &rendered);
                    let next = match &current {
                        Some(current) => merge_json_region(
                            entry,
                            current,
                            previous.as_deref(),
                            &rendered,
                            &mut Vec::new(),
                        )?,
                        None => rendered,
                    };
                    self.write(dest, next);
                } else {
                    let extracted = region::extract_block(&rendered, format);
                    let whole = extracted.is_some();
                    let block = extracted.unwrap_or_else(|| {
                        let version = ctx.get("SCAFFOLD_VERSION").unwrap_or("0");
                        region::wrap_block(&rendered, format, version)
                    });
                    self.adopt(entry, &block);
                    let next = match &current {
                        Some(current) => region::upsert_block(current, &block, format).0,
                        None if whole => rendered,
                        None => format!("{block}\n"),
                    };
                    self.write(dest, next);
                }
            }
            Ownership::UserOwned => {
                let current = self.read(dest)?;
                let is_json = Path::new(dest)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("json"));
                let baseline = self.read(&Baseline::rel(dest))?;
                match current {
                    None => {
                        let written = strip_init_only_policy_keys(dest, &rendered)?;
                        self.adopt(entry, &rendered);
                        self.write(dest, written);
                    }
                    Some(current) if is_json => {
                        let (next, _) =
                            synced_json(entry, &current, baseline.as_deref(), &rendered, None)?;
                        self.adopt(entry, &rendered);
                        if let Some(next) = next {
                            self.write(dest, next);
                            self.because(dest, "new and moved defaults; your other values stay");
                        }
                    }
                    Some(_) => {
                        if baseline.is_none() || !self.installed.files.contains_key(dest) {
                            self.adopt(entry, &rendered);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn managed(
        &mut self,
        entry: &ManifestEntry,
        current: Option<&str>,
        rendered: &str,
        base: Option<&str>,
    ) -> Result<(), ScaffoldError> {
        let dest = entry.dest.as_str();
        let recorded = self
            .installed
            .files
            .get(dest)
            .map(|file| file.sha256.clone());
        let step = managed_step(current, rendered, recorded.as_deref(), base, false);
        match step {
            ManagedStep::Add | ManagedStep::Replace | ManagedStep::Force => {
                self.write(dest, rendered);
                self.adopt(entry, rendered);
            }
            ManagedStep::Adopt => self.found(entry, rendered),
            ManagedStep::Merge(merged) => {
                self.write(dest, merged);
                self.because(dest, "merged with your change");
                self.adopt(entry, rendered);
            }
            ManagedStep::Kept => {
                self.keep(
                    dest,
                    Shown::fixed("your change stands; no new shipped version"),
                );
            }
            ManagedStep::NoBaseline => self.propose(dest, rendered),
            ManagedStep::Conflict(merge) => {
                self.propose(dest, &merge);
                let base = base.unwrap_or_default();
                self.write(
                    &pending::path(dest),
                    PendingResolution::bytes(base, rendered)?,
                );
            }
        }
        Ok(())
    }

    fn managed_no_merge(
        &mut self,
        entry: &ManifestEntry,
        current: Option<&[u8]>,
        shipped: &[u8],
    ) -> Result<(), ScaffoldError> {
        let dest = entry.dest.as_str();
        let recorded = self
            .installed
            .files
            .get(dest)
            .map(|file| file.sha256.clone());
        match managed_no_merge_step(current, shipped, recorded.as_deref(), false) {
            ManagedNoMergeStep::Add | ManagedNoMergeStep::Replace | ManagedNoMergeStep::Force => {
                self.write(dest, shipped.to_vec());
                self.adopt_no_baseline(entry, shipped);
            }
            ManagedNoMergeStep::Adopt => self.found_no_baseline(entry, shipped),
            ManagedNoMergeStep::Kept => {
                self.keep(
                    dest,
                    Shown::fixed("your change stands; no new shipped version"),
                );
            }
            ManagedNoMergeStep::NoRecord => self.propose_bytes(dest, shipped),
            ManagedNoMergeStep::Conflict => {
                self.propose_bytes(dest, shipped);
                let old_sha256 = recorded.as_deref().unwrap_or_default();
                self.write(
                    &pending::path(dest),
                    PendingResolution::no_baseline_bytes(old_sha256, shipped)?,
                );
            }
        }
        Ok(())
    }

    fn propose(&mut self, dest: &str, proposal: &str) {
        self.propose_bytes(dest, proposal.as_bytes());
    }

    fn propose_bytes(&mut self, dest: &str, proposal: &[u8]) {
        self.keep(
            dest,
            Shown::fixed(
                "your change conflicts with the new version; the .new file beside it holds the proposal",
            ),
        );
        self.write(&format!("{dest}.new"), proposal.to_vec());
    }

    /// The recorded files the new version (or current `[ui] parts`) no longer ships.
    fn orphans(
        &mut self,
        manifest: &ScaffoldManifest,
        ignore: &ScaffoldConfig,
        ui: &UiConfig,
    ) -> Result<(), ScaffoldError> {
        for dest in orphans(manifest, ignore, ui, &self.installed) {
            let preexisting = self.installed.is_preexisting(&dest);
            match orphan_step(self.root, &dest, &self.installed.files[&dest], preexisting)? {
                OrphanStep::UnsafePath => {
                    self.keep(
                        &dest,
                        Shown::fixed("recorded path outside the project; never touched"),
                    );
                    continue;
                }
                OrphanStep::Linked(note) => {
                    self.keep(&dest, note);
                    let baseline = Baseline::rel(&dest);
                    if guard_beneath_root(self.root, Path::new(&baseline)).is_ok() {
                        self.remove(&baseline);
                    }
                    self.installed.forget(&dest);
                    continue;
                }
                OrphanStep::Remove => {
                    self.remove(&dest);
                    self.because(&dest, "no longer shipped");
                }
                OrphanStep::KeepModified => {
                    self.keep(&dest, Shown::fixed(KEPT_MODIFIED_ORPHAN));
                }
                OrphanStep::KeepUnowned => {
                    if path_exists(&self.root.join(&dest))? {
                        self.keep(&dest, Shown::fixed(KEPT_UNOWNED_ORPHAN));
                    }
                }
                OrphanStep::KeepPreexisting => {
                    if path_exists(&self.root.join(&dest))? {
                        self.keep(&dest, Shown::fixed(KEPT_PREEXISTING_ORPHAN));
                    }
                }
                OrphanStep::KeepProposal => {
                    self.keep(&dest, kept_proposal_note(&dest));
                    self.remove(&pending::path(&dest));
                }
                OrphanStep::NotAFile => {
                    self.keep(&dest, Shown::fixed(KEPT_NOT_A_FILE_ORPHAN));
                }
            }
            self.remove(&Baseline::rel(&dest));
            self.installed.forget(&dest);
        }
        Ok(())
    }

    /// Compares the planned content with the disk and adds the portal.
    fn finish(
        mut self,
        from: Shown,
        to: Shown,
        portal: Option<(Report, Vec<portal::PortalChange>)>,
    ) -> Result<Plan, ScaffoldError> {
        let mut actions = BTreeMap::new();
        for (path, after) in std::mem::take(&mut self.content) {
            let full = guard_beneath_root(self.root, Path::new(&path))?;
            let before = match std::fs::read(&full) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(ScaffoldError::io(&full, error)),
            };
            if let Some(action) = difference(before.as_deref(), after.as_deref()) {
                actions.insert(path, action);
            }
        }
        if let Some((report, changes)) = portal {
            for file in report.files {
                let path = file.dest.into_string();
                if file.action == Action::Conflicted {
                    let reason = file.notes.into_iter().next().unwrap_or_default();
                    self.kept.insert(path, reason);
                } else {
                    self.seen.insert(path);
                }
            }
            for (path, before, after) in changes {
                if let Some(action) = difference(before.as_deref(), after.as_deref()) {
                    if action == PlanAction::Delete {
                        self.because(&path, "no longer shipped");
                    }
                    actions.insert(path, action);
                }
            }
        }
        // A kept file is one the update does not write.
        for path in self.kept.keys() {
            actions.insert(path.clone(), PlanAction::Kept);
        }
        let unchanged = self
            .seen
            .iter()
            .filter(|path| !actions.contains_key(*path))
            .count();
        let mut paths: Vec<_> = actions
            .into_iter()
            .map(|(path, action)| PlannedPath {
                reason: if action == PlanAction::Kept {
                    self.kept.remove(&path)
                } else {
                    self.reasons.remove(&path)
                },
                path,
                action,
            })
            .collect();
        paths.sort_by_key(PlannedPath::is_record);
        Ok(Plan {
            from,
            to,
            paths,
            unchanged,
            ignored: self.ignored.len(),
            warnings: Vec::new(),
        })
    }
}

fn difference(before: Option<&[u8]>, after: Option<&[u8]>) -> Option<PlanAction> {
    match (before, after) {
        (None, Some(_)) => Some(PlanAction::Add),
        (Some(_), None) => Some(PlanAction::Delete),
        (Some(before), Some(after)) if before != after => Some(PlanAction::Change),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_version_names_the_binary_to_use() {
        assert!(other_version("4.4.0", "4.4.0").is_none());
        let newer = other_version("4.5.0", "4.4.0").unwrap();
        assert!(newer.contains("no plan for 4.5.0: this binary is 4.4.0"));
        assert!(newer.contains("use the codeflow 4.5.0 binary"), "{newer}");
        let older = other_version("4.2.0", "4.4.0").unwrap();
        assert!(
            older.contains("use the codeflow binary of 4.4.0 or later"),
            "{older}"
        );
        let unreadable = other_version("opaque-31337", "4.4.0").unwrap();
        assert!(!unreadable.contains("opaque"), "{unreadable}");
    }

    #[test]
    fn both_forms_carry_the_same_paths_and_counts() {
        let path = |path: &str, action, reason| PlannedPath {
            path: path.to_string(),
            action,
            reason,
        };
        let plan = Plan {
            from: Shown::version("4.3.0"),
            to: Shown::version("4.4.0"),
            paths: vec![
                path("a \"b\".md", PlanAction::Kept, Some(Shown::fixed("why"))),
                path(INSTALLED_MANIFEST, PlanAction::Change, None),
            ],
            unchanged: 3,
            ignored: 1,
            warnings: Vec::new(),
        };
        let json: serde_json::Value = serde_json::from_str(&plan.json()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "schema_version": 1, "from": "4.3.0", "to": "4.4.0",
                "paths": [
                    {"path": "a \"b\".md", "action": "kept", "group": "project", "reason": "why"},
                    {"path": INSTALLED_MANIFEST, "action": "change", "group": "codeflow"}
                ],
                "counts": {"add": 0, "change": 1, "delete": 0, "kept": 1, "unchanged": 3, "ignored": 1}
            })
        );
        let lines = plan.lines();
        assert_eq!(lines[2], "  kept    a \"b\".md  (why)");
        assert_eq!(lines[4], "  change  .codeflow/manifest.json");
        assert_eq!(
            lines.last().unwrap(),
            &"0 add, 1 change, 0 delete, 1 kept, 3 unchanged, 1 ignored"
        );
    }

    #[test]
    fn planner_proposed_policy_bytes_omit_init_only_keys_when_absent_or_missing_git() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(
            base.join("scaffold-manifest.toml"),
            "schema_version = 1\n\n[[entry]]\nsrc = \"policy.json\"\ndest = \".codeflow/policy.json\"\nownership = \"user-owned\"\ntiers = [\"minimal\"]\n",
        )
        .unwrap();
        std::fs::write(
            base.join("policy.json"),
            "{\n  \"schema_version\": 1,\n  \"git\": {\n    \"commit_format\": \"block\",\n    \"pr_one_task\": \"block\"\n  }\n}\n",
        )
        .unwrap();
        let source = crate::scaffold::DirSource::new(dir.path());
        let manifest = ScaffoldManifest::load(&source).unwrap();

        for (case, seed_minimal) in [("absent-policy", false), ("missing-git-object", true)] {
            let root = dir.path().join(case);
            std::fs::create_dir_all(&root).unwrap();
            let state = ProjectState {
                schema_version: 1,
                tier: crate::scaffold::Tier::Minimal,
                scaffold_version: "4.3.1".to_string(),
                stack: "generic".to_string(),
                areas: vec![],
                policy_armed: true,
                git_hooks: "wired".to_string(),
                permission_preset: "default".to_string(),
                product_one_liner: "Fixture project".to_string(),
                release_rules: Some(1),
                file_size_rule: None,
            };
            state.store(&root).unwrap();
            if seed_minimal {
                let minimal = "{\n  \"schema_version\": 1\n}\n";
                std::fs::create_dir_all(root.join(".codeflow/.baseline/.codeflow")).unwrap();
                std::fs::write(root.join(POLICY), minimal).unwrap();
                std::fs::write(root.join(Baseline::rel(POLICY)), minimal).unwrap();
            }

            let mut planner = Planner {
                root: &root,
                installed: InstalledManifest::load_or_default(&root, "4.3.1").unwrap(),
                content: BTreeMap::new(),
                kept: BTreeMap::new(),
                reasons: BTreeMap::new(),
                seen: BTreeSet::new(),
                ignored: BTreeSet::new(),
            };
            let ctx = update_context(&root, &state, "4.4.0");
            for entry in &manifest.entries {
                planner.entry(&source, entry, &ctx).unwrap();
            }
            let proposed_bytes = planner
                .content
                .get(POLICY)
                .and_then(Option::as_ref)
                .unwrap_or_else(|| panic!("{case}: planner proposed no bytes for {POLICY}"));
            let proposed = std::str::from_utf8(proposed_bytes).unwrap();
            let parsed: serde_json::Value = serde_json::from_str(proposed).unwrap();
            assert_eq!(
                parsed["git"]["commit_format"], "block",
                "{case}: {proposed}"
            );
            assert!(
                parsed["git"].get("pr_one_task").is_none(),
                "{case}: planner proposed bytes included init-only git.pr_one_task: {proposed}"
            );
        }
    }
}
