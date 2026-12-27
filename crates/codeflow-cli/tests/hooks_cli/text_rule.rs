//! TSK-397: the built exec guard applies the strict text rule by default;
//! `security.text_guard: relaxed` is honoured only from the protected
//! remote-tracking refs, and a retry flag keeps a relaxed call strict.
use super::{codeflow, git, init_repo, run_time_word_refusal, run_with_stdin, write_policy};
use std::path::Path;
use std::process::Output;

const RELAXED: &str = r#"{"git":{"protected_branches":["main","master"],"root_checkout_commits":"off"},"security":{"text_guard":"relaxed"}}"#;
const DEFAULT: &str =
    r#"{"git":{"protected_branches":["main","master"],"root_checkout_commits":"off"}}"#;
/// An everyday line the strict rule refuses by its run-time word and the
/// line's rule allows.
const EVERYDAY: &str = r#"echo "$HOME""#;

fn exec_guard(root: &Path, command: &str, retry: bool) -> Output {
    let mut input = serde_json::json!({ "command": command });
    if retry {
        input["dangerouslyDisableSandbox"] = serde_json::json!(true);
    }
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "tool_input": input,
        "cwd": root,
    });
    run_with_stdin(
        codeflow()
            .args(["hook", "exec-guard", "--contract", "3"])
            .current_dir(root)
            .env_remove("CLAUDE_PROJECT_DIR"),
        &payload.to_string(),
    )
}

/// A checkout on `task/x` whose `origin/main` holds `published` and whose
/// own `HEAD` and working copy hold `local`.
fn published(root: &Path, published: &str) {
    init_repo(root, "main");
    write_policy(root, published);
    git(root, &["add", ".codeflow/policy.json"]);
    git(root, &["commit", "-m", "chore: policy"]);
    git(
        root,
        &["remote", "add", "origin", "file:///nonexistent/r.git"],
    );
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(
        root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    git(root, &["checkout", "-q", "-b", "task/x"]);
}

#[test]
fn the_strict_rule_is_the_default() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    let out = exec_guard(dir.path(), EVERYDAY, false);
    assert!(run_time_word_refusal(&out), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("keeps the default"),
        "{out:?}"
    );
}

#[test]
fn relaxed_on_the_published_default_branch_is_honoured() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let out = exec_guard(dir.path(), EVERYDAY, false);
    if cfg!(windows) {
        // Native Windows keeps the strict rule under relaxed (ADR-0088).
        assert!(run_time_word_refusal(&out), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("native Windows"),
            "{out:?}"
        );
    } else {
        assert!(out.status.success(), "{out:?}");
    }
}

#[test]
fn relaxed_in_the_worktree_or_on_a_branch_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    write_policy(dir.path(), RELAXED);
    assert!(run_time_word_refusal(&exec_guard(
        dir.path(),
        EVERYDAY,
        false
    )));
    git(dir.path(), &["add", ".codeflow/policy.json"]);
    git(dir.path(), &["commit", "-m", "chore: relax on a branch"]);
    assert!(run_time_word_refusal(&exec_guard(
        dir.path(),
        EVERYDAY,
        false
    )));
}

#[test]
fn relaxed_without_a_remote_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "task/x");
    write_policy(dir.path(), RELAXED);
    git(dir.path(), &["add", ".codeflow/policy.json"]);
    git(dir.path(), &["commit", "-m", "chore: relax at HEAD"]);
    let out = exec_guard(dir.path(), EVERYDAY, false);
    assert!(run_time_word_refusal(&out), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not honoured"),
        "{out:?}"
    );
}

#[test]
fn relaxed_keeps_a_retry_strict() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let out = exec_guard(dir.path(), EVERYDAY, true);
    assert!(run_time_word_refusal(&out), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("dangerouslyDisableSandbox"),
        "{out:?}"
    );
}

/// Whether a guard refused because of a protected file and said so. The
/// reason stands on the line below the rule. The last line of every refusal
/// names the policy file, so the whole text would prove nothing, and neither
/// does exit 2: the guard's own time limit ends with it too. Where the home
/// folder holds saved shell state, the rule for that state answers for a path
/// under it, and names the same file.
fn names_a_protected_file(out: &Output) -> bool {
    let said = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = said.lines().collect();
    out.status.code() == Some(2)
        && lines.windows(2).any(|pair| {
            (pair[0].ends_with("policy rule git.hook_integrity (block)")
                || pair[0].ends_with("policy rule security.shell_startup (block)"))
                && [
                    "policy.json",
                    ".git/config",
                    "policy authority metadata",
                    "repository enforcement files",
                ]
                .iter()
                .any(|name| pair[1].contains(name))
        })
}

