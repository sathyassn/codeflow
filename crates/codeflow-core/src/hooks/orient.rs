//! The session-orient digest (charter §3.4) — deliberately tiny.
//!
//! Base digest guideline: 30 lines / 500 tokens, **pointers not content**. Generated
//! live, never stored. Missing artifacts are gracefully omitted. The same
//! digest backs `codeflow orient`, the `SessionStart` hook, and (later)
//! `mcp serve`. Off-switch: `orient.enabled = false` in
//! `.codeflow/project.toml` (D21).

use std::path::Path;

use crate::models::{EpicFilter, EpicStatus, TaskFilter, TaskStatus};
use crate::workgraph::{MarkdownStore, RecordStore};

use super::policy::Policy;
use super::repo::RepoInfo;

/// Base digest guideline from the charter; line and epic inventories are complete.
pub const MAX_LINES: usize = 30;

#[cfg(test)]
thread_local! {
    /// Test only: runs once between the tasks line and the line rows.
    pub(crate) static BEFORE_LINES: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Generate the orient digest for the `session-orient` agent hook.
///
/// Kept byte-for-byte unchanged for hook consumers; CLI `codeflow orient`
/// calls [`generate_for_terminal`].
///
/// Returns an empty block when orient is disabled in `project.toml`.
#[must_use]
pub fn generate(root: &Path) -> crate::git::TextBlock {
    let authority = super::landed_policy::load(root);
    let project_toml = authority.as_ref().ok().and_then(|a| a.project.clone());
    if !enabled(project_toml.as_ref()) {
        return crate::git::TextBlock::new();
    }

    // The tasks line and the line rows open each work record once. Each
    // still takes its own snapshot of the history facts, so an overlay that
    // appears in between is seen.
    let _records = crate::workgraph::work_start::records_once();
    // Orient is a read command (SPC-013 R-103): it never fetches, so line
    // rows show the remote-tracking refs as last fetched.
    let remote = line_remote(root);
    // One backlog read serves the tasks line and the open-epic counts.
    let backlog = match crate::workgraph::durable_work_tracking_enabled(root) {
        Ok(true) => crate::workgraph::readiness::backlog_to_show(root).map(Some),
        Ok(false) => Ok(None),
        Err(error) => Err(error.to_string()),
    };

    // Each `writeln!` is one line under the block rule (TSK-388).
    let mut out = crate::git::TextBlock::new();
    let name = project_name(root);
    let _ = writeln!(out, "# orient — {name}");

    // The description is checkout prose: a fixed label owns the line's
    // first bytes, so it cannot read as a line of CodeFlow's (TSK-388).
    if let Some(one_liner) = product_one_liner(root, project_toml.as_ref()) {
        let _ = writeln!(out, "product: {one_liner}");
    }

    if let Some(line) = branch_line(root) {
        let _ = writeln!(out, "{line}");
    }

    if let Some(line) = work_line(root) {
        let _ = writeln!(out, "{line}");
    }

    if let Some(line) = backlog
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .and_then(crate::workgraph::readiness::Backlog::skipped_line)
    {
        let _ = writeln!(out, "{line}");
    }
    if let Some(line) = tasks_line(&backlog) {
        let _ = writeln!(out, "{line}");
    }

    if let Some(line) = capabilities_line(root) {
        let _ = writeln!(out, "{line}");
    }

    let adrs = recent_adrs(root, 3);
    if !adrs.is_empty() {
        let _ = writeln!(out, "recent decisions:");
        for adr in adrs {
            let _ = writeln!(out, "  - {adr}");
        }
    }

    let _ = writeln!(out, "{}", gates_line(root));

    // Each line above starts with its own label (`branch:`, `work:`,
    // `tasks:`, `capabilities:`, `gates:`); the policy line does too, and
    // its error keeps that label (TSK-388).
    match super::landed_policy::diagnostic(root) {
        Ok(line) => {
            let _ = writeln!(out, "{line}");
        }
        Err(error) => {
            let _ = writeln!(out, "policy source: {error}");
        }
    }
    let binary = std::process::Command::new("codeflow")
        .args(["git-hook", "capabilities"])
        .output();
    if !binary
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "hooks 3")
    {
        let _ = writeln!(
            out,
            "hook binary missing or older; {}; then codeflow update",
            super::landed_policy::INSTALL
        );
    }
    let pointers = pointer_paths(root);
    if !pointers.is_empty() {
        let _ = writeln!(out, "read: {}", pointers.join(" · "));
    }

    #[cfg(test)]
    if let Some(step) = BEFORE_LINES.with(std::cell::RefCell::take) {
        step();
    }
    append_line_drift(
        root,
        remote,
        authority
            .as_ref()
            .ok()
            .map(|a| a.policy.git.line_sync_interval),
        &mut out,
    );
    append_open_epics(root, &backlog, &mut out);
    out
}

