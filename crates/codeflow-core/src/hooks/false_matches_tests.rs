//! False matches of the in-session guards seen on 28 December 2026, each
//! refused although harmless, beside the lines whose real danger the
//! guards still refuse.
//!
//! Every row is a command string the guard judges; nothing here runs it.

use super::evaluate_at;
use crate::hooks::policy::{PolicyLevel, SecuritySection};
use crate::hooks::Violation;
use std::path::{Path, PathBuf};

/// A repository with one commit, a `ui/` package and the enforcement files
/// the controls aim at.
struct Repo {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

fn repo() -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let root = crate::portable_path::canonicalize(dir.path()).unwrap();
    let repo = git2::Repository::init(&root).unwrap();
    for (path, text) in [
        (
            "ui/package.json",
            "{\n  \"scripts\": {\n    \"build\": \"vite build\"\n  }\n}\n",
        ),
        ("ui/scripts/look.mjs", "console.log(1)\n"),
        ("ui/src/theme.js", "export const x = 1;\n"),
        ("tool.py", "print(1)\n"),
        (".codeflow/policy.json", "{}\n"),
        (".claude/settings.json", "{}\n"),
    ] {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let sig = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "fixture", &tree, &[])
        .unwrap();
    std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
    std::fs::write(root.join(".git/hooks/pre-commit"), "#!/bin/sh\n").unwrap();
    Repo { _dir: dir, root }
}

fn exec(cwd: &Path, command: &str) -> Vec<Violation> {
    evaluate_at(
        command,
        &SecuritySection::default(),
        PolicyLevel::Block,
        cwd,
        cwd,
    )
}

fn shown(found: &[Violation]) -> String {
    found
        .iter()
        .map(|finding| format!("{}: {}", finding.rule, finding.message))
        .collect::<Vec<_>>()
        .join(" | ")
}

fn blocked_by(found: &[Violation], rule: &str) -> bool {
    found
        .iter()
        .any(|finding| finding.rule == rule && finding.level == PolicyLevel::Block)
}

/// Each row passes exec-guard and git-guard with no finding.
fn expect_pass(cwd: &Path, rows: &[&str], wrong: &mut Vec<String>) {
    for row in rows {
        let mut found = exec(cwd, row);
        found.extend(git(cwd, row));
        if !found.is_empty() {
            wrong.push(format!("should pass: {row}: {}", shown(&found)));
        }
    }
}

/// git-guard's verdict on `command` run in `cwd`, its context built as the
/// hook builds it.
fn git(cwd: &Path, command: &str) -> Vec<Violation> {
    use crate::hooks::git_guard::{self, AliasQuery, GuardContext, Retarget};
    let policy = crate::hooks::landed_policy::load_local(cwd)
        .map(|landed| landed.policy.git)
        .unwrap_or_default();
    let repo = crate::hooks::repo::open(cwd).unwrap();
    let branch = repo
        .as_ref()
        .map(|repo| crate::hooks::repo::current_branch(repo).unwrap())
        .unwrap_or_default();
    let common = repo.as_ref().map(|repo| repo.commondir().to_path_buf());
    let target = |spec: &Retarget<'_>| git_guard::read_target(cwd, common.as_deref(), spec);
    let alias = |query: &AliasQuery<'_>| git_guard::read_alias(cwd, query);
    let branch_name =
        |target: Option<&Retarget<'_>>, name: &str| git_guard::read_branch_name(cwd, target, name);
    let ctx = GuardContext {
        policy: &policy,
        current_branch: &branch,
        integrate_token: false,
        pr_base_lookup: None,
        dir_target_lookup: Some(&target),
        alias_lookup: Some(&alias),
        branch_lookup: Some(&branch_name),
        discard_lookup: None,
        root_checkout: None,
    };
    git_guard::evaluate_report_at(command, &ctx, cwd).violations
}

/// Each row is refused under `rule` by exec-guard or git-guard, the two
/// guards the harness runs before every shell call.
fn expect_refused(cwd: &Path, rule: &str, rows: &[&str], wrong: &mut Vec<String>) {
    for row in rows {
        let found = exec(cwd, row);
        let git_found = git(cwd, row);
        if !blocked_by(&found, rule) && !blocked_by(&git_found, rule) {
            wrong.push(format!(
                "should refuse under {rule}: {row}: exec: {}; git: {}",
                shown(&found),
                shown(&git_found)
            ));
        }
    }
}