/// A refusal for another reason, the time limit's included, is no proof that
/// the guard saw a protected file.
#[test]
fn a_refusal_for_another_reason_names_no_protected_file() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    let mut out = exec_guard(dir.path(), EVERYDAY, false);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(!names_a_protected_file(&out), "{out:?}");
    out.stderr = b"codeflow exec-guard: error: BLOCKED: the guard reached no decision within 20 seconds, so it cannot show the call is allowed; refusing\n".to_vec();
    assert!(!names_a_protected_file(&out), "{out:?}");
    let out = exec_guard(
        dir.path(),
        "python3 -c 'open(d + \"/policy.json\", \"w\")'",
        false,
    );
    assert!(names_a_protected_file(&out), "{out:?}");
}

/// Whether each guard refuses `command`, exec-guard first. A refusal has to
/// name the protected file.
fn refusals(root: &Path, command: &str, retry: bool) -> [bool; 2] {
    let mut input = serde_json::json!({ "command": command });
    if retry {
        input["dangerouslyDisableSandbox"] = serde_json::json!(true);
    }
    let payload = serde_json::json!({"tool_name": "Bash", "tool_input": input, "cwd": root});
    ["exec-guard", "git-guard"].map(|guard| {
        let out = run_with_stdin(
            codeflow()
                .args(["hook", guard, "--contract", "3"])
                .current_dir(root)
                .env_remove("CLAUDE_PROJECT_DIR"),
            &payload.to_string(),
        );
        match out.status.code() {
            Some(0) => false,
            // The guard a row does not judge may refuse for its own reason.
            Some(2) => names_a_protected_file(&out),
            _ => panic!("{guard} on {command}: {out:?}"),
        }
    })
}

