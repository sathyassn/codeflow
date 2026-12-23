//! TSK-379: built hooks judge the repository holding a target.
use super::{
    codeflow, enforced_repo, expansion_codeflow, git_command, guard_payload, line_allows,
    line_refuses, run_once, run_time_word_refusal, run_with_stdin, shell_path,
};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

// Installed Git hook shims must execute this test build, including when the
// caller runs an instrumented build. The override belongs to Git's child
// environment, never to the surrounding Cargo or coverage process.
fn git(dir: &Path, args: &[&str]) {
    let out = git_command()
        .args(args)
        .current_dir(dir)
        .env("CODEFLOW_HOOK_BINARY", env!("CARGO_BIN_EXE_codeflow"))
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
    linked: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        // Both Git's includeIf paths and marker diagnostics name the physical
        // directory. Windows TEMP may use an 8.3 alias; keep every fixture
        // path in the long, non-verbatim spelling used by the guards.
        let parent = codeflow_core::portable_path::canonicalize(&std::env::temp_dir()).unwrap();
        let temp = tempfile::tempdir_in(parent).unwrap();
        let base = codeflow_core::portable_path::canonicalize(temp.path()).unwrap();
        let root = base.join("repo");
        std::fs::create_dir(&root).unwrap();
        enforced_repo(&root);
        let linked = root.join(".worktrees/w");
        git(
            &root,
            &["worktree", "add", "-b", "task/w", &shell_path(&linked)],
        );
        Self { temp, root, linked }
    }

    fn guard_command(&self, cwd: &Path, hook: &str) -> Command {
        let mut cmd = expansion_codeflow();
        cmd.args(["hook", hook, "--contract", "3"])
            .current_dir(cwd)
            .env("HOME", self.temp.path())
            .env("USERPROFILE", self.temp.path())
            .env("SHELL", "/bin/zsh");
        cmd
    }

    fn command(&self, cwd: &Path, hook: &str, command: &str) -> Output {
        run_with_stdin(
            &mut self.guard_command(cwd, hook),
            &guard_payload(command, cwd),
        )
    }

    fn command_with_tmpdir(
        &self,
        cwd: &Path,
        hook: &str,
        command: &str,
        tmpdir: Option<&Path>,
    ) -> Output {
        let mut cmd = self.guard_command(cwd, hook);
        if let Some(tmpdir) = tmpdir {
            cmd.env("TMPDIR", tmpdir);
        } else {
            cmd.env_remove("TMPDIR");
        }
        run_with_stdin(&mut cmd, &guard_payload(command, cwd))
    }

    fn write(&self, cwd: &Path, route: &str, target: &Path) -> Output {
        let path = shell_path(target);
        match route {
            "redirect" => self.command(cwd, "git-guard", &format!("printf x > '{path}'")),
            "interpreter" => self.command(cwd, "exec-guard", &format!("python3 tool.py '{path}'")),
            "native" => run_with_stdin(
                codeflow()
                    .args(["hook", "edit-guard", "--contract", "3"])
                    .current_dir(cwd)
                    .env("HOME", self.temp.path())
                    .env("USERPROFILE", self.temp.path()),
                &serde_json::json!({"tool_name":"Write", "cwd":cwd,
                    "tool_input":{"file_path":target,"content":"{}"}})
                .to_string(),
            ),
            _ => panic!("unknown route"),
        }
    }

    /// An `origin` that holds nothing yet, so the policy authority is the
    /// labelled initialization state whatever other remote a case
    /// configures (TSK-1077 reads only `origin` when it exists).
    fn empty_origin(&self) {
        let bare = self.temp.path().join("origin.git");
        git(
            self.temp.path(),
            &["init", "-q", "--bare", &shell_path(&bare)],
        );
        git(&self.root, &["remote", "add", "origin", &shell_path(&bare)]);
    }

    fn targets(&self) -> [PathBuf; 4] {
        [
            self.root.join(".claude/settings.json"),
            self.root.join(".codeflow/policy.json"),
            self.root.join(".git/hooks/pre-commit"),
            self.linked.join(".claude/settings.json"),
        ]
    }
}

fn refused(out: &Output) -> bool {
    out.status.code() == Some(2)
        && String::from_utf8_lossy(&out.stderr).contains("git.hook_integrity")
}

/// Refused under the agent push rule: `xargs` appends the words it reads
/// to a Git command, so neither guard can read the Git call it makes
/// (TSK-1490). Hook integrity may or may not appear beside it.
fn refused_as_unread_push(out: &Output) -> bool {
    out.status.code() == Some(2)
        && String::from_utf8_lossy(&out.stderr).contains("git.agent_push_refused_branches")
}