/// Generate the orient digest for human terminal output (`codeflow orient`),
/// using cf-ui terminal signs, state words, and colours for `style`
/// (TSK-1844).
///
/// Returns an empty block when orient is disabled in `project.toml`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn generate_for_terminal(
    root: &Path,
    style: crate::terminal::Style,
) -> crate::terminal::StyledBlock {
    let authority = super::landed_policy::load(root);
    let project_toml = authority.as_ref().ok().and_then(|a| a.project.clone());
    if !enabled(project_toml.as_ref()) {
        return crate::terminal::StyledBlock::new();
    }

    let _records = crate::workgraph::work_start::records_once();
    let remote = line_remote(root);
    let backlog = match crate::workgraph::durable_work_tracking_enabled(root) {
        Ok(true) => crate::workgraph::readiness::backlog_to_show(root).map(Some),
        Ok(false) => Ok(None),
        Err(error) => Err(error.to_string()),
    };

    let mut out = crate::terminal::StyledBlock::new();
    let name = project_name(root);
    let _ = writeln!(out, "# orient - {name}");

    if let Some(one_liner) = product_one_liner(root, project_toml.as_ref()) {
        let _ = writeln!(out, "product: {one_liner}");
    }

    if let Some(line) = branch_line(root) {
        let _ = writeln!(out, "{line}");
    }

    if let Some(line) = work_line(root) {
        let _ = writeln!(out, "{line}");
    }

    if let Some(line) = backlog
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .and_then(crate::workgraph::readiness::Backlog::skipped_line)
    {
        let _ = writeln!(out, "{line}");
    }
    if let Some(line) = tasks_line_styled(&backlog, style) {
        out.push_line(&line);
    }

    if let Some(line) = capabilities_line_styled(root, style) {
        out.push_line(&line);
    }

    let adrs = recent_adrs(root, 3);
    if !adrs.is_empty() {
        let _ = writeln!(out, "recent decisions:");
        for adr in adrs {
            let _ = writeln!(out, "  - {adr}");
        }
    }

    out.push_line(&gates_line_styled(root, style));

    match super::landed_policy::diagnostic(root) {
        Ok(line) => {
            let _ = writeln!(out, "{line}");
        }
        Err(error) => {
            let _ = writeln!(out, "policy source: {error}");
        }
    }
    let binary = std::process::Command::new("codeflow")
        .args(["git-hook", "capabilities"])
        .output();
    if !binary
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "hooks 3")
    {
        let _ = writeln!(
            out,
            "hook binary missing or older; {}; then codeflow update",
            super::landed_policy::INSTALL
        );
    }
    let pointers = pointer_paths(root);
    if !pointers.is_empty() {
        let _ = writeln!(out, "read: {}", pointers.join(" · "));
    }

    #[cfg(test)]
    if let Some(step) = BEFORE_LINES.with(std::cell::RefCell::take) {
        step();
    }
    let mut tail = crate::git::TextBlock::new();
    append_line_drift(
        root,
        remote,
        authority
            .as_ref()
            .ok()
            .map(|a| a.policy.git.line_sync_interval),
        &mut tail,
    );
    append_open_epics(root, &backlog, &mut tail);
    out.push_block(&tail);
    out
}

/// The remote whose tracking `integration/*` refs the line rows read, as last
/// fetched; `None` reads local lines. Never contacts the remote.
fn line_remote(root: &Path) -> Result<Option<String>, String> {
    let Some(repo) = super::repo::open(root)? else {
        return Ok(None);
    };
    let remotes = repo.remotes().map_err(|e| e.to_string())?;
    let names = super::ref_authority::utf8_remote_names(&remotes)?;
    let remote = if names.iter().any(|n| n == "origin") {
        "origin"
    } else {
        match names.as_slice() {
            [] => return Ok(None),
            [name] => name.as_str(),
            _ => return Err("multiple remotes without origin; showing local lines".into()),
        }
    };
    let tracked = repo
        .references_glob(&format!("refs/remotes/{remote}/integration/*"))
        .map_err(|e| e.to_string())?
        .next()
        .is_some();
    Ok(tracked.then(|| remote.into()))
}