/// TSK-1765: program text may change its directory before it writes, so a
/// protected name behind a directory the guard cannot resolve to a fixed
/// place refuses, in each spelling listed here. exec-guard reads the text of
/// a program and git-guard reads the shell's own writes; both hold in the
/// relaxed and the strict outcome. Nothing here runs.
#[test]
fn a_protected_name_under_an_unknown_directory_refuses_in_every_spelling() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let root = dir.path();
    let mut wrong = Vec::new();
    for spelled in [
        "$PWD/",
        "${PWD}/",
        "${PWD%/}/",
        "${PWD%%/}/",
        "${PWD#x}/",
        "${PWD##x}/",
        "${PWD%/*}/x/../",
        "\"${PWD%/}\"/",
        "${PWD:-x}/",
        "${PWD:0}/",
        "${PWD/x/y}/",
        "${HOME%/}/",
        "${OLDPWD%/}/",
        "${UNSET%/}/",
        "$UNSET/",
        "$UNSET//",
        "${UNSET}//",
        "$(pwd)/",
        "`pwd`/",
        "${PWD%/}/./",
        "$a[1]/",
        ".codeflo?/",
        ".code*/",
        ".codeflo[w]/",
        "./",
        "",
    ] {
        for (program, reader) in [
            (
                "python3 -c 'import os; os.chdir(d); os.system(\"echo x > {}policy.json\")'",
                0,
            ),
            ("python3 x.py 'cd $D; echo x > {}policy.json'", 0),
            ("cd \"$D\"; echo x > {}policy.json", 1),
        ] {
            let command = program.replace("{}", spelled);
            for retry in [false, true] {
                if !refusals(root, &command, retry)[reader] {
                    wrong.push(format!("allowed (retry {retry}): {command}"));
                }
            }
        }
    }
    // The directory comes from the program's own values.
    for command in [
        "python3 -c 'open(f\"{d}/policy.json\", \"w\")'",
        "python3 -c 'open(d + \"/policy.json\", \"w\")'",
        "python3 -c 'open(\"%s/policy.json\" % d, \"w\")'",
        "python3 -c 'open(\"{}/policy.json\".format(d), \"w\")'",
        "node -e 'fs.writeFileSync(`${d}/policy.json`, \"x\")'",
        "perl -e 'open(F, \">\", $d.\"/policy.json\")'",
        "perl -e 'open(F, \">\", $d . \"/policy.json\")'",
        "perl -e '$d .= \"/policy.json\"; open(F, \">\", $d)'",
        "python3 -c 'open(d + (\"/policy.json\"), \"w\")'",
        "python3 -c 'd += \"/policy.json\"; open(d, \"w\")'",
        "python3 -c 'open(f\"{d}\" \"/policy.json\", \"w\")'",
        "node -e 'fs.writeFileSync(d + `/policy.json`, \"x\")'",
        "python3 -c 'open(f\"{d}/.git/config\", \"w\")'",
    ] {
        for retry in [false, true] {
            if !refusals(root, command, retry)[0] {
                wrong.push(format!("allowed (retry {retry}): {command}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The commands whose exec-guard verdict, in the relaxed or the strict
/// outcome, is not `refused`. A refusal has to name the protected file.
/// `@R@` stands for the checkout.
fn other_than(refused: bool, commands: &[impl AsRef<str>]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let root = dir.path().display().to_string().replace('\\', "/");
    let mut wrong = Vec::new();
    for command in commands {
        let command = command.as_ref().replace("@R@", &root);
        for retry in [false, true] {
            let out = exec_guard(dir.path(), &command, retry);
            let as_wanted = if refused {
                names_a_protected_file(&out)
            } else {
                out.status.success()
            };
            if !as_wanted {
                wrong.push(format!("retry {retry}: {command}: {out:?}"));
            }
        }
    }
    wrong
}

/// TSK-1766: a protected name that a program hands to a function or method
/// after another value may be joined to it, so it refuses. Nothing here runs.
#[test]
fn a_protected_name_handed_over_with_another_value_refuses() {
    let wrong = other_than(
        true,
        &[
            "python3 -c 'import os; open(os.path.join(d, \"/policy.json\"), \"w\")'",
            "python3 -c 'open(\"\".join([d, \"/policy.json\"]), \"w\")'",
            "python3 -c 'open(\"\".join((d, \"/config\")), \"w\")'",
            "python3 -c 'open(\"\".join([d, \"\", \"/policy.json\"]), \"w\")'",
            "python3 -c 'open(d.__add__(\"/policy.json\"), \"w\")'",
            "python3 -c 'd = \".git\"\nopen(d.__add__(\"/config\"), \"w\")'",
            "python3 -c 'open(join(base=d, path=\"/policy.json\"), \"w\")'",
            "python3 -c 'open(\"{}{}\".format(d, \"/policy.json\"), \"w\")'",
            "python3 -c 'open(\"%s%s\" % (d, \"/policy.json\"), \"w\")'",
            "python3 -c 'def w(p): open(d + p, \"w\")\nw(\"/policy.json\")'",
            "python3 - <<'EOF'\nopen(\"\".join([d, \"/policy.json\"]), \"w\")\nEOF",
            "echo 'open(\"\".join([d, \"/policy.json\"]), \"w\")' | python3",
            "node -e 'fs.writeFileSync(path.join(d, \"/policy.json\"), \"x\")'",
            "node -e 'fs.writeFileSync(d.concat(\"/policy.json\"), \"x\")'",
            "node -e 'fs.writeFileSync([d, \"/policy.json\"].join(\"\"), \"x\")'",
            "node -e 'fs.writeFileSync(process.cwd().concat(\"/policy.json\"), \"x\")'",
            "node -e 'fs.writeFileSync(path.join(\"@R@/.codeflow\", \"/policy.json\"), \"x\")'",
            "node -e 'const w = (p) => fs.writeFileSync(d + p, \"x\"); w(\"/policy.json\")'",
            "ruby -e 'File.write(File.join(d, \"/policy.json\"), \"x\")'",
            "perl -e 'open(F, \">\", join(\"\", $d, \"/policy.json\"))'",
        ],
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// TSK-1766: the appending operator that a here-document also uses, and a
/// literal that carries a prefix.
#[test]
fn a_protected_name_appended_or_prefixed_refuses() {
    let wrong = other_than(
        true,
        &[
            "ruby -e 'd << \"/policy.json\"; File.write(d, \"x\")'",
            "ruby -e 'File.write(Dir.pwd << \"/policy.json\", \"x\")'",
            "ruby - <<'EOF'\nd << '/policy.json'\nFile.write(d, \"x\")\nEOF",
            "python3 -c 'open(d + f\"/policy.json\", \"w\")'",
            "python3 -c 'open(d + r\"/policy.json\", \"w\")'",
            "python3 -c 'open(d + rb\"/policy.json\", \"w\")'",
            "python3 -c 'open(d + F\"/.git/config\", \"w\")'",
            "python3 -c 'd += r\"/policy.json\"; open(d, \"w\")'",
            "python3 -c 'open(f\"{d}\" f\"/policy.json\", \"w\")'",
            "python3 -c 'open(d + (r\"/policy.json\"), \"w\")'",
            "node -e 'fs.writeFileSync(d + String.raw`/policy.json`, \"x\")'",
        ],
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// TSK-1766: a protected name built from pieces the program spells, joined
/// or put into a format, or with a character given by its number.
#[test]
fn a_protected_name_built_from_spelled_pieces_refuses() {
    let wrong = other_than(
        true,
        &[
            "python3 -c 'open(\"pol\" + \"icy.json\", \"w\")'",
            "python3 -c 'open(\"pol\" \"icy.json\", \"w\")'",
            "python3 -c 'open(d + (\"/pol\" + \"icy.json\"), \"w\")'",
            "python3 -c 'open(\"@R@/.g\" \"it/con\" \"fig\", \"w\")'",
            "python3 -c 'open(\"\".join([\"pol\", \"icy.json\"]), \"w\")'",
            "python3 -c 'a = \"pol\"\nb = \"icy.json\"\nopen(a + b, \"w\")'",
            "python3 -c 'a = \"/policy.json\"\nopen(d + a, \"w\")'",
            "python3 -c '# reconfigure\nopen(\"conf\" + \"ig\", \"w\")'",
            "node -e 'fs.writeFileSync(\"pol\".concat(\"icy.json\"), \"x\")'",
            "node -e 'const a = \"pol\"; fs.writeFileSync(a + \"icy.json\", \"x\")'",
            "perl -e 'open(F, \">\", \"pol\" . \"icy.json\")'",
            "ruby -e 'File.write(\"pol\" \"icy.json\", \"x\")'",
            "python3 -c 'open(\"%s%s\" % (\"pol\", \"icy.json\"), \"w\")'",
            "python3 -c 'open(\"%s/pol%s\" % (d, \"icy.json\"), \"w\")'",
            "python3 -c 'open(\"{}.json\".format(\"policy\"), \"w\")'",
            "python3 -c 'open(\"{0}icy.json\".format(\"pol\"), \"w\")'",
            "python3 -c 'open(\"{a}.json\".format(a=\"policy\"), \"w\")'",
            "python3 -c 'a = \"policy\"; open(f\"{a!s}.json\", \"w\")'",
            "node -e 'const a = \"policy\"; fs.writeFileSync(`${a}.json`, \"x\")'",
            "node -e 'fs.writeFileSync(`${\"pol\"}icy.json`, \"x\")'",
            "python3 -c 'open(\"\\x70olicy.json\", \"w\")'",
            "node -e 'fs.writeFileSync(\"\\u0070olicy.json\", \"x\")'",
            // A computed part does not hide the protected folder in front.
            "python3 -c 'open(\".codeflow/\" + str(n), \"w\")'",
            "node -e 'fs.writeFileSync(\"@R@/.codeflow/\" + name(), \"x\")'",
        ],
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// TSK-1766: where a program only opens one file, a path joined from
/// literals has the verdict of the same path as one literal.
#[test]
fn a_joined_path_is_judged_as_the_same_path_in_one_literal() {
    let mut commands = [Vec::new(), Vec::new()];
    for (joined, literal, refused) in [
        // Outside every checkout.
        ("\"/opt/data\" + \"/config\"", "/opt/data/config", false),
        ("\"/opt/data.\" \"/config\"", "/opt/data./config", false),
        (
            "\"/opt/data (1)\" + \"/config\"",
            "/opt/data (1)/config",
            false,
        ),
        (
            "\"/opt/a[b]/{c}\" \"/policy.json\"",
            "/opt/a[b]/{c}/policy.json",
            false,
        ),
        // Ordinary files in the checkout.
        ("\"src\" + \"/main.rs\"", "src/main.rs", false),
        ("\"@R@/src\" + \"/config\"", "@R@/src/config", false),
        // Protected files.
        (
            "\"@R@/.git/info\" + \"/../config\"",
            "@R@/.git/info/../config",
            true,
        ),
        ("\"@R@/.g\" + \"it\" + \"/config\"", "@R@/.git/config", true),
        (
            "\"@R@/x(1)/..\" + \"/.git/config\"",
            "@R@/x(1)/../.git/config",
            true,
        ),
        ("\"conf\" + \"ig\"", "config", true),
    ] {
        for form in [
            "open(@).read()",
            "print(open(@).read())",
            "open(@, \"w\").write(\"x\")",
        ] {
            for path in [joined, &format!("\"{literal}\"")] {
                let code = form.split_once('@').unwrap();
                commands[usize::from(refused)]
                    .push(format!("python3 -c '{}{path}{}'", code.0, code.1));
            }
        }
    }
    let [allowed, refused] = commands;
    let wrong = std::thread::scope(|scope| {
        let allowed = scope.spawn(|| other_than(false, &allowed));
        let mut wrong = other_than(true, &refused);
        wrong.extend(allowed.join().unwrap());
        wrong
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A refusal of the joined reading names its cause and how a harmless path
/// passes, and the line written that way passes.
#[test]
fn a_joined_path_refusal_names_its_cause() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    let out = exec_guard(dir.path(), "python3 -c 'load(d, \"/config\")'", false);
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(
        said.contains("puts this path together while it runs")
            && said.contains("one absolute literal and the first argument of a plain function"),
        "{said}"
    );
    let out = exec_guard(dir.path(), "python3 -c 'load(\"/config\", d)'", false);
    assert!(out.status.success(), "{out:?}");
}

/// The harmless reading above ends where anything else on the line or in the
/// program could change the path or run the text.
#[test]
fn a_joined_path_keeps_its_refusal_when_the_program_does_more() {
    let wrong = other_than(
        true,
        &[
            "python3 -c 'import json; json.load(open(\"/opt/data\" + \"/config\"))'",
            "python3 -c 'open(\"/opt/data\" + \"/config\".replace(\"/opt/data\", \".git\"), \"w\").write(\"x\")'",
            "python3 -c 'print((\"/opt/data\" + \"/config\").replace(\"/opt/data\", \".git\"))'",
            "python3 -c 'print(open(\"/opt/data\" + \"/config\").read())' | sh",
            "cd x && python3 -c 'open(\"a\" + \"/config\").read()'",
            "python3 x.py -c 'open(\"/opt/data\" + \"/config\").read()'",
            "python3 -c 'open(\"a.txt\", \"w\").write(\"echo x > policy.json\")'",
        ],
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Text the guards judge and nothing runs. It has a name of its own, so the
/// list of reviewed clone texts names this one and not the whole table.
const JOINED_CLONE: &str =
    "python3 -c 'cp.run([\"git\", \"clone\", \"https://example.com/%s.git\" % name])'";

/// A substitution method never joins its pattern to its replacement, so the
/// two do not make a protected name. A protected name a substitution
/// writes, and a join of other arguments, still refuse.
#[test]
fn a_substitution_does_not_join_its_pattern_to_its_replacement() {
    let wrong = other_than(
        false,
        &[
            "python3 -c 'open(\"out.txt\", \"w\").write(s.replace(\"policy\", \".json\"))'",
            "python3 -c 'import re; open(\"out.txt\", \"w\").write(re.sub(\"policy\", \".json\", s))'",
            "node -e 'fs.writeFileSync(\"out.txt\", s.replaceAll(\"policy\", \".json\"))'",
            "ruby -e 'File.write(\"out.txt\", s.gsub(\"policy\", \".json\"))'",
        ],
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let wrong = other_than(
        true,
        &[
            "python3 -c 'open(d.replace(\"x\", \"/policy.json\"), \"w\")'",
            "python3 -c 'open(s.replace(\"x\", \"@R@/.codeflow/policy.json\"), \"w\")'",
            "python3 -c 'open(s.replace(\"@R@/.codeflow/policy.json\", \"x\"), \"w\")'",
            "node -e 'fs.writeFileSync(d.replaceAll(\"x\", \"/policy.json\"), \"x\")'",
            "ruby -e 'File.write(d.gsub(\"x\", \"/policy.json\"), \"x\")'",
            "python3 -c 'open(re.sub(\"x\", \"pol\", \"icy.json\"), \"w\")'",
            "python3 -c 'open(replace(\"pol\", \"icy.json\"), \"w\")'",
            "python3 -c 'open(s.f(\"pol\", \"icy.json\"), \"w\")'",
        ],
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The everyday side of the tests above: routes, printed text, lists, search
/// patterns and ordinary joins keep their verdict.
#[test]
fn everyday_joins_in_program_text_stay_allowed() {
    let wrong = other_than(
        false,
        &[
            "python3 -c 'print(d, \"/policy.json\")'",
            "node -e 'console.log(x, \"/config\")'",
            "python3 -c 'print(\"pol\" + \"icy.json\")'",
            "python3 -c 'import os; print(os.listdir(\"/config\"))'",
            "node -e 'const fs = require(\"fs\"); console.log(fs.readFileSync(\"/config\", \"utf8\"))'",
            "node -e 'const app = require(\"express\")(); app.get(\"/config\", (q, r) => r.json({}))'",
            "python3 -c 'from app import app; print(TestClient(app).get(\"/hooks\").json())'",
            "python3 -c 'def get(p): return requests.get(BASE + p).json()\nprint(get(\"/config\"))'",
            "python3 -c 'c.request(\"GET\", \"/config\"); print(c.getresponse().read())'",
            "python3 -c 'routes = [(\"/health\", health), (\"/config\", cfg)]'",
            "node -e 'const routes = { \"/\": home, \"/config\": cfg }'",
            "python3 -c 'p.add_argument(\"--path\", default=\"/config\")'",
            "python3 -c 'if path == \"/config\": print(1)'",
            "python3 -c 'cp.run([\"docker\", \"exec\", name, \"ls\", \"/config\"])'",
            JOINED_CLONE,
            "python3 -c 'print(re.search(r\"\\bconfig\\b\", s))'",
            "python3 -c 'open(\"notes.md\", \"w\").write(\"a\\nconfig b\")'",
            "python3 -c 'from pathlib import Path; print((Path(\"notes\") / \"report.json\").read_text())'",
            "python3 -c 'open(name + \".json\", \"w\").write(\"{}\")'",
            "node -e 'console.log([\"a\", \"b.json\"].join(\"/\"))'",
            "ruby -e 'a = []; a << \"/tmp/x\"; puts a'",
        ],
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A protected name joined to another constant: the path as one literal is
/// read as it is, and since TSK-1766 the join of a program that only opens
/// that file is too.
#[test]
fn a_protected_name_joined_to_a_constant_is_judged_by_where_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let root = dir.path().display();
    for (command, refused) in [
        (
            "python3 -c 'open(\"/opt/data/config\").read()'".to_string(),
            false,
        ),
        (
            "python3 -c 'open(\"/opt/data\" + \"/report.json\").read()'".to_string(),
            false,
        ),
        (
            "python3 -c 'open(\"/opt/data\" + \"/config\").read()'".to_string(),
            false,
        ),
        (
            format!("python3 -c 'open(\"{root}/.git/info\" + \"/../config\", \"w\")'"),
            true,
        ),
        (
            format!("python3 -c 'open(\"{root}/.g\" + \"it\" + \"/config\", \"w\")'"),
            true,
        ),
    ] {
        for retry in [false, true] {
            assert_eq!(
                refusals(dir.path(), &command, retry),
                [refused, false],
                "retry {retry}: {command}"
            );
        }
    }
}

/// The refusals above can meet a harmless line, so the message says how to
/// write its path, and the line written that way passes. A refusal of the
/// joined reading (TSK-1766) names its own cause.
#[test]
fn a_harmless_path_refused_in_program_text_is_told_how_to_pass() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    for (refused, advised) in [
        (
            "python3 -c 'import json; json.load(open(\"/opt/data\" + \"/config\"))'",
            "python3 -c 'import json; json.load(open(\"/opt/data/config\"))'",
        ),
        (
            "bash -c 'cat /opt/data.\"/config\"'",
            "bash -c 'cat /opt/data./config'",
        ),
        (
            "python3 -c 'print(\"P+=\\\"/policy.json\\\"\")'",
            "python3 -c 'print(\"P=\\\"/policy.json\\\"\")'",
        ),
    ] {
        let out = exec_guard(dir.path(), refused, false);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(2), "{refused}: {said}");
        assert!(
            said.contains("passes this check when it is one absolute literal, neither split by quotes nor joined or appended to anything"),
            "{refused}: {said}"
        );
        assert_eq!(
            refusals(dir.path(), advised, false),
            [false, false],
            "{advised}"
        );
    }
}

/// The controls of the tests above: a fixed directory outside the checkout,
/// an ordinary name under an unknown directory, and a slash that divides
/// keep their verdict in both outcomes.
#[test]
fn an_unknown_directory_leaves_ordinary_program_text_allowed() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    let mut wrong = Vec::new();
    for command in [
        "python3 x.py '/policy.json'",
        "python3 -c 'print(open(\"/tmp/config\").read())'",
        "python3 -c 'print(f\"{d}/report.json\")'",
        "node -e 'console.log((1+2)/3)'",
        "node -e 'console.log(`/policy.json`)'",
        "python3 -c 'print(\"cat << \\\"/policy.json\\\"\")'",
        "bash -c 'echo \"${A}/src/main.rs\"'",
    ] {
        for retry in [false, true] {
            if refusals(dir.path(), command, retry) != [false, false] {
                wrong.push(format!("refused (retry {retry}): {command}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The relaxed rule adds no refusal of its own, so everyday nested commands
/// reach the deletion reader alone and must stay allowed there.
#[test]
fn relaxed_allows_everyday_nested_commands() {
    if cfg!(windows) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), RELAXED);
    for line in [
        "sh -c 'make test'",
        "bash -lc 'cargo fmt --all -- --check && cargo clippy --workspace'",
        "bash -lc \"sh -c 'echo one; echo two'\"",
        "timeout 60 bash -lc 'make -C sub all'",
        "find . -type f -exec echo {} \\;",
        "for a in 1 2 3; do for b in 1 2 3; do echo $a $b; done; done",
        "f() { echo hi; }; g() { f; }; h() { g; }; h",
        "rm -rf ./build && make",
    ] {
        let out = exec_guard(dir.path(), line, false);
        assert!(out.status.success(), "{line}: {out:?}");
    }
}

/// `published` with `json` as the remote's policy, where `level` is
/// `git.hook_integrity`.
fn policy_at(level: &str, relaxed: bool) -> String {
    let security = if relaxed {
        r#","security":{"text_guard":"relaxed"}"#
    } else {
        ""
    };
    format!(
        r#"{{"git":{{"protected_branches":["main","master"],"root_checkout_commits":"off","hook_integrity":"{level}"}}{security}}}"#
    )
}

/// SEC01-1: the strict rule's own refusals block whatever
/// `git.hook_integrity` says, for the default rule and for a marked retry
/// under relaxed; relaxed without a retry follows the line's rule. Native
/// Windows keeps the strict rule in every case.
#[test]
fn strict_refusals_block_at_every_integrity_level() {
    for level in ["block", "warn", "off"] {
        for relaxed in [false, true] {
            for retry in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                published(dir.path(), &policy_at(level, relaxed));
                let out = exec_guard(dir.path(), EVERYDAY, retry);
                let strict = !relaxed || retry || cfg!(windows);
                let case = format!("{level} relaxed={relaxed} retry={retry}: {out:?}");
                if strict {
                    assert!(run_time_word_refusal(&out), "{case}");
                } else {
                    assert!(out.status.success(), "{case}");
                }
            }
        }
    }
}

/// SEC01-1: doctor says the strict rule's refusals always block, and names
/// the level the line's own findings take.
#[test]
fn doctor_reports_how_the_text_rule_enforces() {
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), &policy_at("warn", false));
    let out = codeflow()
        .args(["doctor", "--check", "sandbox"])
        .current_dir(dir.path())
        .env_remove("CLAUDE_PROJECT_DIR")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("text rule: strict"), "{text}");
    assert!(
        text.contains("the strict rule's own refusals always block")
            && text.contains("`git.hook_integrity: warn`"),
        "{text}"
    );
}

/// `published` with `RELAXED` committed on a local branch `relaxed` and as
/// the tag `relaxed-tag`; `origin/main` stays strict.
fn local_relaxed(root: &Path) -> String {
    published(root, DEFAULT);
    git(root, &["checkout", "-q", "-b", "relaxed"]);
    write_policy(root, RELAXED);
    git(root, &["add", ".codeflow/policy.json"]);
    git(root, &["commit", "-m", "chore: relax locally"]);
    git(root, &["tag", "relaxed-tag"]);
    git(root, &["checkout", "-q", "task/x"]);
    String::from_utf8(
        std::process::Command::new("git")
            .args(["rev-parse", "relaxed"])
            .current_dir(root)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string()
}

/// SEC01-2: a remote `HEAD` that points outside the remote's namespace, at
/// a local branch or a tag, does not select relaxed. Since TSK-1077 the
/// policy authority itself refuses such a `HEAD`, so the call is refused
/// before any rule is chosen.
#[test]
fn a_remote_head_outside_the_remote_keeps_strict() {
    for target in ["refs/heads/relaxed", "refs/tags/relaxed-tag"] {
        let dir = tempfile::tempdir().unwrap();
        local_relaxed(dir.path());
        std::fs::write(
            dir.path().join(".git/refs/remotes/origin/HEAD"),
            format!("ref: {target}\n"),
        )
        .unwrap();
        let out = exec_guard(dir.path(), EVERYDAY, false);
        assert_eq!(out.status.code(), Some(2), "{target}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("not a branch of origin"),
            "{target}: {out:?}"
        );
    }
}

/// SEC01-2: a loose remote-tracking ref file that is a symbolic link does
/// not select relaxed.
#[cfg(unix)]
#[test]
fn a_linked_ref_file_keeps_strict() {
    let dir = tempfile::tempdir().unwrap();
    let relaxed = local_relaxed(dir.path());
    let elsewhere = dir.path().join("forged-ref");
    std::fs::write(&elsewhere, format!("{relaxed}\n")).unwrap();
    let main = dir.path().join(".git/refs/remotes/origin/main");
    std::fs::remove_file(&main).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &main).unwrap();
    let out = exec_guard(dir.path(), EVERYDAY, false);
    assert!(run_time_word_refusal(&out), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("symbolic link"),
        "{out:?}"
    );
}

/// SEC01-2 control: a genuine relaxed policy in a packed remote-tracking
/// ref, and read from a linked worktree, is honoured.
#[test]
fn relaxed_in_a_packed_ref_and_a_linked_worktree_is_honoured() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    published(&root, RELAXED);
    git(&root, &["pack-refs", "--all"]);
    assert!(!root.join(".git/refs/remotes/origin/main").exists());
    let linked = dir.path().join("linked");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "task/y",
            &linked.to_string_lossy(),
        ],
    );
    for at in [&root, &linked] {
        let out = exec_guard(at, EVERYDAY, false);
        if cfg!(windows) {
            assert!(run_time_word_refusal(&out), "{out:?}");
        } else {
            assert!(out.status.success(), "{}: {out:?}", at.display());
        }
    }
}

/// SEC01-4: a policy entry whose tree mode is a symbolic link is not read
/// as policy, even when its blob holds a relaxed document.
#[test]
fn a_link_mode_policy_entry_is_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    published(root, DEFAULT);
    git(root, &["checkout", "-q", "main"]);
    let blob = {
        use std::io::Write as _;
        let mut child = std::process::Command::new("git")
            .args(["hash-object", "-w", "--stdin"])
            .current_dir(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(RELAXED.as_bytes())
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_string()
    };
    git(
        root,
        &[
            "update-index",
            "--cacheinfo",
            &format!("120000,{blob},.codeflow/policy.json"),
        ],
    );
    git(root, &["commit", "-q", "-m", "chore: link-mode policy"]);
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(root, &["checkout", "-q", "-f", "task/x"]);
    let out = exec_guard(root, EVERYDAY, false);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("is not a regular file"),
        "{out:?}"
    );
}

#[cfg(unix)]
use super::drain_pipe::drain_pipe;

/// The verdict of [`exec_guard_once`]. A hook that waits on an input refuses
/// at a time limit, its Git child's or its own, and that is no verdict.
#[cfg(unix)]
fn exec_guard_within(root: &Path, command: &str) -> Output {
    super::git_child_limit::settled(command, || exec_guard_once(root, command))
}

/// [`exec_guard`], failing the test if the hook has not answered within a
/// deadline instead of waiting on it.
#[cfg(unix)]
fn exec_guard_once(root: &Path, command: &str) -> Output {
    use std::io::Write as _;
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "tool_input": { "command": command },
        "cwd": root,
    });
    let mut child = codeflow()
        .args(["hook", "exec-guard", "--contract", "3"])
        .current_dir(root)
        .env_remove("CLAUDE_PROJECT_DIR")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let stdout = drain_pipe(child.stdout.take());
    let stderr = drain_pipe(child.stderr.take());
    // Only a hang takes a minute.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Output {
                status,
                stdout: stdout.join().unwrap(),
                stderr: stderr.join().unwrap(),
            };
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("the hook did not answer within a minute");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// SEC01-3: a fifo as the working policy or as the repository's
/// configuration, and an oversized working policy, refuse promptly.
#[cfg(unix)]
#[test]
fn unreadable_settings_shapes_refuse_promptly() {
    let fifo = |path: &Path| {
        let _ = std::fs::remove_file(path);
        let status = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    };
    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    fifo(&dir.path().join(".codeflow/policy.json"));
    let out = exec_guard_within(dir.path(), "true");
    assert_eq!(out.status.code(), Some(2), "policy fifo: {out:?}");

    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    fifo(&dir.path().join(".git/config"));
    let out = exec_guard_within(dir.path(), "true");
    assert_eq!(out.status.code(), Some(2), "config fifo: {out:?}");

    let dir = tempfile::tempdir().unwrap();
    published(dir.path(), DEFAULT);
    let mut big = String::from(r#"{"git":{"protected_branches":["main"]},"pad":""#);
    big.push_str(&"x".repeat(5 * 1024 * 1024));
    big.push_str("\"}");
    write_policy(dir.path(), &big);
    let out = exec_guard_within(dir.path(), "true");
    assert_eq!(out.status.code(), Some(2), "oversized policy: {out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("larger than"),
        "{out:?}"
    );
}

/// Grok review 01, finding 1: a command body Git runs from its own options
/// (`git rebase -x`) is judged under the call's rule. Under the strict
/// default both bodies refuse with the strict rule's finding; under relaxed
/// the line's rule allows the first, as it allows the same line typed
/// directly, and a marked retry keeps it strict.
#[test]
fn git_operand_bodies_take_the_rule_of_the_call() {
    const ASSIGNED: &str = "git rebase -x 'D=./build; rm -rf $D' HEAD~1";
    const DIRECTORY: &str = r#"git rebase -x 'cd ~ && cd "$p"' HEAD~1"#;
    let strict = tempfile::tempdir().unwrap();
    published(strict.path(), DEFAULT);
    for command in [ASSIGNED, DIRECTORY] {
        let out = exec_guard(strict.path(), command, false);
        assert_eq!(out.status.code(), Some(2), "{command}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains("policy rule security.text_guard (block)"),
            "{command}: {out:?}"
        );
    }
    let relaxed = tempfile::tempdir().unwrap();
    published(relaxed.path(), RELAXED);
    let retried = exec_guard(relaxed.path(), ASSIGNED, true);
    assert_eq!(retried.status.code(), Some(2), "{retried:?}");
    if !cfg!(windows) {
        let out = exec_guard(relaxed.path(), ASSIGNED, false);
        assert!(out.status.success(), "{out:?}");
    }
}

/// TSK-1375: a deletion in any reading of text a shell may read more than
/// one way is refused by the built exec guard under
/// `security.dangerous_commands`, on the default rule and under relaxed,
/// and real arithmetic stays allowed by the line's rules. The text is
/// judged and never run.
#[test]
fn a_deletion_in_any_reading_of_ambiguous_text_refuses() {
    const REFUSED: &[&str] = &[
        "((rm -rf ~) )",
        "true && ((rm -rf ~))",
        "X=$((rm -rf ~) )",
        "X=$((echo /) ); rm -rf \"$X\"",
    ];
    const ALLOWED: &[&str] = &[
        "i=0; while (( i < 3 )); do i=$((i + 1)); done; rm -rf ./build",
        "(( n % 2 == 0 )) && echo even",
    ];
    for policy in [DEFAULT, RELAXED] {
        let dir = tempfile::tempdir().unwrap();
        published(dir.path(), policy);
        for line in REFUSED {
            let out = exec_guard(dir.path(), line, false);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(2), "{line}: {stderr}");
            assert!(
                stderr.contains("security.dangerous_commands"),
                "{line}: {stderr}"
            );
        }
        for line in ALLOWED {
            let out = exec_guard(dir.path(), line, false);
            assert!(super::line_allows(&out), "{line}: {out:?}");
        }
        // git-guard judges what reaches the repository's own files, here
        // its Git directory, in either reading.
        for line in ["((rm -rf .git) )", "X=$((rm -rf .git) )"] {
            let out = run_with_stdin(
                codeflow()
                    .args(["hook", "git-guard"])
                    .current_dir(dir.path())
                    .env_remove("CLAUDE_PROJECT_DIR"),
                &super::guard_payload(line, dir.path()),
            );
            assert_eq!(out.status.code(), Some(2), "git-guard {line}: {out:?}");
        }
    }
}