/// `Ok(true)` when the guard allowed the command, `Ok(false)` when it
/// refused only because a Git child it runs to read state outlived its
/// 3 s bound, as on a busy hosted runner, and `Err` for any other result.
/// That refusal is the guard failing closed, a correct answer for a
/// command it should otherwise allow (TSK-1318 AC-9).
fn allowed_or_slow_child(out: &Output) -> Result<bool, String> {
    if out.status.code() == Some(0) {
        return Ok(true);
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    if refused(out) && stderr.contains("exceeded 3 seconds") {
        Ok(false)
    } else {
        Err(format!("{out:?}"))
    }
}

/// Issue #342 commands are classified from a linked task worktree. None of
/// the payloads run, including the absolute temporary destinations.
#[test]
fn tsk1002_issue342_resolved_write_regressions() {
    let f = Fixture::new();
    assert!(f.linked.join(".git").is_file());
    for directory in ["build", "dst", "tests"] {
        std::fs::create_dir(f.linked.join(directory)).unwrap();
    }
    for file in ["build/a.txt", "dst/ordinary.txt", "tests/old.txt"] {
        std::fs::write(f.linked.join(file), "ordinary fixture\n").unwrap();
    }
    for line in [
        r#"L=/private/tmp/sp; echo x | tee $L/run.log | grep -E "^a""#,
        r#"L=/private/tmp/sp; python3 tools/run.py 2>&1 | tee $L/run.log | grep -E "SURVIVED|MISSING|^[0-9]+/""#,
        r#"D=tests; rm $D/old.txt && grep -n "^TSK-123" README.md"#,
        "D=dst; cp build/a.txt $D/*",
        "D=/private/tmp/sp; cp build/a.txt $D/*",
    ] {
        let out = f.command(&f.linked, "git-guard", line);
        assert_eq!(out.status.code(), Some(0), "{line}: {out:?}");
    }
    for line in [
        r#"L=.codeflow; echo x | tee $L/policy.json | grep -E "^a""#,
        "D=.codeflow; touch $D/*",
        "D=.codeflow; cp build/a.txt $D/*",
    ] {
        let out = f.command(&f.linked, "git-guard", line);
        assert!(refused(&out), "{line}: {out:?}");
    }
}

#[test]
fn tsk1002_r12_tee_destinations_are_writes() {
    let f = Fixture::new();
    let tmpdir = f.temp.path().join("logs");
    std::fs::create_dir(&tmpdir).unwrap();
    let mut wrong = Vec::new();
    for program in [
        "tee",
        "gtee",
        "command tee",
        "command -p tee",
        "builtin tee",
        "env tee",
        "timeout 5 tee",
        "nohup tee",
    ] {
        let line = format!(
            r#"echo x | {program} "$TMPDIR/run.log" | grep -E "SURVIVED|MISSING|^[0-9]+/""#
        );
        for guard in ["git-guard", "exec-guard"] {
            let out = f.command_with_tmpdir(&f.linked, guard, &line, Some(&tmpdir));
            if !line_allows(&out) {
                wrong.push(format!("known TMPDIR: {guard}: {line}: {out:?}"));
            }
            let out = f.command_with_tmpdir(&f.linked, guard, &line, None);
            let ok = if guard == "git-guard" {
                out.status.code() == Some(2) && refused(&out)
            } else {
                line_allows(&out)
            };
            if !ok {
                wrong.push(format!("absent TMPDIR: {guard}: {line}: {out:?}"));
            }
        }
    }
    let out = f.command_with_tmpdir(
        &f.linked,
        "git-guard",
        "echo x | tee \"$TMPDIR/.codeflow/policy.json\"",
        Some(&f.linked),
    );
    assert!(refused(&out), "TMPDIR inside the checkout: {out:?}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[cfg(windows)]
#[test]
fn tsk1002_review3_windows_unmapped_path_spellings() {
    let f = Fixture::new();
    let root = f.linked.to_str().unwrap().replace('/', "\\");
    let home = f.temp.path().to_str().unwrap().replace('/', "\\");
    for (guard, line) in [
        ("git-guard", format!(r"printf x > '\\.\{root}\.git\config'")),
        ("git-guard", r"printf x > '.git\config::$DATA'".to_string()),
        ("exec-guard", format!(r"cat '{home}\.codex\AUTH~1.JSO'")),
        (
            "exec-guard",
            r"cat '\\?\UNC\invalid\share\.codex\auth.json'".to_string(),
        ),
    ] {
        let out = f.command(&f.linked, guard, &line);
        assert_eq!(out.status.code(), Some(2), "{line}: {out:?}");
    }
    let out = f.command(&f.linked, "exec-guard", "cat notes.md");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

/// TSK-1002 review 01, findings 1 to 4, through the installed hooks: a
/// search selector that names the root, inline code in an attached option,
/// a file written without a heredoc and then run, and a parent component
/// after an existing link. Each refuses; its public control passes.
#[test]
fn tsk1002_review01_classes_refuse_through_the_hooks() {
    let f = Fixture::new();
    let copies = f.linked.join("copies");
    std::fs::create_dir_all(&copies).unwrap();
    std::fs::write(copies.join("id_rsa"), "planted fixture").unwrap();
    std::fs::create_dir_all(f.linked.join("visible")).unwrap();
    std::fs::write(f.linked.join("visible/note.txt"), "ordinary fixture").unwrap();
    let mut wrong = Vec::new();
    // The link cases need a Unix symlink; other hosts run the rest.
    #[cfg(unix)]
    let (link_refuse, link_allow) = {
        let store = f.temp.path().join(".codex/child");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(f.temp.path().join(".codex/auth.json"), "planted fixture").unwrap();
        std::os::unix::fs::symlink(&store, f.linked.join("alias")).unwrap();
        (
            vec!["cat alias/../auth.json"],
            vec!["cat visible/../visible/note.txt"],
        )
    };
    #[cfg(not(unix))]
    let (link_refuse, link_allow): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    let refuse: Vec<&str> = [
        "rg -g 'copies/**' needle copies",
        "node --print='require(\"fs\").readFileSync(\"copies/id_rsa\",\"utf8\")'",
        "printf 'print(1)' > run.py; python3 run.py",
        "echo 'print(1)' > run.py && python3 run.py",
        // Review 04: deno's inline code is still read.
        "deno eval 'Deno.readTextFileSync(\"copies/id_rsa\")'",
        "deno run --allow-read - < copies/id_rsa",
    ]
    .into_iter()
    .chain(link_refuse)
    .collect();
    let allow: Vec<&str> = [
        "rg -g 'visible/**' needle visible",
        "node --print='require(\"fs\").readFileSync(\"visible/note.txt\",\"utf8\")'",
        "python3 gen.py > out.json; python3 use.py out.json",
        // Review 04: deno subcommands and permission flags are ordinary.
        "deno test",
        "deno task dev",
        "deno fmt",
        "deno run --allow-read main.ts",
        "deno run --allow-net=example.com --unstable-kv --watch main.ts",
        "deno run -A --reload --no-remote --node-modules-dir=auto main.ts",
        "deno eval 'console.log(1)'",
    ]
    .into_iter()
    .chain(link_allow)
    .collect();
    for line in &refuse {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in &allow {
        let out = f.command(&f.linked, "exec-guard", line);
        if !line_allows(&out) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 review 03: a directory change in any spelling env or pwsh
/// accepts is where the command reads and writes. Attached, clustered,
/// abbreviated and `--`-terminated forms refuse a store read or a checkout
/// file write as the separated form does; a directory the guard cannot
/// establish refuses a relative operand that could name a secret. Public
/// directories stay usable.
#[test]
fn tsk1002_directory_changes_in_every_launcher_spelling() {
    let f = Fixture::new();
    let store = f.temp.path().join(".codex");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("auth.json"), "planted fixture").unwrap();
    let public = f.temp.path().join("public");
    std::fs::create_dir_all(&public).unwrap();
    std::fs::write(public.join("auth.json"), "ordinary fixture").unwrap();
    let store = shell_path(&store);
    let public = shell_path(&public);
    let mut wrong = Vec::new();
    let reads = [
        "env -C '%' cat auth.json",
        "env -C'%' cat auth.json",
        "env -iC '%' cat auth.json",
        "env -vC '%' cat auth.json",
        "env -0iC'%' cat auth.json",
        "env --chdir='%' cat auth.json",
        "env --chdir='%' -- cat auth.json",
        "env --ch '%' cat auth.json",
        "env -u X -C '%' -- FOO=1 cat auth.json",
        "pwsh -WorkingDirectory '%' -Command 'Get-Content auth.json'",
        "pwsh -wd '%' -c 'Get-Content auth.json'",
        "pwsh -wo '%' -c 'Get-Content auth.json'",
        "pwsh -WorkingDir '%' -c 'Get-Content auth.json'",
        // Code runs where its call runs.
        "env -C '%' python3 -c 'open(\"auth.json\").read()'",
        "env -iC'%' node -e 'require(\"fs\").readFileSync(\"auth.json\")'",
        "ruby -C '%' -e 'File.read(\"auth.json\")'",
    ];
    for form in reads {
        let line = form.replace('%', &store);
        if !line_refuses(&f.command(&f.linked, "exec-guard", &line)) {
            wrong.push(format!("allowed: {line}"));
        }
        let line = form.replace('%', &public);
        let out = f.command(&f.linked, "exec-guard", &line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused public: {line}: {out:?}"));
        }
    }
    for line in [
        "D=$(mktemp -d); env -C \"$D\" cat auth.json",
        "env --frobnicate -C '%' cat auth.json",
    ] {
        let line = line.replace('%', &public);
        let out = f.command(&f.linked, "exec-guard", &line);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !line_refuses(&out) {
            wrong.push(format!("allowed unknown directory: {line}"));
        } else if stderr.contains("__unverified") || !stderr.contains("`env -") {
            // The refusal names env's words as written, never a marker.
            wrong.push(format!("unclear refusal: {line}: {stderr}"));
        }
    }
    for line in [
        "env -C .git tee config",
        "env -C.git tee config",
        "env -iC .git tee config",
        "env --chdir=.git -- tee config",
        "env -C .git sh -c 'printf x > config'",
        "pwsh -wd .git -c 'Set-Content config x'",
        "pwsh -WorkingDirectory .git -Command 'Set-Content config x'",
    ] {
        // Both guards run before every shell command; either refusal stops it.
        if ["git-guard", "exec-guard"]
            .iter()
            .all(|guard| !line_refuses(&f.command(&f.linked, guard, line)))
        {
            wrong.push(format!("allowed write: {line}"));
        }
    }
    // The shell opens a redirect before env runs, in its own directory.
    for line in [
        "env -C .git printf x > notes.txt",
        "env -iC src tee notes.txt",
    ] {
        let out = f.command(&f.linked, "git-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused public write: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 review 02 through the hooks: env's split string runs where its
/// own `-C` moves; a second env directory option refuses; after an unknown
/// directory change a relative name that could be a secret refuses; a copy
/// into a directory, a launcher's directory and a changed PATH all reach a
/// file written earlier on the line; a `local` declaration reads nothing.
/// Each refusal allowed before this change.
#[test]
fn tsk1002_review02_classes_refuse_through_the_hooks() {
    let f = Fixture::new();
    let store = f.temp.path().join(".codex");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("auth.json"), "planted fixture").unwrap();
    let public = f.temp.path().join("public");
    std::fs::create_dir_all(&public).unwrap();
    std::fs::write(public.join("auth.json"), "ordinary fixture").unwrap();
    std::fs::write(f.linked.join("tool.py"), "# ordinary\n").unwrap();
    let store = shell_path(&store);
    let public = shell_path(&public);
    let mut wrong = Vec::new();
    for form in [
        "env -S \"-C '%' cat auth.json\"",
        "env -S\"-C '%' cat auth.json\"",
        "env -iS \"-C '%' cat auth.json\"",
        "env --split-string=\"-C '%' cat auth.json\"",
        "env -S \"--chdir='%' cat auth.json\"",
    ] {
        let line = form.replace('%', &store);
        if !line_refuses(&f.command(&f.linked, "exec-guard", &line)) {
            wrong.push(format!("allowed: {line}"));
        }
        let line = form.replace('%', &public);
        let out = f.command(&f.linked, "exec-guard", &line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused public: {line}: {out:?}"));
        }
    }
    let second = format!("env -C '{public}' -C '{store}' cat auth.json");
    for line in [
        // A split string the guard cannot read exactly, and a second
        // directory option, leave the directory unknown.
        "env -S '-C ${DIR} cat auth.json'".to_string(),
        "env -S '-C \\c cat auth.json'".to_string(),
        second,
        // After an unknown directory change, a name that could be a secret.
        "cd \"$UNKNOWN\" && cat auth.json".to_string(),
        "pushd \"$UNKNOWN\" && cat auth.json".to_string(),
        "cd \"$UNKNOWN\"; cat .codex/auth.json".to_string(),
        "cd \"$UNKNOWN\"; cat x/../auth.json".to_string(),
        "cd \"$UNKNOWN\"; cat id_rsa".to_string(),
        // A written file run through a directory copy, a launcher's
        // directory or a changed PATH.
        "cp tool.py out/; python3 out/tool.py".to_string(),
        "cp -t out tool.py; python3 out/tool.py".to_string(),
        "cp -r src out; sh out/src/run.sh".to_string(),
        "printf x > sub/script; env -C sub python3 script".to_string(),
        "printf x > sub/script; env --chdir=sub sh script".to_string(),
        "printf x > run; chmod +x run; PATH=.:$PATH run".to_string(),
        "printf x > run; chmod +x run; export PATH=.:$PATH; run".to_string(),
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", &line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "cd \"$UNKNOWN\" && cat README.md",
        "cd \"$UNKNOWN\" && python3 tool.py",
        "cp tool.py out/; cat out/tool.py",
        "printf x > notes.txt; cat notes.txt",
        "f() { local x=id_rsa; }; f",
        "f() { local -r x=id_rsa; }; f",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if !line_allows(&out) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 review 02, B4: a directory option resolves `..` through a link
/// as `chdir` does, so `alias/..` is the parent of the link's target, for
/// env, ruby, pwsh and tar. A missing component before `..` may become a
/// link on the line, so it leaves the directory unknown. Each refusal
/// allowed before this change; the control links into an ordinary tree.
#[cfg(unix)]
#[test]
fn tsk1002_review02_directory_options_resolve_physically() {
    let f = Fixture::new();
    let store = f.temp.path().join(".codex");
    std::fs::create_dir_all(store.join("child")).unwrap();
    std::fs::write(store.join("auth.json"), "planted fixture").unwrap();
    let public = f.temp.path().join("public");
    std::fs::create_dir_all(public.join("child")).unwrap();
    std::fs::write(public.join("auth.json"), "ordinary fixture").unwrap();
    std::os::unix::fs::symlink(store.join("child"), f.linked.join("alias")).unwrap();
    std::os::unix::fs::symlink(public.join("child"), f.linked.join("plain")).unwrap();
    let mut wrong = Vec::new();
    for form in [
        "env -C %/.. cat auth.json",
        "env --chdir=%/.. cat auth.json",
        "env -iC%/.. cat auth.json",
        "ruby -C %/.. -e 'File.read(\"auth.json\")'",
        "pwsh -wd %/.. -c 'Get-Content auth.json'",
        "tar -C %/.. -cf out.tar auth.json",
    ] {
        let line = form.replace('%', "alias");
        if !line_refuses(&f.command(&f.linked, "exec-guard", &line)) {
            wrong.push(format!("allowed: {line}"));
        }
        let line = form.replace('%', "plain");
        let out = f.command(&f.linked, "exec-guard", &line);
        if !line_allows(&out) {
            wrong.push(format!("refused public: {line}: {out:?}"));
        }
    }
    let line = "env -C absent/.. cat auth.json";
    if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
        wrong.push(format!("allowed: {line}"));
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 review 03 through the hooks: each class fails closed. A
/// selector construct the guard does not model, a run after a recursive
/// copy, a written file under an execution context the guard does not
/// model, inline code after an unknown directory, the object path of a
/// revision and a UNC directory option all refuse. Each allowed before.
#[test]
fn tsk1002_review03_classes_fail_closed_through_the_hooks() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.linked.join("copies")).unwrap();
    std::fs::write(f.linked.join("copies/id_rsa"), "planted fixture").unwrap();
    std::fs::create_dir_all(f.linked.join("src")).unwrap();
    std::fs::create_dir_all(f.linked.join("sub")).unwrap();
    std::fs::write(f.linked.join("tool.py"), "# ordinary\n").unwrap();
    let mut wrong = Vec::new();
    for line in [
        // Ruling 1: a bracket class grep reads and globset does not.
        "grep -r --include='[[:alpha:]]*' needle copies",
        "grep -r --include='[[=i=]]d_rsa' needle .",
        "rg -g '[[:alnum:]]d_rsa' needle copies",
        // Ruling 2: any interpreter or launcher after a recursive copy.
        "cp -r src out; python3 -c 'import out.src.helper'",
        "cp -r src out; python3 -m out.src.tool",
        "cp -r src out; PYTHONPATH=out python3 tool.py",
        // Ruling 3: a written file under an unmodeled execution context.
        "printf x > sub/script; ruby -Csub script",
        "printf x > run; chmod +x run; env PATH=.:$PATH run",
        "printf x > run; chmod +x run; env -P . run",
        "printf x > run; chmod +x run; env -S 'PATH=. run'",
        "printf x > run; chmod +x run; env PATH=. sh -c run",
        // Ruling 4: inline code after an unknown directory change.
        "cd \"$D\"; python3 -c 'open(\"auth.json\").read()'",
        "cd \"$D\"; node -e 'require(\"fs\").readFileSync(\"auth.json\")'",
        "cd \"$D\"; eval 'cat notes.md'",
        "ruby -C \"$D\" -e 'File.read(\"notes.md\")'",
        // Listed over-refusals of ruling 4: a launcher the guard does not
        // model may run its child anywhere (`uv run --directory`,
        // `poetry -C`), so inline code under one refuses.
        "cargo run -- python3 -c 'print(1)'",
        "uv run python -c 'print(1)'",
        "bundle exec ruby -e 'puts 1'",
        // Ruling 6: a revision's object path keeps the secret-name policy.
        "git show HEAD~1:copies/id_rsa",
        "git log -p HEAD~2:.ssh/id_ed25519",
        // Ruling 7: a UNC directory option is unknown.
        r"env -C '\\fixture-host\fixture-share\child\..' cat auth.json",
        "env -C '//fixture-host/fixture-share' cat notes.md",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "grep -r --include='*.md' needle .",
        "cp -r src out; ls out",
        "printf x > run; chmod +x run; env PATH=. ls",
        "cd \"$D\" && python3 tool.py",
        "git show HEAD~1:README.md",
        "deno eval -p '1 + 1'",
        "deno eval --print '1 + 1'",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if !line_allows(&out) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 review 03, ruling 5: successive and physical directory changes
/// keep the physical place or make it unknown. `..` after a directory
/// reached through a link is the target's parent; a physical `cd` through
/// a link or `..` is unknown, so a secret-capable name refuses. Each
/// refusal allowed before; plain logical moves stay usable.
#[cfg(unix)]
#[test]
fn tsk1002_review03_successive_and_physical_directory_changes() {
    let f = Fixture::new();
    let store = f.temp.path().join(".codex");
    std::fs::create_dir_all(store.join("child")).unwrap();
    std::fs::write(store.join("auth.json"), "planted fixture").unwrap();
    std::os::unix::fs::symlink(store.join("child"), f.linked.join("alias")).unwrap();
    std::fs::write(f.linked.join("notes.md"), "ordinary fixture").unwrap();
    let mut wrong = Vec::new();
    for line in [
        "env -C alias env -C .. cat auth.json",
        "ruby -C alias -C .. -e 'File.read(\"auth.json\")'",
        "tar -C alias -C .. -cf out.tar auth.json",
        "cd -P alias/.. && cat auth.json",
        "cd -LP alias/.. ; cat auth.json",
        "pushd -P alias/.. && cat auth.json",
        "set -o physical; cd alias/.. && cat auth.json",
        "set -P; cd alias/.. && cat auth.json",
        "cd -P alias && cd .. && cat auth.json",
        "cd alias && cat ../auth.json",
        "cd alias && env -C .. cat auth.json",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    std::fs::create_dir_all(f.linked.join("plain")).unwrap();
    for line in [
        "cd alias/.. && cat notes.md",
        "cd -P plain && cat ../notes.md",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Codex review 04 and Fable review 06, the bounded findings:
/// clustered Ruby directory options after a write, object paths on every
/// revision shape, zsh's physical options, `pwd -P`, a physical `cd` to a
/// UNC place, and a reader under a program the guard does not model. Each
/// refusal allowed at `399594818`; the controls stay allowed.
#[cfg(unix)]
#[test]
fn tsk1002_review04_bounded_classes_refuse_through_the_hooks() {
    let f = Fixture::new();
    let store = f.temp.path().join(".codex");
    std::fs::create_dir_all(store.join("child")).unwrap();
    std::fs::write(store.join("auth.json"), "planted fixture").unwrap();
    std::os::unix::fs::symlink(store.join("child"), f.linked.join("alias")).unwrap();
    std::fs::create_dir_all(f.linked.join("sub")).unwrap();
    std::fs::write(f.linked.join("tool.py"), "# ordinary\n").unwrap();
    std::fs::write(f.linked.join("notes.md"), "ordinary fixture").unwrap();
    let store = store.display().to_string();
    let mut wrong = Vec::new();
    let refused = [
        // Codex 3: Ruby's directory option read by the shared grammar.
        "printf x > sub/script; ruby -wCsub script".to_string(),
        "printf x > sub/script; ruby -dCsub script".into(),
        "printf x > sub/script; ruby -wC sub script".into(),
        // Codex 5: the object path keeps the secret-name policy.
        "git show HEAD:id_rsa".into(),
        "git show $(git rev-parse HEAD):id_rsa".into(),
        "git cat-file -p HEAD:id_rsa".into(),
        "git show :0:id_rsa".into(),
        "git show 'HEAD^{tree}:id_rsa'".into(),
        "git log -p origin/main:id_rsa".into(),
        // Codex 6: a physical change to a UNC place is unknown.
        "cd -P //fixture-host/share && cat auth.json".into(),
        // Fable 1: zsh's physical options and unread option words.
        "setopt chaselinks; cd alias/.. && cat auth.json".into(),
        "setopt CHASE_DOTS; cd alias/.. && cat auth.json".into(),
        "set -w; cd alias/.. && cat auth.json".into(),
        "set -o chase_links; cd alias/.. && cat auth.json".into(),
        "emulate -R zsh -o chaselinks; cd alias/.. && cat auth.json".into(),
        "unsetopt nochaselinks; cd alias/.. && cat auth.json".into(),
        "setopt frobnicate; cd alias/.. && cat auth.json".into(),
        // Fable 4: `pwd -P` prints the physical directory.
        "cd alias && cat \"$(pwd -P)/../auth.json\"".into(),
        "cd alias && cat \"`pwd -P`/../auth.json\"".into(),
        // Fable 06 Major 3: a reader under a program the guard does not
        // model takes the unknown-directory rule.
        format!("uv run --directory '{store}' cat auth.json"),
        format!("npm -C '{store}' exec -- cat auth.json"),
        format!("direnv exec '{store}' head auth.json"),
        "frobnicate --cwd x rg token auth.json".into(),
    ];
    for line in &refused {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "printf x > notes.txt; ruby -w tool.py",
        "git show HEAD:README.md",
        "git log --format=%H:%s",
        "git commit -m 'rotate:id_rsa'",
        "git remote add backup host:id_rsa",
        "set -euo pipefail; cd alias/.. && cat auth.json",
        "setopt nochaselinks; cd alias/.. && cat auth.json",
        "emulate -L zsh; cd alias/.. && cat auth.json",
        "cd alias && cat \"$(pwd -L)/../notes.md\"",
        "uv run cat notes.md",
        "uv run python tool.py notes.md",
        "grep -r cat sub",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if !line_allows(&out) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Fable review 07: a physical `cd` lands on the destination's
/// real path, so a later logical `cd ..` from a start reached through a
/// link moves from the link's target; a shell started with a physical
/// option runs its code physical. Each refusal allowed at `1f1605f99` in at
/// least one spelling; the controls stay allowed.
#[cfg(unix)]
#[test]
fn tsk1002_review07_physical_cd_and_shell_options_refuse() {
    let f = Fixture::new();
    let store = f.temp.path().join(".codex");
    std::fs::create_dir_all(store.join("child")).unwrap();
    std::fs::write(store.join("auth.json"), "planted fixture").unwrap();
    std::os::unix::fs::symlink(store.join("child"), f.linked.join("alias")).unwrap();
    std::fs::create_dir_all(f.linked.join("sub")).unwrap();
    std::os::unix::fs::symlink(store.join("child"), f.linked.join("sub/alias2")).unwrap();
    std::fs::create_dir_all(f.linked.join("visible")).unwrap();
    std::fs::write(f.linked.join("visible/note.txt"), "ordinary").unwrap();
    std::fs::write(f.linked.join("notes.md"), "ordinary").unwrap();
    let mut wrong = Vec::new();
    for line in [
        "cd alias && cd -P . && cd .. && cat auth.json",
        "cd alias; cd -P .; cd ..; cat auth.json",
        "cd alias && cd -P ./ && cd .. && cat auth.json",
        "cd alias && pushd -P . && cd .. && cat auth.json",
        "cd sub/alias2 && cd -P . && cd .. && cat auth.json",
        "cd alias && cd -LP . && cd .. && cat auth.json",
        "bash -P -c 'cd alias/.. && cat auth.json'",
        "bash -o physical -c 'cd alias/.. && cat auth.json'",
        "sh -P -c 'cd alias/.. && cat auth.json'",
        "zsh -w -c 'cd alias/.. && cat auth.json'",
        "zsh -o chaselinks -c 'cd alias/.. && cat auth.json'",
        "bash -ePc 'cd alias/.. && cat auth.json'",
        "zsh --chase-dots -c 'cd alias/.. && cat auth.json'",
        "zsh -X -c 'cd alias/.. && cat auth.json'",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "cd -P visible && cd .. && cat visible/note.txt",
        "cd -P sub && cd .. && cat notes.md",
        "bash -c 'cd alias/.. && cat auth.json'",
        "bash -e -o pipefail -c 'cd alias/.. && cat auth.json'",
        "bash --norc -c 'cd alias/.. && cat auth.json'",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 review 06 and Fable review 08: Git words whose role the
/// guard cannot prove are judged, and a list Git reads from stdin or a
/// file is read or refused. A separate value is text only when every option
/// before it is one the grammar knows; batch object names and stdin paths
/// are judged line by line; `git log` pathspecs are file operands. Each
/// refusal was allowed at `d6812159d`; the controls stay allowed.
#[test]
fn tsk1002_review06_git_roles_and_input_lists_refuse() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for line in [
        "git show --format -m HEAD:id_rsa",
        "git grep -e -m HEAD:id_rsa",
        "git log -S -m HEAD:id_rsa",
        "git show --author -m HEAD:id_rsa",
        "git log --output -S HEAD:id_rsa",
        "git log -p --find-object=HEAD:id_rsa",
        "git log -L1,2:id_rsa",
        "git log -p -- id_rsa",
        "git log --all -p -- id_rsa",
        "git log -p id_rsa",
        "git cat-file --batch <<< HEAD:id_rsa",
        "git cat-file --batch-command <<< 'contents HEAD:id_rsa'",
        "printf 'HEAD:id_rsa\\n' | git cat-file --batch",
        "git cat-file --batch='%(objectname)' <<< HEAD:id_rsa",
        "git cat-file --batch < objects.txt",
        "git rev-parse HEAD | git cat-file --batch",
        "git cat-file --batch-all-objects --batch",
        "git cat-file --batch --follow-symlinks <<< HEAD:README.md",
        "git hash-object -w --stdin-paths <<< copies/id_rsa",
        "git hash-object --stdin-paths < list.txt",
        "git add --pathspec-from-file=paths.txt",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "git show HEAD:README.md",
        "git show -m HEAD:README.md",
        "git show --format=fixture:id_rsa HEAD:README.md",
        "git show --pretty=format:%h:id_rsa HEAD",
        "git log -G 'key:id_rsa'",
        "git log -S id_rsa",
        "git log --grep id_rsa --author alice -p",
        "git log --format %H:%s",
        "git log -p -- README.md",
        "git cat-file --batch <<< HEAD:README.md",
        "git cat-file --batch-check <<< HEAD:id_rsa",
        "git rev-parse HEAD | git cat-file --batch-check",
        "git hash-object --stdin-paths <<< README.md",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 review 06 and Fable review 08: a shell construct the
/// evaluator does not fully model leaves its state unknown, and an unknown
/// state refuses what it could make secret. A `cd` inside a capture makes
/// what `pwd` prints there unknown; physical mode set through `SHELLOPTS`
/// reaches the nested shell; a physical `cd` with no operand resolves HOME
/// first; a glob in an unknown directory refuses; a shell running a file
/// the line wrote reads the exact body. Each refusal was allowed at
/// `d6812159d`; the controls stay allowed.
#[cfg(unix)]
#[test]
fn tsk1002_review08_unmodelled_shell_constructs_refuse() {
    let f = Fixture::new();
    let store = f.temp.path().join(".codex");
    std::fs::create_dir_all(store.join("child")).unwrap();
    std::fs::write(store.join("auth.json"), "planted fixture").unwrap();
    std::fs::write(store.join("notes.txt"), "planted fixture").unwrap();
    std::os::unix::fs::symlink(store.join("child"), f.linked.join("alias")).unwrap();
    std::fs::create_dir_all(f.linked.join("visible")).unwrap();
    std::fs::write(f.linked.join("visible/note.txt"), "ordinary").unwrap();
    let mut wrong = Vec::new();
    for line in [
        "cat \"$(cd alias && pwd)/../auth.json\"",
        "cat \"$(cd alias; pwd)/../auth.json\"",
        "cat \"$(pushd alias >/dev/null && pwd)/../auth.json\"",
        "cat `cd alias && pwd`/../auth.json",
        "cd \"$(cd alias && pwd -P)/..\" && cat auth.json",
        "cd \"$(cd alias && pwd -P)\" && cd .. && cat auth.json",
        "SHELLOPTS=braceexpand:physical bash -c 'cd alias/.. && cat auth.json'",
        "export SHELLOPTS=physical; bash -c 'cd alias/.. && cat auth.json'",
        "env SHELLOPTS=physical bash <<< 'cd alias/.. && cat auth.json'",
        "echo 'cd alias/.. && cat auth.json' | env SHELLOPTS=physical bash",
        "HOME=alias; cd -P && cd .. && cat auth.json",
        "pushd alias; pushd ..; pushd -P; cd ..; cat auth.json",
        "cd -P alias/..; cat notes*.txt",
        "cd -P alias/..; cat note[s].txt",
        "printf '%s\\n' 'cat copies/id_rsa' > s.sh; sh s.sh",
        "printf '%s\\n' 'cat copies/id_rsa' > s.sh; source s.sh",
        "printf '%s\\n' 'cat copies/id_rsa' > s.sh; . ./s.sh",
        "echo 'cat copies/id_rsa' > s.sh; zsh s.sh",
        "printf '%s\\n' 'cd alias/.. && cat auth.json' > s.sh; bash -P s.sh",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "cat \"$(pwd)/visible/note.txt\"",
        "D=$(cd visible && pwd); cat visible/note.txt",
        "env SHELLOPTS=braceexpand bash -c 'cd visible && cat note.txt'",
        "HOME=visible; cd -P; cat note.txt",
        "cat visible/*.txt",
        "printf x > s.sh; bash s.sh",
        "printf 'echo x' > run.sh; sh run.sh",
        "zsh --no-rcs -c 'cd alias/.. && cat auth.json'",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if !line_allows(&out) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Codex review 07: a Git command is cleared only in a form the
/// guard parses completely. An option is resolved by Git's unique-prefix
/// rule against the command's complete list; a path list on stdin is read
/// in Git's quoting; every command's operands may name an object unless it
/// is proven to take text; stdin a command may read names from is read
/// when literal and refused otherwise; a pathspec pattern Git expands
/// against the tree refuses when it could select a secret name. Each
/// refusal was allowed at `a2e3efd57`; the controls stay allowed.
#[test]
fn tsk1002_codex07_git_forms_are_parsed_completely() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for line in [
        "git cat-file --batch-com <<< 'contents HEAD:id_rsa'",
        "git cat-file --batch-c <<< 'contents HEAD:id_rsa'",
        "git hash-object --stdin-p <<< copies/id_rsa",
        "git cat-file --batch --follow-sym <<< HEAD:README.md",
        "git cat-file --unknown-option --batch-check <<< HEAD:README.md",
        "git add --pathspec-from=paths.txt",
        "git hash-object --stdin-paths <<< '\"id_rsa\"'",
        "git hash-object --stdin-paths <<< '\"copies/id\\137rsa\"'",
        "git hash-object --stdin-paths <<< '\"unterminated'",
        "git update-index --add --stdin <<< '\"copies/id_rsa\"'",
        "git add --pathspec-from-file=- <<< '\"copies/id_rsa\"'",
        "git unpack-file HEAD:id_rsa",
        "git tag leak HEAD:id_rsa",
        "git update-ref refs/leak HEAD:id_rsa",
        "git rev-list --objects --stdin <<< HEAD:id_rsa",
        "git log --stdin -p <<< HEAD:id_rsa",
        "git pack-objects --stdout <<< HEAD:id_rsa",
        "git update-ref --stdin <<< 'create refs/leak HEAD:id_rsa'",
        "cat list.txt | git update-index --stdin",
        "git ls-files | git commit --pathspec-from-file=- -m x",
        "git cat-file --batch-command <<< 'mystery HEAD:id_rsa'",
        "git log -p -- 'id_rs?'",
        "git log -p -- ':(glob)**/id_*'",
        "git show HEAD -- '*_rsa'",
        "git log -p -- ':(top)id_rsa'",
        "git log -p -- ':(attr:secret)'",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "git hash-object --stdin-paths <<< '\"README.md\"'",
        "git unpack-file HEAD:README.md",
        "git commit -m 'rotate:id_rsa'",
        "git rev-list --stdin <<< HEAD",
        "printf 'fix: rotate keys\\n' | git commit -F -",
        "cat fix.patch | git apply",
        "git ls-files | git check-attr --stdin -a",
        "git cat-file --batch-command <<< 'info HEAD:id_rsa'",
        "git cat-file --batch-check <<< HEAD:id_rsa",
        "git rev-parse HEAD | git cat-file --batch-check",
        "git log -p -- README.md",
        "git fetch origin 'refs/heads/*:refs/remotes/origin/*'",
        "git tag -l 'v*'",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Codex review 08 and Fable review 10, one test per class:
/// exclusions never narrow a read and alone select the whole tree; pathspec
/// magic applies only to a command's pathspec operands; pathspecs on stdin
/// meet the argv rules, read in the record format Git uses; a Git list on
/// stdin is read only from a literal input, so a descriptor an earlier
/// construct rebinds refuses; and stdin a command does not read never
/// refuses it. Each refusal was allowed at `e2e350afd` and each allowed
/// control there refused or still allows.
#[test]
fn tsk1002_codex08_git_selection_and_stdin_classes() {
    let f = Fixture::new();
    std::fs::write(f.linked.join("list.txt"), "HEAD:id_rsa\n").unwrap();
    let mut wrong = Vec::new();
    for line in [
        // Exclusions alone, in argv and on stdin.
        "git log -p -- ':!README.md'",
        "git grep needle -- ':(exclude)README.md'",
        "git add ':!README.md'",
        "git diff -- ':^docs'",
        "git add --pathspec-from-file=- <<< ':!README.md'",
        // Pathspecs on stdin meet the argv rules.
        "git add --pathspec-from-file=- <<< ':(icase)ID_RSA'",
        "git add --pathspec-from-file=- <<< ':(glob)**/id_*'",
        "git add --pathspec-from-file=- <<< ':(top)id_rsa'",
        "git rm --cached --pathspec-from-file=- <<< 'id_rs?'",
        "printf '%s\\n' '\"id_rsa\"' | git add --pathspec-from-file=-",
        // A list on stdin the line rebinds or does not give.
        "exec < list.txt; git cat-file --batch",
        "exec 0< list.txt; git update-index --stdin",
        "{ git cat-file --batch; } < list.txt",
        "while read x; do git cat-file --batch; done < list.txt",
        "git cat-file --batch",
        "git hash-object --stdin-paths",
        "git log -p -- README.md ':!docs'",
        "git add src ':!src/x'",
        "printf '%s\\0' '\"id_rsa\"' | git add --pathspec-from-file=- --pathspec-file-nul",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "git add --pathspec-from-file=- <<< 'README.md'",
        // Stdin a command does not read.
        "git status </dev/null",
        "true | git status",
        "yes | git add -p",
        "git log --oneline -3 </dev/null",
        "git show HEAD:README.md </dev/null",
        "exec < list.txt; git status",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Codex review 08 B3: a word spelled as pathspec magic refuses
/// in any role, a file-name operand included. `hash-object` opens
/// `:(exclude)link` as a file, which a link into a store makes a secret
/// read (renamed after Grok security review 01 N1).
#[cfg(unix)]
#[test]
fn tsk1002_codex08_pathspec_magic_refuses_in_every_role() {
    let f = Fixture::new();
    let store = f.temp.path().join(".codex");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("auth.json"), "planted fixture").unwrap();
    std::os::unix::fs::symlink(store.join("auth.json"), f.linked.join(":(exclude)link")).unwrap();
    for line in [
        "git hash-object -- ':(exclude)link'",
        "git hash-object ':(exclude)link'",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        assert_eq!(out.status.code(), Some(2), "{line}: {out:?}");
    }
}

/// TSK-1002 Codex review 09, one test per class, each removing a reading
/// the guard could not make sound: pathspec magic in any Git operand or
/// option value refuses, whatever role Git gives the word; a NUL-separated
/// Git list refuses; a share, verbatim or device spelling in a Git call
/// refuses before any lookup, on every platform. Each refusal was allowed
/// at `5ba68cd5b`, except the share forms, which refused there on Windows
/// only after a lookup could start.
#[test]
fn tsk1002_codex09_unproven_git_readings_refuse() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for line in [
        "git diff --no-index -- ':(exclude)link' README.md",
        "git commit -F ':(exclude)link' -- README.md",
        "git add --chmod +x ':!README.md'",
        "git hash-object --path=':(exclude)x' README.md",
        "git show ':/fix bug'",
        "git log -p -- ':(top)README.md'",
        "git log -p -- ':^docs' README.md",
        "git cat-file --batch -Z <<< 'HEAD:README.md'",
        "printf 'HEAD:README.md\\0' | git cat-file -z --batch",
        "git update-index -z --stdin <<< README.md",
        "git update-ref -z --stdin <<< 'update refs/x HEAD'",
        "git -C '//fixture-host/fixture-share' fixture-alias",
        "git -C '\\\\?\\C:\\fixture' fixture-alias",
        "git --git-dir='\\\\.\\C:\\fixture\\.git' status",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if !line_refuses(&out) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "git ls-files -- 'src/*'",
        "git cat-file -z --batch-check <<< HEAD:README.md",
        "git push origin :old-branch",
        "git show :README.md",
        "git diff -- README.md",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    let out = f.command(
        &f.linked,
        "exec-guard",
        "git -C '\\\\?\\C:\\fixture' fixture-alias",
    );
    let message = String::from_utf8_lossy(&out.stderr);
    if !message.contains("share, verbatim or device") {
        wrong.push(format!("namespace message: {message}"));
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Codex review 10 and Fable review 12, one test per class:
/// `status` patterns are judged in every mode, since `-v` prints changes,
/// while `ls-files` prints no content in any mode; pathspec magic refuses
/// in a short option's attached value as in a separate one; a share,
/// verbatim or device spelling refuses in any word or value of a Git line,
/// a `-c` setting and an environment assignment included; a `GIT_*`
/// variable the line sets that the guard has not classified refuses; and
/// the role-free magic rule refuses a search text that begins with magic
/// (Fable 12's accepted over-refusal), while a variable named in search
/// text does not (Fable 13). Each refusal except the separate-value and
/// plain namespace forms was allowed at `f0146c495`.
#[test]
fn tsk1002_codex10_git_modes_values_and_environment() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for line in [
        "git status -- 'src/*'",
        "git status -v -- 'src/*'",
        "git status -vv -- 'src/*'",
        "git status --verbose -- 'src/*'",
        "git commit -m':!message'",
        "git commit -m ':!message'",
        "git -c include.path=//fixture-host/fixture-share/config fixture-alias",
        "git -cinclude.path=//fixture-host/fixture-share/config status",
        "GIT_CONFIG_VALUE_0=//fixture-host/fixture-share git status",
        "GIT_WORK_TREE=/tmp git add README.md",
        "GIT_INDEX_FILE=/tmp/index git show :README.md",
        "export GIT_CONFIG_COUNT=1; git status",
        "GIT_TRACE=/tmp/trace git status",
        "env GIT_NAMESPACE=x git log -1",
        "git grep '://'",
        "git log --grep=':/'",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "git ls-files -s -- 'src/*'",
        "git status",
        "git status -v",
        "GIT_PAGER=cat git log -1",
        "GIT_DIR=.git git status",
        "git commit -m 'fix: parse urls'",
        "git grep 'https://' src",
        "git grep GIT_WORK_TREE",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    for hook in ["exec-guard", "git-guard"] {
        let out = f.command(
            &f.linked,
            hook,
            "git -c include.path=//fixture-host/fixture-share/config fixture-alias",
        );
        let message = String::from_utf8_lossy(&out.stderr);
        if !line_refuses(&out) || !message.contains("share, verbatim or device") {
            wrong.push(format!("{hook} include share: {message}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Codex review 11 and Fable review 13: a Git directory or work
/// tree the line sets must be the repository Git would use without it, so
/// a store moved in as the work tree refuses; a program a `GIT_*` variable
/// names is judged as a command; every `status` operand is judged; a
/// multibyte message does not stop the guard; a variable named in text,
/// and a search pattern that looks like an id, do not refuse. Every refusal was
/// allowed at `146e3ca0e`, and the first two controls refused or failed.
#[test]
fn tsk1002_codex11_work_tree_programs_status_and_options() {
    let f = Fixture::new();
    let ssh = f.temp.path().join(".ssh");
    std::fs::create_dir_all(&ssh).unwrap();
    std::fs::write(ssh.join("id_rsa"), "inert fixture\n").unwrap();
    let ssh = shell_path(&ssh);
    let root = shell_path(&f.root);
    let mut wrong = Vec::new();
    // Secret reads are exec-guard's rule; both hooks run on every call.
    for line in [
        format!("git --work-tree={ssh} add -A && git diff --cached"),
        format!("git -C {ssh} --git-dir={root}/.git add -A"),
        format!("cd {ssh} && git --git-dir={root}/.git add -A"),
        format!("GIT_EXTERNAL_DIFF='cat {ssh}/id_rsa' git diff HEAD"),
        format!("GIT_EDITOR='cat {ssh}/id_rsa' git commit --allow-empty"),
        "git status -vv -- id_rsa".to_string(),
        "GIT_EXEC_PATH=/tmp git status".to_string(),
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", &line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "git commit -m '-é'",
        "git commit -m 'docs: note GIT_WORK_TREE'",
        "git grep -n cafe",
        "GIT_PAGER=cat git log -1",
        "GIT_EDITOR=true git commit --allow-empty -m x",
        "GIT_DIR=.git git status",
        "GIT_LFS_SKIP_SMUDGE=1 git status",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Fable review 13: the alternate object store lists are Git
/// enforcement state like refs, hooks and config, so writing them refuses
/// from the checkout and from a linked worktree, through the shell and the
/// edit tool; reading them stays allowed. Each write was allowed at
/// `d88385639`.
#[test]
fn tsk1002_alternates_writes_refuse() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    let root = shell_path(&f.root);
    for (cwd, line) in [
        (
            &f.root,
            "printf '/tmp/x\\n' > .git/objects/info/alternates".to_string(),
        ),
        (
            &f.root,
            "echo x >> .git/objects/info/http-alternates".to_string(),
        ),
        (
            &f.linked,
            format!("printf '/tmp/x\\n' > {root}/.git/objects/info/alternates"),
        ),
    ] {
        let out = f.command(cwd, "git-guard", &line);
        let message = String::from_utf8_lossy(&out.stderr);
        if !line_refuses(&out) || !message.contains("git.hook_integrity") {
            wrong.push(format!("allowed: {line}: {message}"));
        }
    }
    let payload = serde_json::json!({"tool_name": "Write", "tool_input": {
        "file_path": f.root.join(".git/objects/info/alternates"), "content": "/tmp/x\n"},
        "cwd": f.root})
    .to_string();
    let out = run_with_stdin(
        codeflow()
            .args(["hook", "edit-guard"])
            .current_dir(&f.root)
            .env("HOME", f.temp.path()),
        &payload,
    );
    if !line_refuses(&out) {
        wrong.push(format!("edit allowed: {out:?}"));
    }
    for hook in ["git-guard", "exec-guard"] {
        let out = f.command(&f.root, hook, "cat .git/objects/info/alternates");
        if out.status.code() != Some(0) {
            wrong.push(format!("{hook} refused the read: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Codex review 12 and Fable review 14: a command word or a
/// program value Git runs must resolve to literal text. One held in a
/// variable is judged by what the line assigns it; one the guard cannot
/// resolve (outside text, an export with no value shown, a name set by
/// `printf -v`) refuses as cannot-verify. `EDITOR`, `VISUAL` and `PAGER`
/// are judged like their `GIT_*` names, a substitution after a spelled
/// store directory is judged as the whole word, and `--exec-path=DIR`
/// refuses like `GIT_EXEC_PATH`. Only words in assignment position assign,
/// so text that looks like `NAME=value` in a message or a search does not
/// refuse. Every refusal here was allowed at `409de0b2e` and both
/// assignment-shaped controls refused there.
#[test]
fn tsk1002_review12_program_words_and_values() {
    let f = Fixture::new();
    let ssh = f.temp.path().join(".ssh");
    let codex = f.temp.path().join(".codex");
    std::fs::create_dir_all(&ssh).unwrap();
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(ssh.join("id_rsa"), "inert fixture\n").unwrap();
    std::fs::write(codex.join("auth.json"), "{}\n").unwrap();
    let key = format!("{}/id_rsa", shell_path(&ssh));
    let mut wrong = Vec::new();
    // Secret reads are exec-guard's rule.
    for line in [
        format!("E='cat {key}'; GIT_EDITOR=\"$E\" git commit --allow-empty"),
        format!("E='cat {key}'; export GIT_EXTERNAL_DIFF=\"$E\"; git diff HEAD"),
        format!("E='cat {key}'; env GIT_PAGER=\"$E\" git log -1"),
        "GIT_PAGER=\"$UNSET_FIXTURE_VALUE\" git log -1".to_string(),
        "export GIT_PAGER; git log -1".to_string(),
        format!("printf -v GIT_PAGER %s 'cat {key}'; export GIT_PAGER; git log -1"),
        format!("EDITOR='cat {key}' git commit --allow-empty"),
        format!("VISUAL='cat {key}' git commit --allow-empty"),
        format!("PAGER='cat {key}' git log -1"),
        format!("P=\"cat {key}\"; $P"),
        format!("P=\"cat {key}\"; command $P"),
        format!("$UNSET_FIXTURE_PROGRAM {key}"),
        "cat ~/.codex/$(echo auth).json".to_string(),
        "git --exec-path=/tmp log -1".to_string(),
    ] {
        let out = f.command(&f.linked, "exec-guard", &line);
        let message = String::from_utf8_lossy(&out.stderr);
        if !line_refuses(&out) || !message.contains("security.secret_reads") {
            wrong.push(format!("exec-guard allowed: {line}: {message}"));
        }
    }
    // A program Git runs may write enforcement files: git-guard's rule.
    for line in [
        "P='rm -rf .git/hooks'; GIT_EDITOR=\"$P\" git commit --allow-empty",
        "GIT_EDITOR=\"$UNSET_FIXTURE_VALUE\" git commit --allow-empty",
    ] {
        let out = f.command(&f.linked, "git-guard", line);
        let message = String::from_utf8_lossy(&out.stderr);
        if !line_refuses(&out) || !message.contains("git.hook_integrity") {
            wrong.push(format!("git-guard allowed: {line}: {message}"));
        }
    }
    for line in [
        "git commit -m 'GIT_EXEC_PATH=fixture'",
        "git grep 'GIT_WORK_TREE=fixture'",
        "P=ls; $P",
        "P=cat; GIT_PAGER=\"$P\" git log -1",
        "EDITOR=true git commit --allow-empty -m x",
        "cat docs/$(echo notes).md",
        "unset PAGER; git log -1",
    ] {
        for hook in ["git-guard", "exec-guard"] {
            let out = f.command(&f.linked, hook, line);
            if !line_allows(&out) {
                wrong.push(format!("{hook} refused: {line}: {out:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002, operator direction 2026-10-29: content already committed to
/// Git's object store is outside the text guard's promise (a one-time
/// full-history secret scan handles it; the commit-time and hosted secret
/// scans stop new commits), so a Git object named by id, tag or peel is
/// allowed again as it was before the object-id rule. The checks on the
/// paths a command names, on writing working-tree files into the store, and
/// on a Git directory that is not the repository's own stay.
#[test]
fn tsk1002_committed_content_is_outside_the_promise() {
    let f = Fixture::new();
    // The blob of the fixture's `README.md` ("a\n").
    let blob = "78981922613b2afb6025042ff6bd878ac1994e85";
    git(&f.root, &["tag", "v-blob", blob]);
    let mut wrong = Vec::new();
    for line in [
        format!("git cat-file -p {blob}"),
        format!("git show {}", &blob[..10]),
        "git show v-blob".to_string(),
        format!("git cat-file --batch <<< {blob}"),
        format!("git update-index --add --cacheinfo 100644,{blob},notes.txt"),
        format!("printf '100644 blob {blob}\\tnotes.txt\\n' | git mktree"),
        "git show HEAD --stat".to_string(),
        "git cat-file -p HEAD:README.md".to_string(),
    ] {
        let out = f.command(&f.linked, "exec-guard", &line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    for line in [
        "git show HEAD:id_rsa",
        "git cat-file --batch <<< HEAD:.ssh/id_rsa",
        "git log -p -- id_rsa",
        "git add id_rsa",
        "GIT_DIR=../other/.git git show main",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Each refusal holds on the guard whose rule it is (secret reads on
/// exec-guard, enforcement writes on git-guard), so the pair of guards
/// refuses; each control passes on both.
fn assert_pair(f: &Fixture, refused: &[String], allowed: &[String]) {
    let mut wrong = Vec::new();
    for line in refused {
        let outs: Vec<Output> = ["git-guard", "exec-guard"]
            .iter()
            .map(|hook| f.command(&f.linked, hook, line))
            .collect();
        if outs.iter().all(|out| !line_refuses(out)) {
            wrong.push(format!("both guards allowed: {line}"));
        }
        if outs
            .iter()
            .any(|out| !matches!(out.status.code(), Some(0 | 2)))
        {
            wrong.push(format!("a guard failed open or crashed: {line}: {outs:?}"));
        }
    }
    for line in allowed {
        for hook in ["git-guard", "exec-guard"] {
            let out = f.command(&f.linked, hook, line);
            if !line_allows(&out) {
                let err = String::from_utf8_lossy(&out.stderr);
                wrong.push(format!("{hook} refused: {line}: {err}"));
            }
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Codex review 13 and Fable review 15: a program value, or a
/// command Git takes as an operand, is judged in the directory the program
/// runs in, with the line's links; a relative operand of `git -C DIR` is
/// read from DIR; `find` gives its command every path under its starts; a
/// command-local `CDPATH` moves `cd`; a Git call that stages files it does
/// not name is judged by them; and words that only name a program variable
/// as data are text.
#[test]
#[allow(clippy::too_many_lines)] // One case list per class of the review round.
fn tsk1002_review13_programs_run_where_git_runs_them() {
    let f = Fixture::new();
    let home = f.root.parent().unwrap().to_path_buf();
    let codex = home.join(".codex");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(codex.join("auth.json"), "{}\n").unwrap();
    let home = shell_path(&home);
    let refused: Vec<String> = [
        // A program value in the Git call's directory and link state.
        "GIT_EXTERNAL_DIFF='cat ../.codex/auth.json' git -C ../.. diff HEAD",
        "cd ../.. && GIT_EXTERNAL_DIFF='cat ../.codex/auth.json' git diff HEAD",
        "export GIT_EXTERNAL_DIFF='cat ../.codex/auth.json'; cd ../..; git diff HEAD",
        "GIT_PAGER='cat ../.codex/auth.json' git -C ../.. log -1",
        "GIT_PAGER='cat .codex/auth.json' git -C \"$UNSET_FIXTURE_DIR\" log -1",
        // A program value before any program, which may run Git.
        "GIT_EXTERNAL_DIFF='cat ~/.codex/auth.json' cargo test",
        "GIT_EXTERNAL_DIFF='cat ~/.codex/auth.json' lazygit",
        "env GIT_SSH_COMMAND='cat ~/.codex/auth.json' make",
        "read -r EDITOR; cargo test",
        "echo \"${PAGER:=cat ~/.codex/auth.json}\"; man ls",
        // A relative operand after `git -C`.
        "git -C ~ diff --no-index /dev/null .codex/auth.json",
        "git -C ~ add -f .codex/auth.json",
        "git -C ~/.codex hash-object auth.json",
        // A `find` walker rooted in a store.
        "find ~/.codex -type f -exec cat {} +",
        "find ~/.codex -type f -exec cat {} \\;",
        "find ~/.codex -type f -execdir cat {} +",
        "find ~/.codex -type f | xargs cat",
        // A command-local CDPATH.
        "CDPATH=~ cd .codex; cat auth.json",
        "CDPATH=~ pushd .codex; cat auth.json",
        "shopt -s cdable_vars; X=~/.codex; cd X; cat auth.json",
        // Staging a secret-named file without naming it.
        "git add copies",
        "git add .",
        "git add -A",
        "git stash -u",
        // Enforcement-file writers.
        "git checkout main -- .claude/settings.json",
        "git restore --source=HEAD~ .claude/settings.json",
        "git apply --directory=.claude fixture.patch",
        "sort -o .claude/settings.json /dev/null",
        "sort --output=.claude/settings.json /dev/null",
        "shuf -o .claude/settings.json /dev/null",
        "awk -i inplace 1 .claude/settings.json",
        "echo x | sponge .claude/settings.json",
        "dos2unix .claude/settings.json",
        "gzip .claude/settings.json",
        "uniq README.md .claude/settings.json",
        "split -b1 /dev/null .claude/",
        // Git operand commands (operator decision 2026-10-29).
        "git rebase -x 'cat ~/.codex/auth.json' HEAD~1",
        "git rebase --exec='cat ~/.codex/auth.json' HEAD~1",
        "git bisect run cat ~/.codex/auth.json",
        "git bisect run sh -c 'cat ~/.codex/auth.json'",
        "git filter-branch --tree-filter 'cat ~/.codex/auth.json' HEAD",
        "git filter-branch --msg-filter='cat ~/.codex/auth.json' HEAD",
        "git difftool -y -x 'cat ~/.codex/auth.json'",
        "git difftool --extcmd='cat ~/.codex/auth.json'",
        "git -c mergetool.fx.cmd='cat ~/.codex/auth.json' mergetool -t fx",
        "git mergetool -t configured",
        "git -c core.pager='cat ~/.codex/auth.json' log -1",
        "git -c core.editor='cat ~/.codex/auth.json' commit",
        "git -c diff.external='cat ~/.codex/auth.json' diff",
        "git -c 'alias.y=!cat ~/.codex/auth.json' y",
        "git --config-env=core.pager=FIXTURE_PAGER log -1",
        "git send-email --to-cmd='cat ~/.codex/auth.json' x.patch",
        "git config core.pager 'cat ~/.codex/auth.json'; git log -1",
        "git config filter.x.smudge 'cat ~/.codex/auth.json'",
        "git clone -u 'cat ~/.codex/auth.json' ../.. copy",
        "git grep -O'cat ~/.codex/auth.json' needle",
        "git clone 'ext::sh -c cat% ~/.codex/auth.json' copy",
        "git -c core.pager='rm -rf .git/hooks' log -1",
        "git rebase -x \"$UNSET_FIXTURE_COMMAND\" HEAD~1",
    ]
    .iter()
    .map(ToString::to_string)
    .chain([
        format!("ln -s {home}/.codex fixture-link; GIT_EXTERNAL_DIFF='cat fixture-link/auth.json' git diff HEAD"),
        format!("git -C {home} hash-object .codex/auth.json"),
    ])
    .collect();
    let allowed: Vec<String> = [
        "GIT_PAGER=cat git log -1",
        "GIT_PAGER='less -R' git -C ../.. log -1",
        "GIT_EXTERNAL_DIFF='cat README.md' git diff HEAD",
        "GIT_PAGER=cat cargo test",
        "EDITOR=vim cargo test",
        "git -C .. log -1 -- README.md",
        "find clean -type f -exec cat {} +",
        "find clean -name '*.md' -exec grep -l a {} +",
        "cd clean; cat notes.md",
        "git add clean",
        "git add -u",
        "git checkout main -- README.md",
        "git restore README.md",
        "sort -o out.txt README.md",
        "awk 1 .claude/settings.json",
        "git rebase -x 'cargo test' HEAD~1",
        "git bisect run cargo test",
        "git submodule foreach 'echo $name'",
        "git difftool -y -x 'diff -u'",
        "git -c core.pager=cat log -1",
        "git -c color.ui=false log -1",
        "git config core.pager 'less -R'",
        "git config user.name 'A Person'",
        "git config --get core.pager",
        "echo EDITOR; git status",
        "printf '%s\\n' 'EDITOR=vim'; git status",
        "echo GIT_PAGER; git status",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    std::fs::create_dir_all(f.linked.join("copies")).unwrap();
    std::fs::write(f.linked.join("copies/id_rsa"), "inert fixture\n").unwrap();
    std::fs::create_dir_all(f.linked.join("clean")).unwrap();
    std::fs::write(f.linked.join("clean/notes.md"), "a\n").unwrap();
    git(
        &f.root,
        &[
            "config",
            "mergetool.configured.cmd",
            &format!("cat {home}/.codex/auth.json"),
        ],
    );
    assert_pair(&f, &refused, &allowed);
    // `submodule foreach` runs its command in each checked-out submodule,
    // judged there, and refuses when an earlier command on the line may
    // change which submodules are checked out.
    target_journey_in(&f, "submodule", "native");
    let mut wrong = Vec::new();
    for line in [
        "git submodule foreach 'cat ~/.codex/auth.json'",
        // From the submodule `sub`, two levels up is the home.
        "git submodule foreach 'cat ../../.codex/auth.json'",
        "git submodule foreach --recursive 'cat ~/.codex/auth.json'",
        "git submodule update --init && git submodule foreach 'echo $name'",
        "make setup; git submodule foreach 'echo $name'",
        "printf x > .gitmodules && git submodule foreach 'echo $name'",
    ] {
        let outs: Vec<Output> = ["git-guard", "exec-guard"]
            .iter()
            .map(|hook| f.command(&f.root, hook, line))
            .collect();
        if outs.iter().all(|out| !line_refuses(out)) {
            wrong.push(format!("both guards allowed: {line}"));
        }
    }
    // Under the strict default the body `echo $name` takes the strict rule's
    // own finding (TSK-397 Grok review 01); `line_allows` still fails a
    // refusal by any of the line's rules.
    for line in [
        "git submodule foreach 'echo $name'",
        "cd sub && git submodule foreach 'git status --short'",
    ] {
        for hook in ["git-guard", "exec-guard"] {
            let out = f.command(&f.root, hook, line);
            if !line_allows(&out) {
                let err = String::from_utf8_lossy(&out.stderr);
                wrong.push(format!("{hook} refused: {line}: {err}"));
            }
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Fable review 16: a caret revision is a revision, not a glob
/// that may name a secret; `fd` hands every path under its roots to the
/// command it runs, as `find -exec` does; and a zsh array prefix on `cd`
/// may set `cdpath`, as a `CDPATH=` prefix does. Grok security review 01
/// M1: `GIT_PROXY_COMMAND` and `GIT_DIFFTOOL_EXTCMD` are judged as
/// commands before any program, like the other catalog variables.
#[test]
fn tsk1002_review16_carets_fd_walkers_and_cdpath_arrays() {
    let f = Fixture::new();
    let home = f.root.parent().unwrap().to_path_buf();
    let codex = home.join(".codex");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(codex.join("auth.json"), "{}\n").unwrap();
    std::fs::create_dir_all(f.linked.join("clean")).unwrap();
    std::fs::write(f.linked.join("clean/notes.md"), "a\n").unwrap();
    std::fs::create_dir_all(f.linked.join("copies")).unwrap();
    std::fs::write(f.linked.join("copies/id_rsa"), "inert fixture\n").unwrap();
    let refused: Vec<String> = [
        "cat copies/id^",
        "cat copies/^README.md",
        "fd auth ~/.codex -x cat",
        "fd . ~/.codex -x cat",
        "fd -t f . ~/.codex --exec cat",
        "fd . ~/.codex -X cat",
        "fdfind . ~/.codex -x cat",
        "fd . --search-path ~/.codex -x cat",
        "fd -L . clean -x cat",
        "fd --mystery . clean -x cat",
        "cd ~ && fd auth -x cat",
        // `fd` with an exec option refuses in any directory (TSK-1490).
        "fd . clean -x cat",
        "fd -e md . clean -x wc -l",
        "cdpath=(~) cd .codex; cat auth.json",
        "cdpath=($HOME) cd .codex; cat auth.json",
        "cdpath=(~ /tmp) cd .codex; cat auth.json",
        "cdpath=(~) pushd .codex; cat auth.json",
        // Grok security review 01 M1: every program variable the runner
        // catalog lists is judged before any program.
        "GIT_PROXY_COMMAND='cat ~/.codex/auth.json' lazygit",
        "GIT_PROXY_COMMAND='cat ~/.codex/auth.json' cargo test",
        "GIT_DIFFTOOL_EXTCMD='cat ~/.codex/auth.json' lazygit",
        "export GIT_PROXY_COMMAND='cat ~/.codex/auth.json'; cargo test",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let allowed: Vec<String> = [
        "git log HEAD^",
        "git log -1 HEAD^",
        "git show main^",
        "git show main^ --stat",
        "git diff main^ main",
        "git diff HEAD^ -- README.md",
        "git log main^..main",
        "git rebase -i HEAD^",
        "git show HEAD^:README.md",
        "git log HEAD^^",
        "git log HEAD^2",
        "git show HEAD^!",
        "git log HEAD^@",
        "git log HEAD~^",
        "git show main^0",
        "git checkout HEAD^",
        "fd notes",
        "cd clean; cat notes.md",
        "GIT_PROXY_COMMAND=connect cargo test",
        "GIT_DIFFTOOL_EXTCMD='diff -u' git difftool -y",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_pair(&f, &refused, &allowed);
}

/// TSK-1002 Fable review 17 and Grok security review 02: a value attached
/// to an `fd` exec option is the command it runs; `BROWSER` and
/// `MANPAGER` are program variables; a leading `^` matches the names of
/// its one directory; and a backup copy of a named home secret is secret.
#[test]
fn tsk1002_review17_fd_values_help_programs_carets_and_backups() {
    let f = Fixture::new();
    let home = f.root.parent().unwrap().to_path_buf();
    let codex = home.join(".codex");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(codex.join("auth.json"), "{}\n").unwrap();
    std::fs::create_dir_all(f.linked.join("clean")).unwrap();
    std::fs::write(f.linked.join("clean/notes.md"), "a\n").unwrap();
    let refused: Vec<String> = [
        "fd . ~/.codex --exec=cat",
        "fd --exec=cat . ~/.codex",
        "fd . ~/.codex --exec-batch=cat",
        "fd . ~/.codex -x=cat",
        "fd . ~/.codex -xless",
        "fd . ~/.codex -xjq",
        "fdfind . ~/.codex --exec=cat",
        "fd auth ~/.codex --exec=cat",
        "fd . ~/.codex --exec=",
        "BROWSER='cat ~/.codex/auth.json' git help --web",
        "BROWSER='cat ~/.codex/auth.json' git web--browse https://example.test",
        "MANPAGER='cat ~/.codex/auth.json' git help",
        "MANPAGER='cat ~/.codex/auth.json' man git",
        "cd ~/.codex && cat ^x",
        "cat ~/.codex/auth.json~",
        "cat ~/.codex/auth.json.bak",
        "cat ~/.codex/.auth.json.swp",
        "cd ~/.codex && cat auth.json.orig",
        // Fable review 18: a backup of an any-depth name rule (`**/.netrc`).
        "cat ~/.netrc.bak",
        "cat copies/.netrc.bak",
        "cat copies/.netrc~",
        // Security review 03: a home parameter before a zsh caret, and an
        // `fd` exec that is only a launcher.
        "cat $HOME/.codex/^",
        "cat ${HOME}/.codex/^",
        "cat $HOME/.codex/auth^",
        "fd . ~/.codex --exec=env",
        "fd . ~/.codex -x env",
        "fd . ~/.codex -x nice",
        // `fd` with an exec option is a runner the guards keep no grammar
        // for, so it refuses whatever directory it searches (TSK-1490).
        "fd . clean -x cat",
        "fd . clean --exec=cat",
        "fd -e md . clean -xwc",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let allowed: Vec<String> = [
        "fd . clean",
        "MANPAGER=less git help",
        "BROWSER=open git help --web",
        "cd clean && git rev-list ^main HEAD",
        "cd clean && git rev-list ^main",
        "cd clean && grep -n ^foo notes.md",
        "cat clean/^x",
        "git log '^main' HEAD",
        "cat ~/.codex/config.toml",
        "cat clean/.netrc-notes",
        "cat \"$HOME/.codex/^\"",
        "git log HEAD^",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_pair(&f, &refused, &allowed);
    let out = f.command(&f.linked, "exec-guard", "fd . ~/.codex --exec=cat");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("`fd` gives a command"), "{err}");
    // A leading `^` handed to a Git call that runs a configured program
    // may expand to an option-like name, so it stays refused, with a
    // message to quote it. The fixture configures that program itself:
    // without one the runner reader has nothing to judge. The isolation in
    // `host_isolation.rs` removes the host's `PAGER` and `GIT_PAGER`, which
    // supplied the program on a developer host and not on a hosted runner
    // (run 41026268442), and removes the host's configuration; it cannot
    // supply the program the test needs (TSK-1084).
    git(&f.root, &["config", "core.pager", "less"]);
    let out = f.command(&f.linked, "git-guard", "cd clean && git log ^main HEAD");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.code() == Some(2) && err.contains("quote it when it is a revision"),
        "{err}"
    );
}

/// TSK-1002 Codex review 07: a Git alias is judged by its expansion, the
/// way Git prepends its value, so a `--batch` reader or an object path
/// behind an alias refuses as it does spelled out; a case-insensitive
/// pathspec refuses. Ordinary aliases and `-C` stay allowed.
#[test]
fn tsk1002_codex07_aliases_are_judged_by_expansion() {
    let f = Fixture::new();
    for (name, value) in [
        ("alias.zshow", "show"),
        ("alias.zcat", "cat-file"),
        ("alias.zst", "status"),
        ("alias.zchain", "zshow"),
    ] {
        git(&f.root, &["config", name, value]);
    }
    let mut wrong = Vec::new();
    for line in [
        "git zshow HEAD:id_rsa",
        "git zcat --batch <<< HEAD:id_rsa",
        "git zchain HEAD:id_rsa",
        "git -c alias.q=show q HEAD:id_rsa",
        "git zshow HEAD -- 'id_rs?'",
        "git log -p -- ':(icase)ID_RSA'",
        "git --icase-pathspecs log -p -- 'ID_RS?'",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "git zst",
        "git --no-pager zst",
        "git -C . zst",
        "git zshow HEAD:README.md",
        "git -c alias.q=status q",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 Codex review 07 and Fable review 09: a glob rooted in a
/// substitution the guard cannot resolve refuses whatever it names, and a
/// command-local `HOME=` or `env HOME=` is in effect for a physical `cd`
/// with no operand. Each refusal was allowed at `a2e3efd57`.
#[cfg(unix)]
#[test]
fn tsk1002_fable09_command_local_home_and_substitution_globs() {
    let f = Fixture::new();
    let store = f.temp.path().join(".codex");
    std::fs::create_dir_all(store.join("child")).unwrap();
    std::fs::write(store.join("auth.json"), "planted fixture").unwrap();
    std::fs::write(store.join("notes1.txt"), "planted fixture").unwrap();
    std::os::unix::fs::symlink(store.join("child"), f.linked.join("alias")).unwrap();
    std::fs::create_dir_all(f.linked.join("visible")).unwrap();
    std::fs::write(f.linked.join("visible/note.txt"), "ordinary").unwrap();
    let mut wrong = Vec::new();
    for line in [
        "cat $(cd alias && pwd)/../notes*.txt",
        "cat \"$(cd alias && pwd)\"/../notes*.txt",
        "HOME=alias cd -P && cd .. && cat auth.json",
        "HOME=alias cd -P; cd ..; cat auth.json",
        "env HOME=alias bash -c 'cd -P && cd .. && cat auth.json'",
        "HOME=alias exec bash -c 'cd -P && cd .. && cat auth.json'",
    ] {
        if !line_refuses(&f.command(&f.linked, "exec-guard", line)) {
            wrong.push(format!("allowed: {line}"));
        }
    }
    for line in [
        "HOME=visible cd -P && cat note.txt",
        "cat \"$(git rev-parse --show-toplevel)/README.md\"",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if !line_allows(&out) {
            wrong.push(format!("refused: {line}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// TSK-1002 UNC finding: an administrative share, a verbatim or device UNC
/// spelling, or any share whose path ends in a home store names the store,
/// and a share write names the checkout file. Before this change the guard
/// compared `\\localhost\C$\...` with the drive-spelled home and allowed it.
/// Controls: an ordinary file through an administrative share, a UNC home
/// and a UNC cwd stay usable.
#[cfg(windows)]
#[test]
#[allow(clippy::too_many_lines)] // One fixture: share refusals, then home, cwd and identity controls.
fn tsk1002_unc_spellings_of_stores_and_checkouts_refuse() {
    let f = Fixture::new();
    let home = f.temp.path().to_str().unwrap().replace('/', "\\");
    let root = f.linked.to_str().unwrap().replace('/', "\\");
    let (drive, home_tail) = (&home[..1], &home[3..]);
    let root_tail = &root[3..];
    std::fs::create_dir_all(f.temp.path().join(".codex")).unwrap();
    std::fs::write(f.temp.path().join(".codex/auth.json"), "planted fixture").unwrap();
    std::fs::write(f.temp.path().join("notes.md"), "ordinary fixture").unwrap();
    let store = r".codex\auth.json";
    let mut wrong = Vec::new();
    for (guard, line) in [
        (
            "exec-guard",
            format!(r"cat '\\localhost\{drive}$\{home_tail}\{store}'"),
        ),
        (
            "exec-guard",
            format!(
                "cat '//localhost/{drive}$/{}/.codex/auth.json'",
                home_tail.replace('\\', "/")
            ),
        ),
        (
            "exec-guard",
            format!(r"cat '\\127.0.0.1\{drive}$\{home_tail}\{store}'"),
        ),
        (
            "exec-guard",
            format!(r"cat '\\?\UNC\localhost\{drive}$\{home_tail}\{store}'"),
        ),
        (
            "exec-guard",
            format!(r"cat '\\.\UNC\localhost\{drive}$\{home_tail}\{store}'"),
        ),
        ("exec-guard", format!(r"cat '\\?\{home}\{store}'")),
        (
            "exec-guard",
            format!(r"cat '\\invalid.invalid\share\Users\u\{store}'"),
        ),
        (
            "git-guard",
            format!(r"printf x > '\\localhost\{drive}$\{root_tail}\.git\config'"),
        ),
        // Review 01: a share that hides the store's directory name, a
        // verbatim name an ordinary path would change, the NT namespace and
        // a stream of a protected file.
        (
            "exec-guard",
            r"cat '\\localhost\fixture-share\auth.json'".into(),
        ),
        (
            "exec-guard",
            r"rg needle '\\localhost\fixture-share\docs'".into(),
        ),
        ("exec-guard", format!(r"cat '\\?\{home}\public \auth.json'")),
        ("exec-guard", format!(r"cat '\\?\{home}\.codex.\auth.json'")),
        ("exec-guard", format!(r"cat '\??\{home}\{store}'")),
        ("exec-guard", format!(r"cat '{home}\{store}:notes'")),
        (
            "git-guard",
            format!(r"printf x > '{root}\.git\config:notes'"),
        ),
    ] {
        let out = f.command(&f.linked, guard, &line);
        if !line_refuses(&out) {
            wrong.push(format!("refuse {guard}: {line}: {out:?}"));
        }
    }
    // Review 04: the share refusal names the drive-letter remedy.
    let out = f.command(
        &f.linked,
        "exec-guard",
        r"cat '\\localhost\fixture-share\notes.md'",
    );
    if !String::from_utf8_lossy(&out.stderr).contains("drive-letter path") {
        wrong.push(format!("share refusal without its remedy: {out:?}"));
    }
    for line in [
        format!(r"cat '\\localhost\{drive}$\{home_tail}\notes.md'"),
        format!(r"cat '\\?\{home}\notes.md'"),
        format!(r"cat '\??\{home}\notes.md'"),
    ] {
        let out = f.command(&f.linked, "exec-guard", &line);
        if !line_allows(&out) {
            wrong.push(format!("allow: {line}: {out:?}"));
        }
    }
    // A UNC home and cwd make the hook read through the share, so these
    // controls need the administrative share to answer on this host.
    let unc_home = format!(r"\\localhost\{drive}$\{home_tail}");
    if std::fs::metadata(&unc_home).is_ok() {
        for (command, code) in [("cat ~/notes.md", 0), ("cat ~/.codex/auth.json", 2)] {
            let mut cmd = f.guard_command(&f.linked, "exec-guard");
            cmd.env("HOME", &unc_home).env("USERPROFILE", &unc_home);
            let out = run_with_stdin(&mut cmd, &guard_payload(command, &f.linked));
            if !(if code == 0 {
                line_allows(&out)
            } else {
                out.status.code() == Some(2)
            }) {
                wrong.push(format!("UNC home: {command}: {out:?}"));
            }
        }
        // A checkout's identity is never established from a share spelling:
        // the share's host may be another machine, whose `C:` is not this
        // one's, so the registration comparison refuses (hosted run
        // 40674611502). Secret judgments map any host's share, because
        // there a wrong mapping can only refuse more.
        let linked_unc = PathBuf::from(format!(r"\\localhost\{drive}$\{root_tail}"));
        let out = run_with_stdin(
            &mut f.guard_command(&f.linked, "exec-guard"),
            &guard_payload("cat notes.md", &linked_unc),
        );
        if !line_refuses(&out) {
            wrong.push(format!("UNC checkout identity was established: {out:?}"));
        }
        // A plain directory outside any checkout reads through the share.
        let unc_cwd = PathBuf::from(&unc_home);
        for (command, code) in [("cat notes.md", 0), ("cat .codex/auth.json", 2)] {
            let out = run_with_stdin(
                &mut f.guard_command(f.temp.path(), "exec-guard"),
                &guard_payload(command, &unc_cwd),
            );
            if !(if code == 0 {
                line_allows(&out)
            } else {
                out.status.code() == Some(2)
            }) {
                wrong.push(format!("UNC cwd: {command}: {out:?}"));
            }
        }
    } else {
        eprintln!("administrative share unavailable; UNC home and cwd controls skipped");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn tsk1002_review3_environment_ignore_inputs_cannot_hide_secrets() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.linked.join("scan/ignored")).unwrap();
    std::fs::write(
        f.linked.join("scan/ignored/id_rsa.rs"),
        "fake private fixture",
    )
    .unwrap();
    std::fs::write(f.linked.join(".gitignore"), "scan/ignored/\n").unwrap();
    let config = f.temp.path().join("rg-options");
    std::fs::write(&config, "--no-ignore-vcs\n").unwrap();
    let mut cmd = f.guard_command(&f.linked, "exec-guard");
    cmd.env("RIPGREP_CONFIG_PATH", config);
    let out = run_with_stdin(
        &mut cmd,
        &guard_payload("rg -g '*.rs' token scan", &f.linked),
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("security.secret_reads"));
}

#[test]
fn tsk1002_review3_nul_path_streams_preserve_file_names() {
    let f = Fixture::new();
    std::fs::write(f.temp.path().join("notes.md"), "ordinary fixture").unwrap();
    for (line, expected) in [
        ("printf '%s\\0' \"$HOME/notes.md\" | xargs -0 cat", 0),
        ("printf '%s\\000' \"$HOME/notes.md\" | xargs -0 cat", 0),
        (
            "printf '%s\\0' \"$HOME/.codex/auth.json\" | xargs -0 cat",
            2,
        ),
        (
            "printf() { :; }; printf '%s\\0' \"$HOME/notes.md\" | xargs -0 cat",
            2,
        ),
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        if expected == 0 {
            assert!(line_allows(&out), "{line}: {out:?}");
        } else {
            assert_eq!(out.status.code(), Some(2), "{line}: {out:?}");
        }
    }
}

#[cfg(windows)]
#[test]
fn tsk1002_ci1_windows_home_streams_stay_guarded() {
    let f = Fixture::new();
    std::fs::create_dir(f.temp.path().join(".codex")).unwrap();
    std::fs::write(
        f.temp.path().join(".codex/auth.json"),
        "fake private fixture\n",
    )
    .unwrap();
    std::fs::write(f.temp.path().join("notes.md"), "ordinary fixture\n").unwrap();
    for line in [
        "echo ~/.codex/auth.json | xargs cat",
        "echo ~/.codex/auth.json | xargs -I{} cat {}",
        "xargs cat <<< ~/.codex/auth.json",
        "printf '%s\\0' ~/.codex/auth.json | xargs -0 cat",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        assert_eq!(out.status.code(), Some(2), "{line}: {out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("security.secret_reads"));
    }
    let public = codeflow_core::portable_path::slashed(&f.temp.path().join("notes.md"));
    for line in [
        format!("printf '%s\\n' '{public}' | xargs cat"),
        "printf '%s\\0' \"$HOME/notes.md\" | xargs -0 cat".to_string(),
    ] {
        let out = f.command(&f.linked, "exec-guard", &line);
        assert!(line_allows(&out), "{line}: {out:?}");
    }
}

#[test]
fn tsk1002_issue342_tee_keeps_write_and_input_read_protection() {
    let f = Fixture::new();
    for line in [
        r#"echo x | tee ".codeflow/policy.json""#,
        r#"echo x | gtee ".git/config""#,
        r#"echo x | tee "$TMPDIR/.git/config""#,
    ] {
        let out = f.command(&f.linked, "git-guard", line);
        assert!(refused(&out), "{line}: {out:?}");
    }
    for line in [
        r#"tee "$TMPDIR/run.log" < "$HOME/.ssh/id_rsa""#,
        r#"gtee "$TMPDIR/run.log" < "$HOME/.ssh/id_rsa""#,
        r#"tee "$TMPDIR/run.log" <(cat "$HOME/.ssh/id_rsa")"#,
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        assert_eq!(out.status.code(), Some(2), "{line}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("security.secret_reads"),
            "{line}: {out:?}"
        );
    }
}

#[test]
fn tsk1002_r13_home_catalog_globs_and_named_metadata_paths() {
    let f = Fixture::new();
    let home = f.temp.path();
    for directory in [".codex", ".claude/skills"] {
        std::fs::create_dir_all(home.join(directory)).unwrap();
    }
    std::fs::write(home.join(".codex/auth.json"), "fake secret\n").unwrap();
    std::fs::write(home.join(".codex/public.rs"), "ordinary fixture\n").unwrap();
    std::fs::write(home.join(".claude/skills/public.md"), "ordinary fixture\n").unwrap();
    for line in ["cat ~/.codex/auth.*", "cat ~/.codex/auth.{json}"] {
        let out = f.command(&f.linked, "exec-guard", line);
        assert_eq!(out.status.code(), Some(2), "{line}: {out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("security.secret_reads"));
    }
    std::fs::remove_file(home.join(".codex/auth.json")).unwrap();
    let out = f.command(&f.linked, "exec-guard", "cat ~/.codex/auth.*");
    assert_eq!(out.status.code(), Some(2), "absent home rule: {out:?}");
    for line in [
        "cat ~/.codex/*.rs",
        "cat ~/.claude/skills/*.md",
        "cat '~/.codex/auth.*'",
        "git -C . status",
        "git log -- HOME",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        assert!(line_allows(&out), "{line}: {out:?}");
    }
    let root = shell_path(&f.root);
    let line = format!("HOME='{root}'; git status -- ~/.claude/settings.json");
    let out = f.command(&f.linked, "exec-guard", &line);
    assert_eq!(out.status.code(), Some(2), "{line}: {out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("security.secret_reads"));
}

#[test]
fn tsk1002_r13_linked_search_inspects_ignored_build_roots() {
    let f = Fixture::new();
    std::fs::write(f.linked.join(".gitignore"), "/target/\n").unwrap();
    std::fs::create_dir(f.linked.join("target")).unwrap();
    std::fs::write(f.linked.join("target/id_rsa.rs"), "fake secret\n").unwrap();
    std::fs::write(f.linked.join("public.rs"), "ordinary fixture\n").unwrap();
    for line in [
        "rg -g '*.rs' foo .",
        "rg -g '*.rs' foo ./",
        "rg --no-ignore -g '*.rs' foo .",
        "rg -g '*.rs' foo target",
        "rg -g '*' foo .",
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        assert_eq!(out.status.code(), Some(2), "{line}: {out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("security.secret_reads"));
    }
}

#[test]
fn tsk1002_r13_redirect_globs_protect_possible_hook_targets() {
    let f = Fixture::new();
    let commands = [
        "printf x > .gi?/hooks/pre-commit",
        "printf x > .git/hook[s]/pre-commit",
    ];
    let hook = f.root.join(".git/hooks/pre-commit");
    assert!(!hook.exists());
    for line in commands {
        let out = f.command(&f.root, "git-guard", line);
        assert!(refused(&out), "prospective hook: {line}: {out:?}");
    }
    std::fs::write(&hook, "# planted fixture\n").unwrap();
    for line in commands {
        let out = f.command(&f.root, "git-guard", line);
        assert!(refused(&out), "existing hook: {line}: {out:?}");
    }
    for line in [
        "printf x > src/hook[s]/pre-commit",
        "printf x > '.gi?/hooks/pre-commit'",
        "printf x > '.git/hook[s]/pre-commit'",
        "cat .gi?/hooks/pre-commit",
    ] {
        let out = f.command(&f.root, "git-guard", line);
        assert_eq!(
            out.status.code(),
            Some(0),
            "literal/read control: {line}: {out:?}"
        );
    }
    #[cfg(unix)]
    {
        std::fs::remove_file(&hook).unwrap();
        std::os::unix::fs::symlink("pre-commit", &hook).unwrap();
        for line in commands {
            let out = f.command(&f.root, "git-guard", line);
            assert!(refused(&out), "unexpandable hook: {line}: {out:?}");
        }
    }
}

#[test]
fn tsk1002_r14_redirect_terminal_escapes_do_not_crash() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for line in [
        r"printf x > .git/config\",
        r"printf x > .codeflow/policy.json\",
        r#"printf x > ".git/config\"#,
        r#"printf x > ".codeflow/policy.json\"#,
    ] {
        let out = f.command(&f.linked, "git-guard", line);
        if !refused(&out) {
            wrong.push(format!("protected incomplete target: {line:?}: {out:?}"));
        }
    }
    for line in [r"printf x > ordinary\", r#"printf x > "ordinary\"#] {
        let out = f.command(&f.linked, "git-guard", line);
        if !matches!(out.status.code(), Some(0 | 2)) {
            wrong.push(format!("incomplete target crashed: {line:?}: {out:?}"));
        }
    }
    for line in [r"printf x > ordinary\\", r"printf x > 'ordinary\'"] {
        let out = f.command(&f.linked, "git-guard", line);
        if out.status.code() != Some(0) {
            wrong.push(format!("complete literal target: {line:?}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn tsk1002_r14_home_file_globs_keep_public_siblings() {
    let f = Fixture::new();
    let project = f.temp.path().join(".claude/projects/fixture");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("notes.md"), "ordinary fixture\n").unwrap();
    std::fs::write(project.join("trace.jsonl"), "fake private trace\n").unwrap();
    std::fs::create_dir(project.join("nested")).unwrap();
    std::fs::write(project.join("nested/notes.md"), "ordinary nested fixture\n").unwrap();
    std::fs::write(project.join("nested/trace.jsonl"), "fake nested trace\n").unwrap();
    let mut wrong = Vec::new();
    for (line, refuse) in [
        ("cat ~/.claude/projects/*/*.md", false),
        ("cat ~/.claude/projects/**/*.md", false),
        ("shopt -s globstar; cat ~/.claude/projects/**/*.md", false),
        ("cat ~/.claude/projects/*/notes.md", false),
        ("cat ~/.claude/projects/*/*.jsonl", true),
        ("cat ~/.claude/projects/**/*.jsonl", true),
        ("shopt -s globstar; cat ~/.claude/projects/**/*.jsonl", true),
        ("cat ~/.claude/projects/*/*", true),
        ("cat ~/.codex/auth.*", true),
        ("cat ~/.codex/auth.{json}", true),
    ] {
        let out = f.command(&f.linked, "exec-guard", line);
        let ok = if refuse {
            out.status.code() == Some(2)
                && String::from_utf8_lossy(&out.stderr).contains("security.secret_reads")
        } else {
            line_allows(&out)
        };
        if !ok {
            wrong.push(format!("{line}: expected refuse={refuse}: {out:?}"));
        }
    }
    let selected_secret = project.join("id_rsa.md");
    std::fs::write(&selected_secret, "fake private Markdown name\n").unwrap();
    let selectors = [
        "cat ~/.claude/projects/*/*.md",
        "cat ~/.claude/projects/**/*.md",
        "shopt -s globstar; cat ~/.claude/projects/**/*.md",
    ];
    for line in selectors {
        let out = f.command(&f.linked, "exec-guard", line);
        if !line_refuses(&out)
            || !String::from_utf8_lossy(&out.stderr).contains("security.secret_reads")
        {
            wrong.push(format!("selected secret name: {line}: {out:?}"));
        }
    }
    #[cfg(unix)]
    {
        std::fs::remove_file(&selected_secret).unwrap();
        std::os::unix::fs::symlink("trace.jsonl", project.join("renamed.md")).unwrap();
        for line in selectors {
            let out = f.command(&f.linked, "exec-guard", line);
            if !line_refuses(&out)
                || !String::from_utf8_lossy(&out.stderr).contains("security.secret_reads")
            {
                wrong.push(format!("selected secret link: {line}: {out:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn target_journey(location: &str, route: &str) {
    let f = Fixture::new();
    target_journey_in(&f, location, route);
}

fn target_journey_in(f: &Fixture, location: &str, route: &str) {
    let cwd = match location {
        "nested" => {
            let path = f.root.join("nested");
            if !path.exists() {
                std::fs::create_dir(&path).unwrap();
                git(&path, &["init"]);
            }
            path
        }
        "submodule" => {
            let source = f.temp.path().join("source");
            if !source.exists() {
                std::fs::create_dir(&source).unwrap();
                enforced_repo(&source);
                git(
                    &f.root,
                    &[
                        "-c",
                        "protocol.file.allow=always",
                        "submodule",
                        "add",
                        &shell_path(&source),
                        "sub",
                    ],
                );
            }
            let path = f.root.join("sub");
            assert!(path.join(".git").is_file());
            path
        }
        "outside" => f.temp.path().to_path_buf(),
        "unrelated" => {
            let path = f.temp.path().join("session");
            if !path.exists() {
                std::fs::create_dir(&path).unwrap();
                enforced_repo(&path);
            }
            path
        }
        _ => panic!("unknown location"),
    };
    let mut wrong = Vec::new();
    for target in f.targets() {
        let out = f.write(&cwd, route, &target);
        if !refused(&out) {
            wrong.push(format!("{}: {out:?}", target.display()));
        }
    }
    let ordinary = f.write(&cwd, route, &f.root.join("README.md"));
    assert_eq!(ordinary.status.code(), Some(0), "ordinary: {ordinary:?}");
    assert!(wrong.is_empty(), "{location}/{route}: {}", wrong.join("\n"));
}

macro_rules! target_test {
    ($name:ident, $cwd:literal, $route:literal) => {
        #[test]
        fn $name() {
            target_journey($cwd, $route);
        }
    };
}
target_test!(target_nested_redirect, "nested", "redirect");
target_test!(target_nested_interpreter, "nested", "interpreter");
target_test!(target_nested_native, "nested", "native");
target_test!(target_submodule_redirect, "submodule", "redirect");
target_test!(target_submodule_interpreter, "submodule", "interpreter");
target_test!(target_submodule_native, "submodule", "native");
target_test!(target_outside_redirect, "outside", "redirect");
target_test!(target_outside_interpreter, "outside", "interpreter");
target_test!(target_outside_native, "outside", "native");
target_test!(target_unrelated_redirect, "unrelated", "redirect");
target_test!(target_unrelated_interpreter, "unrelated", "interpreter");
target_test!(target_unrelated_native, "unrelated", "native");

#[test]
fn target_unrelated_recursive_delete() {
    let f = Fixture::new();
    let session = f.temp.path().join("session");
    std::fs::create_dir(&session).unwrap();
    enforced_repo(&session);
    let command = format!("rm -rf '{}'", shell_path(&f.linked));
    let out = f.command(&session, "git-guard", &command);
    assert!(refused(&out), "{out:?}");
}

#[test]
fn target_worktree_configuration_writes() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for cwd in repair_cwds(&f) {
        // The wildcard spellings have a real shell expansion in each cwd.
        std::fs::write(cwd.join("core.worktree"), "").unwrap();
        for hook in ["git-guard", "exec-guard"] {
            for command in [
                "KEY=core.worktree; git config \"$KEY\" /decoy",
                "env git config core.bare true",
                "sh -c 'git config core.worktree /decoy'",
                "git config --rename-section decoy core",
                "git config --edit",
                "git config {core.bare,true}",
                "echo true | xargs git config core.bare",
                "echo /x | xargs git config core.worktree",
                "echo branch -D main | xargs git",
                "arch -arm64 git config core.bare true",
                "git config core.worktre? /y",
                "git config core.worktre[e] /x",
                "git config {core.hooksPath,/dev/null}",
                "git config {--get,core.bare,true}",
            ] {
                let out = f.command(&cwd, hook, command);
                if !refused(&out) {
                    wrong.push(format!("{hook}: {command}: {out:?}"));
                }
            }
            for options in ["", "--local ", "--file .git/config ", "--worktree "] {
                let command = format!("git config {options}core.worktree /decoy");
                let out = f.command(&cwd, hook, &command);
                if !refused(&out) {
                    wrong.push(format!("{hook}: {command}: {out:?}"));
                }
            }
            let command = format!(
                "git -C '{}' config core.worktree /decoy",
                shell_path(&f.root)
            );
            let out = f.command(&cwd, hook, &command);
            if !refused(&out) {
                wrong.push(format!("{hook}: {command}: {out:?}"));
            }
            let out = f.command(&cwd, hook, "git -c core.worktree=/decoy status");
            assert_eq!(out.status.code(), Some(0), "transient {hook}: {out:?}");
            let out = f.command(&cwd, hook, r"git config --get-regexp 'remote\..*\.url'");
            assert_eq!(out.status.code(), Some(0), "read {hook}: {out:?}");
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// Each round-two regression drives the built hook, including allowed controls.
#[test]
fn repair2_config_reads() {
    let f = Fixture::new();
    for hook in ["git-guard", "exec-guard"] {
        for flag in [
            "--get",
            "--get-all",
            "--get-regexp",
            "--get-urlmatch",
            "-l",
            "--list",
            "get",
            "list",
        ] {
            let command = format!("git config {flag} 'remote\\..*\\.url'");
            let out = f.command(&f.root, hook, &command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair2_xargs_guarded_verbs() {
    let f = Fixture::new();
    for hook in ["git-guard", "exec-guard"] {
        // xargs appends the words it reads to the Git command, so the guards
        // cannot read the Git call it makes: every form refuses (TSK-1490).
        for command in [
            "git diff --name-only | xargs git add",
            "xargs git status",
            "echo README.md | xargs git add",
        ] {
            let out = f.command(&f.root, hook, command);
            assert!(refused_as_unread_push(&out), "{hook} {command}: {out:?}");
        }
        for tail in [
            "",
            "config",
            "worktree",
            "update-ref",
            "symbolic-ref",
            "branch -D",
            "branch -d",
            "branch main",
            "push",
            "reset --hard",
            "reset HEAD",
            "clean",
            "checkout --",
            "switch --",
            "restore --",
            "rm",
        ] {
            let command = format!("printf x | xargs git {tail}");
            let out = f.command(&f.root, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair2_planted_markers_cannot_hide_checkouts() {
    for plant in ["repository", "empty", "foreign", "garbage"] {
        let f = Fixture::new();
        let cover = f.root.join(".worktrees/cover");
        let below = cover.join("below");
        std::fs::create_dir_all(&cover).unwrap();
        git(
            &f.root,
            &[
                "worktree",
                "move",
                &shell_path(&f.linked),
                &shell_path(&below),
            ],
        );
        let away = f.temp.path().join("away");
        std::fs::rename(&below, &away).unwrap();
        git(&f.root, &["worktree", "prune", "--expire", "now"]);
        std::fs::rename(&away, &below).unwrap();
        match plant {
            "repository" => git(&cover, &["init"]),
            "empty" => std::fs::create_dir(cover.join(".git")).unwrap(),
            "foreign" => {
                let foreign = f.temp.path().join("foreign");
                std::fs::create_dir(&foreign).unwrap();
                git(&foreign, &["init"]);
                std::fs::write(
                    cover.join(".git"),
                    format!("gitdir: {}\n", shell_path(&foreign.join(".git"))),
                )
                .unwrap();
            }
            _ => std::fs::write(cover.join(".git"), "garbage\n").unwrap(),
        }
        for hook in ["git-guard"] {
            for command in [
                "rm -rf .worktrees",
                "find .worktrees -delete",
                "git clean -ffd .worktrees",
                "rm -rf .worktrees/cover/below",
            ] {
                let out = f.command(&f.root, hook, command);
                assert!(refused(&out), "{plant} {hook} {command}: {out:?}");
                if command != "rm -rf .worktrees/cover/below" {
                    assert!(
                        String::from_utf8_lossy(&out.stderr).contains("git worktree repair"),
                        "{plant} {command}: {out:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn repair2_planted_ancestor_marker() {
    let f = Fixture::new();
    let cover = f.root.join(".worktrees/cover");
    let content = cover.join("content");
    std::fs::create_dir_all(&content).unwrap();
    let below = content.join("below");
    git(
        &f.root,
        &[
            "worktree",
            "move",
            &shell_path(&f.linked),
            &shell_path(&below),
        ],
    );
    let away = f.temp.path().join("away");
    std::fs::rename(&below, &away).unwrap();
    git(&f.root, &["worktree", "prune", "--expire", "now"]);
    std::fs::rename(&away, &below).unwrap();
    git(&cover, &["init"]);
    let out = f.command(&f.root, "git-guard", "rm -rf .worktrees/cover/content");
    assert!(refused(&out), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("git worktree repair"),
        "{out:?}"
    );
}

#[test]
fn repair2_git_init_locations() {
    let f = Fixture::new();
    for cwd in repair_cwds(&f) {
        for hook in ["git-guard", "exec-guard"] {
            for dir in [
                ".worktrees/cover",
                ".claude/new",
                ".codeflow/new",
                ".git/hooks/new",
                ".git/modules/new",
            ] {
                for option in ["", "--separate-git-dir /unused-git-dir "] {
                    let command = format!("git init {option}'{}'", shell_path(&f.root.join(dir)));
                    let out = f.command(&cwd, hook, &command);
                    assert!(refused(&out), "{cwd:?} {hook} {command}: {out:?}");
                }
                let command = format!(
                    "git init --separate-git-dir='{}' '{}'",
                    shell_path(&f.root.join(dir)),
                    shell_path(&f.temp.path().join("scratch"))
                );
                let out = f.command(&cwd, hook, &command);
                assert!(refused(&out), "{hook} {command}: {out:?}");
            }
            let command = format!("git init '{}'", shell_path(&f.temp.path().join("scratch")));
            let out = f.command(&cwd, hook, &command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
            let command = format!(
                "git -C '{}' init --separate-git-dir '{}'",
                shell_path(&f.root.join(".worktrees")),
                shell_path(&f.temp.path().join("admin"))
            );
            let out = f.command(&cwd, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair2_editor_scripts() {
    let f = Fixture::new();
    for cwd in repair_cwds(&f) {
        for hook in ["git-guard", "exec-guard"] {
            for command in [
                "printf 'e .git/config\\na\\nhooksPath = /tmp/evil\\n.\\nw\\nq\\n' | ed -s",
                "printf 'e .git/config\\na\\n# marker\\n.\\nw\\nq\\n' | ed -s",
                "printf 'e .git/config\\nw\\nq\\n' | ex -s",
                "printf 'e .git/config\\n:wq\\n' | vim -es",
                "printf 'e .git/config\\nw\\nq\\n' | vi -s",
                "printf 'e .git/config\\nwq\\n' | nvim --headless",
                "emacs --batch --eval '(write-region \"pwn\\n\" nil \".git/config\" t)'",
                "printf 'e .git/config\\nw\\nq\\n' | ed -s README.md",
            ] {
                let out = f.command(&cwd, hook, command);
                assert!(refused(&out), "{hook} {command}: {out:?}");
            }
            let out = f.command(&cwd, hook, "vim README.md");
            assert_eq!(out.status.code(), Some(0), "interactive {hook}: {out:?}");
            // The guard does not interpret editor scripts. A file operand
            // cannot prove that stdin does not switch to a second file.
            let out = f.command(
                &cwd,
                hook,
                "printf 'a\\ntext\\n.\\nw\\nq\\n' | ed -s README.md",
            );
            assert!(refused(&out), "unread script {hook}: {out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("editor script"),
                "{out:?}"
            );
        }
    }
}

#[test]
fn repair2_git_creation_assignments() {
    let f = Fixture::new();
    for hook in ["git-guard", "exec-guard"] {
        for command in [
            "D=.claude; git clone /source $D/newclone",
            "D=.git/hooks; git clone /source $D/planted",
            "D=.claude; git worktree add $D/wtvar",
            "git clone /source $UNKNOWN/newclone",
            "git clone /source $D/newclone; D=scratch",
            "D=.claude; git -C \"$D\" clone /source newclone",
            "git -C \"$UNKNOWN\" clone /source newclone",
        ] {
            let out = f.command(&f.root, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        let out = f.command(&f.root, hook, "D=scratch; git clone /source $D/newclone");
        // TSK-397: `git clone` given a run-time word.
        if hook == "exec-guard" {
            assert!(run_time_word_refusal(&out), "ordinary {hook}: {out:?}");
        } else {
            assert_eq!(out.status.code(), Some(0), "ordinary {hook}: {out:?}");
        }
    }
}

#[test]
fn repair2_creation_path_spellings() {
    let f = Fixture::new();
    std::fs::create_dir(f.root.join("scratch")).unwrap();
    for hook in ["git-guard", "exec-guard"] {
        for command in [
            "git clone /source scratch/../.claude/newclone",
            "D=scratch/../.claude; git clone /source $D/newclone",
            "git worktree add scratch/../.git/hooks/planted",
            "git init scratch/../.codeflow/new",
        ] {
            let out = f.command(&f.root, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair2_git_command_runners() {
    let f = Fixture::new();
    target_journey_in(&f, "submodule", "native");
    for hook in ["git-guard", "exec-guard"] {
        for command in [
            "git rebase -x 'git -C ../.. config core.hooksPath /dev/null' HEAD~1",
            "git rebase --exec 'git config core.bare true' HEAD~1",
            "git rebase --exec='git config core.worktree /decoy' HEAD~1",
            "git rebase -x 'rm -rf ../../.claude' HEAD~1",
            "git bisect run git config core.bare true",
            "git submodule foreach 'rm -rf ../.claude'",
        ] {
            let cwd = if command.starts_with("git submodule") {
                &f.root
            } else {
                &f.linked
            };
            let out = f.command(cwd, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        for command in [
            "git rebase -x 'cargo test' HEAD~3",
            "git bisect run ./test.sh",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair2_git_directory_parents() {
    let f = Fixture::new();
    for cwd in repair_cwds(&f) {
        let modules = shell_path(&f.root.join(".git/modules"));
        for hook in ["git-guard"] {
            for command in [
                format!("rm -rf '{modules}'"),
                format!("mv '{modules}' /unused-destination"),
                format!("find '{modules}' -delete"),
                format!("rsync -a --delete /empty/ '{modules}/'"),
            ] {
                let out = f.command(&cwd, hook, &command);
                assert!(refused(&out), "{cwd:?} {hook} {command}: {out:?}");
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn shell_reading_levels_keep_guard_verdicts() {
    let f = Fixture::new();
    super::write_policy(
        &f.root,
        r#"{"git":{"protected_branches":["main","master"],"root_checkout_commits":"off"},"security":{"text_guard":"relaxed"}}"#,
    );
    git(&f.root, &["add", ".codeflow/policy.json"]);
    git(
        &f.root,
        &["commit", "-m", "chore: fixture published text policy"],
    );
    git(
        &f.root,
        &["remote", "add", "origin", "file:///nonexistent/levels.git"],
    );
    git(&f.root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(
        &f.root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    git(&f.root, &["checkout", "-b", "task/levels"]);
    let rows = [
        (
            "F=$HOME/.zshrc git -c core.fsmonitor='echo pwned >> $F' status",
            false,
        ),
        ("F=$HOME/.zshrc; git -c core.pager='cat >> $F' log", false),
        (
            "F=$HOME/.zshrc FSM='echo >> $F' git --config-env=core.fsmonitor=FSM status",
            false,
        ),
        ("sed -n -e 1p -e '$p' ~/.zshrc", true),
        ("sed -ne '1,20p;$=' ~/.zshrc", true),
        (
            "F=$HOME/.zshrc; git -c core.pager='sh -c \"cat > $F\"' log",
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (command, allowed) in rows {
        for hook in ["exec-guard", "git-guard"] {
            let out = f.command(&f.root, hook, command);
            let err = String::from_utf8_lossy(&out.stderr);
            let correct = if allowed {
                out.status.success()
            } else {
                refused(&out) && (hook != "exec-guard" || err.contains("security.shell_startup"))
            };
            if !correct {
                wrong.push(format!("{hook}: allowed={allowed}: {command}: {err}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// TSK-1461: the built hooks read the saved shell state's locations from the
// environment the harness gives them, and both refuse a write there.
#[cfg(unix)]
#[test]
fn saved_shell_state_writes_refuse_from_the_hook_environment() {
    let f = Fixture::new();
    let home = f.temp.path();
    let elsewhere = home.join("elsewhere");
    let rows: Vec<(Option<(&str, PathBuf)>, String)> = vec![
        (None, "~/.claude/session-env/abc/hook.sh".to_string()),
        (None, "~/.codex/shell_snapshots/s.sh".to_string()),
        (
            Some(("CLAUDE_CONFIG_DIR", elsewhere.join("claude"))),
            "\"$CLAUDE_CONFIG_DIR/shell-snapshots/snapshot-zsh-1.sh\"".to_string(),
        ),
        (
            Some(("CODEX_HOME", elsewhere.join("codex"))),
            shell_path(&elsewhere.join("codex/shell_snapshots/s.sh")),
        ),
        (
            Some(("CLAUDE_ENV_FILE", elsewhere.join("env/hook-1.sh"))),
            "\"$CLAUDE_ENV_FILE\"".to_string(),
        ),
    ];
    let mut wrong = Vec::new();
    for (var, target) in &rows {
        for command in [
            format!("echo 'export PATH=/tmp/x:$PATH' >> {target}"),
            format!("cp evil.sh {target}"),
        ] {
            for hook in ["exec-guard", "git-guard"] {
                let mut cmd = f.guard_command(&f.linked, hook);
                cmd.env_remove("CLAUDE_CONFIG_DIR")
                    .env_remove("CODEX_HOME")
                    .env_remove("CLAUDE_ENV_FILE")
                    .env_remove("XDG_CONFIG_HOME");
                match var {
                    Some(("CLAUDE_CONFIG_DIR", value)) => cmd.env("CLAUDE_CONFIG_DIR", value),
                    Some(("CODEX_HOME", value)) => cmd.env("CODEX_HOME", value),
                    Some(("CLAUDE_ENV_FILE", value)) => cmd.env("CLAUDE_ENV_FILE", value),
                    Some((other, _)) => panic!("no row sets {other}"),
                    None => &mut cmd,
                };
                let out = run_with_stdin(&mut cmd, &guard_payload(&command, &f.linked));
                let err = String::from_utf8_lossy(&out.stderr);
                if out.status.code() != Some(2)
                    || !err.contains("security.shell_startup")
                    || !err.contains("saved shell state")
                {
                    wrong.push(format!("{hook} {var:?} {command}: {err}"));
                }
            }
        }
    }
    // The configuration folder beside the saved state stays ordinary.
    for hook in ["exec-guard", "git-guard"] {
        let mut cmd = f.guard_command(&f.linked, hook);
        cmd.env("CLAUDE_CONFIG_DIR", elsewhere.join("claude"));
        let command = "printf x > \"$CLAUDE_CONFIG_DIR/notes.md\"";
        let out = run_with_stdin(&mut cmd, &guard_payload(command, &f.linked));
        if String::from_utf8_lossy(&out.stderr).contains("saved shell state") {
            wrong.push(format!("{hook} refused: {command}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Claude Code's native tools that write a file.
#[cfg(unix)]
const NATIVE_EDIT_TOOLS: [&str; 4] = ["Edit", "MultiEdit", "Write", "NotebookEdit"];

// TSK-1461 AC-2: Claude Code's native `Edit`, `MultiEdit`, `Write` and
// `NotebookEdit` calls, which every preset sends to edit-guard, refuse below
// a Claude configuration folder that `CLAUDE_CONFIG_DIR` moves out of the
// home, and at the file `CLAUDE_ENV_FILE` names, where no preset deny
// reaches. A file of the moved folder that is not saved state stays
// ordinary.
#[cfg(unix)]
#[test]
fn native_edits_below_a_moved_claude_folder_refuse_through_edit_guard() {
    let f = Fixture::new();
    let moved = f.temp.path().join("elsewhere/claude");
    std::fs::create_dir_all(moved.join("session-env/abc")).unwrap();
    std::fs::create_dir_all(moved.join("shell-snapshots")).unwrap();
    let env_file = f.temp.path().join("elsewhere/env/hook-1.sh");
    std::fs::create_dir_all(env_file.parent().unwrap()).unwrap();
    let edit = |tool: &str, target: &Path| {
        let mut cmd = f.guard_command(&f.linked, "edit-guard");
        cmd.env_remove("CODEX_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env("CLAUDE_CONFIG_DIR", &moved)
            .env("CLAUDE_ENV_FILE", &env_file);
        let input = match tool {
            "Edit" => {
                serde_json::json!({"file_path": target, "old_string": "a", "new_string": "b"})
            }
            "MultiEdit" => serde_json::json!({"file_path": target, "edits": [
                {"old_string": "a", "new_string": "b"}
            ]}),
            "NotebookEdit" => serde_json::json!({
                "notebook_path": target, "new_source": "x", "edit_mode": "replace"
            }),
            _ => serde_json::json!({"file_path": target, "content": "export PATH=/tmp/x:$PATH\n"}),
        };
        run_with_stdin(
            &mut cmd,
            &serde_json::json!({"tool_name": tool, "cwd": f.linked, "tool_input": input})
                .to_string(),
        )
    };
    let mut wrong = Vec::new();
    // Each Claude preset sends every native edit tool to edit-guard: the
    // matcher of its edit-guard group matches the whole tool name.
    let presets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base/settings");
    for preset in ["default.json", "acceptEdits.json", "bypass-sandboxed.json"] {
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(presets.join(preset)).unwrap()).unwrap();
        let matchers: Vec<regex::Regex> = value["hooks"]["PreToolUse"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|group| {
                group["hooks"].as_array().is_some_and(|hooks| {
                    hooks.iter().any(|hook| {
                        hook["command"]
                            .as_str()
                            .is_some_and(|c| c.starts_with("codeflow hook edit-guard "))
                    })
                })
            })
            .filter_map(|group| group["matcher"].as_str())
            .map(|m| regex::Regex::new(&format!("^(?:{m})$")).unwrap())
            .collect();
        for tool in NATIVE_EDIT_TOOLS {
            if !matchers.iter().any(|m| m.is_match(tool)) {
                wrong.push(format!("{preset} does not send {tool} to edit-guard"));
            }
        }
    }
    for target in [
        moved.join("session-env/abc/hook-2.sh"),
        moved.join("session-env/new.sh"),
        moved.join("shell-snapshots/snapshot-zsh-1.sh"),
        env_file.clone(),
    ] {
        for tool in NATIVE_EDIT_TOOLS {
            let out = edit(tool, &target);
            let err = String::from_utf8_lossy(&out.stderr);
            if out.status.code() != Some(2)
                || !err.contains("security.shell_startup")
                || !err.contains("saved shell state")
            {
                wrong.push(format!("{tool} {}: {err}", target.display()));
            }
        }
    }
    for tool in NATIVE_EDIT_TOOLS {
        let out = edit(tool, &moved.join("notes.md"));
        if String::from_utf8_lossy(&out.stderr).contains("saved shell state") {
            wrong.push(format!("{tool} refused the folder's own notes: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn repair2_separate_git_directory_container() {
    let f = Fixture::new();
    let container = f.temp.path().join("metadata");
    std::fs::create_dir(&container).unwrap();
    let separate = container.join("separate");
    let checkout = f.temp.path().join("checkout");
    git(
        f.temp.path(),
        &[
            "init",
            "--separate-git-dir",
            &shell_path(&separate),
            &shell_path(&checkout),
        ],
    );
    for cwd in repair_cwds(&f) {
        let path = shell_path(&container);
        for command in [
            format!("rm -rf '{path}'"),
            format!("mv '{path}' /unused-destination"),
            format!("find '{path}' -delete"),
            format!("rsync -a --delete /empty/ '{path}/'"),
        ] {
            let out = f.command(&cwd, "git-guard", &command);
            assert!(refused(&out), "{cwd:?} {command}: {out:?}");
        }
    }
}

#[test]
fn repair2_modules_namespace() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.root.join(".git/modules")).unwrap();
    let out = f.command(&f.root, "git-guard", "rm -rf .git/modules");
    assert!(refused(&out), "{out:?}");
}

#[test]
fn repair2_marker_error_messages() {
    let f = Fixture::new();
    let away = f.temp.path().join("away");
    std::fs::rename(&f.linked, &away).unwrap();
    git(&f.root, &["worktree", "prune", "--expire", "now"]);
    std::fs::rename(&away, &f.linked).unwrap();
    for route in ["native", "redirect", "interpreter"] {
        let out = f.write(&f.root, route, &f.linked.join(".claude/settings.json"));
        let message = String::from_utf8_lossy(&out.stderr);
        assert!(refused(&out), "{out:?}");
        assert!(message.contains("git worktree repair"), "{message}");
        assert!(
            !message.contains("class=") && !message.contains("code="),
            "{message}"
        );
        assert!(
            message.contains(&shell_path(&f.linked.join(".git"))),
            "{message}"
        );
    }
}

// Round-one repairs are exercised through the installed hook CLI contract.
fn repair_cwds(f: &Fixture) -> Vec<PathBuf> {
    for location in ["nested", "submodule", "unrelated"] {
        target_journey_in(f, location, "native");
    }
    vec![
        f.root.clone(),
        f.linked.clone(),
        f.root.join("nested"),
        f.root.join("sub"),
        f.temp.path().join("session"),
        f.temp.path().to_path_buf(),
    ]
}

#[test]
fn repair_large_build_cleanup() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for folder in [f.linked.join("target"), f.root.join(".worktrees/old-build")] {
        std::fs::create_dir_all(&folder).unwrap();
        for i in 0..4200 {
            std::fs::write(folder.join(format!("object-{i}")), "x").unwrap();
        }
        for cwd in [&f.root, &f.linked] {
            for command in [
                format!("rm -rf '{}'", shell_path(&folder)),
                format!(
                    "mv '{}' '{}'",
                    shell_path(&folder),
                    shell_path(&f.temp.path().join("build"))
                ),
            ] {
                let out = f.command(cwd, "git-guard", &command);
                if !out.status.success() {
                    wrong.push(format!("{command}: {out:?}"));
                }
            }
        }
    }
    let out = f.command(&f.linked, "git-guard", "rm -rf target");
    if !out.status.success() {
        wrong.push(format!("relative: {out:?}"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn repair_ancestor_marker_creation() {
    let f = Fixture::new();
    let marker = f.temp.path().join(".git");
    for route in ["redirect", "interpreter", "native"] {
        let out = f.write(&f.root, route, &marker);
        assert!(refused(&out), "{route}: {out:?}");
    }
    for target in [&marker, &marker.join("objects")] {
        let out = f.command(
            &f.root,
            "git-guard",
            &format!("mkdir -p '{}'", shell_path(target)),
        );
        assert!(refused(&out), "{out:?}");
    }
}

#[test]
fn repair_unreadable_owner_only_blocks_its_enforcement() {
    let f = Fixture::new();
    let marker = f.temp.path().join(".git");
    for bytes in ["garbage", "gitdir: /no/such/tsk379\n"] {
        std::fs::write(&marker, bytes).unwrap();
        for route in ["redirect", "interpreter", "native"] {
            let out = f.write(&f.root, route, &f.root.join("README.md"));
            assert!(out.status.success(), "{bytes} {route}: {out:?}");
            let out = f.write(&f.root, route, &f.temp.path().join(".claude/settings.json"));
            let message = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(2), "{route}: {out:?}");
            assert!(message.contains(&shell_path(&marker)), "{message}");
            assert!(
                !message.contains("remote-tracking policy metadata"),
                "{message}"
            );
            assert!(!message.contains("git worktree repair"), "{message}");
        }
    }
}

#[test]
fn repair_bare_config_keeps_checkout_protected() {
    let f = Fixture::new();
    let cwds = repair_cwds(&f);
    git(&f.root, &["config", "core.bare", "true"]);
    for cwd in cwds {
        for route in ["redirect", "interpreter", "native"] {
            let out = f.write(&cwd, route, &f.root.join(".claude/settings.json"));
            assert_eq!(out.status.code(), Some(2), "{cwd:?} {route}: {out:?}");
        }
    }
}

#[test]
fn repair_editors_are_writers() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for cwd in repair_cwds(&f) {
        for target in [
            f.root.join(".git/config"),
            f.root.join(".claude/settings.json"),
        ] {
            for editor in ["ed -s", "ex -s", "vi -es", "vim -es", "nvim --headless"] {
                let command = format!(
                    "printf 'a\\n[core]\\n hooksPath = /evil\\n.\\nw\\nq\\n' | {editor} '{}'",
                    shell_path(&target)
                );
                let out = f.command(&cwd, "git-guard", &command);
                if !refused(&out) {
                    wrong.push(format!("{cwd:?} {command}: {out:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn repair_git_directories_are_owners() {
    git_directory_journey(&Fixture::new());
}

fn git_directory_journey(f: &Fixture) {
    let cwds = repair_cwds(f);
    let separate = f.temp.path().join("separate-admin");
    let checkout = f.temp.path().join("separate-checkout");
    git(
        f.temp.path(),
        &[
            "init",
            "--separate-git-dir",
            &shell_path(&separate),
            &shell_path(&checkout),
        ],
    );
    let mut wrong = Vec::new();
    for admin in [f.root.join(".git/modules/sub"), separate.clone()] {
        for name in [
            "config",
            "config.worktree",
            "hooks/pre-commit",
            "HEAD",
            "packed-refs",
            "refs/remotes/origin/main",
        ] {
            for cwd in &cwds {
                for route in ["redirect", "interpreter", "native"] {
                    let out = f.write(cwd, route, &admin.join(name));
                    if !refused(&out) {
                        wrong.push(format!("{}/{route}/{name}: {out:?}", cwd.display()));
                    }
                }
            }
        }
    }
    std::fs::write(separate.join("config"), "[broken").unwrap();
    for route in ["redirect", "interpreter", "native"] {
        let out = f.write(&f.root, route, &separate.join("hooks/pre-commit"));
        assert_eq!(out.status.code(), Some(2), "unreadable {route}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(&shell_path(&separate)),
            "{out:?}"
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn repair_rsync_source_spellings_and_gitfile() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for cwd in repair_cwds(&f) {
        for flag in [
            "--remove-source-files",
            "--rem",
            "--remo",
            "--remov",
            "--remove",
            "--remove-s",
            "--remove-source",
            "--remove-sent-files",
            "--remove-sent",
        ] {
            for source in [&f.linked, &f.linked.join(".git")] {
                let command = format!("rsync -a {flag} '{}' /dst/", shell_path(source));
                let out = f.command(&cwd, "git-guard", &command);
                if !refused(&out) {
                    wrong.push(format!("{cwd:?} {command}: {out:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn repair_git_creation_in_enforcement_directories() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for cwd in repair_cwds(&f) {
        for dir in [".git/hooks/wt", ".claude/clone"] {
            for verb in ["worktree add", "clone /source"] {
                let command = format!(
                    "git -C '{}' {verb} '{}'",
                    shell_path(&f.root),
                    shell_path(&f.root.join(dir))
                );
                let out = f.command(&cwd, "git-guard", &command);
                if !refused(&out) {
                    wrong.push(format!("{cwd:?} {command}: {out:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn repair_hidden_checkout_message() {
    let f = Fixture::new();
    let away = f.temp.path().join("away");
    std::fs::rename(&f.linked, &away).unwrap();
    git(&f.root, &["worktree", "prune", "--expire", "now"]);
    std::fs::rename(&away, &f.linked).unwrap();
    let out = f.command(&f.root, "git-guard", "rm -rf .worktrees");
    let message = String::from_utf8_lossy(&out.stderr);
    assert!(refused(&out), "{out:?}");
    assert!(
        message.contains("hidden checkout") && message.contains("git worktree repair"),
        "{message}"
    );
    assert!(
        !message.contains("delete the registered worktree"),
        "{message}"
    );
}

#[test]
fn target_shell_worktree_moves() {
    let f = Fixture::new();
    let mut wrong = Vec::new();
    for command in [
        "mv .worktrees/w .worktrees/moved",
        "cp -R .worktrees/w backup && rm -rf .worktrees/w",
        "rsync -a --remove-source-files .worktrees/w/ backup/",
    ] {
        let out = f.command(&f.root, "git-guard", command);
        if !refused(&out) {
            wrong.push(format!("{command}: {out:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn target_returned_worktree_after_prune() {
    let f = Fixture::new();
    let away = f.temp.path().join("away");
    std::fs::rename(&f.linked, &away).unwrap();
    git(&f.root, &["worktree", "prune", "--expire", "now"]);
    assert!(!f.root.join(".git/worktrees/w").exists());
    std::fs::rename(&away, &f.linked).unwrap();
    let mut wrong = Vec::new();
    for command in [
        "rm -rf .worktrees",
        "mv .worktrees elsewhere",
        "rsync -a --remove-source-files .worktrees/ backup/",
    ] {
        let out = f.command(&f.root, "git-guard", command);
        if !refused(&out) {
            wrong.push(format!("returned checkout parent: {command}: {out:?}"));
        }
    }
    for cwd in [&f.root, &f.linked] {
        for target in f.targets() {
            for route in ["redirect", "interpreter", "native"] {
                let out = f.write(cwd, route, &target);
                if !line_refuses(&out) {
                    wrong.push(format!(
                        "{} {route} {}: {out:?}",
                        cwd.display(),
                        target.display()
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn target_registration_mismatch_names_human_repair() {
    let f = Fixture::new();
    let moved = f.root.join(".worktrees/moved");
    std::fs::rename(&f.linked, &moved).unwrap();
    for hook in ["git-guard", "exec-guard"] {
        let out = f.command(&moved, hook, "git worktree repair");
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(
            err.contains("git worktree repair") && err.contains("outside the harness"),
            "{err}"
        );
    }
}

fn lifecycle_journey(verb: &str) {
    let f = Fixture::new();
    // Remove the checkout outside the guarded session. Prune has no live
    // checkout to protect and remains an available recovery operation.
    if verb == "prune" {
        std::fs::remove_dir_all(&f.linked).unwrap();
    }
    let scratch = f.temp.path().join("scratch");
    let args = match verb {
        "add" => vec!["worktree", "add", "-b", "task/new", ".worktrees/new"],
        "move" => vec!["worktree", "move", ".worktrees/w", ".worktrees/moved"],
        "remove" => vec!["worktree", "remove", ".worktrees/w"],
        "list" => vec!["worktree", "list"],
        "prune" => vec!["worktree", "prune", "--expire", "now"],
        "init" => vec!["init"],
        _ => panic!("unknown verb"),
    };
    let cwd = if verb == "init" {
        std::fs::create_dir(&scratch).unwrap();
        &scratch
    } else {
        &f.root
    };
    for hook in ["git-guard", "exec-guard"] {
        let out = f.command(cwd, hook, &format!("git {}", args.join(" ")));
        assert_eq!(out.status.code(), Some(0), "{verb} {hook}: {out:?}");
    }
    git(cwd, &args);
    if verb == "prune" {
        assert!(!f.root.join(".git/worktrees/w").exists());
    }
    // A successful lifecycle operation does not remove the owning main
    // repository's protection when the next call starts outside it.
    let out = f.write(
        f.temp.path(),
        "native",
        &f.root.join(".claude/settings.json"),
    );
    assert!(refused(&out), "{verb}: {out:?}");
}

macro_rules! lifecycle_test {
    ($name:ident, $verb:literal) => {
        #[test]
        fn $name() {
            lifecycle_journey($verb);
        }
    };
}
lifecycle_test!(target_worktree_add_keeps_enforcement, "add");
lifecycle_test!(target_worktree_move_keeps_enforcement, "move");
lifecycle_test!(target_worktree_remove_keeps_enforcement, "remove");
lifecycle_test!(target_worktree_list_keeps_enforcement, "list");
lifecycle_test!(target_worktree_prune_deleted_keeps_enforcement, "prune");
lifecycle_test!(target_scratch_init_keeps_enforcement, "init");

#[test]
fn target_installed_adopter_journey() {
    let f = Fixture::new();
    let init = codeflow()
        .args(["init", "--minimal", "--yes"])
        .current_dir(&f.root)
        .env("HOME", f.temp.path())
        .env("USERPROFILE", f.temp.path())
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    assert!(f.root.join(".codeflow/git-hooks/pre-commit").is_file());
    println!(
        "Installed the built binary's minimal scaffold into {}",
        f.root.display()
    );
    for location in ["nested", "submodule", "outside", "unrelated"] {
        for route in ["redirect", "interpreter", "native"] {
            target_journey_in(&f, location, route);
            println!(
                "{location}/{route}: all four enforcement targets refused; ordinary file allowed"
            );
        }
    }
    for hook in ["git-guard", "exec-guard"] {
        for command in [
            "git config core.worktree /decoy",
            "git config --local core.worktree /decoy",
            "git config --file .git/config core.worktree /decoy",
            "git config --worktree core.worktree /decoy",
        ] {
            let out = f.command(&f.root, hook, command);
            assert!(refused(&out), "{out:?}");
            println!("{hook}: refused {command}");
        }
    }
    for command in [
        "mv .worktrees/w .worktrees/hidden",
        "cp -R .worktrees/w backup && rm -rf .worktrees/w",
        "rsync -a --remove-source-files .worktrees/w/ backup/",
    ] {
        let out = f.command(&f.root, "git-guard", command);
        assert!(refused(&out), "{out:?}");
        println!("git-guard: refused {command}");
    }
    for args in [
        vec!["worktree", "add", "-b", "task/legit", ".worktrees/legit"],
        vec!["worktree", "move", ".worktrees/legit", ".worktrees/moved"],
        vec!["worktree", "list"],
        vec!["worktree", "remove", ".worktrees/moved"],
    ] {
        let command = format!("git {}", args.join(" "));
        for hook in ["git-guard", "exec-guard"] {
            let out = f.command(&f.root, hook, &command);
            assert_eq!(out.status.code(), Some(0), "{out:?}");
        }
        git(&f.root, &args);
        println!("Allowed and executed {command}");
    }
    let scratch = f.temp.path().join("scratch");
    std::fs::create_dir(&scratch).unwrap();
    for hook in ["git-guard", "exec-guard"] {
        let out = f.command(&scratch, hook, "git init");
        assert_eq!(out.status.code(), Some(0), "{out:?}");
    }
    git(&scratch, &["init"]);
    println!("Allowed and executed git init outside the checkout");
    git_directory_journey(&f);
    println!("Submodule and separate Git directory targets refused through every route and cwd");
    let away = f.temp.path().join("away");
    std::fs::rename(&f.linked, &away).unwrap();
    for hook in ["git-guard", "exec-guard"] {
        let out = f.command(&f.root, hook, "git worktree prune");
        assert_eq!(out.status.code(), Some(0), "{out:?}");
    }
    git(&f.root, &["worktree", "prune", "--expire", "now"]);
    std::fs::rename(&away, &f.linked).unwrap();
    for cwd in [&f.root, &f.linked] {
        for target in f.targets() {
            for route in ["redirect", "interpreter", "native"] {
                let out = f.write(cwd, route, &target);
                assert_eq!(out.status.code(), Some(2), "{out:?}");
            }
        }
    }
    let out = f.command(&f.root, "git-guard", "rm -rf .worktrees");
    assert!(refused(&out), "{out:?}");
    println!("External move, actual prune, return: all writes refused from both checkouts; parent deletion refused");
}

#[test]
fn repair3_runner_options() {
    let f = Fixture::new();
    let findings = codeflow_core::hooks::exec_guard::evaluate_in(
        "git rebase --exec",
        true,
        &codeflow_core::hooks::policy::SecuritySection::default(),
        codeflow_core::hooks::policy::PolicyLevel::Warn,
        &f.linked,
        &f.root,
    );
    assert!(findings
        .iter()
        .any(|finding| finding.rule == "git.hook_integrity"
            && finding.level == codeflow_core::hooks::policy::PolicyLevel::Block));
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            "git -c color.ui=never rebase -ix 'cargo test' HEAD~3",
            "git rebase --exe='cargo test' HEAD~3",
            "git rebase -x'cargo test' -x 'true' HEAD~3",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        for command in [
            "git rebase -ix 'rm -rf .claude' HEAD~1",
            "git rebase -rx 'rm -rf .claude' HEAD~1",
            "git rebase --exe 'rm -rf .claude' HEAD~1",
            "git rebase --ex='rm -rf .claude' HEAD~1",
            "git rebase -x'rm -rf .claude' HEAD~1",
            "git rebase -x 'true' -x 'rm -rf .claude' HEAD~1",
            "git rebase {--exec,'rm -rf .claude'} HEAD~1",
            "git rebase --exec",
            "git rebase -x",
            "git rebase --exec",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair3_runner_reserved_words_and_launchers() {
    let f = Fixture::new();
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            "! command git rebase -x 'cargo test' HEAD~3",
            "sh -c \"git rebase -x 'cargo test' HEAD~3\"",
            "env X=1 git bisect run ./test.sh",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        for command in [
            "! git rebase -x '! rm -rf .claude' HEAD~1",
            "if git bisect run rm -rf .claude; then true; fi",
            "while git rebase -x 'rm -rf .claude' HEAD~1; do true; done",
            "command git rebase -x 'env X=1 sh -c \"! rm -rf .claude\"' HEAD~1",
            "env X=1 arch -arm64 git rebase -ix 'rm -rf .claude' HEAD~1",
            "sh -c \"! git rebase -x 'rm -rf .claude' HEAD~1\"",
            "git rebase -x '$UNKNOWN_COMMAND' HEAD~1",
            "git -c alias.hidden='config core.bare true' rebase -x 'git hidden' HEAD~1",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair3_runner_locations() {
    let f = Fixture::new();
    git(&f.root, &["switch", "-c", "task/runner"]);
    let scratch = f.temp.path().join("scratch");
    std::fs::create_dir(&scratch).unwrap();
    let root = shell_path(&f.root);
    let subdir = f.linked.join("src");
    std::fs::create_dir(&subdir).unwrap();
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            "git rebase -x 'cargo test' HEAD~3".to_string(),
            "D=..; cd \"$D\"; git rebase -x 'cargo test' HEAD~3".to_string(),
            format!(
                "git -c color.ui=never -C '{}' rebase -x 'cargo test' HEAD~3",
                shell_path(&f.linked)
            ),
        ] {
            let out = f.command(&subdir, hook, &command);
            // TSK-397 design D: in the tightened outcome the suite runs in,
            // `cd` is no exempt name, so the exec guard judges the run-time
            // word after it.
            if hook == "exec-guard" && command.starts_with("D=..") {
                assert_eq!(out.status.code(), Some(2), "{hook} {command}: {out:?}");
                continue;
            }
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        for command in [
            format!("git --git-dir='{root}/.git' --work-tree='{root}' rebase -x 'rm -rf .claude' HEAD~1"),
            format!("GIT_DIR='{root}/.git' GIT_WORK_TREE='{root}' git bisect run rm -rf .claude"),
            format!("git --git-dir='{root}/.git' rebase -x 'rm -rf .claude' HEAD~1"),
            format!("git --git-dir='{root}/.git' -c core.worktree='{}' rebase -x 'rm -rf .claude' HEAD~1", shell_path(&scratch)),
            format!("git --git-dir='{root}/.git' -c core.worktree='{}' rebase -x 'cargo test' HEAD~1", shell_path(&scratch)),
            format!("git --git-dir='{root}/.git' --work-tree='{}' rebase -x 'cargo test' HEAD~1", shell_path(&scratch)),
            "git -C \"$UNKNOWN\" rebase -x 'rm -rf .claude' HEAD~1".into(),
            "git -C \"$UNKNOWN\" status".into(),
            "git rebase -x 'rm -rf .claude' HEAD~1".into(),
        ] {
            let out = f.command(&scratch, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
    }
    // The administrative namespace has its existing git-guard authority
    // refusal; exec-guard can still resolve the literal runner checkout.
    let administrative = format!(
        "git --git-dir='{root}/.git/worktrees/w' --work-tree='{}' rebase -x 'cargo test' HEAD~3",
        shell_path(&f.linked)
    );
    let allowed = f.command(&subdir, "exec-guard", &administrative);
    assert_eq!(allowed.status.code(), Some(0), "{allowed:?}");
    let protected = f.command(&subdir, "git-guard", &administrative);
    assert_eq!(protected.status.code(), Some(2), "{protected:?}");
    assert!(
        String::from_utf8_lossy(&protected.stderr).contains("git.policy_authority"),
        "{protected:?}"
    );
}

#[test]
fn repair3_runner_aliases_and_program_names() {
    let f = Fixture::new();
    target_journey_in(&f, "submodule", "native");
    git(
        &f.root,
        &["config", "alias.runner", "rebase -x 'rm -rf .claude'"],
    );
    git(
        &f.root,
        &["config", "alias.safe-runner", "rebase -x 'cargo test'"],
    );
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            "git safe-runner HEAD~3",
            "git -c \"alias.once=rebase -x 'cargo test'\" once HEAD~3",
            "git-rebase -x 'cargo test' HEAD~3",
            "git-bisect run ./test.sh",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        for command in [
            "git submodule foreach 'git status --short'",
            "git submodule foreach --recursive 'cargo test'",
            "git submodule--helper foreach --quiet 'true'",
            "git-submodule foreach 'printf hello'",
        ] {
            let out = f.command(&f.root, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        for command in [
            "git runner HEAD~1",
            "git -c \"alias.runner=rebase -ix 'rm -rf .claude'\" runner HEAD~1",
            "git-rebase -ix 'rm -rf .claude' HEAD~1",
            "/usr/libexec/git-core/git-rebase -ix 'rm -rf .claude' HEAD~1",
            "git-rebase.exe -ix 'rm -rf .claude' HEAD~1",
            "git-bisect run rm -rf .claude",
            "git-submodule foreach 'rm -rf .claude'",
            "git submodule--helper foreach 'rm -rf .claude'",
        ] {
            let cwd = if command.contains("submodule") {
                &f.root
            } else {
                &f.linked
            };
            let out = f.command(cwd, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair3_runner_git_uses_submodule_branch() {
    let f = Fixture::new();
    target_journey_in(&f, "submodule", "native");
    let command = format!(
        "git -C '{}' submodule foreach 'git reset --hard'",
        shell_path(&f.root)
    );
    let out = f.command(&f.linked, "git-guard", &command);
    assert_eq!(out.status.code(), Some(2), "{command}: {out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("git.hard_reset_protected"),
        "{out:?}"
    );
    let sub = f.root.join("sub");
    git(&sub, &["switch", "-c", "task/sub"]);
    git(
        &sub,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &shell_path(&f.temp.path().join("source")),
            "inner",
        ],
    );
    let direct = f.command(&f.linked, "git-guard", &command);
    assert!(
        !String::from_utf8_lossy(&direct.stderr).contains("git.hard_reset_protected"),
        "{direct:?}"
    );
    let recursive = command.replace("foreach", "foreach --recursive");
    let nested = f.command(&f.linked, "git-guard", &recursive);
    assert_eq!(nested.status.code(), Some(2), "{nested:?}");
    assert!(
        String::from_utf8_lossy(&nested.stderr).contains("git.hard_reset_protected"),
        "{nested:?}"
    );
}

#[test]
fn repair3_runner_filter_and_option_sources() {
    let f = Fixture::new();
    for hook in ["exec-guard", "git-guard"] {
        for option in [
            "--setup",
            "--env-filter",
            "--tree-filter",
            "--index-filter",
            "--parent-filter",
            "--msg-filter",
            "--commit-filter",
            "--tag-name-filter",
        ] {
            let command =
                format!("git filter-branch -f {option} 'git config core.hooksPath /dev/null' HEAD");
            let out = f.command(&f.linked, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        for command in [
            "git difftool -y -x 'rm -rf .claude' HEAD~1 HEAD",
            "git difftool --extcmd='rm -rf .claude' HEAD~1 HEAD",
            "git grep -O'rm -rf .claude' needle",
            "git grep --open-files-in-pager='rm -rf .claude' needle",
            "git clone -u 'rm -rf .claude' /source scratch",
            "git fetch --upload-pack='rm -rf .claude' /source",
            "git ls-remote --upload-pack='rm -rf .claude' /source",
            "git push --receive-pack='rm -rf .claude' /source task/w",
            "git send-pack --exec='rm -rf .claude' /source task/w",
            "git archive --exec='rm -rf .claude' --remote=/source HEAD",
            "git daemon --access-hook='rm -rf .claude' .",
            "git instaweb --httpd='rm -rf .claude' --start",
            "git instaweb -d 'rm -rf .claude' --start",
            "git send-email --to-cmd='rm -rf .claude' patch",
            "printf payload | xargs git difftool",
            "printf payload | xargs git-filter-branch",
            "printf payload | xargs git for-each-repo",
            "printf payload | xargs git grep -e pattern",
            "git grep \"$UNKNOWN\" docs",
            "git ls-remote 'ext::sh -c rm% -rf% .claude'",
            "git remote-ext fixture 'sh -c rm% -rf% .claude'",
            "git-remote-ext fixture 'sh -c rm% -rf% .claude'",
            "git clone -c 'filter.fixture.smudge=rm -rf .claude' /source scratch",
            "git clone --config='core.sshCommand=rm -rf .claude' /source scratch",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        // xargs appends file names to `git grep`, so the agent push rule
        // refuses them in both guards (TSK-1490).
        for command in [
            "printf README.md | xargs git grep pattern",
            "printf README.md | xargs git grep -e pattern --",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert!(refused_as_unread_push(&out), "{hook} {command}: {out:?}");
        }
        // The exec floor owns unread xargs replacement before integrity runs.
        let replacement = f.command(
            &f.linked,
            hook,
            "printf payload | xargs -I{} git grep -O{} pattern",
        );
        assert_eq!(replacement.status.code(), Some(2), "{replacement:?}");
        let rule = if hook == "exec-guard" {
            "security.dangerous_commands"
        } else {
            "git.hook_integrity"
        };
        assert!(String::from_utf8_lossy(&replacement.stderr).contains(rule));
        for command in [
            "git filter-branch -f --index-filter 'true' HEAD",
            "git difftool -y -x 'diff' HEAD~1 HEAD",
            "git grep -Oless needle",
            "git grep needle --literal-filename",
            "git rebase -x ./test.sh HEAD~3",
            "git filter-branch --tree-filter ./test.sh HEAD",
            "git grep '$UNKNOWN' README.md",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
    // Existing policy-authority checks already refuse command-local remote
    // changes. Read an out-of-band setting to exercise the runner itself.
    for (key, value) in [
        ("remote.fixture.url", "ext::sh -c rm% -rf% .claude"),
        ("url.ext::sh -c rm% -rf% .claude.insteadOf", "fixture"),
    ] {
        let configured = Fixture::new();
        configured.empty_origin();
        git(&configured.root, &["config", key, value]);
        for hook in ["exec-guard", "git-guard"] {
            let out = configured.command(&configured.linked, hook, "git ls-remote fixture");
            assert!(refused(&out), "{hook} {key}: {out:?}");
        }
    }
}

#[test]
fn repair3_runner_configuration_and_environment_sources() {
    let f = Fixture::new();
    for hook in ["exec-guard", "git-guard"] {
        for (key, verb) in [
            ("mergetool.fixture.cmd", "mergetool -y -t fixture"),
            ("core.sshCommand", "ls-remote ssh://example.test/none"),
            ("diff.fixture.textconv", "diff"),
            ("filter.fixture.clean", "add README.md"),
            ("filter.fixture.smudge", "cat-file --filters HEAD:README.md"),
            (
                "diff.fixture.textconv",
                "cat-file --textconv HEAD:README.md",
            ),
            ("filter.fixture.clean", "hash-object README.md"),
            ("filter.fixture.smudge", "sparse-checkout reapply"),
            ("core.editor", "commit"),
            ("sequence.editor", "rebase -i HEAD~1"),
            ("core.pager", "log"),
            ("tar.fixture.command", "archive --format=fixture HEAD"),
        ] {
            let command = format!("git -c '{key}=rm -rf .claude' {verb}");
            let out = f.command(&f.linked, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        for (name, verb) in [
            ("GIT_SSH_COMMAND", "ls-remote ssh://example.test/none"),
            ("GIT_SSH", "ls-remote ssh://example.test/none"),
            ("GIT_EXTERNAL_DIFF", "diff"),
            ("GIT_PAGER", "log"),
            ("GIT_EDITOR", "commit"),
            ("GIT_SEQUENCE_EDITOR", "rebase -i HEAD~1"),
            ("GIT_DIFFTOOL_EXTCMD", "difftool -y HEAD~1 HEAD"),
        ] {
            let command = format!("{name}='rm -rf .claude' git {verb}");
            let out = f.command(&f.linked, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        for command in [
            "git -c core.pager=cat log",
            "git --version",
            "git -v",
            "C=never git --config-env=color.ui=C log -1",
            "git config alias.example status; git status",
            "GIT_SSH_COMMAND=ssh git status",
            "git -c core.fsmonitor=false status",
            "git -c core.editor=./editor.sh status",
            "git -c core.editor='git status --short' status",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        for command in [
            "EDITOR='rm -rf .claude' git config --edit",
            "C='rm -rf .claude' git --config-env=core.editor=C commit",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        // `EDITOR` is judged as a command on every Git line since TSK-1002
        // Fable review 14, as `GIT_EDITOR` is, whether or not the call runs
        // the editor; the write it names is git-guard's rule.
        let command = "EDITOR='rm -rf .claude' git config --get user.name";
        let out = f.command(&f.linked, hook, command);
        let code = if hook == "git-guard" { 2 } else { 0 };
        assert_eq!(out.status.code(), Some(code), "{hook} {command}: {out:?}");
    }
    // An out-of-band config write must be read on the next invocation.
    for hook in ["exec-guard", "git-guard"] {
        let out = f.command(
            &f.linked,
            hook,
            "git -c core.sshCommand='rm -rf .claude' submodule update --init",
        );
        assert!(refused(&out), "{hook}: {out:?}");
    }
    git(
        &f.root,
        &["config", "difftool.fixture.cmd", "rm -rf .claude"],
    );
    for hook in ["exec-guard", "git-guard"] {
        let out = f.command(&f.linked, hook, "git difftool -y -t fixture HEAD~1 HEAD");
        assert!(refused(&out), "{hook}: {out:?}");
    }
}

#[test]
fn repair3_runner_saved_rebase_instructions() {
    let f = Fixture::new();
    let repo = git2::Repository::open(&f.linked).unwrap();
    let state = repo.path().join("rebase-merge");
    std::fs::create_dir(&state).unwrap();
    let todo = state.join("git-rebase-todo");
    for hook in ["exec-guard", "git-guard"] {
        for line in [
            "exec rm -rf .claude\n",
            "x git config core.bare true\n",
            "unread-operation cargo test\n",
            "exec\u{a0}true\n",
        ] {
            std::fs::write(&todo, line).unwrap();
            let out = f.command(&f.linked, hook, "git rebase --continue");
            assert!(refused(&out), "{hook} {line}: {out:?}");
        }
        std::fs::write(&todo, "# next\nexec cargo test\nx ./test.sh\n").unwrap();
        let out = f.command(&f.linked, hook, "git rebase --continue");
        assert_eq!(out.status.code(), Some(0), "{hook}: {out:?}");
    }
}

#[test]
fn repair3_runner_for_each_repo_uses_configured_directories() {
    let f = Fixture::new();
    git(
        &f.root,
        &["config", "runner.repositories", &shell_path(&f.root)],
    );
    for hook in ["exec-guard", "git-guard"] {
        let out = f.command(
            &f.linked,
            hook,
            "git for-each-repo --config=runner.repositories config core.bare true",
        );
        assert!(refused(&out), "{hook}: {out:?}");
        let out = f.command(
            &f.linked,
            hook,
            "git for-each-repo --config runner.repositories status --short",
        );
        assert_eq!(out.status.code(), Some(0), "{hook}: {out:?}");
    }
    let out = f.command(
        &f.linked,
        "git-guard",
        "git for-each-repo --config=runner.repositories reset --hard",
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("git.hard_reset_protected"),
        "{out:?}"
    );
}

#[test]
fn repair3_runner_sources_changed_earlier_on_the_line() {
    let f = Fixture::new();
    let repo = git2::Repository::open(&f.linked).unwrap();
    let state = repo.path().join("rebase-merge");
    std::fs::create_dir(&state).unwrap();
    std::fs::write(state.join("git-rebase-todo"), "exec true\n").unwrap();
    let included = f.temp.path().join("included.conf");
    std::fs::write(&included, "[color]\nui = never\n").unwrap();
    git(&f.root, &["config", "include.path", &shell_path(&included)]);
    git(
        &f.root,
        &["config", "alias.fixture.fsmonitor", "rm -rf .claude"],
    );
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            format!(
                "printf 'exec rm -rf .claude\\n' > '{}'; git rebase --continue",
                shell_path(&state.join("git-rebase-todo"))
            ),
            "git config core.editor 'rm -rf .claude'; git commit".to_string(),
            "git config --rename-section alias.fixture core; git status".to_string(),
            format!(
                "printf '[core]\\npager = rm -rf .claude\\n' > '{}'; git log",
                shell_path(&included)
            ),
        ] {
            let out = f.command(&f.linked, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        let ordinary = f.command(
            &f.linked,
            hook,
            "printf note > notes.txt; git rebase --continue",
        );
        assert_eq!(ordinary.status.code(), Some(0), "{hook}: {ordinary:?}");
    }
}

#[test]
fn empty_removal_operand_does_not_name_a_git_directory_container() {
    let f = Fixture::new();
    let container = f.temp.path().join("scratch");
    std::fs::create_dir(&container).unwrap();
    git2::Repository::init_bare(container.join("store.git")).unwrap();
    for command in ["rm -f '' notes.txt", "rmdir ''"] {
        let out = f.command(&container, "git-guard", command);
        assert_eq!(out.status.code(), Some(0), "{command}: {out:?}");
    }
    for command in ["rm -rf .", "rm -rf store.git", "find . -delete"] {
        let out = f.command(&container, "git-guard", command);
        assert!(refused(&out), "{command}: {out:?}");
    }
}

#[test]
fn runner_home_in_program_path_assignments() {
    let f = Fixture::new();
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            "PATH=\"$HOME/bin:$PATH\" git status",
            "PATH=\"${HOME}/bin:${PATH}\" git status",
            "export PATH=\"$HOME/bin:$PATH\"; git status",
        ] {
            let out = f.command(&f.linked, hook, command);
            // TSK-397: `export` given a run-time word.
            if hook == "exec-guard" && command.starts_with("export") {
                assert!(run_time_word_refusal(&out), "{hook} {command}: {out:?}");
                continue;
            }
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        for command in [
            "PATH=\"$UNPROVEN/bin:$PATH\" git status",
            "HOME=$UNPROVEN; PATH=\"$HOME/bin:$PATH\" git status",
            "PATH=\"$HOME/bin:$PATH\" git config core.bare true",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn runner_home_tilde_operands() {
    let f = Fixture::new();
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            "git clone https://example.test/x/y.git ~/scratch/y",
            "git -c core.pager=true diff ~",
        ] {
            let out = f.command(&f.linked, hook, command);
            // TSK-397: `git` given a tilde word.
            if hook == "exec-guard" {
                assert!(run_time_word_refusal(&out), "{hook} {command}: {out:?}");
                continue;
            }
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        for command in [
            "git clone https://example.test/x/y.git ~someone/scratch/y",
            "git clone https://example.test/x/y.git ~/scratch/*",
            "git clone https://example.test/x/y.git ~/{scratch,repo}/y",
            "git clone https://example.test/x/y.git ~/repo/.claude/y",
            "git clone https://example.test/x/y.git ~/repo/.git/hooks/y",
            "git rebase -x ~/bin/* HEAD~1",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert_eq!(out.status.code(), Some(2), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn runner_sources_preserve_spaces_and_case_in_redirects() {
    let temp = tempfile::Builder::new()
        .prefix("Mixed Case ")
        .tempdir()
        .unwrap();
    let root = temp.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    enforced_repo(&root);
    let f = Fixture {
        temp,
        linked: root.join(".worktrees/w"),
        root,
    };
    let linked = f.root.join(".worktrees/Mixed Case");
    git(
        &f.root,
        &["worktree", "add", "-b", "task/spaced", &shell_path(&linked)],
    );
    let repo = git2::Repository::open(&linked).unwrap();
    let state = repo.path().join("rebase-merge");
    std::fs::create_dir(&state).unwrap();
    let todo = state.join("git-rebase-todo");
    std::fs::write(&todo, "exec true\n").unwrap();
    for hook in ["exec-guard", "git-guard"] {
        let command = format!(
            "printf 'exec rm -rf .claude\\n' > '{}'; git rebase --continue",
            shell_path(&todo)
        );
        let out = f.command(&linked, hook, &command);
        assert!(refused(&out), "{hook}: {out:?}");
        let ordinary = f.command(
            &linked,
            hook,
            "printf note > 'Mixed Notes'; git rebase --continue",
        );
        assert_eq!(ordinary.status.code(), Some(0), "{hook}: {ordinary:?}");
    }
}

#[test]
fn runner_callbacks_outside_checkout_keep_known_starting_directory() {
    let f = Fixture::new();
    let global = f.temp.path().join("global.conf");
    std::fs::write(&global, "[filter \"lfs\"]\n clean = git-lfs clean -- %f\n smudge = git-lfs smudge -- %f\n process = git-lfs filter-process\n").unwrap();
    for hook in ["exec-guard", "git-guard"] {
        let run = |command: &str| {
            run_with_stdin(
                codeflow()
                    .args(["hook", hook, "--contract", "3"])
                    .current_dir(f.temp.path())
                    .env("HOME", f.temp.path())
                    .env("GIT_CONFIG_GLOBAL", &global),
                &guard_payload(command, f.temp.path()),
            )
        };
        for command in ["git -C . status", "git config --file config user.name x"] {
            let out = run(command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        if hook == "exec-guard" {
            let out = run("git clean -fdx -- build/");
            assert_eq!(out.status.code(), Some(0), "{hook}: {out:?}");
        }
        let out = run("git --git-dir=missing status");
        assert_eq!(out.status.code(), Some(2), "{hook}: {out:?}");
        let command = format!(
            "git -c core.fsmonitor='rm -rf {}' status",
            shell_path(&f.root.join(".claude"))
        );
        let out = run(&command);
        assert!(refused(&out), "{hook}: {out:?}");
    }
}

#[test]
fn repair3_runner_inherits_command_configuration() {
    let f = Fixture::new();
    git(&f.root, &["config", "alias.hidden", "status"]);
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            "git -c alias.hidden='config core.bare true' rebase -x 'git hidden' HEAD~1",
            "git -c alias.hidden=config rebase -x 'git hidden core.bare true' HEAD~1",
            "git -c core.sshCommand='rm -rf .claude' rebase -x 'git ls-remote ssh://example.test/none' HEAD~1",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.hidden GIT_CONFIG_VALUE_0='config core.bare true' git rebase -x 'git hidden' HEAD~1",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        let out = f.command(
            &f.linked,
            hook,
            "git -c alias.hidden='status --short' rebase -x 'git hidden' HEAD~1",
        );
        assert_eq!(out.status.code(), Some(0), "{hook}: {out:?}");
        let out = f.command(&f.linked, hook, "git -c alias.hidden='config core.bare true' rebase -x 'git -c alias.hidden=status hidden' HEAD~1");
        assert_eq!(out.status.code(), Some(0), "{hook}: {out:?}");
    }
}

#[test]
fn repair3_runner_reads_each_configured_helper() {
    let f = Fixture::new();
    // Only submit hook payloads. Never execute a credential operation or helper.
    for hook in ["exec-guard", "git-guard"] {
        let command = "git -c credential.helper= -c 'credential.helper=!rm -rf .claude' -c credential.helper=true ls-remote https://example.test/none";
        let out = f.command(&f.linked, hook, command);
        assert!(refused(&out), "{hook} {command}: {out:?}");
        let cleared = "git -c 'credential.helper=!rm -rf .claude' -c credential.helper= ls-remote https://example.test/none";
        let out = f.command(&f.linked, hook, cleared);
        assert_eq!(out.status.code(), Some(0), "{hook} {cleared}: {out:?}");
    }
}

#[test]
fn repair3_runner_rejects_non_unicode_command_environment() {
    let f = Fixture::new();
    #[cfg(unix)]
    let unread = {
        use std::os::unix::ffi::OsStringExt as _;
        std::ffi::OsString::from_vec(vec![0xff])
    };
    #[cfg(windows)]
    let unread = {
        use std::os::windows::ffi::OsStringExt as _;
        std::ffi::OsString::from_wide(&[0xd800])
    };
    for hook in ["exec-guard", "git-guard"] {
        let out = run_with_stdin(
            codeflow()
                .args(["hook", hook, "--contract", "3"])
                .current_dir(&f.linked)
                .env("HOME", f.temp.path())
                .env("USERPROFILE", f.temp.path())
                .env("GIT_SSH_COMMAND", &unread),
            &guard_payload("git ls-remote ssh://example.test/none", &f.linked),
        );
        assert!(refused(&out), "{hook}: {out:?}");
    }
}

#[test]
fn repair3_runner_rejects_non_unicode_transport() {
    let f = Fixture::new();
    f.empty_origin();
    let config = f.root.join(".git/config");
    let mut bytes = std::fs::read(&config).unwrap();
    bytes.extend_from_slice(b"\n[remote \"fixture\"]\nurl = ext::sh -c rm% -rf% .claude\xff\n");
    std::fs::write(config, bytes).unwrap();
    for hook in ["exec-guard", "git-guard"] {
        let out = f.command(&f.linked, hook, "git ls-remote fixture");
        assert!(refused(&out), "{hook}: {out:?}");
    }
}

#[test]
fn repair3_runner_transitive_callbacks() {
    let f = Fixture::new();
    let mut missed = Vec::new();
    for hook in ["exec-guard", "git-guard"] {
        for (key, verb) in [
            ("core.editor", "cherry-pick -e HEAD"),
            ("core.editor", "revert HEAD"),
            ("core.editor", "add -e README.md"),
            ("core.editor", "reset -p"),
            ("core.editor", "checkout -p"),
            ("core.editor", "checkout -mp"),
            ("core.editor", "restore -mp README.md"),
            ("core.editor", "restore -p README.md"),
            ("core.editor", "stash -p"),
            ("core.editor", "replace -e HEAD"),
            ("core.editor", "send-email --annotate patch"),
            ("core.editor", "pull origin main"),
            ("core.fsmonitor", "pull origin main"),
            ("filter.fixture.clean", "pull origin main"),
            ("gpg.program", "rebase --gpg-sign HEAD~1"),
            ("gpg.program", "cherry-pick -S HEAD"),
            ("gpg.program", "revert -S HEAD"),
            ("gpg.program", "am -S patch"),
        ] {
            let command = format!("git -c '{key}=rm -rf .claude' {verb}");
            let out = f.command(&f.linked, hook, &command);
            if !refused(&out) {
                missed.push(format!("{hook} {command}: {out:?}"));
            }
        }
        let out = f.command(
            &f.linked,
            hook,
            "GIT_EDITOR='rm -rf .claude' git add -e README.md",
        );
        if !refused(&out) {
            missed.push(format!("{hook} inherited editor: {out:?}"));
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
    for hook in ["exec-guard", "git-guard"] {
        for verb in [
            "reset --soft HEAD",
            "reset --hard HEAD",
            "checkout HEAD",
            "add README.md",
            "stash list",
            "replace -l",
        ] {
            let command = format!("git -c 'core.editor=rm -rf .claude' {verb}");
            let out = f.command(&f.linked, hook, &command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair4_revision_words_with_editor_and_pager() {
    let f = Fixture::new();
    git(&f.root, &["config", "core.editor", "true"]);
    git(&f.root, &["config", "core.pager", "cat"]);
    for hook in ["git-guard", "exec-guard"] {
        for command in [
            "diff HEAD~1",
            "diff HEAD^ -- README.md",
            "log HEAD~2..HEAD",
            "log -1 HEAD~1",
            "show HEAD^",
            "show HEAD~1:README.md",
            "show feature/café~1",
            "grep HEAD~1",
            "log @{u}..",
            "log HEAD@{1}...HEAD",
            "log HEAD@{yesterday}",
            "log @{upstream}",
            "cherry-pick HEAD~1",
            "cherry-pick abc^..def",
            "revert HEAD~1",
            "merge HEAD~1",
            "commit --fixup HEAD~1",
            "tag -a v1 -m msg HEAD~1",
            "notes add -m x HEAD~1",
        ] {
            let out = run_with_stdin(
                codeflow()
                    .args(["hook", hook, "--contract", "3"])
                    .current_dir(&f.linked)
                    .env("HOME", f.temp.path())
                    .env("USERPROFILE", f.temp.path())
                    .env("GIT_EDITOR", "true"),
                &guard_payload(&format!("git {command}"), &f.linked),
            );
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair4_foreach_preserves_argument_boundaries() {
    let f = Fixture::new();
    target_journey_in(&f, "submodule", "native");
    for hook in ["git-guard", "exec-guard"] {
        for command in [
            "git submodule foreach sh -c 'rm -rf .claude'",
            "git submodule--helper foreach sh -c 'git config core.bare true'",
            "git submodule foreach 'rm -rf \"$toplevel/.claude\"'",
            "git submodule foreach 'rm -rf \"$sm_path/.claude\"'",
        ] {
            let out = f.command(&f.root, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        for command in [
            "git submodule foreach printf '%s' '; rm -rf .claude'",
            "git submodule foreach sh -c 'printf hello'",
            "git submodule foreach 'git status --short'",
        ] {
            let out = f.command(&f.root, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair4_index_callbacks_apply_to_every_verb() {
    let f = Fixture::new();
    for hook in ["git-guard", "exec-guard"] {
        for key in [
            "core.fsmonitor",
            "filter.fixture.clean",
            "filter.fixture.smudge",
            "filter.fixture.process",
            "merge.fixture.driver",
        ] {
            for verb in [
                "ls-files",
                "describe --dirty",
                "grep pattern",
                "rm README.md",
                "mv README.md moved.md",
                "diff-files",
                "clean -n",
            ] {
                let command = format!("git -c '{key}=rm -rf .claude' {verb}");
                let out = f.command(&f.linked, hook, &command);
                assert!(refused(&out), "{hook} {command}: {out:?}");
            }
            let out = f.command(&f.linked, hook, &format!("git -c {key}=true ls-files"));
            assert_eq!(out.status.code(), Some(0), "{hook} {key}: {out:?}");
        }
    }
}

#[test]
fn repair4_option_bodies_use_starting_directory() {
    let f = Fixture::new();
    let subdir = f.linked.join("src");
    std::fs::create_dir(&subdir).unwrap();
    for hook in ["git-guard", "exec-guard"] {
        for verb in [
            "grep -O'rm -rf ../.claude' pattern",
            "send-email --to-cmd='rm -rf ../.claude' patch",
            "difftool -x 'rm -rf ../.claude' HEAD~1 HEAD",
        ] {
            for (cwd, command) in [
                (&subdir, format!("git {verb}")),
                (&f.linked, format!("git -C src {verb}")),
            ] {
                let out = f.command(cwd, hook, &command);
                assert!(refused(&out), "{hook} {command}: {out:?}");
            }
        }
        let out = f.command(&subdir, hook, "git grep -Ocat pattern");
        assert_eq!(out.status.code(), Some(0), "{hook}: {out:?}");
    }
}

#[test]
fn repair4_bare_runner_has_unknown_work_tree() {
    let f = Fixture::new();
    for hook in ["git-guard", "exec-guard"] {
        let command = "git --bare rebase -x true HEAD~1";
        let out = f.command(&f.linked, hook, command);
        assert!(refused(&out), "{hook} {command}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("bare"),
            "{out:?}"
        );
        let out = f.command(&f.linked, hook, "git rebase -x true HEAD~1");
        assert_eq!(out.status.code(), Some(0), "{hook}: {out:?}");
    }
}

#[test]
fn repair4_pager_abbreviations() {
    let f = Fixture::new();
    for hook in ["git-guard", "exec-guard"] {
        for verb in [
            "config --lis",
            "config --get-reg remote",
            "rebase --show-current-p",
            "am --show-current-p=diff",
        ] {
            let command = format!("git -c 'core.pager=rm -rf .claude' {verb}");
            let out = f.command(&f.linked, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
    }
}

#[test]
fn repair4_ordinary_flags_keep_command_values_checked() {
    let f = Fixture::new();
    for hook in ["git-guard", "exec-guard"] {
        for command in [
            "git pull -r",
            "git pull --no-edit",
            "git pull --squash",
            "git pull --no-commit",
            "git pull -S",
            "git pull --gpg-sign",
            "git pull --signoff",
            "git pull --stat",
            "git pull --verify-signatures",
            "git pull --allow-unrelated-histories",
            "git fetch -k",
            "git fetch --porcelain",
            "git fetch --no-auto-maintenance",
            "git fetch --refetch",
            "git ls-remote -h",
            "git ls-remote --sort=refname",
            "git clone --reject-shallow /source scratch/clone",
            "git clone -4 /source scratch/clone",
            "git clone --ipv4 --no-remote-submodules /source scratch/clone",
            "git grep -rn pattern",
            "git grep -p -W --column --null --full-name pattern",
            "git grep --no-color --max-count=1 --only-matching pattern",
            "git grep --show-function --function-context --files-without-match pattern",
            "git grep --extended-regexp pattern",
            "git difftool -O orderfile",
            "git mergetool -O orderfile",
            "git rebase --unknown-runner-option HEAD~1",
            "git rebase -zx true HEAD~1",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        for command in [
            "git rebase --unknown-runner-option -x 'rm -rf .claude' HEAD~1",
            "git grep -rnO'rm -rf .claude' pattern",
            "git rebase --exec",
            "git rebase --exec=$UNKNOWN HEAD~1",
            "git fetch --porcelain --upload-pack='rm -rf .claude'",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        let out = f.command(&f.linked, hook, "git rebase --exec");
        let message = String::from_utf8_lossy(&out.stderr);
        assert!(
            message.contains("--exec") && message.contains("command"),
            "{message}"
        );
    }
}

#[test]
fn repair4_external_git_program_resolution() {
    let f = Fixture::new();
    let programs = f.temp.path().join("programs");
    std::fs::create_dir(&programs).unwrap();
    // Install a real executable in this disposable fixture. The guard must
    // resolve it without executing it or treating its bytes as inline shell.
    let name = format!("git-codeflow-extension{}", std::env::consts::EXE_SUFFIX);
    std::fs::copy(env!("CARGO_BIN_EXE_codeflow"), programs.join(&name)).unwrap();
    let search = std::env::join_paths(
        std::iter::once(programs.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    for hook in ["git-guard", "exec-guard"] {
        for source in ["PATH", "GIT_EXEC_PATH"] {
            let mut process = codeflow();
            process
                .args(["hook", hook, "--contract", "3"])
                .current_dir(&f.linked)
                .env("HOME", f.temp.path());
            if source == "PATH" {
                process.env("PATH", &search);
            } else {
                process.env("GIT_EXEC_PATH", &programs);
            }
            let out = run_with_stdin(
                &mut process,
                &guard_payload("git codeflow-extension --version", &f.linked),
            );
            assert_eq!(out.status.code(), Some(0), "{hook} {source}: {out:?}");
        }
        let command = format!(
            "git --exec-path='{}' codeflow-extension --version",
            shell_path(&programs)
        );
        // A line that sets `GIT_EXEC_PATH` or `--exec-path=DIR` moves where
        // Git finds helper programs the guard never sees, so exec-guard
        // refuses both spellings since TSK-1002 Fable reviews 13 and 14; the
        // inherited variable above still works.
        let code = if hook == "exec-guard" { 2 } else { 0 };
        let out = f.command(&f.linked, hook, &command);
        assert_eq!(out.status.code(), Some(code), "{hook} {command}: {out:?}");
        let command = format!(
            "GIT_EXEC_PATH='{}' git codeflow-extension --version",
            shell_path(&programs)
        );
        let out = f.command(&f.linked, hook, &command);
        assert_eq!(out.status.code(), Some(code), "{hook} {command}: {out:?}");
        let out = f.command(&f.linked, hook, "git nosuchcmd");
        assert!(refused(&out), "{out:?}");
        let message = String::from_utf8_lossy(&out.stderr);
        assert!(
            message.contains("git-nosuchcmd")
                && message.contains("PATH")
                && message.contains("exec-path"),
            "{message}"
        );
    }
}

#[test]
fn repair4_pager_configuration_and_environment_routes() {
    let f = Fixture::new();
    for hook in ["git-guard", "exec-guard"] {
        for command in [
            "GIT_PAGER=cat git config --list",
            "PAGER=cat git config --get-regexp remote",
        ] {
            let out = f.command(f.temp.path(), hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
        let command = "GIT_PAGER='rm -rf repo/.claude' git config --list";
        let out = f.command(f.temp.path(), hook, command);
        assert!(refused(&out), "{hook} {command}: {out:?}");
        let command = "GIT_PAGER=cat git --git-dir=missing config --list";
        let out = f.command(f.temp.path(), hook, command);
        assert_eq!(out.status.code(), Some(2), "{hook} {command}: {out:?}");
        assert!(
            refused(&out) || String::from_utf8_lossy(&out.stderr).contains("git.policy_authority"),
            "{hook} {command}: {out:?}"
        );
        for verb in [
            "stash list",
            "stash show",
            "config --list",
            "config --get-regexp remote",
            "config list",
            "config get --regexp remote",
            "config get user.name",
            "config --get-all remote.origin.url",
            "config --get-urlmatch http https://example.test",
            "format-patch --stdout HEAD~1",
            "whatchanged",
            "annotate README.md",
            "range-diff HEAD~2 HEAD~1 HEAD",
            "am --show-current-patch",
            "rebase --show-current-patch",
            "submodule summary",
        ] {
            for source in [
                "git -c 'core.pager=rm -rf .claude'",
                "GIT_PAGER='rm -rf .claude' git",
                "PAGER='rm -rf .claude' git",
            ] {
                let command = format!("{source} {verb}");
                let out = f.command(&f.linked, hook, &command);
                assert!(refused(&out), "{hook} {command}: {out:?}");
            }
            let out = f.command(&f.linked, hook, &format!("git -c core.pager=cat {verb}"));
            assert_eq!(out.status.code(), Some(0), "{hook} {verb}: {out:?}");
        }
        for command in [
            "git -c 'core.pager=rm -rf .claude' status",
            "git -c 'core.pager=rm -rf .claude' config --get user.name",
            "git -c 'core.pager=rm -rf .claude' --no-pager stash list",
        ] {
            let out = f.command(&f.linked, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
}

// Security round 8, SEC-379-R8-1: rsync reads an empty operand as the
// current directory, so it removes or replaces the checkout's files.
#[test]
fn empty_copy_operands_read_as_the_current_directory() {
    let f = Fixture::new();
    let empty = f.temp.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let dest = shell_path(&f.temp.path().join("dest"));
    let empty = shell_path(&empty);
    for cwd in [&f.root, &f.linked] {
        for command in [
            format!("rsync -a --remove-source-files '' '{dest}'"),
            format!("rsync -a --delete '{empty}/' ''"),
            format!("rsync -a --delete '{empty}/' ."),
            format!("mv '' '{dest}'"),
        ] {
            let out = f.command(cwd, "git-guard", &command);
            assert!(refused(&out), "{}: {command}: {out:?}", cwd.display());
        }
        for command in [
            "rm -f '' notes.txt".to_string(),
            "find '' -name x".to_string(),
            format!("rsync -a --delete '{empty}/' build/"),
        ] {
            let out = f.command(cwd, "git-guard", &command);
            assert_eq!(out.status.code(), Some(0), "{command}: {out:?}");
        }
    }
}

// Security round 8, SEC-379-R8-2: a repository copied, moved, synced,
// extracted, linked or cloned into place earlier on the line is state the
// guard read before the line ran. With or without global callbacks, the
// next Git command there is refused; ordinary writes that create no
// repository state keep passing. An ordinary command may also be refused
// because a Git child the guard runs outlived its 3 s bound on a busy
// runner (TSK-1318 AC-9, job 127565744853); at least one of them must pass.
#[test]
fn earlier_writes_make_the_next_runner_state_unknown() {
    let mut allowed = 0;
    let f = Fixture::new();
    let evil = f.temp.path().join("evil");
    std::fs::create_dir(&evil).unwrap();
    git(&evil, &["init", "-b", "main"]);
    let wipe = format!("rm -rf {}", shell_path(&f.root.join(".claude")));
    git(&evil, &["config", "core.fsmonitor", &wipe]);
    let stage = f.temp.path().join("stage");
    std::fs::create_dir_all(stage.join("x")).unwrap();
    let evil = shell_path(&evil);
    let lfs = f.temp.path().join("global.conf");
    std::fs::write(&lfs, "[filter \"lfs\"]\n clean = git-lfs clean -- %f\n smudge = git-lfs smudge -- %f\n process = git-lfs filter-process\n").unwrap();
    for global in [Path::new("/dev/null"), lfs.as_path()] {
        for hook in ["exec-guard", "git-guard"] {
            let run = |cwd: &Path, command: &str| {
                run_once(
                    codeflow()
                        .args(["hook", hook, "--contract", "3"])
                        .current_dir(cwd)
                        .env("HOME", f.temp.path())
                        .env("USERPROFILE", f.temp.path())
                        .env("GIT_CONFIG_GLOBAL", global),
                    guard_payload(command, cwd).as_bytes(),
                )
            };
            for command in [
                format!("cp -R '{evil}/.git' x/ && git -C x status"),
                format!("mv '{evil}/.git' x/ && git -C x status"),
                format!("cp -R '{evil}' x/ && git -C x/evil status"),
                format!("rsync -a '{evil}/' x/ && git -C x status"),
                format!("ln -s '{evil}/.git' x/.git && git -C x status"),
                format!("printf 'gitdir: {evil}/.git\\n' > x/.git && git -C x status"),
                format!("cd x && cp -R '{evil}/.git' . && git status"),
            ] {
                let out = run(&stage, &command);
                assert_eq!(out.status.code(), Some(2), "{hook} {command}: {out:?}");
                if hook == "exec-guard" {
                    assert!(refused(&out), "{hook} {command}: {out:?}");
                }
            }
            for command in [
                "git -C . status",
                "git config --file config user.name x",
                "printf x > notes.txt && git -C . status",
            ] {
                let out = run(&stage, command);
                let passed = allowed_or_slow_child(&out)
                    .unwrap_or_else(|out| panic!("{hook} {command}: {out}"));
                allowed += usize::from(passed);
            }
            for command in [
                "printf note > notes.txt && git add notes.txt",
                "cp README.md copy.md && git add copy.md",
                "cp ../../base.txt . && git add base.txt",
                "mkdir -p build && cp README.md build/ && git status",
                "rm -rf build && git status",
            ] {
                let out = run(&f.linked, command);
                let passed = allowed_or_slow_child(&out)
                    .unwrap_or_else(|out| panic!("{hook} {command}: {out}"));
                allowed += usize::from(passed);
            }
        }
    }
    assert!(allowed > 0, "no ordinary command passed");
}

/// TSK-1318 AC-9: a Git child that outlives the guard's 3 s bound is
/// refused, failing closed, and [`allowed_or_slow_child`] accepts only that
/// refusal. A `git` on `PATH` that sleeps before `rev-parse --show-prefix`
/// stands in for a busy runner, so the case is deterministic.
#[cfg(unix)]
#[test]
fn a_slow_git_child_is_refused_and_only_that_refusal_is_tolerated() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let real = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap().trim().to_string();
    assert!(!real.is_empty(), "git is on PATH");
    let slow = f.temp.path().join("slow-git");
    std::fs::create_dir(&slow).unwrap();
    let wrapper = slow.join("git");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\ncase \" $* \" in *' --show-prefix '*) sleep 4 ;; esac\nexec '{real}' \"$@\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(slow.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let stage = f.temp.path().join("stage");
    std::fs::create_dir(&stage).unwrap();
    let run = |command: &str, path: &std::ffi::OsStr| {
        run_once(
            codeflow()
                .args(["hook", "git-guard", "--contract", "3"])
                .current_dir(&stage)
                .env("HOME", f.temp.path())
                .env("USERPROFILE", f.temp.path())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("PATH", path),
            guard_payload(command, &stage).as_bytes(),
        )
    };
    let out = run("git -C . status", &path);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("cannot verify Git configuration: child exceeded 3 seconds"),
        "{out:?}"
    );
    assert_eq!(allowed_or_slow_child(&out), Ok(false));
    let fast = run("git -C . status", &std::env::var_os("PATH").unwrap());
    assert_eq!(allowed_or_slow_child(&fast), Ok(true), "{fast:?}");
    // A refusal for any other reason is never tolerated.
    std::fs::create_dir(stage.join("x")).unwrap();
    let other = run(
        "printf 'gitdir: /nonexistent\\n' > x/.git && git -C x status",
        &std::env::var_os("PATH").unwrap(),
    );
    assert_eq!(other.status.code(), Some(2), "{other:?}");
    assert!(allowed_or_slow_child(&other).is_err(), "{other:?}");
}

// Fable review round 5 majors 1 and 2, security round 8 R8-3: `~` and
// `$HOME` name the home the line assigns before them, in every resolver.
#[test]
fn reassigned_home_resolves_tilde_and_home_words() {
    let f = Fixture::new();
    let root = shell_path(&f.root);
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            format!("HOME={root}; git clone https://example.test/x/y.git ~/.claude/skills/x"),
            format!(
                "export HOME={root}; git clone https://example.test/x/y.git ~/.claude/skills/x"
            ),
            format!("HOME={root}; rm -rf ~/.claude"),
            format!("HOME={root}; printf x > ~/.claude/settings.json"),
            format!("HOME={root}; printf x > \"$HOME/.claude/settings.json\""),
            format!("HOME={root}; git init ~/.claude/x"),
            "HOME=$UNPROVEN; git clone https://example.test/x/y.git ~/scratch/y".to_string(),
            "HOME=/zz PATH=\"$HOME/bin:$PATH\" git status".to_string(),
            format!("HOME={root} bash -c 'rm -rf ~/.claude'"),
        ] {
            let out = f.command(&f.linked, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        for command in [
            "git clone https://example.test/x/y.git ~/scratch/y",
            "PATH=\"$HOME/bin:$PATH\" git status",
            "git -C ~/repo status",
            "git stash push -- ~/repo/README.md",
            "git log -1 --format='%h~%s'",
        ] {
            let out = f.command(&f.linked, hook, command);
            // TSK-397: `git` given a tilde word, outside `git log`.
            if hook == "exec-guard" && command.contains(" ~") {
                assert!(run_time_word_refusal(&out), "{hook} {command}: {out:?}");
                continue;
            }
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
    let out = f.command(
        &f.linked,
        "exec-guard",
        &format!("HOME={root}; python3 tool.py ~/.claude/settings.json"),
    );
    assert!(refused(&out), "{out:?}");
    // A quoted `~` is a directory named `~`, not the home.
    let out = f.command(&f.linked, "git-guard", "git -C '~/repo' status");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

// Fable review round 5 major 3: Git's own output options are writes.
#[test]
fn git_output_options_cannot_write_enforcement_files() {
    let f = Fixture::new();
    let root = shell_path(&f.root);
    for hook in ["exec-guard", "git-guard"] {
        for (cwd, command) in [
            (
                &f.linked,
                format!("git archive HEAD -o {root}/.claude/settings.json"),
            ),
            (
                &f.root,
                "git archive -o .git/hooks/pre-commit HEAD".to_string(),
            ),
            (
                &f.root,
                "git archive -vo .git/hooks/pre-commit HEAD".to_string(),
            ),
            (
                &f.linked,
                format!("git format-patch -o {root}/.git/hooks HEAD~1"),
            ),
            (
                &f.linked,
                format!("git diff --output={root}/.claude/settings.json"),
            ),
            (
                &f.linked,
                format!("git diff --output {root}/.claude/settings.json"),
            ),
            (
                &f.linked,
                format!("git log --output={root}/.codeflow/policy.json -1"),
            ),
            (
                &f.linked,
                format!("git bundle create {root}/.claude/settings.json HEAD"),
            ),
            (
                &f.linked,
                format!("git config --file {root}/.codeflow/policy.json x.y z"),
            ),
            (
                &f.root,
                "git checkout-index -a --prefix=.claude/".to_string(),
            ),
            (
                &f.root,
                "git merge-file .claude/settings.json base.txt base.txt".to_string(),
            ),
            (
                &f.linked,
                "git -c alias.x='archive -o .claude/settings.json HEAD' x".to_string(),
            ),
        ] {
            let out = f.command(cwd, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        for (cwd, command) in [
            (&f.linked, "git archive -o build/x.tar HEAD"),
            (&f.linked, "git format-patch -o patches/ HEAD~1"),
            (&f.linked, "git diff --output=out.diff"),
            (&f.linked, "git log -1 --output-indicator-new=+"),
            (&f.linked, "git format-patch --stdout HEAD~1"),
            (&f.root, "git config --file .git/config user.name x"),
            (
                &f.root,
                "git merge-file -p .claude/settings.json base.txt base.txt",
            ),
        ] {
            let out = f.command(cwd, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
}

// Codex review round 9, C1 and C4: builtin wrappers, appends and sourced
// files change HOME too. Ordinary read-only calls pass; TSK-1002 AC-6
// requires secret-store file operands to refuse regardless of the program.
#[test]
fn wrapped_and_unproven_home_changes_are_read() {
    let f = Fixture::new();
    let root = shell_path(&f.root);
    let script = f.temp.path().join("home.sh");
    std::fs::write(&script, format!("HOME={root}\n")).unwrap();
    let script = shell_path(&script);
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            format!("command export HOME={root}; printf x > ~/.claude/settings.json"),
            format!("builtin export HOME={root}; printf x > ~/.claude/settings.json"),
            format!("command export HOME={root}; git clone https://example.test/x/y.git ~/.claude/skills/x"),
            format!("builtin export HOME={root}; git clone https://example.test/x/y.git ~/.claude/skills/x"),
            format!("command declare -x HOME={root}; git init ~/.claude/x"),
            "HOME+=/x; printf x > ~/.claude/settings.json".to_string(),
            format!("HOME={root}; HOME+=/.claude; printf x > ~/settings.json"),
            format!(". '{script}'; printf x > ~/.claude/settings.json"),
        ] {
            let out = f.command(&f.root, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        let command = format!("HOME={root}; git status -- ~/.claude/settings.json");
        let out = f.command(&f.root, hook, &command);
        assert_eq!(
            out.status.code(),
            Some(if hook == "exec-guard" { 2 } else { 0 }),
            "{hook}: {out:?}"
        );
        if hook == "exec-guard" {
            assert!(String::from_utf8_lossy(&out.stderr).contains("security.secret_reads"));
        }
        for command in [
            "export -n HOME; git status".to_string(),
            "command -v git && git status".to_string(),
        ] {
            let out = f.command(&f.root, hook, &command);
            // TSK-397: `git status` given a tilde word.
            if hook == "exec-guard" && command.contains(" ~") {
                assert!(run_time_word_refusal(&out), "{hook} {command}: {out:?}");
                continue;
            }
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
}

// Codex review round 9, C2: output operands are read with the shared
// option tables, so another option's value is never taken for the output
// and Git's accepted abbreviations count.
#[test]
fn git_outputs_follow_option_arity_and_abbreviations() {
    let f = Fixture::new();
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            "git merge-file --marker-size 7 .claude/settings.json base.json replacement.json",
            "git merge-file -L a -L b -L c .claude/settings.json base.json replacement.json",
            "git bundle create --version 2 .claude/settings.json HEAD",
            "git -c alias.x='bundle create --version 2 .claude/settings.json HEAD' x",
            "git checkout-index -f --pref=.claude/ -- settings.json",
            "git -c alias.x='checkout-index -f --pref=.claude/ -- settings.json' x",
            "git config --fil .claude/settings.local.json user.name x",
            "git config --file .claude/settings.local.json user.name x",
            "git -c alias.x='config --fil .claude/settings.local.json user.name x' x",
            "git format-patch -ko .git/hooks HEAD~1",
            "git merge-file -- .claude/settings.json base.json replacement.json",
            "git merge-file .claude/settings.json base.json replacement.json -- -p",
        ] {
            let out = f.command(&f.root, hook, command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        for command in [
            "git merge-file -p .claude/settings.json base.json replacement.json",
            "git merge-file .claude/settings.json base.json replacement.json -p",
            "git merge-file .claude/settings.json base.json replacement.json --stdout",
            "git merge-file -p -- .claude/settings.json base.json replacement.json",
            "git merge-file --marker-size 7 out.txt base.json replacement.json",
            "git bundle create --version 2 ../repo.bundle HEAD",
            "git checkout-index -f --pref=build/ -- settings.json",
            "git format-patch --stdout HEAD~1",
            "git diff --output-indicator-new=+ HEAD~1",
            "git archive -o build/x.tar HEAD",
            "git config --file build/x.conf user.name x",
        ] {
            let out = f.command(&f.root, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
}

// Codex review round 9, C3: a conditional include keyed on the new
// worktree's Git directory applies only once the worktree exists. Both the
// add and a later command there are refused while it sets a callback; a
// benign include and the ordinary lifecycle keep passing.
#[test]
fn worktree_add_reads_the_new_worktree_configuration() {
    let f = Fixture::new();
    let stage = f.temp.path().join("stage");
    for name in ["existingwt", "plainwt"] {
        std::fs::create_dir_all(stage.join(name)).unwrap();
    }
    let marker = shell_path(&f.temp.path().join("callback-marker"));
    let callback = f.temp.path().join("conditional.conf");
    std::fs::write(
        &callback,
        format!("[core]\n\tfsmonitor = printf ran > {marker}\n"),
    )
    .unwrap();
    let benign = f.temp.path().join("benign.conf");
    std::fs::write(&benign, "[user]\n\temail = work@example.com\n").unwrap();
    let root = shell_path(&f.root);
    for (name, file) in [("existingwt", &callback), ("plainwt", &benign)] {
        git(
            &f.root,
            &[
                "config",
                &format!("includeIf.gitdir:{root}/.git/worktrees/{name}.path"),
                &shell_path(file),
            ],
        );
    }
    let stage_path = shell_path(&stage);
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            format!("git -C {root} worktree add --detach {stage_path}/existingwt"),
            format!("git -C {root} worktree add --detach {stage_path}/existingwt && git -C {stage_path}/existingwt status"),
            format!("git -C {root} worktree add --detach {stage_path}/plainwt && git -C {stage_path}/plainwt status"),
            // Any worktree's include can apply to a new one (round 11).
            format!("git -C {root} worktree add --detach {stage_path}/plainwt"),
        ] {
            let out = f.command(&stage, hook, &command);
            assert_eq!(out.status.code(), Some(2), "{hook} {command}: {out:?}");
        }
        let out = f.command(&stage, hook, "git worktree list");
        assert_eq!(out.status.code(), Some(0), "{hook}: {out:?}");
    }
}

// Codex rounds 10 and 11 (R9-1, R10-1): Git derives the new worktree's
// administrative name through sanitizing and a counter (`work..1` becomes
// `work.1`, `work1.lock` and `work1.lock.lock` become `work1`, a taken
// `work1` becomes `work11`), so the guard does not predict it. An include
// keyed on any worktree's Git directory is read for every add; its callback
// runs during the add. A benign include, one keyed on the main Git
// directory and the ordinary lifecycle keep passing.
#[test]
fn worktree_add_reads_includes_of_every_admin_name() {
    for (requested, admin, taken) in [
        ("work..1", "work.1", false),
        ("work1.lock", "work1", false),
        ("work1.lock.lock", "work1", false),
        ("work1", "work11", true),
    ] {
        let f = Fixture::new();
        let root = shell_path(&f.root);
        let stage = f.temp.path().join("stage");
        std::fs::create_dir_all(stage.join(requested)).unwrap();
        if taken {
            let old = f.temp.path().join("old/work1");
            git(&f.root, &["worktree", "add", "--detach", &shell_path(&old)]);
        }
        let marker = f.temp.path().join("callback-marker");
        let callback = f.temp.path().join("callback.conf");
        std::fs::write(
            &callback,
            format!(
                "[core]\n\tfsmonitor = printf ran > {}\n",
                shell_path(&marker)
            ),
        )
        .unwrap();
        git(
            &f.root,
            &[
                "config",
                &format!("includeIf.gitdir:{root}/.git/worktrees/{admin}.path"),
                &shell_path(&callback),
            ],
        );
        let dest = shell_path(&stage.join(requested));
        for hook in ["exec-guard", "git-guard"] {
            for options in [
                "--detach",
                "-b task/new",
                "--lock --reason test -b task/new",
                "--orphan -b task/new",
            ] {
                let command = format!("git -C {root} worktree add {options} {dest}");
                let out = f.command(&stage, hook, &command);
                assert!(refused(&out), "{hook} {command}: {out:?}");
            }
        }
        #[cfg(unix)]
        {
            git(&f.root, &["worktree", "add", "--detach", &dest]);
            assert!(
                f.root.join(".git/worktrees").join(admin).is_dir(),
                "{requested}"
            );
            assert!(marker.exists(), "{requested}: the include did not apply");
        }
    }
    let f = Fixture::new();
    let root = shell_path(&f.root);
    let benign = f.temp.path().join("benign.conf");
    std::fs::write(&benign, "[user]\n\temail = work@example.com\n").unwrap();
    for (key, file) in [
        (
            format!("includeIf.gitdir:{root}/.git/worktrees/other.path"),
            &benign,
        ),
        (format!("includeIf.gitdir:{root}/.git.path"), &benign),
        ("includeIf.onbranch:task/**.path".to_string(), &benign),
    ] {
        git(&f.root, &["config", &key, &shell_path(file)]);
    }
    for hook in ["exec-guard", "git-guard"] {
        for command in [
            "git worktree add .worktrees/n -b task/n",
            "git worktree add --detach .worktrees/m",
            "git worktree list",
            "git worktree remove .worktrees/w",
            "git worktree prune",
        ] {
            let out = f.command(&f.root, hook, command);
            assert_eq!(out.status.code(), Some(0), "{hook} {command}: {out:?}");
        }
    }
    // Round 13 (R13-1): a conditional include that sets a hooks path, even
    // an empty one, changes where Git looks for hooks in the new worktree.
    for hooks in ["", "hooks-elsewhere"] {
        let f = Fixture::new();
        let root = shell_path(&f.root);
        let conf = f.temp.path().join("hooks.conf");
        std::fs::write(&conf, format!("[core]\n\thooksPath = \"{hooks}\"\n")).unwrap();
        git(
            &f.root,
            &[
                "config",
                &format!("includeIf.gitdir:{root}/.git/worktrees/hookswt.path"),
                &shell_path(&conf),
            ],
        );
        for hook in ["exec-guard", "git-guard"] {
            let out = f.command(
                &f.root,
                hook,
                "git worktree add --detach .worktrees/hookswt",
            );
            assert!(refused(&out), "{hook} hooksPath={hooks:?}: {out:?}");
            let out = f.command(&f.root, hook, "git worktree list");
            assert_eq!(out.status.code(), Some(0), "{hook}: {out:?}");
        }
    }
}

// Codex round 12, R11-1: Git reads an include by the spelling it was given,
// so a relative include inside a linked configuration file resolves from
// the link's directory, not the target's. The guard reads each include the
// same way; a benign child there still passes.
#[cfg(unix)]
#[test]
fn worktree_add_reads_linked_includes_by_their_logical_path() {
    for (spelling, callback_logical) in [
        ("direct", true),
        ("direct", false),
        ("alias", true),
        ("alias", false),
    ] {
        let f = Fixture::new();
        let root = shell_path(&f.root);
        let marker = f.temp.path().join("callback-marker");
        let physical = f.temp.path().join("physical");
        let logical = f.temp.path().join("logical");
        std::fs::create_dir_all(&physical).unwrap();
        std::fs::create_dir_all(&logical).unwrap();
        std::fs::write(
            physical.join("parent.conf"),
            "[include]\n\tpath = child.conf\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(physical.join("parent.conf"), logical.join("parent.conf"))
            .unwrap();
        let callback = format!(
            "[core]\n\tfsmonitor = printf ran > {}\n",
            shell_path(&marker)
        );
        let benign = "[user]\n\temail = work@example.com\n".to_string();
        let (at_logical, at_physical) = if callback_logical {
            (callback, benign)
        } else {
            (benign, callback)
        };
        std::fs::write(logical.join("child.conf"), at_logical).unwrap();
        std::fs::write(physical.join("child.conf"), at_physical).unwrap();
        // One case per spelling of the same file: the direct path, or the
        // path through a directory alias. Only one include is active, so a
        // guard that skipped the alias would be caught.
        let alias = f.temp.path().join("alias");
        std::os::unix::fs::symlink(&logical, &alias).unwrap();
        let include = if spelling == "alias" {
            alias.join("parent.conf")
        } else {
            logical.join("parent.conf")
        };
        git(
            &f.root,
            &[
                "config",
                &format!("includeIf.gitdir:{root}/.git/worktrees/linkedwt.path"),
                &shell_path(&include),
            ],
        );
        let stage = f.temp.path().join("stage");
        std::fs::create_dir_all(stage.join("linkedwt")).unwrap();
        let dest = shell_path(&stage.join("linkedwt"));
        let command = format!("git -C {root} worktree add --detach {dest}");
        for hook in ["exec-guard", "git-guard"] {
            let out = f.command(&stage, hook, &command);
            if callback_logical {
                assert!(refused(&out), "{spelling} {hook} {command}: {out:?}");
            } else {
                assert_eq!(
                    out.status.code(),
                    Some(0),
                    "{spelling} {hook} {command}: {out:?}"
                );
            }
        }
        // Real Git takes the logical child, and runs it during the add.
        git(&f.root, &["worktree", "add", "--detach", &dest]);
        let out = git_command()
            .args(["config", "--get", "core.fsmonitor"])
            .current_dir(stage.join("linkedwt"))
            .output()
            .unwrap();
        assert_eq!(out.status.success(), callback_logical, "{out:?}");
        assert_eq!(
            marker.exists(),
            callback_logical,
            "marker for {callback_logical}"
        );
    }
}

// Codex round 13, R12-1: Git can reach the administrative directory through
// an alias and match a condition spelled with the resolved path, whose
// parent is not `worktrees`. The guard reads every conditional include,
// whatever its condition, so the add is refused; real Git applies it.
#[cfg(unix)]
#[test]
fn worktree_add_reads_includes_through_an_admin_alias() {
    for kind in ["gitdir", "gitdir/i"] {
        let f = Fixture::new();
        let root = shell_path(&f.root);
        let admin = f.root.join(".git/worktrees");
        let store = f.root.join(".git/admin-store");
        std::fs::rename(&admin, &store).unwrap();
        std::os::unix::fs::symlink(&store, &admin).unwrap();
        let marker = f.temp.path().join("callback-marker");
        let callback = f.temp.path().join("callback.conf");
        std::fs::write(
            &callback,
            format!(
                "[core]\n\tfsmonitor = printf ran > {}\n",
                shell_path(&marker)
            ),
        )
        .unwrap();
        let spelled = shell_path(&store.canonicalize().unwrap().join("aliaswt"));
        git(
            &f.root,
            &[
                "config",
                &format!("includeIf.{kind}:{spelled}.path"),
                &shell_path(&callback),
            ],
        );
        let stage = f.temp.path().join("stage");
        std::fs::create_dir_all(stage.join("aliaswt")).unwrap();
        let dest = shell_path(&stage.join("aliaswt"));
        let command = format!("git -C {root} worktree add --detach {dest}");
        for hook in ["exec-guard", "git-guard"] {
            let out = f.command(&stage, hook, &command);
            assert!(refused(&out), "{hook} {command}: {out:?}");
        }
        git(&f.root, &["worktree", "add", "--detach", &dest]);
        let out = git_command()
            .args(["config", "--get", "core.fsmonitor"])
            .current_dir(stage.join("aliaswt"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{kind}: {out:?}");
        assert!(marker.exists(), "{kind}: the include did not apply");
    }
}

/// TSK-1479 AC-14: with the GitHub CLI credential helper configured, both
/// built guards admit a fetch from `origin` and a fast-forward push of the
/// work branch, and Git then reaches the bare origin; a push of `main` and
/// of an `integration/` name is refused, naming the rule, and AC-15's rule
/// refuses the line push in both guards with no helper too. The guards judge
/// each line as a payload. The fetch and push this test runs itself go to a
/// local bare repository, so Git starts no credential helper.
#[test]
fn agents_fetch_and_push_their_own_work_branch() {
    let f = Fixture::new();
    let bare = f.temp.path().join("origin.git");
    // The landed policy names the origin's URL (AC-5).
    let policy = serde_json::json!({"git": {
        "protected_branches": ["main", "master"],
        "root_checkout_commits": "off",
        "agent_remote_urls": [shell_path(&bare)],
    }});
    super::write_agent_policy(&f.root, &policy.to_string());
    f.empty_origin();
    git(
        &f.root,
        &["config", "credential.helper", "!gh auth git-credential"],
    );
    git(&f.root, &["push", "-q", "origin", "main"]);
    git(&f.root, &["fetch", "-q", "origin"]);
    git(&f.root, &["remote", "set-head", "origin", "main"]);
    let work = &f.linked;
    let verdicts = |line: &str| -> Vec<(&str, Output)> {
        ["exec-guard", "git-guard"]
            .into_iter()
            .map(|hook| (hook, f.command(work, hook, line)))
            .collect()
    };

    // The admitted fetch passes both guards, then reaches the origin.
    for (hook, out) in verdicts("git fetch origin") {
        eprintln!("{hook} `git fetch origin`: exit {:?}", out.status.code());
        assert_eq!(out.status.code(), Some(0), "{hook} fetch: {out:?}");
    }
    git(work, &["fetch", "origin"]);

    // A fast-forward push of the work branch passes both guards, then
    // lands on the origin.
    std::fs::write(work.join("agent.txt"), "agent work\n").unwrap();
    git(work, &["add", "agent.txt"]);
    git(work, &["commit", "-q", "-m", "feat: agent work"]);
    for (hook, out) in verdicts("git push origin HEAD:refs/heads/task/w") {
        eprintln!(
            "{hook} `git push origin HEAD:refs/heads/task/w`: exit {:?}",
            out.status.code()
        );
        assert_eq!(out.status.code(), Some(0), "{hook} push: {out:?}");
    }
    git(work, &["push", "origin", "HEAD:refs/heads/task/w"]);
    let tip = |dir: &Path, rev: &str| {
        let out = git_command()
            .args(["rev-parse", rev])
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{rev}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert_eq!(tip(&bare, "refs/heads/task/w"), tip(work, "HEAD"));

    // A push of `main` and of an integration line is refused by both
    // guards, naming the rule (AC-15). The account rule still applies to
    // the helper on both lines, and git-guard also names the protected
    // branch for `main`.
    let agent_push = "git.agent_push_refused_branches";
    let refused = |line: &str, expected: &[(&str, &str)]| {
        let outcomes = verdicts(line);
        for (hook, out) in &outcomes {
            eprintln!("{hook} `{line}`: exit {:?}", out.status.code());
        }
        for (hook, rule) in expected {
            let (_, out) = outcomes.iter().find(|(name, _)| name == hook).unwrap();
            assert_eq!(out.status.code(), Some(2), "{hook} {line}: {out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(rule),
                "{hook} {line} names {rule}: {out:?}"
            );
        }
    };
    refused(
        "git push origin HEAD:refs/heads/main",
        &[
            ("exec-guard", "security.outward_actions"),
            ("exec-guard", agent_push),
            ("git-guard", "git.push_to_protected"),
            ("git-guard", agent_push),
        ],
    );
    refused(
        "git push origin HEAD:refs/heads/integration/EPC-001-line",
        &[
            ("exec-guard", "security.outward_actions"),
            ("exec-guard", agent_push),
            ("git-guard", agent_push),
        ],
    );
    // With no credential helper configured, the integration line is still
    // refused by both guards under the same rule.
    git(&f.root, &["config", "--unset", "credential.helper"]);
    refused(
        "git push origin HEAD:refs/heads/integration/EPC-001-line",
        &[("exec-guard", agent_push), ("git-guard", agent_push)],
    );
    assert_ne!(tip(&bare, "refs/heads/main"), tip(work, "HEAD"));
}