fn append_line_drift(
    root: &Path,
    remote: Result<Option<String>, String>,
    interval: Option<u32>,
    out: &mut crate::git::TextBlock,
) {
    use crate::workgraph::line_drift::{self, date_seconds, date_string};
    let remote = match remote {
        Ok(remote) => remote,
        Err(error) => {
            let _ = writeln!(out, "integration lines: {error}");
            None
        }
    };
    let rows = match line_drift::read(root, remote.as_deref()) {
        Ok(rows) => rows,
        Err(error) => {
            let _ = writeln!(out, "integration lines unavailable: {error}");
            return;
        }
    };
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(i64::MAX);
    for row in rows {
        let state = if row.oldest_divergent_commit.is_none() {
            "fresh, no own commits".into()
        } else if let Some(sync) = row.last_sync {
            format!("last sync {}", date_string(sync))
        } else {
            let creation = row.created.map_or_else(|| "unknown".into(), date_string);
            format!(
                "creation {creation}; oldest divergent commit {}",
                date_string(row.oldest_divergent_commit.unwrap_or_default())
            )
        };
        let age = row
            .oldest_unlanded_task
            .as_deref()
            .and_then(date_seconds)
            .map_or_else(
                || "none".into(),
                |date| format!("{}d", now.saturating_sub(date).max(0) / 86_400),
            );
        let flag = if row.sync_due(now, interval.unwrap_or(0)) {
            format!(
                "; sync overdue: codeflow line sync {} (pending TSK-421)",
                crate::git::display_text(&row.line)
            )
        } else {
            String::new()
        };
        let source = if row.local {
            "local"
        } else {
            "remote, as last fetched"
        };
        let _ = writeln!(
            out,
            "line: {} ({source}) · {} behind {} · {state} · oldest unlanded task {age}{flag}",
            crate::git::display_text(&row.line),
            row.behind,
            crate::git::display_text(&row.target)
        );
        if !row.undated_tasks.is_empty() {
            let _ = writeln!(
                out,
                "line records: {} skipped, missing or invalid created date: {}",
                crate::git::display_text(&row.line),
                crate::git::display_text(&row.undated_tasks.join(", "))
            );
        }
    }
}

fn append_open_epics(
    root: &Path,
    backlog: &Result<Option<crate::workgraph::readiness::Backlog>, String>,
    out: &mut crate::git::TextBlock,
) {
    let pm = root.join("project-management");
    let result = (|| {
        if crate::absence::proven_absent(&pm).map_err(|e| e.to_string())? {
            return Ok(());
        }
        // Opening the store creates its folders; a read never does (as in
        // `work_line`).
        if pm.is_dir()
            && !crate::workgraph::layout::records_folder_is_linked(&pm)
            && !pm.join("epics").is_dir()
            && !pm.join("tasks").is_dir()
        {
            return Ok(());
        }
        let store = MarkdownStore::new(&pm).map_err(|e| e.to_string())?;
        let epics = store
            .list_epics(EpicFilter::default())
            .map_err(|e| e.to_string())?;
        let tasks = store
            .list_tasks(TaskFilter::default())
            .map_err(|e| e.to_string())?;
        let backlog = backlog.as_ref().map_err(Clone::clone)?.as_ref();
        for epic in epics.into_iter().filter(|e| {
            !matches!(
                e.status,
                EpicStatus::Complete | EpicStatus::Cancelled | EpicStatus::Archived
            )
        }) {
            let started = backlog.as_ref().map_or_else(
                || {
                    tasks
                        .iter()
                        .filter(|t| {
                            t.epic_id.as_deref() == Some(&epic.format_id)
                                && t.status == TaskStatus::InProgress
                        })
                        .count()
                },
                |b| {
                    b.entries
                        .iter()
                        .filter(|e| {
                            e.epic_id.as_deref() == Some(&epic.format_id) && !e.branches.is_empty()
                        })
                        .count()
                },
            );
            let _ = writeln!(
                out,
                "open epic: {} · {} · {started} started tasks",
                epic.format_id,
                crate::git::display_message(&epic.title)
            );
        }
        Ok::<_, String>(())
    })();
    if let Err(error) = result {
        let _ = writeln!(out, "open epics unavailable: {error}");
    }
}

fn enabled(project_toml: Option<&toml::Value>) -> bool {
    project_toml
        .and_then(|v| v.get("orient"))
        .and_then(|o| o.get("enabled"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(true)
}

fn project_name(root: &Path) -> String {
    root.file_name().map_or_else(
        || "project".to_string(),
        |n| crate::git::GitName::from_os_str(n).display().to_string(),
    )
}

/// One line of purpose: `project.toml product_one_liner`, then product.md
/// frontmatter, then the first prose line under `## Purpose`, then the
/// first heading.
fn product_one_liner(root: &Path, project_toml: Option<&toml::Value>) -> Option<String> {
    if let Some(s) = project_toml
        .and_then(|v| v.get("product_one_liner"))
        .and_then(toml::Value::as_str)
    {
        if !s.trim().is_empty() {
            return Some(truncate(s.trim(), 120));
        }
    }

    let text = std::fs::read_to_string(root.join("docs").join("product.md")).ok()?;

    if let Some(rest) = text.strip_prefix("---\n") {
        if let Some((frontmatter, _)) = rest.split_once("\n---") {
            for line in frontmatter.lines() {
                for key in ["one_liner:", "description:", "summary:"] {
                    if let Some(v) = line.strip_prefix(key) {
                        let v = v.trim().trim_matches('"');
                        if !v.is_empty() {
                            return Some(truncate(v, 120));
                        }
                    }
                }
            }
        }
    }

    if let Some(idx) = text.find("## Purpose") {
        for line in text[idx..].lines().skip(1) {
            let line = line.trim();
            if line.is_empty()
                || line.starts_with("<!--")
                || line.starts_with('#')
                || line.contains("-->")
                || line.starts_with("{{")
            {
                if line.starts_with('#') {
                    break; // next section, no prose found
                }
                continue;
            }
            return Some(truncate(line, 120));
        }
    }

    let first = text.lines().find(|l| !l.trim().is_empty())?;
    Some(truncate(first.trim_start_matches('#').trim(), 120))
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}…")
    }
}

