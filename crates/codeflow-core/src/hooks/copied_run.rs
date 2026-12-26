//! One permitted way for a line that copies files and then runs something
//! from the copy (TSK-1621).
//!
//! Several rules refuse such a line, each because it cannot read the copy
//! before the copy exists, and their remedies named different ways: run the
//! commands separately, or leave the line to the operator. This names one
//! way in all of them. Only the words of a refusal change: no finding is
//! added, dropped or moved to another level.

use super::Violation;
use std::path::{Component, Path, PathBuf};

/// A program the line writes before it runs it.
pub(crate) const WRITTEN_EARLIER: &str =
    "a file written earlier on this line is executed without a verified code reading";

/// Git state an earlier command on the line may replace.
pub(crate) const RUNNER_STALE: &str = "an earlier command may rewrite Git runner configuration or saved instructions; run the commands separately";

/// Code whose secret reads the guard cannot judge.
pub(crate) const UNREAD_INPUT: &str = "cannot verify the executable input's secret reads";

/// Name running the commands separately, and nothing else, in every blocking
/// finding of a line that only copies files and runs something from the copy.
///
/// The line must start with a literal `cp`, its only copy, and hold no
/// redirect, heredoc, pipe or part the shell fills in, so it spells no
/// program text of its own. Every blocking finding must be one of the three
/// above, or say that the folder the copy makes, or a path inside it, does
/// not exist yet. With any other blocking finding the refusal keeps its own
/// words, since separate calls do not clear that one. `cwd` is the folder
/// the line runs in.
pub fn name_separate_calls(command: &str, cwd: &Path, findings: &mut [Violation]) {
    if !super::any_blocking(findings) {
        return;
    }
    let Some(target) = copy_target(command, cwd) else {
        return;
    };
    let blocking = |finding: &Violation| finding.level == super::PolicyLevel::Block;
    if !findings
        .iter()
        .filter(|finding| blocking(finding))
        .all(|finding| waits_for_the_copy(finding, &target))
    {
        return;
    }
    for finding in findings.iter_mut().filter(|finding| blocking(finding)) {
        finding.remedy = crate::remedy::COPY_THEN_RUN.remedy();
    }
}

/// The whole path the literal `cp` that starts the line copies to: its last
/// word, read from `cwd`, without `.` components. `None` when any other word
/// on the line names `cp`, since the copy alone and the rest in one call
/// would then be refused again, and for a path with `..`.
fn copy_target(command: &str, cwd: &Path) -> Option<PathBuf> {
    if command.contains(['<', '>', '|', '$', '`']) {
        return None;
    }
    let lines: Vec<Vec<String>> = super::git_guard::command_segments(command)
        .iter()
        .map(|segment| super::git_guard::command_argv(segment))
        .collect();
    let copies = lines
        .iter()
        .flatten()
        .filter(|word| Path::new(word).file_name().is_some_and(|name| name == "cp"))
        .count();
    let words = lines.first()?;
    if words.first()? != "cp" || copies != 1 {
        return None;
    }
    let target = cwd.join(words.last()?);
    (!climbs(&target)).then(|| {
        target
            .components()
            .filter(|part| *part != Component::CurDir)
            .collect()
    })
}

fn climbs(path: &Path) -> bool {
    path.components().any(|part| part == Component::ParentDir)
}

/// Git's repository check could not find the folder the copy makes, or a
/// path inside it.
fn misses_the_copy(finding: &Violation, target: &Path) -> bool {
    const BEFORE: &str = ": failed to resolve path '";
    let message = &finding.message;
    finding.rule == "git.policy_authority"
        && message.starts_with("Cannot read repository marker ")
        && message
            .find(BEFORE)
            .and_then(|at| {
                message[at + BEFORE.len()..].strip_suffix("': No such file or directory.")
            })
            .map(Path::new)
            .is_some_and(|missing| missing.starts_with(target) && !climbs(missing))
}