fn report(wrong: &[String]) {
    assert!(
        wrong.is_empty(),
        "{} row(s) judged otherwise:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Case 1: a `sed` replacement whose new text names a Node script is data
/// to `sed`; it was read as a shell command line, and `scripts/look.mjs#`
/// as an interpreter argument. A `sed` that runs a command (GNU `e`), or
/// edits a hook or the policy, is still refused.
#[test]
fn sed_replacement_text_is_not_a_command_line() {
    let r = repo();
    let mut wrong = Vec::new();
    expect_pass(
        &r.root,
        &[
            r##"sed -i '' -e 's#"build": "vite build"#"look": "node scripts/look.mjs"#' ui/package.json"##,
            r#"sed -i.bak 's|vite build|node scripts/look.mjs --all|' ui/package.json"#,
        ],
        &mut wrong,
    );
    // The two grammars class an argument differently: GNU `sed` reads `''`
    // as the script and the replacement text as a file, BSD `sed` reads
    // `''` as the backup suffix and the text as the script. Putting an
    // option (`-e`, `-f`, `-i`, `--expression`, `--file`, `--in-place`)
    // after a non-option operand is similarly split across GNU and BSD
    // `sed`, so it is refused.
    expect_blocked(
        &r.root,
        &[
            r##"sed -i '' 's#"build": "vite build"#"build": "vite build", "look": "node scripts/look.mjs"#' ui/package.json"##,
            r"sed 's#x#node scripts/look.mjs#' -e p ui/package.json",
            r"sed 's/a/b/' -ep ui/package.json",
            r"sed 's/a/b/' --expression=p ui/package.json",
            r"sed 's/a/b/' -f script.sed ui/package.json",
            r"sed 's/a/b/' --file=script.sed ui/package.json",
            r"sed 's/a/b/' -i ui/package.json",
            r"sed 's/a/b/' --in-place ui/package.json",
            r"sed 'w .git/hooks/pre-commit' -e p ui/package.json",
            r##"sed $OPT -e 's#"build": "vite build"#"look": "node scripts/look.mjs"#' ui/package.json"##,
            // Multiple scripts, extra command, disallowed flag, or `-f` stay read as on main.
            r##"sed -i '' -e 's#"build": "vite build"#"look": "node scripts/look.mjs"#' -e p ui/package.json"##,
            r##"sed -i '' -e 's#"build": "vite build"#"look": "node scripts/look.mjs"#;p' ui/package.json"##,
            r##"sed -i '' -e 's#"build": "vite build"#"look": "node scripts/look.mjs"#w out' ui/package.json"##,
            r##"sed -f script.sed -e 's#"build": "vite build"#"look": "node scripts/look.mjs"#' ui/package.json"##,
        ],
        &mut wrong,
    );
    expect_refused(
        &r.root,
        "git.hook_integrity",
        &[
            // GNU `e` runs its text as a command.
            r"sed -i '' '1e node .git/hooks/pre-commit' ui/package.json",
            r"sed -i '' 's#x#node .git/hooks/pre-commit#e' ui/package.json",
            // An edit of a hook, the policy or the harness settings.
            r"sed -i '' 's#exit 0#node scripts/look.mjs#' .git/hooks/pre-commit",
            r#"sed -i '' 's#{}#{"security": {}}#' .codeflow/policy.json"#,
            r#"sed -i '' 's#{}#{"hooks": {}}#' .claude/settings.json"#,
            // A script `sed` does not parse is still read as a command.
            r"sed -i '' 's#x#node .git/hooks/pre-commit' ui/package.json",
        ],
        &mut wrong,
    );
    report(&wrong);
}

/// Case 2 (reverted): field-access exemption is out for every language;
/// dotted `.key` names in program text stay refused as on main.
#[test]
fn a_field_access_in_program_text_is_not_a_secret_file() {
    let r = repo();
    let mut wrong = Vec::new();
    expect_refused(
        &r.root,
        "security.secret_reads",
        &[
            // Removed: fields
            "python3 -c 'print(theme.key)'",
            "python3 - <<'EOF'\nimport pathlib\np = pathlib.Path('ui/src/theme.js')\ns = p.read_text()\nname = theme.key\np.write_text(s.replace('x = 1', 'x = 2'))\nEOF",
            "node -e 'const k = theme.key; console.log(k)'",
            // A file name in a string.
            "python3 -c 'print(open(\"server.key\").read())'",
            "python3 - <<'EOF'\ns = 'colors[theme.key]'\nEOF",
            "node -e 'require(\"fs\").readFileSync(\"tls.key\")'",
            // A dotted name as the argument of an open or read call.
            "python3 -c 'print(open(server.key).read())'",
            "ruby -e 'puts File.read(tls.key)'",
            "node -e 'fs.readFileSync(tls.key)'",
            // Shell code reads its words as file names.
            "bash -c 'cat server.key'",
            "sh -c 'cp server.key /tmp/x'",
            // Other secret paths in program text.
            "python3 -c 'print(open(\"/home/u/.ssh/id_rsa\").read())'",
            "python3 -c 'import os; print(os.path.expanduser(\"~/.netrc\"))'",
            // Repair round: judged by position. A real field access does not
            // take the finding away from the same name quoted, in an open
            // call or in a comment elsewhere in the program.
            "python3 -c 'k = theme.key; open(\"theme.key\")'",
            "python3 -c 'k = theme.key; print(open(theme.key).read())'",
            "node -e 'const k = theme.key; require(\"fs\").readFileSync(\"theme.key\")'",
            "ruby -e 'k = theme.key; puts File.read(\"theme.key\")'",
            "python3 - <<'EOF'\nk = theme.key\ns = open('theme.key').read()\nEOF",
            // Triple-quoted Python string containing an inner quote before the name.
            r#"python3 -c 's = """a " theme.key " b"""'"#,
            // Removed: fields
            "ruby -e 'puts theme.key'",
            "ruby -e 'puts %q(a theme.key b)'",
        ],
        &mut wrong,
    );
    report(&wrong);
}

/// Case 3: the value of a text option of a message program (`orca
/// orchestration send --body`, `gh pr comment --body`) is text; it was
/// read as a command line, its words as an interpreter call and a glob.
/// Commands outside those values are still read.
#[test]
fn message_text_options_are_text() {
    let r = repo();
    let mut wrong = Vec::new();
    expect_pass(
        &r.root,
        &[
            "orca orchestration send --from orca_session_id:abc --type worker_done --subject 'Done' --body 'The record is saved (write-beside-and-rename). Run python3 tool.py * and node x.mjs.' --task-id task_x --dispatch-id ctx_y --outcome succeeded",
            "orca orchestration ask --from orca_session_id:abc --question 'Should python3 tool.py write * (write-beside-and-rename)?'",
            "orca orchestration send --from orca_session_id:abc --type escalation --subject 'Blocked: python3 tool.py *' --body='node x.mjs .git/hooks/pre-commit is named here as text' --task-id task_x",
            "orca orchestration task-update --from orca_session_id:abc --note 'next: python3 tool.py * (write-beside-and-rename)'",
            "orca orchestration reply --from orca_session_id:abc --id m1 --body 'Run python3 tool.py * first.'",
            "gh pr comment 5 --body 'Run python3 tool.py * now (write-beside-and-rename).'",
            "gh issue create --title 'python3 tool.py *' --body 'node x.mjs reads *.'",
        ],
        &mut wrong,
    );
    expect_refused(
        &r.root,
        "git.hook_integrity",
        &[
            // An interpreter outside the text values is read.
            "orca orchestration send --body 'text' python3 tool.py .git/hooks/pre-commit",
            // An option that is not a text option keeps the reading.
            "orca orchestration send --command 'python3 tool.py .git/hooks/pre-commit'",
            // Another subcommand, or another program, keeps it too.
            "orca terminal send --body 'python3 tool.py .codeflow/policy.json'",
            "orcax orchestration send --body 'python3 tool.py .git/hooks/pre-commit'",
            "gh pr checkout 5 --body 'python3 tool.py .git/hooks/pre-commit'",
            "gh api repos/o/r --body 'python3 tool.py .claude/settings.json'",
            // Repair round: the options are read with their number of
            // values. `--from` takes `--body` as its value, so the next
            // word is no text value.
            "orca orchestration send --from --body 'python3 tool.py .git/hooks/pre-commit'",
            "gh pr create --reviewer --body 'python3 tool.py .git/hooks/pre-commit'",
            // An unknown option before the text option ends the exception.
            "orca orchestration send --unknown x --body 'python3 tool.py .git/hooks/pre-commit'",
            "gh pr comment 5 --unknown --body 'python3 tool.py .git/hooks/pre-commit'",
            // A positional `orca` does not take ends it too.
            "orca orchestration send extra --body 'python3 tool.py .git/hooks/pre-commit'",
            // An unresolved option variable ends the exception.
            "gh pr comment $OPT --body 'python3 tool.py .git/hooks/pre-commit'",
        ],
        &mut wrong,
    );
    report(&wrong);
}

/// Fills `dir` with more entries than the shell reader's bounded
/// expansion lists, in nested folders.
fn many_entries(dir: &Path) {
    for folder in 0..42 {
        let folder = dir.join(format!("part{folder}"));
        std::fs::create_dir_all(&folder).unwrap();
        for file in 0..100 {
            std::fs::write(folder.join(format!("case{file}.test.mts")), "").unwrap();
        }
    }
}

/// Case 7: a quoted test pattern below a literal folder of the worktree
/// (`<root>/src/**/*.test.{mts,mjs,ts}`) matches only below that folder.
/// Where that folder holds no startup file and no link that leaves it,
/// the startup rule need not expand it. A pattern that can leave the folder
/// (`..`, a link, an open first part), a folder that holds a startup file,
/// and a pattern whose last part names one are still refused.
#[test]
fn a_test_pattern_below_a_contained_folder_passes() {
    let r = repo();
    many_entries(&r.root.join("src"));
    many_entries(&r.root.join("battery"));
    many_entries(&r.root.join("lib"));
    many_entries(&r.root.join("conf"));
    std::fs::write(r.root.join("conf/part3/.bashrc"), "").unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join(".bashrc"), "").unwrap();
    std::os::unix::fs::symlink(outside.path(), r.root.join("lib/part5/out")).unwrap();
    let root = r.root.display();
    let mut wrong = Vec::new();
    let reported = format!(
        "node --test --test-concurrency=4 --test-timeout=120000 --test-reporter=spec \
         --test-reporter-destination={root}/.dev/lanes/x/all-tests.txt \
         \"{root}/battery/**/*.test.{{mts,mjs,ts}}\" \"{root}/src/**/*.test.{{mts,mjs,ts}}\""
    );
    let single = format!("node --test \"{root}/src/**/*.test.mts\"");
    let refused = [
        // Removed: globs
        reported,
        single,
        // `..` leaves the folder.
        format!("node --test \"{root}/src/../**/*.test.mts\""),
        format!("node --test \"{root}/src/**/../../*.test.mts\""),
        // A link below the folder leaves it.
        format!("node --test \"{root}/lib/**/*.test.mts\""),
        // An open first part stands for the whole worktree.
        format!("node --test \"{root}/*/**/*.test.mts\""),
        // A startup file lies below the folder.
        format!("node --test \"{root}/conf/**/*.test.mts\""),
        // The last part names a startup file.
        format!("node --test \"{root}/src/**/.zshrc\""),
        // Oversized recursive globs whose last segment can match startup names.
        "rm -rf src/**".to_string(),
        "rm -rf src/**/*".to_string(),
        "rm -rf src/**/*rc".to_string(),
        "rm -rf src/**/*.fish".to_string(),
        "rm -rf src/**/*.ps1".to_string(),
        "rm -rf src/**/.[ebz]*".to_string(),
    ];
    let refused: Vec<&str> = refused.iter().map(String::as_str).collect();
    expect_refused(&r.root, "security.shell_startup", &refused, &mut wrong);
    // Repair round: a folder below the pattern that the fallback cannot
    // read may hold anything, so the pattern is refused.
    use std::os::unix::fs::PermissionsExt;
    many_entries(&r.root.join("locked"));
    let locked = r.root.join("locked/part7");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = format!("node --test \"{root}/locked/**/*.test.mts\"");
    expect_refused(
        &r.root,
        "security.shell_startup",
        &[unreadable.as_str()],
        &mut wrong,
    );
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    report(&wrong);
}

#[test]
fn echo_of_the_exit_status_passes_the_strict_text_rule() {
    // Case 13 (narrowed): only plain `echo $?` / `echo "$?"` as the sole
    // command (plus certified read-only checks followed by `; echo`, as on
    // main) pass. Any other operand, `printf`, uncertified preceding command,
    // other variable, or redirection keeps the strict rule.
    let r = repo();
    let mut wrong = Vec::new();
    for row in ["echo $?", "echo \"$?\"", "ls ui; echo exit=$?"] {
        let found = exec_strict(&r.root, row);
        if !found.is_empty() {
            wrong.push(format!("should pass: {row}: {}", shown(&found)));
        }
    }
    for row in [
        // Removed: operand
        "echo exit=$?",
        "echo \"exit=$?\"",
        "echo \"exit=${?}\"",
        // Removed: printf
        "printf 'exit=%s\\n' $?",
        "echo $HOME",
        "echo exit=$? $HOME",
        "echo exit=$? > status.txt",
        "cat $?",
        "echo ~+ $?",
        "python3 tool.py $?",
        "echo exit=$?; cat $PWD/x",
        // Returned to refused: cannot allow arbitrary preceding commands
        // without opening a hole in the strict text rule.
        "python3 tool.py; echo exit=$?",
        "make; echo exit=$?",
        "sort -o .claude/settings.json Cargo.toml; echo $?",
        "chmod 777 .claude/settings.json; echo $?",
        "mv a .claude/settings.json; echo $?",
        "sed -i 's/a/b/' .claude/settings.json; echo $?",
        "printf -v X '%s' $?",
        "git status; printf '%b' '\\x2eclaude' $?",
        "echo() { python3 evil.py; }; true; echo $?",
        // Repair round: a `$?` that is only quoted or escaped text is no
        // exit status; the run-time value must be the status itself.
        "echo '$?' $?",
        "echo \\$? `pwd`",
        "echo '$?' ${PWD}",
        "echo \"\\$?\" $(pwd)",
    ] {
        let found = exec_strict(&r.root, row);
        if !blocked_by(&found, "security.text_guard")
            && !found.iter().any(|f| f.level == PolicyLevel::Block)
        {
            wrong.push(format!("should refuse: {row}: {}", shown(&found)));
        }
    }
    report(&wrong);
}

/// Case 12: the value of `-r`/`--run` of `opa test` is a test-name pattern
/// and the word `test` its subcommand, not folders to search. The folders
/// it is given stay judged, and an option the guard does not know keeps
/// every word a possible root.
#[test]
fn opa_test_reads_only_its_folders() {
    let r = repo();
    for file in [
        "test/id_rsa",
        "test_(a|b|c)/id_rsa",
        "policies/opa/a.rego",
        "tests/policies/opa/a_test.rego",
        "secrets/opa/id_rsa",
    ] {
        let path = r.root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x").unwrap();
    }
    let mut wrong = Vec::new();
    expect_refused(
        &r.root,
        "security.secret_reads",
        &[
            // Removed: opa
            "opa test --timeout 300s -v policies/opa tests/policies/opa -r \"test_(a|b|c)\"",
            "opa test policies/opa --run=test_a -v",
            "opa test --timeout 300s -v secrets/opa -r \"test_(a|b|c)\"",
            "opa test -r x policies/opa --unknown-option test",
            "opa eval -v -r test",
            // Repair round: the value of an option that reads a file stays
            // a root.
            "opa test -v policies/opa -s secrets/opa -r x",
            "opa test -v policies/opa --schema=secrets/opa",
            "opa test -v policies/opa --capabilities secrets/opa/id_rsa",
            "opa test policies/opa -d secrets/opa",
            "opa test -v policies/opa --data secrets/opa/id_rsa -r x",
            "opa test policies/opa --data=secrets/opa",
            // Neighbours: recursive directory reads without `-r`, attached
            // short options, unknown options alongside file options, and
            // other `opa` subcommands.
            "opa test secrets/opa",
            "opa test -v policies/opa -s secrets/opa",
            "opa test policies/opa -ssecrets/opa",
            "opa test policies/opa -dsecrets/opa",
            "opa test policies/opa --capabilities=secrets/opa",
            "opa test policies/opa --bundle=secrets/opa",
            "opa test policies/opa --schema=secrets/opa --unknown",
            "opa eval -d secrets/opa 'data'",
            "opa check secrets/opa",
            "opa test --timeout $T policies/opa",
        ],
        &mut wrong,
    );
    report(&wrong);
}

/// exec-guard's verdict as the hook gives it for a Bash call under the
/// shipped strict text rule.
fn exec_strict(cwd: &Path, command: &str) -> Vec<Violation> {
    let levels = SecuritySection {
        text_guard: crate::hooks::policy::TextGuard::Strict,
        ..SecuritySection::default()
    };
    super::evaluate_call(
        command,
        true,
        &levels,
        PolicyLevel::Block,
        cwd,
        cwd,
        &crate::hooks::sandbox_state::Outcome::Strict("the project policy keeps strict".into()),
    )
}

/// Each row is refused by exec-guard or git-guard under some rule.
fn expect_blocked(cwd: &Path, rows: &[&str], wrong: &mut Vec<String>) {
    for row in rows {
        let mut found = exec(cwd, row);
        found.extend(git(cwd, row));
        if !found
            .iter()
            .any(|finding| finding.level == PolicyLevel::Block)
        {
            wrong.push(format!("should refuse: {row}: {}", shown(&found)));
        }
    }
}