fn branch_line(root: &Path) -> Option<String> {
    let info = match RepoInfo::discover(root) {
        Ok(info) => info?,
        Err(error) => return Some(format!("branch cannot be read: {error}")),
    };
    let policy = match Policy::load(root) {
        Ok(policy) => policy,
        Err(error) => return Some(format!("branch policy cannot be read: {error}")),
    };
    let branch = match &info.branch_name {
        None => "(detached)".to_string(),
        Some(name) => name.display().to_string(),
    };
    let kind = if info.is_worktree {
        "worktree"
    } else {
        "root checkout"
    };
    let protected = if policy.git.branch_is_protected(&info.branch) {
        ", protected — develop in a worktree on a feature branch"
    } else {
        ""
    };
    Some(format!("branch: {branch} ({kind}{protected})"))
}

fn work_line(root: &Path) -> Option<String> {
    let pm = root.join("project-management");
    if !crate::workgraph::layout::records_folder_is_linked(&pm)
        && !pm.join("epics").is_dir()
        && !pm.join("tasks").is_dir()
    {
        return None;
    }
    // A store refused for a linked folder says so instead of dropping the
    // work line (issue 94).
    let store = match MarkdownStore::new(&pm) {
        Ok(store) => store,
        Err(error) => return Some(format!("work: records unreadable: {error}")),
    };
    let epics = store.list_epics(EpicFilter::default()).ok()?;
    let tasks = store.list_tasks(TaskFilter::default()).ok()?;
    let active_epics = epics
        .iter()
        .filter(|e| e.status == EpicStatus::InProgress)
        .count();
    let open_tasks = tasks
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                TaskStatus::Todo | TaskStatus::InProgress | TaskStatus::Blocked
            )
        })
        .count();
    Some(format!(
        "work: {} epics ({active_epics} in progress) · {} tasks ({open_tasks} open)",
        epics.len(),
        tasks.len(),
    ))
}

/// Derived task states for the `session-orient` hook (kept byte-for-byte
/// unchanged for agent hook consumers).
fn tasks_line(
    backlog: &Result<Option<crate::workgraph::readiness::Backlog>, String>,
) -> Option<String> {
    use crate::workgraph::readiness::State;
    let backlog = backlog.as_ref().ok()?.as_ref()?;
    if backlog.entries.is_empty() {
        return None;
    }
    let counts = [
        (State::Ready, "Ready"),
        (State::Active, "In progress"),
        (State::Landed, "Merged, not closed"),
        (State::Waiting, "Waiting"),
        (State::Blocked, "Blocked"),
        (State::Invalid, "Record error"),
    ]
    .into_iter()
    .filter(|(state, _)| *state != State::Landed || backlog.in_state(*state).next().is_some())
    .map(|(state, label)| format!("{label} {}", backlog.in_state(state).count()))
    .collect::<Vec<_>>()
    .join(" · ");
    let next = backlog
        .in_state(State::Ready)
        .next()
        // A record title: a line break in it is indented (TSK-388).
        .map(|entry| {
            format!(
                "; next: {} {}",
                entry.task_id,
                crate::git::display_message(&truncate(&entry.title, 60))
            )
        })
        .unwrap_or_default();
    Some(format!("tasks: {counts}{next} (`codeflow work next`)"))
}

/// Derived task states with cf-ui signs, state words, and colours for
/// `codeflow orient`.
fn tasks_line_styled(
    backlog: &Result<Option<crate::workgraph::readiness::Backlog>, String>,
    style: crate::terminal::Style,
) -> Option<crate::terminal::Line> {
    let backlog = backlog.as_ref().ok()?.as_ref()?;
    if backlog.entries.is_empty() {
        return None;
    }
    let mut line = crate::terminal::Line::new();
    line.text("tasks: ");
    line.append(&backlog.counts_line_styled(style));
    if let Some(entry) = backlog
        .in_state(crate::workgraph::readiness::State::Ready)
        .next()
    {
        line.text(&format!(
            "; next: {} {}",
            entry.task_id,
            crate::git::display_message(&truncate(&entry.title, 60))
        ));
    }
    line.text(" (`codeflow work next`)");
    Some(line)
}