fn waits_for_the_copy(finding: &Violation, target: &Path) -> bool {
    misses_the_copy(finding, target)
        || finding.message == UNREAD_INPUT
        || finding.message == format!("cannot read Git runner: {RUNNER_STALE}")
        || finding.message == format!("cannot verify shell input code: {WRITTEN_EARLIER}")
        || finding.message
            == format!(
                "cannot verify interpreter expansion `{WRITTEN_EARLIER}` where a checkout or enforcement path is reachable"
            )
}

#[cfg(test)]
mod tests {
    use super::super::PolicyLevel;
    use super::*;

    const LINE: &str = "cp -R web copy && sh copy/build.sh";

    fn finding(level: PolicyLevel, message: &str) -> Violation {
        Violation::new(
            "security.secret_reads",
            level,
            message.to_string(),
            crate::remedy::OUTWARD_ACTION.remedy(),
        )
    }

    /// Only the remedies change, and all of them name the same way.
    #[test]
    fn every_refusal_of_a_copy_that_is_run_names_one_way() {
        let runner = format!("cannot read Git runner: {RUNNER_STALE}");
        let before = [UNREAD_INPUT, runner.as_str()].map(|m| finding(PolicyLevel::Block, m));
        let mut after = before.clone();
        name_separate_calls(LINE, Path::new("/p"), &mut after);
        for (before, after) in before.iter().zip(&after) {
            assert_eq!(
                (&before.rule, before.level, &before.message),
                (&after.rule, after.level, &after.message)
            );
            assert_eq!(after.remedy, crate::remedy::COPY_THEN_RUN.remedy());
        }
    }

    /// A missing folder counts only when it is the one the copy makes.
    #[test]
    fn only_the_folder_the_copy_makes_may_be_missing() {
        let missing = |folder: &str| {
            let mut findings = [finding(
                PolicyLevel::Block,
                &format!("Cannot read repository marker /p/.git: failed to resolve path '{folder}': No such file or directory."),
            )];
            findings[0].rule = "git.policy_authority".to_string();
            name_separate_calls(
                "cp -R web ./copy && git -C copy status",
                Path::new("/p"),
                &mut findings,
            );
            findings[0].remedy == crate::remedy::COPY_THEN_RUN.remedy()
        };
        for folder in ["/p/copy", "/p/copy/inner"] {
            assert!(missing(folder), "{folder}");
        }
        for folder in ["/p/other", "/p/xcopy", "/p/nested/copy", "/p/copy/../other"] {
            assert!(!missing(folder), "{folder}");
        }
    }

    /// Another blocking finding, or a line that is more than a literal copy
    /// and a run, keeps every remedy.
    #[test]
    fn other_refusals_keep_their_own_words() {
        let unread = finding(PolicyLevel::Block, UNREAD_INPUT);
        let other = finding(PolicyLevel::Block, "file operand names a secret file");
        let mixed = [unread.clone(), other];
        let mut after = mixed.clone();
        name_separate_calls(LINE, Path::new("/p"), &mut after);
        for (before, after) in mixed.iter().zip(&after) {
            assert_eq!(after.remedy, before.remedy);
        }
        for line in [
            "cat > a.sh <<'EOF'\nid\nEOF\nsh a.sh",
            "cp -R web \"$D\" && sh \"$D/build.sh\"",
            "cp -R web copy && echo id > copy/build.sh && sh copy/build.sh",
            "cp -R web copy && printf id | tee copy/build.sh && sh copy/build.sh",
            "sh copy/build.sh",
            "cp -R web copy && cp -R docs second && sh second/build.sh",
            "cp -R web copy && env /bin/cp -R docs second && sh copy/build.sh",
            "cd web && cp -R . ../copy && sh ../copy/build.sh",
        ] {
            let mut findings = [unread.clone()];
            name_separate_calls(line, Path::new("/p"), &mut findings);
            assert_eq!(findings[0].remedy, unread.remedy, "{line}");
        }
    }
}
