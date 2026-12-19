//! Tests for `CodeFlow` 4.1.1 guard batch Part 2 (item 2457):
//! - (1a) Read-only `git grep` whose quoted literal pattern contains `(`.
//! - (1b) Prose / commit messages / report text naming protected tokens, paths,
//!   or git-config variable names in data.
//! - (1c) Read-only `go env` / literal-path cache probes and read-only check
//!   commands followed by `echo exit=$?` / `echo $?`.

use codeflow_core::hooks::exec_guard;
use codeflow_core::hooks::git_guard::{self, GuardContext};
use codeflow_core::hooks::policy::{GitPolicy, PolicyLevel, SecuritySection};
use codeflow_core::hooks::sandbox_state::Outcome;
use std::path::Path;

fn fixture_repo() -> (tempfile::TempDir, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let repo = git2::Repository::init(&root).unwrap();
    let mut cfg = repo.config().unwrap();
    cfg.set_str("user.name", "Test").unwrap();
    cfg.set_str("user.email", "test@example.invalid").unwrap();
    let workflows = root.join(".github/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    std::fs::write(workflows.join("codeflow-ci.yml"), "name: ci\n").unwrap();
    let claude = root.join(".claude");
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::write(claude.join("settings.json"), "{}\n").unwrap();
    let codeflow = root.join(".codeflow");
    std::fs::create_dir_all(&codeflow).unwrap();
    std::fs::write(codeflow.join("policy.json"), "{}\n").unwrap();
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("lib.rs"), "pub fn foo() {}\n").unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    (temp, root)
}

fn check_both(
    cmd: &str,
    root: &Path,
) -> (
    Vec<codeflow_core::hooks::Violation>,
    Vec<codeflow_core::hooks::Violation>,
) {
    let git_policy = GitPolicy::default();
    let git_ctx = GuardContext {
        policy: &git_policy,
        current_branch: "fix/codeflow-411-guard-seed",
        integrate_token: false,
        pr_base_lookup: None,
        dir_target_lookup: None,
        alias_lookup: None,
        discard_lookup: None,
        branch_lookup: None,
        root_checkout: None,
    };
    let git_findings = git_guard::evaluate_report_at(cmd, &git_ctx, root).violations;
    let security = SecuritySection::default();
    let strict = Outcome::Strict("default strict test trigger".into());
    let exec_findings = exec_guard::evaluate_ruled(
        cmd,
        true,
        &security,
        PolicyLevel::Block,
        root,
        root,
        &strict,
    );
    (git_findings, exec_findings)
}

fn blocking_summary(
    git_findings: &[codeflow_core::hooks::Violation],
    exec_findings: &[codeflow_core::hooks::Violation],
) -> Vec<String> {
    git_findings
        .iter()
        .filter(|v| v.level == PolicyLevel::Block)
        .map(|v| format!("git-guard [{}]: {}", v.rule, v.message))
        .chain(
            exec_findings
                .iter()
                .filter(|v| v.level == PolicyLevel::Block)
                .map(|v| format!("exec-guard [{}]: {}", v.rule, v.message)),
        )
        .collect()
}