/// Count capability statuses with cf-ui signs, state words, and colours for
/// `codeflow orient`. Uses `, ` rather than `·` so `inactive` (`·`) never
/// collides with a separator.
fn capabilities_line_styled(
    root: &Path,
    style: crate::terminal::Style,
) -> Option<crate::terminal::Line> {
    const STATUSES: [&str; 4] = ["shipped", "building", "planned", "deprecated"];
    let text = std::fs::read_to_string(root.join("docs").join("capabilities.md")).ok()?;
    let (entries, _issues) = crate::capability::parse_capabilities(&text);
    let mut counts = [0usize; 4];
    for entry in &entries {
        if let Some(idx) = STATUSES.iter().position(|s| *s == entry.status) {
            counts[idx] += 1;
        }
    }
    if counts.iter().all(|c| *c == 0) {
        return None;
    }
    let mut line = crate::terminal::Line::new();
    line.text("capabilities: ");
    let mut first = true;
    for (status, count) in STATUSES.iter().zip(counts.iter()) {
        if *count == 0 {
            continue;
        }
        if !first {
            line.text(", ");
        }
        first = false;
        line.text(&format!("{count} "));
        line.token(&crate::terminal::capability_token_for_count(
            status, *count, style,
        ));
    }
    Some(line)
}

/// Count capability statuses from `docs/capabilities.md` yaml entries.
///
/// Delegates to the canonical registry parser
/// (`crate::capability::parse_capabilities`) rather than an ad-hoc text scan,
/// so HTML-commented example entries (the scaffold's `<!-- ... CAP-001 ...
/// -->`) are masked out here exactly as they are in `status`/`validate`
/// — a fresh repo must not count its own doc-comment example as a real
/// capability.
fn capabilities_line(root: &Path) -> Option<String> {
    const STATUSES: [&str; 4] = ["shipped", "building", "planned", "deprecated"];
    let text = std::fs::read_to_string(root.join("docs").join("capabilities.md")).ok()?;
    let (entries, _issues) = crate::capability::parse_capabilities(&text);
    let mut counts = [0usize; 4];
    for entry in &entries {
        if let Some(idx) = STATUSES.iter().position(|s| *s == entry.status) {
            counts[idx] += 1;
        }
    }
    if counts.iter().all(|c| *c == 0) {
        return None;
    }
    let parts: Vec<String> = STATUSES
        .iter()
        .zip(counts.iter())
        .filter(|(_, c)| **c > 0)
        .map(|(s, c)| format!("{c} {s}"))
        .collect();
    Some(format!("capabilities: {}", parts.join(" · ")))
}

/// Titles of the most recent `n` ADRs in `docs/decisions/`.
fn recent_adrs(root: &Path, n: usize) -> Vec<String> {
    let dir = root.join("docs").join("decisions");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(std::result::Result::ok)
        // A title is read by joining the name back, so a name that is not
        // valid UTF-8 is left out (OS text rule, issue 79).
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| {
            std::path::Path::new(n)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                && !n.to_lowercase().contains("template")
                && !n.eq_ignore_ascii_case("readme.md")
        })
        .collect();
    // ADR-10000 is newer than ADR-9999, so the order reads the number.
    names.sort_by(|a, b| crate::ids::compare_ids(a, b));
    names
        .iter()
        .rev()
        .take(n)
        .map(|name| {
            let title = std::fs::read_to_string(dir.join(name))
                .ok()
                .and_then(|text| {
                    text.lines()
                        .find(|l| l.starts_with("# "))
                        .map(|l| l.trim_start_matches("# ").to_string())
                });
            title.unwrap_or_else(|| name.trim_end_matches(".md").to_string())
        })
        .collect()
}

/// One-line enforcement status for `codeflow orient`, using cf-ui terminal
/// signs beside honest hook installation words (`installed` / `missing`).
fn gates_line_styled(root: &Path, style: crate::terminal::Style) -> crate::terminal::Line {
    use crate::terminal::Sign;
    let mut line = crate::terminal::Line::new();
    let hooks_dir = match git_hooks_dir(root) {
        Ok(path) => path,
        Err(error) => {
            line.text(&format!("gates: cannot read active hooks: {error}"));
            return line;
        }
    };
    let hook_wired = |name: &str| hooks_dir.as_ref().is_some_and(|d| d.join(name).exists());
    let settings =
        std::fs::read_to_string(root.join(".claude").join("settings.json")).unwrap_or_default();
    let codex = root.join(".codex");

    let on_tok = Sign::Approved.with_word("installed", style);
    let off_tok = Sign::Failed.with_word("missing", style);
    let push_group = |line: &mut crate::terminal::Line, title: &str, items: &[(&str, bool)]| {
        line.text(title);
        line.text("[");
        for (idx, (name, on)) in items.iter().enumerate() {
            if idx > 0 {
                line.text(", ");
            }
            line.text(name);
            line.text(" ");
            line.token(if *on { &on_tok } else { &off_tok });
        }
        line.text("]");
    };

    line.text("gates: ");
    push_group(
        &mut line,
        "git-hooks",
        &[
            ("pre-commit", hook_wired("pre-commit")),
            ("commit-msg", hook_wired("commit-msg")),
            ("pre-push", hook_wired("pre-push")),
        ],
    );
    line.text(" ");
    push_group(
        &mut line,
        "claude",
        &[
            ("git-guard", settings.contains("git-guard")),
            ("orient", settings.contains("session-orient")),
            ("summary", settings.contains("session-summary")),
        ],
    );
    line.text(" ");
    push_group(
        &mut line,
        "codex",
        &[
            ("hooks.json", codex.join("hooks.json").exists()),
            ("config.toml", codex.join("config.toml").exists()),
        ],
    );
    line
}

/// One-line enforcement status: which hooks are wired (charter §3.4).
///
/// The codex segment is presence-only — hook trust lives in codex's own
/// state and cannot be read from here, so ✓ means "shipped", not "live"
/// (interactive codex fires these only after a one-time `/hooks` trust).
fn gates_line(root: &Path) -> String {
    let mark = |on: bool| if on { "✓" } else { "✗" };

    let hooks_dir = match git_hooks_dir(root) {
        Ok(path) => path,
        Err(error) => return format!("gates: cannot read active hooks: {error}"),
    };
    let hook_wired = |name: &str| hooks_dir.as_ref().is_some_and(|d| d.join(name).exists());

    let settings =
        std::fs::read_to_string(root.join(".claude").join("settings.json")).unwrap_or_default();
    let codex = root.join(".codex");

    format!(
        "gates: git-hooks[pre-commit{} commit-msg{} pre-push{}] claude[git-guard{} orient{} summary{}] codex[hooks.json{} config.toml{}]",
        mark(hook_wired("pre-commit")),
        mark(hook_wired("commit-msg")),
        mark(hook_wired("pre-push")),
        mark(settings.contains("git-guard")),
        mark(settings.contains("session-orient")),
        mark(settings.contains("session-summary")),
        mark(codex.join("hooks.json").exists()),
        mark(codex.join("config.toml").exists()),
    )
}

/// Resolve the active hooks directory (`core.hooksPath` or `<git>/hooks`).
/// Shared with `doctor`'s hooks check so both surfaces resolve wiring the
/// same way.
pub(crate) fn git_hooks_dir(root: &Path) -> Result<Option<std::path::PathBuf>, String> {
    let Some(repo) = super::repo::open(root)? else {
        return Ok(None);
    };
    let config = repo
        .config()
        .and_then(|mut config| config.snapshot())
        .map_err(|error| format!("cannot read hook configuration: {error}"))?;
    match config.get_bytes("core.hookspath") {
        Ok(bytes) => {
            let path = crate::git::GitName::from_bytes(bytes)
                .os_path()
                .map_err(|error| error.to_string())?;
            Ok(Some(if path.is_absolute() {
                path
            } else {
                root.join(path)
            }))
        }
        Err(error) if error.code() == git2::ErrorCode::NotFound => {
            Ok(Some(repo.commondir().join("hooks")))
        }
        Err(error) => Err(format!("cannot read core.hooksPath: {error}")),
    }
}