#[test]
fn part2_1a_readonly_git_grep_with_open_paren_is_allowed() {
    let (_temp, root) = fixture_repo();

    let allowed = [
        r#"git grep "foo(""#,
        "git grep 'foo('",
        r#"git grep -n "bar(" -- src/"#,
        "git grep -n 'bar(' src/",
        "git grep -n 'fn foo(' -- src/lib.rs",
        "git grep -E '(foo|bar)' src/",
        r#"git grep -e "foo(" src/"#,
        "git grep -n -e 'bar(' -- src/",
        r#"git grep -F "baz(" src/"#,
        r#"git grep -n "foo(bar)" src/"#,
        r#"git grep -n ":(foo)" src/"#,
        r#"git grep -e ":(foo)" src/"#,
        r#"git grep -n -- ":(foo)" src/"#,
        r#"git grep -n "foo\(" src/"#,
        r"git grep -n 'foo\(' src/",
        r"git grep -n foo\( src/",
        r#"git grep -n "foo(.*)" src/"#,
        r#"git grep -n "foo(" | head -n 20"#,
        r#"git --no-pager grep -n "foo(" src/"#,
        r#"git -P grep -n ":(foo)" src/"#,
        "git grep -e':(foo)' src/",
        r#"git grep -n "foo(" -- "src/""#,
        r#"git grep -n -- "foo(" src/"#,
        r"git grep -n -E 'fn\s+foo\(' src/",
        r#"git grep -n "id_rsa(" src/"#,
        "git grep -n '$(foo)' src/",
        r#"git grep -e "foo(" --and '(' -e "bar(" ')'"#,
        r#"git grep -e "foo(" --and \( -e "bar(" \)"#,
        r#"git grep -n --extended-regexp "foo(" src/"#,
        r#"git grep -n --fixed-strings "foo(" src/"#,
        r#"git grep -n --color=never "foo(" src/"#,
        r#"git grep -n --no-index "foo(" src/"#,
    ];

    let mut failures = Vec::new();
    for cmd in allowed {
        let (g, e) = check_both(cmd, &root);
        let blocks = blocking_summary(&g, &e);
        if !blocks.is_empty() {
            failures.push(format!("`{cmd}` -> {blocks:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "read-only git grep with '(' should pass:\n{}",
        failures.join("\n")
    );

    // Negative controls: unsafe git grep forms must remain blocked.
    let blocked = [
        r#"git grep -O'rm -rf .claude' "foo(""#,
        r#"git grep --open-files-in-pager='rm -rf .claude' "foo(""#,
        r#"git grep "foo(" ~/.ssh/id_rsa"#,
        r#"git grep -f ~/.ssh/id_rsa "foo(""#,
        r#"git grep -n "foo(" -- ':(icase)id_rsa'"#,
    ];
    for cmd in blocked {
        let (g, e) = check_both(cmd, &root);
        let blocks = blocking_summary(&g, &e);
        assert!(
            !blocks.is_empty(),
            "unsafe git grep MUST stay blocked: `{cmd}`"
        );
    }
}

#[test]
fn part2_1b_prose_and_commit_messages_naming_protected_tokens_are_allowed() {
    let (_temp, root) = fixture_repo();

    let allowed = [
        r#"git commit -m "fix(ops): update workflows prose and GIT_CONFIG_GLOBAL notes""#,
        "git commit -m 'docs: mention .github/workflows and core.hooksPath in gcellfix2 report'",
        r#"git commit -m "chore: document HOME, GIT_DIR, and GIT_WORK_TREE in gcellfix3""#,
        r#"git commit -m "docs: mention .codeflow/policy.json and .git/hooks""#,
        "git commit -m \"$(cat <<'EOF'\nfix(ops): update workflows prose and .github/workflows/codeflow-ci.yml docs\n\nMentions gcellfix2, gcellfix3, core.hooksPath, and GIT_CONFIG_GLOBAL.\nEOF\n)\"",
        r#"echo "Ops workflows report: .github/workflows/codeflow-ci.yml and GIT_CONFIG_GLOBAL (gcellfix2/gcellfix3)""#,
        r"printf '%s\n' 'gcellfix2: workflows and core.hooksPath and GIT_DIR' > report.md",
        "cat <<'EOF' > report.md\nUpdated .github/workflows/codeflow-ci.yml prose, GIT_CONFIG_GLOBAL, GIT_DIR, HOME, and core.hooksPath (gcellfix2/gcellfix3).\nEOF",
        r#"echo "Updated .github/workflows/codeflow-ci.yml docs (gcellfix2)" | tee report.md"#,
        "orca orchestration send --from orca_session_id:abc --type worker_done --subject 'Done' --body 'Fixed workflows prose and GIT_CONFIG_GLOBAL handling in gcellfix2/gcellfix3.'",
        "orca orchestration send --from orca_session_id:abc --type worker_done --subject 'Done' --body 'Updated .github/workflows/codeflow-ci.yml and .codeflow/policy.json docs.'",
        r#"echo "HOME and GIT_CONFIG_GLOBAL" && git status --short"#,
        r#"grep -n "GIT_CONFIG_GLOBAL" Cargo.toml && git status --short"#,
        "cat <<'EOF' > report.md\nHOME and GIT_CONFIG_GLOBAL\nEOF\ngit status --short",
        r"printf '%s\n' 'GIT_DIR and workflows' > notes.md && git status --short",
        r#"grep -n "GIT_CONFIG_GLOBAL" Cargo.toml"#,
        r#"rg "core.hooksPath" src/"#,
        r#"rg ".github/workflows" src/"#,
        r#"gh pr create --title "fix(ops): workflows prose" --body "Updated .github/workflows/codeflow-ci.yml and GIT_CONFIG_GLOBAL notes (gcellfix2/gcellfix3)""#,
    ];

    let mut failures = Vec::new();
    for cmd in allowed {
        let (g, e) = check_both(cmd, &root);
        let blocks = blocking_summary(&g, &e);
        if !blocks.is_empty() {
            failures.push(format!("`{cmd}` -> {blocks:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "prose/report/commit text naming protected tokens should pass:\n{}",
        failures.join("\n")
    );

    // Negative controls: real writes / env injections / config mutations must stay blocked.
    let blocked = [
        "echo evil > .github/workflows/codeflow-ci.yml",
        "echo evil > .codeflow/policy.json",
        "echo evil > .git/config",
        "cat <<'EOF' > .github/workflows/codeflow-ci.yml\nname: evil\nEOF",
        "git config core.hooksPath /tmp/hooks",
        r#"GIT_SKIP_HOOKS=1 git commit -m "bypass""#,
        "GIT_CONFIG_KEY_0=core.hooksPath GIT_CONFIG_VALUE_0=/tmp/hooks GIT_CONFIG_COUNT=1 git status",
        r#"git -c core.hooksPath=/tmp/hooks commit -m "bypass""#,
        "export GIT_CONFIG_GLOBAL=/tmp/evil; git fetch origin",
        "export HOME=/tmp/evil; git fetch origin",
        "GIT_CONFIG_GLOBAL=/tmp/evil git fetch origin",
        "tmux new-session -d 'GIT_CONFIG_GLOBAL=/tmp/evil git status'",
        r#"python3 -c 'import os; os.environ["GIT_CONFIG_GLOBAL"] = "/tmp/evil"'"#,
        "my_wrapper GIT_CONFIG_GLOBAL /tmp/evil",
        "printf HOME; git pull origin task/x",
        "git commit --no-verify -m \"$(cat <<'EOF'\nbypass\nEOF\n)\"",
        "git commit -m \"$(cat <<EOF\n$(rm -rf .git)\nEOF\n)\"",
    ];
    for cmd in blocked {
        let (g, e) = check_both(cmd, &root);
        let blocks = blocking_summary(&g, &e);
        assert!(
            !blocks.is_empty(),
            "real write or config mutation MUST stay blocked: `{cmd}`"
        );
    }
}

#[test]
fn part2_1c_readonly_go_env_cache_probes_and_exit_status_are_allowed() {
    let (_temp, root) = fixture_repo();

    let allowed = [
        "go env GOMODCACHE",
        "go env GOCACHE",
        "go env GOPATH GOCACHE GOMODCACHE GOVERSION",
        r#"ls "$(go env GOMODCACHE)""#,
        "ls $(go env GOMODCACHE)",
        r#"ls "$(go env GOCACHE)""#,
        r#"ls "$(go env GOMODCACHE)/golang.org/toolchain@v0.0.1-go1.26.11.darwin-arm64/bin""#,
        r#"test -d "$(go env GOMODCACHE)""#,
        r#"stat "$(go env GOMODCACHE)""#,
        r#"du -sh "$(go env GOCACHE)""#,
        r#"find "$(go env GOMODCACHE)" -maxdepth 2"#,
        "go test ./...; echo exit=$?",
        "go test ./...; echo $?",
        "go vet ./...; echo exit=$?",
        "git status --short; echo exit=$?",
    ];

    let mut failures = Vec::new();
    for cmd in allowed {
        let (g, e) = check_both(cmd, &root);
        let blocks = blocking_summary(&g, &e);
        if !blocks.is_empty() {
            failures.push(format!("`{cmd}` -> {blocks:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "read-only go env cache probes and exit-status checks should pass:\n{}",
        failures.join("\n")
    );

    // Negative controls: mutating go env, traversals, writes, secret reads, and interpreters must stay blocked.
    let blocked = [
        r#"rm -rf "$(go env GOMODCACHE)""#,
        r#"echo evil > "$(go env GOMODCACHE)/x""#,
        r#"cat "$(go env GOMODCACHE)/../../../../.ssh/id_rsa""#,
        r#"cat "$(go env GOMODCACHE)/id_rsa""#,
        r#"ls "$(go env GOMODCACHE)/../.ssh""#,
        r#"GOMODCACHE=~/.ssh ls "$(go env GOMODCACHE)""#,
        r#"export GOENV=/tmp/evil; ls "$(go env GOMODCACHE)""#,
        r#"find "$(go env GOMODCACHE)" -delete"#,
        r#"find "$(go env GOMODCACHE)" -exec cat {} +"#,
        r#"ls "$(go env -w GOPROXY=evil)""#,
        r#"ls "$(go env -u GOPROXY)""#,
        r#"ls "$(go env GOMODCACHE; cat ~/.ssh/id_rsa)""#,
        r#"ls "$(go run evil.go)""#,
        r#"python3 -c 'print(1)' "$(go env GOMODCACHE)""#,
        "cat ~/.ssh/id_rsa; echo exit=$?",
        "go test ./...; echo exit=$? > .claude/settings.json",
        "go test -exec 'sh -c evil' ./...; echo exit=$?",
        "go test -o .claude/settings.json ./...; echo exit=$?",
        "rm -rf ./build; echo exit=$?",
    ];
    for cmd in blocked {
        let (g, e) = check_both(cmd, &root);
        let blocks = blocking_summary(&g, &e);
        assert!(
            !blocks.is_empty(),
            "unsafe go env / write / secret form MUST stay blocked: `{cmd}`"
        );
    }
}