fn pointer_paths(root: &Path) -> Vec<String> {
    [
        "docs/product.md",
        "docs/architecture.md",
        "docs/capabilities.md",
        "docs/decisions/",
        "AGENTS.md",
    ]
    .iter()
    .filter(|p| root.join(p.trim_end_matches('/')).exists())
    .map(ToString::to_string)
    .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// Round fifteen on issue 79: a hooks path that is not valid UTF-8 is the
    /// folder git runs, not the default hooks folder.
    #[cfg(unix)]
    #[test]
    fn a_hooks_path_that_is_not_utf8_is_the_active_folder() {
        use std::io::Write as _;
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        let mut config = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(".git").join("config"))
            .unwrap();
        config
            .write_all(b"[core]\n\thooksPath = hooks-\xff\n")
            .unwrap();
        let active = git_hooks_dir(dir.path()).unwrap().unwrap();
        assert_eq!(
            active.as_os_str().as_bytes(),
            [dir.path().as_os_str().as_bytes(), b"/hooks-\xff"].concat()
        );
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = crate::git::command()
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .expect("git runs");
        assert!(out.status.success());
    }

    fn full_fixture(root: &Path) {
        git(root, &["init", "-b", "feat/x"]);
        std::fs::create_dir_all(root.join("docs/decisions")).unwrap();
        std::fs::create_dir_all(root.join(".codeflow")).unwrap();
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::write(
            root.join("docs/product.md"),
            "# demo — product\n\n## Purpose\n\nA tiny demo project for orient tests.\n",
        )
        .unwrap();
        std::fs::write(root.join("docs/architecture.md"), "# arch\n").unwrap();
        std::fs::write(
            root.join("docs/capabilities.md"),
            "# caps\n\n```yaml\nid: CAP-001\nstatus: shipped\n```\n\n```yaml\nid: CAP-002\nstatus: building\n```\n\n```yaml\nid: CAP-003\nstatus: shipped\n```\n",
        )
        .unwrap();
        for (n, title) in [
            (1, "use markdown"),
            (2, "bundle sqlite"),
            (3, "embed assets"),
            (4, "ship one binary"),
        ] {
            std::fs::write(
                root.join(format!("docs/decisions/ADR-{n:04}.md")),
                format!("# ADR-{n:04} — {title}\n\nbody\n"),
            )
            .unwrap();
        }
        std::fs::write(
            root.join(".claude/settings.json"),
            r#"{"hooks":{"PreToolUse":[{"hooks":[{"command":"codeflow hook git-guard"}]}],"SessionStart":[{"hooks":[{"command":"codeflow hook session-orient"}]}],"SessionEnd":[{"hooks":[{"command":"codeflow hook session-summary"}]}]}}"#,
        )
        .unwrap();
        std::fs::write(root.join("AGENTS.md"), "# contract\n").unwrap();
        std::fs::create_dir_all(root.join(".codex")).unwrap();
        std::fs::write(root.join(".codex/hooks.json"), "{\"hooks\":{}}\n").unwrap();
        std::fs::write(
            root.join(".codex/config.toml"),
            "approval_policy = \"on-request\"\n",
        )
        .unwrap();
    }

    #[test]
    fn recent_adrs_are_the_highest_numbers_past_four_digits() {
        let dir = tempfile::tempdir().unwrap();
        let decisions = dir.path().join("docs/decisions");
        std::fs::create_dir_all(&decisions).unwrap();
        for id in ["ADR-0002", "ADR-9999", "ADR-10000", "ADR-10001"] {
            std::fs::write(
                decisions.join(format!("{id}-x.md")),
                format!("# {id} title\n"),
            )
            .unwrap();
        }
        assert_eq!(
            recent_adrs(dir.path(), 2),
            ["ADR-10001 title".to_string(), "ADR-10000 title".to_string()]
        );
    }

    #[test]
    fn test_digest_full_fixture_within_budget() {
        let dir = tempfile::tempdir().unwrap();
        full_fixture(dir.path());
        let digest = generate(dir.path());

        assert!(digest.lines().count() <= MAX_LINES, "{digest:?}");
        // <500 token budget: chars/4 is a generous proxy.
        assert!(
            digest.len() < 2000,
            "digest too large: {} bytes",
            digest.len()
        );

        assert!(digest.contains("# orient —"));
        assert!(digest.contains("A tiny demo project"));
        assert!(digest.contains("branch: feat/x"));
        assert!(digest.contains("capabilities: 2 shipped · 1 building"));
        // Last 3 ADRs only, newest first.
        assert!(digest.contains("ADR-0004 — ship one binary"));
        assert!(digest.contains("ADR-0002 — bundle sqlite"));
        assert!(!digest.contains("ADR-0001"));
        assert!(digest.contains("claude[git-guard✓ orient✓ summary✓]"));
        assert!(digest.contains("codex[hooks.json✓ config.toml✓]"));
        assert!(digest.contains("read: docs/product.md"));
        assert!(digest.contains("AGENTS.md"));
    }

    #[test]
    fn test_digest_empty_dir_graceful() {
        let dir = tempfile::tempdir().unwrap();
        let digest = generate(dir.path());
        assert!(digest.starts_with("# orient —"));
        assert!(!digest.contains("capabilities:"));
        assert!(!digest.contains("recent decisions:"));
        assert!(digest.lines().count() <= MAX_LINES);
    }

    #[test]
    fn test_digest_disabled_by_project_toml() {
        let dir = tempfile::tempdir().unwrap();
        let cf = dir.path().join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        std::fs::write(cf.join("project.toml"), "[orient]\nenabled = false\n").unwrap();
        assert_eq!(generate(dir.path()), "");
    }

    #[test]
    fn test_one_liner_from_project_toml_wins() {
        let dir = tempfile::tempdir().unwrap();
        let cf = dir.path().join(".codeflow");
        std::fs::create_dir_all(&cf).unwrap();
        std::fs::write(
            cf.join("project.toml"),
            "product_one_liner = \"the discipline layer\"\n",
        )
        .unwrap();
        let digest = generate(dir.path());
        assert!(digest.contains("the discipline layer"));
    }

    /// Issue 94: a linked `project-management` gets no folders created
    /// where it points, and the digest says why the work line is missing.
    #[cfg(unix)]
    #[test]
    fn a_linked_project_management_is_named_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("epics")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("project-management")).unwrap();
        let line = work_line(dir.path()).unwrap();
        assert!(
            line.starts_with("work: records unreadable:")
                && line.contains("project-management is a symbolic link"),
            "{line}"
        );
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1);

        // An empty or dangling target is named too, never silently skipped.
        std::fs::remove_dir(outside.path().join("epics")).unwrap();
        let empty = work_line(dir.path()).unwrap();
        assert!(
            empty.contains("project-management is a symbolic link"),
            "{empty}"
        );
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        let dangling = dir.path().join("dangling");
        std::fs::remove_file(dir.path().join("project-management")).unwrap();
        std::os::unix::fs::symlink(&dangling, dir.path().join("project-management")).unwrap();
        let line = work_line(dir.path()).unwrap();
        assert!(
            line.contains("project-management is a symbolic link"),
            "{line}"
        );
        assert!(!dangling.exists());
    }

    /// The Windows form of issue 94: an empty or dangling junction at
    /// `project-management` is named in the digest and nothing is created
    /// where it points.
    #[cfg(windows)]
    #[test]
    fn a_junction_at_project_management_is_named_not_written() {
        for dangling in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let target = outside.path().join("pm");
            std::fs::create_dir(&target).unwrap();
            let pm = dir.path().join("project-management");
            std::fs::create_dir(&pm).unwrap();
            let redirect =
                crate::bounded_file::confined::windows::tests::junction(&pm, &target).unwrap();
            if dangling {
                std::fs::remove_dir(&target).unwrap();
            }
            let line = work_line(dir.path()).unwrap();
            assert!(
                line.starts_with("work: records unreadable:")
                    && line.contains("project-management is a symbolic link"),
                "dangling {dangling}: {line}"
            );
            if dangling {
                assert!(!target.exists());
            } else {
                assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
            }
            drop(redirect);
        }
    }

    #[test]
    fn test_work_counts_from_markdown_store() {
        use crate::models::{Epic, Task};

        let dir = tempfile::tempdir().unwrap();
        let store = MarkdownStore::new(dir.path().join("project-management")).unwrap();
        let now = "2026-06-12T00:00:00Z".to_string();
        let epic = Epic {
            id: "EPC-001".into(),
            format_id: "EPC-001".into(),
            title: "Hook plane".into(),
            summary: None,
            status: EpicStatus::InProgress,
            work_type: "feat".into(),
            pr_number: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        store.create_epic(&epic).unwrap();
        for (i, status) in [TaskStatus::Todo, TaskStatus::Complete].iter().enumerate() {
            store
                .create_task(&Task {
                    id: format!("TSK-001-00{i}"),
                    format_id: format!("TSK-001-00{i}"),
                    epic_id: Some("EPC-001".into()),
                    standalone_reason: None,
                    specs: Vec::new(),
                    title: format!("t{i}"),
                    description: None,
                    status: *status,
                    work_type: "feat".into(),
                    estimate: None,
                    acceptance: Vec::new(),
                    tests: Vec::new(),
                    depends_on: Vec::new(),
                    integration_target: None,
                    branch: None,
                    pr_number: None,
                    created_at: now.clone(),
                    updated_at: now.clone(),
                    started_at: None,
                    completed_at: None,
                })
                .unwrap();
        }

        let digest = generate(dir.path());
        assert!(
            digest.contains("work: 1 epics (1 in progress) · 2 tasks (1 open)"),
            "{digest:?}"
        );
    }

    #[test]
    fn test_capabilities_line_ignores_unknown_status() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(
            dir.path().join("docs/capabilities.md"),
            "# caps\n\n\
             ```yaml\nid: CAP-001\nstatus: shipped\n```\n\n\
             ```yaml\nid: CAP-002\nstatus: bogus\n```\n\n\
             ```yaml\nid: CAP-003\nstatus: planned\n```\n",
        )
        .unwrap();
        let line = capabilities_line(dir.path()).unwrap();
        assert_eq!(line, "capabilities: 1 shipped · 1 planned");
    }

    /// A capability entry that lives inside an HTML comment (the scaffold
    /// template's worked example) must not be counted — a fresh repo's
    /// orient digest should show zero capabilities, not the doc-comment
    /// example, matching `capability::parse_capabilities`'s masking.
    #[test]
    fn test_capabilities_line_ignores_html_commented_entry() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(
            dir.path().join("docs/capabilities.md"),
            "# caps\n\n\
             <!-- worked example:\n\
             ## CAP-001 — example\n\n\
             ```yaml\nid: CAP-001\nname: example\nstatus: shipped\n```\n\
             -->\n",
        )
        .unwrap();
        assert_eq!(
            capabilities_line(dir.path()),
            None,
            "an HTML-commented example entry must not be counted"
        );
    }

    #[test]
    fn test_gates_line_reports_missing_hooks() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        let line = gates_line(dir.path());
        assert!(line.contains("pre-commit✗"));
        assert!(line.contains("git-guard✗"));
        assert!(line.contains("codex[hooks.json✗ config.toml✗]"), "{line}");
    }

    /// Presence-only, per segment: hooks.json without config.toml (or vice
    /// versa) reports exactly what is on disk — never a summary judgment,
    /// since hook trust is codex-internal and unreadable from here.
    #[test]
    fn test_gates_line_reports_codex_files_individually() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        std::fs::create_dir_all(dir.path().join(".codex")).unwrap();
        std::fs::write(dir.path().join(".codex/hooks.json"), "{}").unwrap();
        let line = gates_line(dir.path());
        assert!(line.contains("codex[hooks.json✓ config.toml✗]"), "{line}");
    }

    #[test]
    fn test_gates_line_detects_wired_hooks() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-b", "main"]);
        let hooks = dir.path().join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\n").unwrap();
        let line = gates_line(dir.path());
        assert!(line.contains("pre-commit✓"), "{line}");
        assert!(line.contains("commit-msg✗"));
    }
}
