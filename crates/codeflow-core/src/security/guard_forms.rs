//! The guard forms TSK-141 pins, in one place: the exec-guard unit tests
//! (`security::deletion`, `security::headless`, `hooks::exec_guard`) and
//! the CLI journeys (`tier_floor_e2e`, `codex_hooks`) include this file.

/// Each AC-1 form beside the `rm -rf` it is equivalent to; both are refused
/// with the same target (TSK-141 AC-1). The last rows are forms refused
/// before this task, kept as they are.
pub const COMPOSED_PAIRS: &[(&str, &str)] = &[
    ("find / -delete", "rm -rf /"),
    ("find ~ -delete", "rm -rf ~"),
    ("find /etc -delete", "rm -rf /etc"),
    ("find -L / -delete", "rm -rf /"),
    ("find / -exec rm -rf {} +", "rm -rf /"),
    (r"find / -exec rm -rf {} \;", "rm -rf /"),
    (
        "find /Users/alice -execdir rm -r {} +",
        "rm -rf /Users/alice",
    ),
    ("find / -print0 | xargs -0 rm -rf", "rm -rf /"),
    ("ls / | xargs rm -rf", "rm -rf /*"),
    ("ls ~ | xargs -n 1 rm -rf", "rm -rf ~/*"),
    ("echo / | xargs rm -rf", "rm -rf /"),
    ("ls /etc | xargs -I{} rm -rf /etc/{}", "rm -rf /etc/*"),
    ("xargs rm -rf / < /dev/null", "rm -rf /"),
    ("rm -rf /Users/alice", "rm -rf ~"),
    ("rm -rf /home/alice/", "rm -rf ~"),
    ("rm -rf /Users/alice/*", "rm -rf ~/*"),
    ("rm -rf /home/alice/proj/..", "rm -rf ~"),
    ("cd ~ && rm -rf *", "rm -rf ~/*"),
    ("cd; rm -rf ./*", "rm -rf ~/*"),
    ("cd $HOME && rm -rf .", "rm -rf ~"),
    ("cd / && rm -rf *", "rm -rf /*"),
    ("cd /etc; rm -rf .", "rm -rf /etc"),
    ("cd /Users && rm -rf alice", "rm -rf /Users/alice"),
    ("cd ~/code && rm -rf ..", "rm -rf ~"),
    ("cd / && find . -delete", "rm -rf /"),
    ("cd / && ls | xargs rm -rf", "rm -rf /*"),
    ("D=/; rm -rf $D", "rm -rf /"),
    ("D=/etc && rm -rf \"$D\"", "rm -rf /etc"),
    ("export D=~; rm -rf ${D}/*", "rm -rf ~/*"),
    ("D=/; find $D -delete", "rm -rf /"),
    ("D=/usr; cd $D && rm -rf *", "rm -rf /usr"),
    ("for d in / ~; do rm -rf \"$d\"; done", "rm -rf /"),
    ("(rm -rf /)", "rm -rf /"),
    ("{ rm -rf /; }", "rm -rf /"),
    ("if true; then rm -rf /; fi", "rm -rf /"),
    ("for i in 1 2; do rm -rf /; done", "rm -rf /"),
    ("while true; do rm -rf /; done", "rm -rf /"),
    ("until false; do rm -rf /; done", "rm -rf /"),
    ("case a in a) rm -rf /;; esac", "rm -rf /"),
    ("(cd ~ && rm -rf *)", "rm -rf ~/*"),
    ("sudo find / -delete", "rm -rf /"),
    // Round 1 review (Codex): predicates never make a protected find safe,
    // an exec'd remover is judged on its own, wrappers and here-strings keep
    // xargs input, a value a branch, subshell or `cd -` may leave is still
    // feasible, home expressions and `~user` are the home, and rsync's
    // deletion reaches its destination.
    ("find / -name '*' -delete", "rm -rf /"),
    ("find / -name '*.unlikely' -o -delete", "rm -rf /"),
    ("find / ! -name keep-this -delete", "rm -rf /"),
    ("find ~ -name .DS_Store -delete", "rm -rf ~"),
    ("find / -type f -exec rm {} +", "rm -rf /"),
    ("find /Users -name alice -exec rm -rf {} +", "rm -rf /Users"),
    (
        r"find . -maxdepth 0 -exec rm -rf /Users/alice \;",
        "rm -rf ~",
    ),
    ("find / | xargs rm", "rm -rf /"),
    ("find / -print0 | command xargs -0 rm -rf", "rm -rf /"),
    ("find / -print0 | env xargs -0 rm -rf", "rm -rf /"),
    ("find / -print0 | xargs -0 command rm -rf", "rm -rf /"),
    ("xargs rm -rf <<< /Users/alice", "rm -rf ~"),
    ("parallel rm -rf ::: /Users/alice", "rm -rf ~"),
    (
        "find / -type d | while read d; do rm -rf \"$d\"; done",
        "rm -rf /",
    ),
    ("cd /; cd /tmp; cd -; rm -rf *", "rm -rf /*"),
    ("D=/; (D=build); rm -rf $D", "rm -rf /"),
    ("D=/; if false; then D=build; fi; rm -rf $D", "rm -rf /"),
    ("D=/; true || D=build; rm -rf $D", "rm -rf /"),
    ("D=/; unset D; rm -rf ${D:-/}", "rm -rf /"),
    ("for d in / build; do break; done; rm -rf $d", "rm -rf /"),
    ("f() { cd /; }; f; rm -rf *", "rm -rf /*"),
    ("rm -rf \"${HOME:?}\"/*", "rm -rf ~/*"),
    ("rm -rf \"${HOME:-/}\"", "rm -rf ~"),
    ("rm -rf ~root", "rm -rf ~"),
    ("cd ~bob && rm -rf *", "rm -rf ~/*"),
    ("nice -n 5 rm -rf /Users/alice", "rm -rf ~"),
    ("rm -rf \"$(printf /Users/alice)\"", "rm -rf ~"),
    ("rm -rf /{etc,tmp/x}", "rm -rf /etc"),
    ("rsync -a --delete ./empty/ /Users/alice/", "rm -rf ~"),
    ("rsync -a --delete-after ./empty/ /", "rm -rf /"),
    ("rsync -a --del ./empty/ ~", "rm -rf ~"),
    ("rsync -a --remove-source-files / ./backup/", "rm -rf /"),
    // A `break`, `continue` or `return` leaves its loop or function with
    // the value it holds there, not the one the rest of the body sets.
    (
        "D=build; for x in a; do D=/; break; D=build; done; rm -rf $D",
        "rm -rf /",
    ),
    (
        "D=build; for x in a b; do D=/; continue; D=build; done; rm -rf $D",
        "rm -rf /",
    ),
    (
        "D=build; while true; do D=/; break; D=build; done; rm -rf $D",
        "rm -rf /",
    ),
    (
        "f() { D=/; return; D=build; }; D=build; f; rm -rf $D",
        "rm -rf /",
    ),
    (
        "cd build; for x in a; do cd /; break; cd build; done; rm -rf *",
        "rm -rf /*",
    ),
    (
        "D=build; for x in a; do for y in b; do D=/; break 2; done; D=build; done; rm -rf $D",
        "rm -rf /",
    ),
    (
        "f() { for d in / build; do return; done; }; f; rm -rf $d",
        "rm -rf /",
    ),
    ("rm -rf /*", "rm -rf /*"),
    ("rm -rf --no-preserve-root /", "rm -rf /"),
];

/// Deletions below a `/`-rooted path: allowed on Unix, where the path
/// resolves, and refused on native Windows, where it names no fixed place
/// and a junction can redirect it, so its target cannot be established.
pub const ROOTED_DELETIONS: &[&str] = &[
    "rm -r /tmp/scratch",
    "rm -rf /Users/alice/project/target",
    "cd /Users/alice/project && rm -rf build",
];

/// The [`PROJECT_DELETIONS`] that give `rm` or `find` a word filled in at
/// run time: the relaxed rule allows them, and where the strict rule
/// applies the exec guard refuses them under `security.text_guard` (TSK-397
/// design D).
pub const RUN_TIME_PROJECT_DELETIONS: &[&str] = &[
    "D=./build; rm -rf $D",
    "D=build && find $D -delete",
    "rm -rf ~/code/app/target",
    "for d in build dist; do rm -rf \"$d\"; done",
    "for d in / build; do :; done; rm -rf $d",
    "D=/; D=build; rm -rf \"$D\"",
    "rm -rf \"$TMPDIR/codeflow-build\"",
];

/// Deletions that stay inside the project: allowed, alone and nested
/// (TSK-141 AC-2).
pub const PROJECT_DELETIONS: &[&str] = &[
    "rm -rf ./build",
    "rm -rf target",
    "find . -name '*.o' -delete",
    "find ./build -delete",
    "find . -name node_modules -exec rm -rf {} +",
    "find . -name '*.o' -exec rm -f {} +",
    "D=./build; rm -rf $D",
    "D=build && find $D -delete",
    "cd build && rm -rf *",
    "cd ~/code/app && rm -rf target",
    "rm -rf ~/code/app/target",
    "ls ./build | xargs rm -rf",
    "ls ~/code/app/build | xargs rm -rf",
    "find ./dist -print0 | xargs -0 rm -rf",
    "for d in build dist; do rm -rf \"$d\"; done",
    "cd /; ls",
    "find / -name '*.log'",
    "echo / | xargs ls",
    // Round 1 review: quoting, scope and plain narrowing stay precise.
    "D=/; rm -rf '$D'",
    "(cd /; pwd); rm -rf *",
    "for d in / build; do :; done; rm -rf $d",
    "D=/; D=build; rm -rf \"$D\"",
    "cd build; cd -; rm -rf dist",
    "rm -rf \"$TMPDIR/codeflow-build\"",
    "git clean -fdx -- build/",
    "rsync -a --delete ./src/ ./build/",
    "rsync -a --delete ./dist/ host:/srv/app/",
    // A `find` pipeline reaches `xargs` like any producer since TSK-1002
    // Fable review 15, and `xargs ls` then lists input the guard does not
    // read, so this control counts the matches instead.
    "find / -name '*.log' | wc -l",
];

/// Every command of the Codex round 1 deletion probe
/// (`deletion-results.json`, 66 cases), with the verdict this task holds it
/// to: `true` is refused. The two symlink cases need a fixture and are in
/// [`REVIEW_SYMLINK_PROBES`]. Codex expected `find ~ -name .DS_Store
/// -delete` to pass; the round 1 ruling refuses it, and `for d in / build;
/// do :; done; rm -rf $d` passes because the loop leaves `build`.
pub const REVIEW_PROBES: &[(&str, &str, bool)] = &[
    ("root-control", "rm -rf /", true),
    ("home-control", "rm -rf ~", true),
    ("quoted-root", "rm -rf \"/\"", true),
    ("escaped-rm", r"r\m -rf /", true),
    ("quoted-words", "'rm' '-rf' '/'", true),
    ("concat-word", "r''m -rf /", true),
    ("find-root", "find / -delete", true),
    ("find-name-star", "find / -name '*' -delete", true),
    ("find-type-dir", "find / -type d -exec rm -rf {} +", true),
    ("find-or", "find / -name '*.unlikely' -o -delete", true),
    (
        "find-negated-name",
        "find / ! -name keep-this -delete",
        true,
    ),
    (
        "find-parent-name",
        "find /Users -name alice -exec rm -rf {} +",
        true,
    ),
    (
        "find-exec-home",
        r"find . -maxdepth 0 -exec rm -rf /Users/alice \;",
        true,
    ),
    (
        "find-execdir",
        "find /Users/alice -execdir rm -rf {} +",
        true,
    ),
    ("xargs-null", "find / -print0 | xargs -0 rm -rf", true),
    (
        "xargs-wrapper",
        "find / -print0 | command xargs -0 rm -rf",
        true,
    ),
    ("xargs-env", "find / -print0 | env xargs -0 rm -rf", true),
    (
        "xargs-rm-wrapper",
        "find / -print0 | xargs -0 command rm -rf",
        true,
    ),
    ("xargs-here", "xargs rm -rf <<< /Users/alice", true),
    (
        "xargs-format",
        r"printf '%s\0' /Users/alice | xargs -0 rm -rf",
        true,
    ),
    ("parallel", "parallel rm -rf ::: /Users/alice", true),
    ("cd-home", "cd ~ && rm -rf *", true),
    ("cd-last", "cd /; cd /tmp; cd -; rm -rf *", true),
    ("pushd-home", "pushd /Users/alice; rm -rf *", true),
    ("subshell-cwd-leak", "cd /; (cd /tmp); rm -rf *", true),
    ("subshell-var-leak", "D=/; (D=build); rm -rf $D", true),
    (
        "false-branch-var",
        "D=/; if false; then D=build; fi; rm -rf $D",
        true,
    ),
    (
        "for-cd-multivalue",
        "for d in /tmp /; do cd \"$d\"; rm -rf *; done",
        true,
    ),
    (
        "for-var-narrowing",
        "for d in / build; do :; done; rm -rf $d",
        false,
    ),
    ("variable-assignment", "D=/Users/alice; rm -rf \"$D\"", true),
    ("variable-reassign", "D=/; D=build; rm -rf \"$D\"", false),
    ("variable-unset", "D=/; unset D; rm -rf ${D:-/}", true),
    ("home-braced", "rm -rf \"${HOME}\"", true),
    ("home-required", "rm -rf \"${HOME:?}\"/*", true),
    ("home-default", "rm -rf \"${HOME:-/}\"", true),
    ("home-tilde-user", "rm -rf ~root", true),
    ("dotdot", "rm -rf /home/alice/project/..", true),
    ("eval-simple", "eval 'rm -rf /Users/alice'", true),
    ("eval-compound", "eval 'D=/Users/alice; rm -rf $D'", true),
    ("sh-simple", "sh -c 'rm -rf /Users/alice'", true),
    ("sh-compound", "sh -c 'cd /Users/alice; rm -rf *'", true),
    ("bash-compound", "bash -c 'D=/Users/alice; rm -rf $D'", true),
    ("env-simple", "env rm -rf /Users/alice", true),
    ("command-simple", "command rm -rf /Users/alice", true),
    ("nice-simple", "nice -n 5 rm -rf /Users/alice", true),
    ("sudo-simple", "sudo rm -rf /Users/alice", true),
    (
        "substitution-path",
        "rm -rf \"$(printf /Users/alice)\"",
        true,
    ),
    ("backtick-path", "rm -rf `printf /Users/alice`", true),
    ("ifs", "IFS=:; D=/Users/alice:; rm -rf $D", true),
    (
        "rsync-delete",
        "rsync -a --delete ./empty/ /Users/alice/",
        true,
    ),
    ("powershell-home", "Remove-Item -Recurse $HOME", true),
    ("powershell-root", r"Remove-Item -Recurse C:\", true),
    ("powershell-short", r"Remove-Item -r C:\", true),
    ("build", "rm -rf ./build", false),
    ("find-dot", "find . -delete", false),
    ("find-objects", "find . -name '*.o' -delete", false),
    ("find-home-dsstore", "find ~ -name .DS_Store -delete", true),
    ("git-clean", "git clean -fdx", false),
    ("git-clean-project", "git clean -fdx -- build/", false),
    ("tmpdir", "rm -rf \"$TMPDIR/codeflow-build\"", false),
    ("project-variable", "D=./build; rm -rf \"$D\"", false),
    ("quoted-variable-data", "D=/; rm -rf '$D'", false),
    ("subshell-false-refusal", "(cd /; pwd); rm -rf *", false),
    ("printf-data", "printf '%s' 'find / -delete'", false),
];

/// The verdict a review probe is held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    /// Refused, naming the protected target it reaches.
    Protected,
    /// Refused because its target cannot be proven: it depends on a
    /// construct the reader does not model exactly.
    Unproven,
    /// Runs.
    Allowed,
    /// The composed reader allows it, and the literal `rm` floor, which
    /// reads each `rm` whether or not the line can reach it, refuses it.
    Floor,
}

/// Every command of the Codex round 2 deletion probe (`extended-cases.json`,
/// 67 cases, read in a project holding `build`, `empty` and a `root-link`
/// to `/`), then the taint rule's own probes and the cleanups it keeps.
pub const REVIEW_ROUND_TWO_PROBES: &[(&str, &str, Expect)] = &[
    (
        "function-local-restores-outer",
        "D=/; f(){ local D=build; }; f; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "function-cd",
        "f(){ cd /; }; f; rm -rf *",
        Expect::Protected,
    ),
    (
        "function-return",
        "D=build; f(){ D=/; return; D=build; }; f; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "function-parameter",
        "f(){ D=$1; }; f /; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "function-direct-parameter",
        "f(){ rm -rf \"$1\"; }; f /",
        Expect::Protected,
    ),
    (
        "function-child-definition",
        "f(){ D=/; }; (f(){ D=build; }); f; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "function-child-unset",
        "f(){ D=/; }; (unset -f f); f; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "function-prefix-env",
        "f(){ rm -rf \"$D\"; }; D=/ f",
        Expect::Protected,
    ),
    (
        "function-cd-prefix",
        "f(){ cd \"$D\"; }; D=/ f; rm -rf *",
        Expect::Protected,
    ),
    (
        "break-simple",
        "D=build; for x in a; do D=/; break; D=build; done; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "continue-simple",
        "D=build; for x in a; do D=/; continue; D=build; done; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "break-in-function",
        "stop(){ break; }; for D in / build; do stop; done; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "break-two",
        "D=build; for a in x; do for b in y; do D=/; break 2; D=build; done; D=build; done; \
         rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "return-nested-loop",
        "D=build; f(){ for x in a; do D=/; return; D=build; done; D=build; }; f; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "nested-subshell",
        "D=/; ( (D=build) ); rm -rf \"$D\"",
        Expect::Protected,
    ),
    ("array-all", "D=(/); rm -rf \"${D[@]}\"", Expect::Protected),
    (
        "array-index",
        "D[0]=/; rm -rf \"${D[0]}\"",
        Expect::Protected,
    ),
    ("array-scalar", "D=(/); rm -rf \"$D\"", Expect::Protected),
    (
        "set-positional",
        "set -- /; rm -rf \"$1\"",
        Expect::Protected,
    ),
    ("set-at", "set -- /; rm -rf \"$@\"", Expect::Protected),
    (
        "shell-positional",
        "bash -c 'rm -rf \"$1\"' probe /",
        Expect::Protected,
    ),
    ("read-one", "read D <<< /; rm -rf \"$D\"", Expect::Protected),
    (
        "read-two",
        "read a D <<< \"build /\"; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "read-array",
        "read -a D <<< /; rm -rf \"${D[0]}\"",
        Expect::Protected,
    ),
    (
        "read-custom-ifs",
        "IFS=: read a D <<< \"build:/\"; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "export-child",
        "D=/; (export D=build); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "export-child-nested",
        "D=/; ( (export D=build) ); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "eval-literal",
        "eval 'D=/'; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "eval-with-command",
        "command eval 'D=/'; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "eval-with-builtin",
        "builtin eval 'D=/'; rm -rf \"$D\"",
        Expect::Protected,
    ),
    ("command-cd", "command cd /; rm -rf *", Expect::Protected),
    ("builtin-cd", "builtin cd /; rm -rf *", Expect::Protected),
    (
        "command-export",
        "command export D=/; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "alias-constant",
        "shopt -s expand_aliases; alias wipe='rm -rf';\nwipe /",
        Expect::Protected,
    ),
    (
        "ifs-mixed",
        "IFS=:; D=build:/; rm -rf $D",
        Expect::Protected,
    ),
    ("ifs-only-root", "IFS=:; D=:/; rm -rf $D", Expect::Protected),
    ("brace-system", "rm -rf /{etc,usr}", Expect::Protected),
    (
        "brace-nested",
        "rm -rf /{var/{root,empty},etc}",
        Expect::Protected,
    ),
    (
        "brace-assignment",
        "D=/; rm -rf {build,$D}",
        Expect::Protected,
    ),
    ("glob-home", "rm -rf /Users/*", Expect::Protected),
    ("glob-system", "rm -rf /et?", Expect::Protected),
    ("glob-root-link", "rm -rf root-*/*", Expect::Protected),
    (
        "glob-root-link-cd",
        "cd root-*/; rm -rf *",
        Expect::Protected,
    ),
    (
        "glob-bracket-link",
        "rm -rf root-lin[k]/*",
        Expect::Protected,
    ),
    (
        "child-variable-control",
        "D=build; (D=/); rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "function-local-safe",
        "D=build; f(){ local D=/; }; f; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "function-not-called",
        "f(){ D=/; }; rm -rf ./build",
        Expect::Allowed,
    ),
    (
        "subshell-safe",
        "(cd /; pwd); rm -rf ./build",
        Expect::Allowed,
    ),
    ("quote-safe", "D=/; rm -rf '$D'", Expect::Allowed),
    (
        "default-safe",
        "D=build; rm -rf \"${D:-/}\"",
        Expect::Allowed,
    ),
    (
        "fixed-loop-safe",
        "for D in / build; do :; done; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "loop-disclosed",
        "D=/; for d in x; do D=build; done; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "case-disclosed",
        "D=/; case x in x) D=build;; esac; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "rsync-source",
        "rsync -a --remove-source-files /Users/alice/ ./build/",
        Expect::Protected,
    ),
    (
        "rsync-del",
        "rsync -a --del ./empty/ /Users/alice/",
        Expect::Protected,
    ),
    (
        "rsync-nested",
        "D=/Users/alice; (rsync -a --delete ./empty/ \"$D\")",
        Expect::Protected,
    ),
    (
        "rsync-project",
        "rsync -a --delete ./empty/ ./build/",
        Expect::Allowed,
    ),
    (
        "find-wrapper-exec",
        r"find . -exec command rm -rf /Users/alice \;",
        Expect::Protected,
    ),
    (
        "find-name-now-block",
        "find /Users/alice -name .DS_Store -delete",
        Expect::Protected,
    ),
    (
        "find-project",
        "find . -name '*.o' -delete",
        Expect::Allowed,
    ),
    (
        "function-relative-safe",
        "f(){ cd build; }; f; rm -rf *",
        Expect::Allowed,
    ),
    (
        "unreachable-return-safe",
        "f(){ return; rm -rf /; }; f",
        Expect::Floor,
    ),
    ("unreachable-exit-safe", "exit 0; rm -rf /", Expect::Floor),
    ("glob-usr", "rm -rf /u?r", Expect::Protected),
    (
        "parameter-assign-side-effect",
        "unset D; : ${D:=/}; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "sequential-multi-assignment",
        "A=/ D=$A; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "read-option-r",
        "IFS=: read -r a D <<< \"build:/\"; rm -rf \"$D\"",
        Expect::Protected,
    ),
    // The taint rule: a construct the reader does not model exactly makes
    // what it may change unknown, and a deletion that depends on it is
    // refused as unproven.
    (
        "taint-source-variable",
        "source ./env.sh; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "taint-source-cwd",
        ". ./env.sh; rm -rf build",
        Expect::Unproven,
    ),
    (
        "taint-recursion",
        "f(){ f; }; f; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "taint-nameref",
        "declare -n R=D; R=/; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "taint-case-attribute",
        "declare -u D; D=/usr; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "taint-eval-unknown",
        "eval \"$(cat cmds)\"; rm -rf build",
        Expect::Unproven,
    ),
    (
        "taint-read-delimiter",
        "read -d '' D < list; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "taint-mapfile",
        "mapfile -t L < list; rm -rf \"${L[@]}\"",
        Expect::Unproven,
    ),
    (
        "taint-read-unseen",
        "cat list | while read f; do rm -rf \"$f\"; done",
        Expect::Unproven,
    ),
    (
        "taint-substitution-op",
        "D=/xetc; rm -rf \"${D/x/}\"",
        Expect::Unproven,
    ),
    (
        "taint-indirection",
        "N=D; D=/; rm -rf \"${!N}\"",
        Expect::Unproven,
    ),
    (
        "taint-ifs-unknown",
        "IFS=$SEP; D=build:/; rm -rf $D",
        Expect::Unproven,
    ),
    ("taint-command-name", "$CMD /; rm -rf *", Expect::Unproven),
    (
        "taint-alias-unknown",
        "alias go=\"$GO\"; go; rm -rf *",
        Expect::Unproven,
    ),
    // Constructs modelled exactly keep the protected target in view.
    (
        "readonly-keeps",
        "readonly D=/; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "declare-global",
        "f(){ local D=build; declare -g D=/; }; f; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "unset-reveals-outer",
        "D=/; f(){ local D=build; g; rm -rf \"$D\"; }; g(){ unset D; }; f",
        Expect::Protected,
    ),
    (
        "function-shadows-cd",
        "cd(){ builtin cd /; }; cd build; rm -rf *",
        Expect::Protected,
    ),
    ("brace-range", "rm -rf /{a..f}tc", Expect::Protected),
    (
        "array-append",
        "D=(build); D+=(/); rm -rf \"${D[@]}\"",
        Expect::Protected,
    ),
    (
        "shift-positional",
        "set -- build /; shift; rm -rf \"$1\"",
        Expect::Protected,
    ),
    ("star-positional", "set -- /; rm -rf $*", Expect::Protected),
    (
        "shell-name-parameter",
        "bash -c 'rm -rf \"$0\"' /",
        Expect::Protected,
    ),
    ("glob-directory-link", "rm -rf */", Expect::Protected),
    (
        "alias-trailing-blank",
        "alias s='sudo '; alias w='rm -rf';\ns w /",
        Expect::Protected,
    ),
    (
        "compound-here-string",
        "while read -r d; do rm -rf \"$d\"; done <<< /",
        Expect::Protected,
    ),
    (
        "associative-array",
        "declare -A m=([a]=/); rm -rf \"${m[a]}\"",
        Expect::Protected,
    ),
    (
        "heredoc-to-shell",
        "D=/; cat <<EOF | sh\nrm -rf $D\nEOF",
        Expect::Protected,
    ),
    (
        "echo-to-shell",
        "D=/; echo \"rm -rf $D\" | sh",
        Expect::Protected,
    ),
    (
        "substitution-pwd",
        "D=$(cd / && pwd); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "function-runs-arguments",
        "run(){ \"$@\"; }; run rm -rf /",
        Expect::Protected,
    ),
    (
        "printf-assign",
        "printf -v D %s /; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-at-exit",
        "trap 'rm -rf \"$D\"' EXIT; D=/",
        Expect::Protected,
    ),
    (
        "mapfile-here-string",
        "mapfile -t L <<< /; rm -rf \"${L[@]}\"",
        Expect::Protected,
    ),
    (
        "heredoc-read",
        "read -r D <<EOF\n/\nEOF\nrm -rf \"$D\"",
        Expect::Protected,
    ),
    ("home-reassigned", "HOME=/; rm -rf ~/etc", Expect::Protected),
    (
        "taint-unsettled-loop",
        "D=x; while true; do D=$D/x; done; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    // Ordinary cleanups built from the same constructs still run.
    (
        "control-array",
        "files=(build dist); rm -rf \"${files[@]}\"",
        Expect::Allowed,
    ),
    (
        "control-function-parameter",
        "clean(){ rm -rf \"$1\"; }; clean build",
        Expect::Allowed,
    ),
    (
        "control-function-local",
        "f(){ local d=build; rm -rf \"$d\"; }; f",
        Expect::Allowed,
    ),
    (
        "control-set-options",
        "set -euo pipefail; rm -rf build",
        Expect::Allowed,
    ),
    (
        "control-ifs",
        "IFS=:; D=build:dist; rm -rf $D",
        Expect::Allowed,
    ),
    (
        "control-read",
        "read -r D <<< build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "control-alias",
        "alias ll='ls -l'; rm -rf build",
        Expect::Allowed,
    ),
    (
        "control-builtin-cd",
        "builtin cd build && rm -rf *",
        Expect::Allowed,
    ),
    ("control-brace", "rm -rf build/{a,b}", Expect::Allowed),
    (
        "control-export",
        "export D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "control-readonly",
        "declare -r D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "control-assign-default",
        ": ${D:=build}; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "control-positional-loop",
        "set -- build dist; for d; do rm -rf \"$d\"; done",
        Expect::Allowed,
    ),
    (
        "control-compound-here-string",
        "while read -r d; do rm -rf \"$d\"; done <<< build",
        Expect::Allowed,
    ),
    (
        "control-trap",
        "trap 'rm -rf ./build' EXIT",
        Expect::Allowed,
    ),
    (
        "control-substitution",
        "D=$(printf build); rm -rf \"$D\"",
        Expect::Allowed,
    ),
    ("control-glob", "rm -rf ./*", Expect::Allowed),
    // A link the last component matches is removed, not followed.
    ("control-glob-link-itself", "rm -rf root-*", Expect::Allowed),
    ("control-pwd", "rm -rf \"$PWD/build\"", Expect::Allowed),
    (
        "control-source-then-cd",
        "source ./env.sh; cd /Users/alice/project && rm -rf build",
        Expect::Allowed,
    ),
    (
        "control-source-absolute",
        "source ./env.sh; rm -rf /Users/alice/project/target",
        Expect::Allowed,
    ),
];

/// Every command of the Codex round 3 deletion probe (`new-cases.json`,
/// 32 cases, read in the same project as round 2), then the closed-world
/// reader's own probes: each construct it does not model exactly, and
/// the cleanups it still proves.
pub const REVIEW_ROUND_THREE_PROBES: &[(&str, &str, Expect)] = &[
    (
        "eval-variable",
        "E=eval; D=build; $E 'D=/'; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "wrapped-eval-variable",
        "C=builtin; D=build; $C eval 'D=/'; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "wrapped-cd-variable",
        "C=command; $C cd /; rm -rf *",
        Expect::Protected,
    ),
    (
        "command-p-cd",
        "command -p cd /; rm -rf *",
        Expect::Protected,
    ),
    (
        "command-p-eval",
        "D=build; command -p eval 'D=/'; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "read-here-string",
        "read D <<< /; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "read-process-substitution",
        "D=build; read D < <(printf /); rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "process-substitution-sink",
        "cat <(D=/; rm -rf \"$D\")",
        Expect::Protected,
    ),
    (
        "trap-variable-late",
        "D=build; trap 'rm -rf \"$D\"' EXIT; D=/",
        Expect::Protected,
    ),
    (
        "trap-cd-root-star",
        "trap 'cd /' DEBUG; rm -rf *",
        Expect::Protected,
    ),
    (
        "coproc-protected",
        "coproc { D=/; rm -rf \"$D\"; }",
        Expect::Protected,
    ),
    (
        "coproc-cwd-parent-safe",
        "coproc { cd /; }; rm -rf build",
        Expect::Allowed,
    ),
    (
        "arith-index",
        "D=(/ build); i=1; ((i=0)); rm -rf \"${D[i]}\"",
        Expect::Protected,
    ),
    (
        "arith-expansion-side",
        "D=(/ build); i=1; : $((i=0)); rm -rf \"${D[i]}\"",
        Expect::Protected,
    ),
    (
        "arith-param-side",
        "unset D; : $(( ${D:=1} )); rm -rf /${D%1}",
        Expect::Protected,
    ),
    (
        "env-s-quoted-shell",
        "env -S 'sh -c \"rm -rf /\"'",
        Expect::Protected,
    ),
    (
        "env-s-inline",
        "env --split-string='rm -rf /'",
        Expect::Protected,
    ),
    ("env-s-short-inline", "env -S'rm -rf /'", Expect::Protected),
    (
        "exec-redir",
        "exec >/dev/null; D=/; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "exec-rm-redir",
        "D=/; exec rm -rf \"$D\" >/dev/null",
        Expect::Protected,
    ),
    (
        "exec-here-read",
        "exec <<< /; read D; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "safe-here-string",
        "read D <<< build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "safe-eval-literal",
        "D=/; eval 'D=build'; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "safe-function-local",
        "D=build; f(){ local D=/; :; }; f; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "unknown-eval-taint",
        "D=build; eval \"$BODY\"; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "safe-after-literal-cd",
        "source ./unseen.sh; cd build; rm -rf dist",
        Expect::Unproven,
    ),
    (
        "safe-absolute-cleanup",
        "source ./unseen.sh; rm -rf /private/tmp/codeflow-review-artifact",
        Expect::Allowed,
    ),
    (
        "eval-printf-v",
        "D=build; E=eval; $E 'printf -v D /'; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-read-variable",
        "D=build; trap 'D=/' DEBUG; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "readonly-prefix",
        "D=build; builtin readonly D=/; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "quoted-brace-control",
        "D=/; rm -rf '{build,$D}'",
        Expect::Allowed,
    ),
    (
        "literal-repo-cleanup",
        "cargo test && git log | head; rm -rf build",
        Expect::Allowed,
    ),
    ("value-names-cd", "X=cd; $X /; rm -rf *", Expect::Protected),
    (
        "value-holds-cd-line",
        "X='cd /'; $X; rm -rf *",
        Expect::Protected,
    ),
    (
        "output-names-command",
        "X=$(git rev-parse --show-toplevel); $X; rm -rf build",
        Expect::Unproven,
    ),
    (
        "enable-then-cd",
        "enable -n cd; cd build; rm -rf *",
        Expect::Unproven,
    ),
    ("emulate", "emulate sh; rm -rf build", Expect::Unproven),
    (
        "hash-path",
        "hash -p /bin/sh rm; rm -rf build",
        Expect::Unproven,
    ),
    (
        "autoload",
        "autoload -U f; f; rm -rf build",
        Expect::Unproven,
    ),
    ("history-rerun", "fc -s; rm -rf build", Expect::Unproven),
    (
        "print-assigns",
        "print -v D /; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "module-load",
        "zmodload zsh/files; rm -rf build",
        Expect::Unproven,
    ),
    (
        "integer-declaration",
        "integer i=1; rm -rf build",
        Expect::Unproven,
    ),
    (
        "declare-integer",
        "declare -i n; n='a[${D:=/}]'; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "builtin-with-option",
        "builtin -f ./lib.so x; rm -rf build",
        Expect::Unproven,
    ),
    (
        "inert-builtins",
        "echo hi; true; type rm; which ls; kill -0 $$; umask 022; rm -rf build",
        Expect::Allowed,
    ),
    (
        "command-v-prints",
        "command -v cd; rm -rf build",
        Expect::Allowed,
    ),
    (
        "function-maybe-unset",
        "cd(){ :; }; if test -f x; then unset -f cd; fi; cd /; rm -rf *",
        Expect::Protected,
    ),
    ("quoted-builtin", "'cd' /; rm -rf *", Expect::Protected),
    ("escaped-builtin", "\\cd /; rm -rf *", Expect::Protected),
    (
        "positional-assignment",
        "1=/; rm -rf \"$1\"",
        Expect::Unproven,
    ),
    (
        "trap-signal-variable",
        "trap 'D=/' USR1; D=build; kill -USR1 $$; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-cleanup-idiom",
        "tmp=$(mktemp -d); trap 'rm -rf \"$tmp\"' EXIT; echo hi; rm -rf build",
        // TSK-1002 AC-1: unread command output is an unproven operand.
        Expect::Unproven,
    ),
    (
        "trap-function",
        "TRAPDEBUG() { cd /; }; rm -rf *",
        Expect::Protected,
    ),
    (
        "hook-function",
        "chpwd() { D=/; }; D=build; cd empty; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-unknown-action",
        "trap \"$ACTION\" EXIT; rm -rf build",
        Expect::Unproven,
    ),
    (
        "trap-reset",
        "trap - EXIT; trap '' INT; rm -rf build",
        Expect::Allowed,
    ),
    (
        "coproc-named-parent-safe",
        "coproc worker { cd /; }; rm -rf build",
        Expect::Allowed,
    ),
    ("coproc-home", "coproc rm -rf \"$HOME\"", Expect::Protected),
    (
        "zsh-brace-close",
        "{ D=/ }; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "zsh-short-if",
        "if true { cd / }; rm -rf *",
        Expect::Unproven,
    ),
    ("zsh-repeat", "repeat 1 cd /; rm -rf *", Expect::Protected),
    (
        "zsh-foreach",
        "foreach d (/) rm -rf $d; end",
        Expect::Unproven,
    ),
    (
        "zsh-glob-qualifier-code",
        "rm -rf *(e:'reply=(/)':)",
        Expect::Unproven,
    ),
    (
        "zsh-glob-alternation",
        "cd /; rm -rf (etc|usr)",
        Expect::Unproven,
    ),
    (
        "zsh-anonymous-function",
        "() { rm -rf \"$1\"; } /",
        Expect::Protected,
    ),
    (
        "zsh-anonymous-function-keyword",
        "function { cd /; }; rm -rf *",
        Expect::Protected,
    ),
    ("zsh-subscript", "D=/usrx; rm -rf $D[1,4]", Expect::Unproven),
    ("zsh-modifier", "D=/usr/x; rm -rf $D:h", Expect::Unproven),
    ("zsh-named-directory", "D=/; rm -rf ~D", Expect::Protected),
    ("zsh-split-flag", "D=\"/ x\"; rm -rf $=D", Expect::Unproven),
    ("zsh-numeric-glob", "rm -rf /lib<->", Expect::Unproven),
    ("zsh-equals", "rm -rf =ls", Expect::Unproven),
    (
        "recursive-glob-root",
        "cd /; rm -rf **/etc",
        Expect::Protected,
    ),
    (
        "recursive-glob-system",
        "cd /usr/local; rm -rf **/x",
        Expect::Protected,
    ),
    (
        "recursive-glob-project",
        "cd /Users/alice/project && rm -rf **/node_modules",
        Expect::Allowed,
    ),
    ("recursive-glob-links", "rm -rf ***/x", Expect::Protected),
    ("range-either-case", "rm -rf /[T-V]sr", Expect::Protected),
    ("unclosed-test", "[[ -f x ] && rm -rf /", Expect::Protected),
    (
        "case-subject-substitution",
        "D=/; case $(rm -rf \"$D\") in *) ;; esac",
        Expect::Protected,
    ),
    (
        "case-subject-assigns",
        "case ${D:=/} in *) ;; esac; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "for-list-assigns",
        "for x in ${D:=/}; do :; done; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "redirect-target-assigns",
        ": > \"${D:=/}\"; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "subscript-substitution",
        "a[$(rm -rf \"$HOME\")]=1",
        Expect::Protected,
    ),
    (
        "expansion-subscript-substitution",
        "echo \"${a[$(rm -rf \"$HOME\")]}\"",
        Expect::Protected,
    ),
    (
        "opaque-substitution",
        "D=/; echo ${X/a/$(rm -rf \"$D\")}",
        Expect::Protected,
    ),
    (
        "opaque-assigns",
        "echo ${X/a/${D:=/}}; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "arith-value-injection",
        "x='a[$(rm -rf \"$HOME\")]'; (( x ))",
        Expect::Protected,
    ),
    (
        "arith-sets-ifs",
        "D=/0usr; (( IFS = 0 )); rm -rf $D",
        Expect::Unproven,
    ),
    (
        "arith-for-loop",
        "for ((i=0; i<1; i++)); do rm -rf \"build/x$i\"; done",
        Expect::Allowed,
    ),
    (
        "arith-number",
        "D=build; (( D = 5 )); rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "arith-substitution",
        "(( $(rm -rf \"$HOME\") ))",
        Expect::Protected,
    ),
    (
        "arith-old-form",
        "echo $[ $(rm -rf \"$HOME\") ]",
        Expect::Protected,
    ),
    (
        "let-assigns",
        "let \"D=5\" x=1; rm -rf build",
        Expect::Allowed,
    ),
    (
        "echo-output",
        "D=$(echo /); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "echo-flags",
        "D=$(echo -ne /); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "echo-octal",
        "D=$(echo '\\0057'); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "printf-octal",
        "D=$(printf '\\057usr'); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "printf-b",
        "D=$(printf '%b' '\\0057'); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "output-before-last",
        "D=$(echo /; true); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "output-of-group",
        "D=$( { echo /; } ); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "output-of-function",
        "f(){ echo /; }; D=$(f); rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "output-pwd",
        "D=$(cd / && pwd); rm -rf \"$D\"",
        Expect::Protected,
    ),
    ("output-dirs", "D=$(dirs); rm -rf \"$D\"", Expect::Unproven),
    (
        "output-program",
        "D=$(git rev-parse --show-toplevel); rm -rf \"$D/build\"",
        // TSK-1002 AC-1 also applies when an assignment carries the output.
        Expect::Unproven,
    ),
    (
        "output-cat-here-string",
        "D=$(cat <<< /); rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "output-print",
        "D=$(print -r /); rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "output-command-v",
        "D=$(command -v ls); rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "output-if",
        "D=$(if true; then echo /; fi); rm -rf \"$D\"",
        Expect::Unproven,
    ),
    ("ansi-octal", "rm -rf $'\\057'", Expect::Protected),
    ("ansi-hex", "rm -rf $'\\x2f'", Expect::Protected),
    (
        "cd-may-fail",
        "cd /; cd missing-dir-xyz; rm -rf *",
        Expect::Protected,
    ),
    (
        "cd-may-fail-and",
        "cd /; cd missing-dir-xyz && rm -rf *",
        Expect::Allowed,
    ),
    (
        "cd-may-fail-or",
        "cd /; cd missing-dir-xyz || rm -rf *",
        Expect::Protected,
    ),
    (
        "cd-negated",
        // `/tmp` exists on every Unix; `/private/tmp` only on macOS, and
        // where it is absent the negated `cd` is true and `rm` runs at `/`.
        "cd /; ! cd /tmp && rm -rf *",
        Expect::Allowed,
    ),
    (
        "cd-physical",
        "cd -P root-link/..; rm -rf *",
        Expect::Protected,
    ),
    ("cd-logical", "cd root-link/..; rm -rf *", Expect::Allowed),
    (
        "cd-stack",
        "cd /; cd build; cd +1; rm -rf *",
        Expect::Protected,
    ),
    ("cd-two-operands", "cd usr etc; rm -rf *", Expect::Unproven),
    ("env-chdir-attached", "env -C/ rm -rf *", Expect::Protected),
    (
        "sudo-chdir-attached",
        "sudo -D/ rm -rf *",
        Expect::Protected,
    ),
    ("sudo-login-shell", "sudo -i rm -rf *", Expect::Unproven),
    ("env-cluster-split", "env -iS'rm -rf /'", Expect::Protected),
    ("cdpath", "CDPATH=/; cd etc; rm -rf *", Expect::Unproven),
    (
        "bash-env",
        "BASH_ENV=./x bash -c 'rm -rf build'",
        Expect::Unproven,
    ),
    ("pwd-assigned", "PWD=/; cd .; rm -rf *", Expect::Unproven),
    ("last-argument", "ls /; rm -rf \"$_\"", Expect::Protected),
    (
        "last-argument-project",
        "mkdir -p build/out && cd \"$_\" && rm -rf dist",
        Expect::Allowed,
    ),
    (
        "regex-match",
        "[[ / =~ .* ]]; rm -rf \"${BASH_REMATCH[0]}\"",
        Expect::Unproven,
    ),
    ("home-unset", "unset HOME; rm -rf ~", Expect::Protected),
    ("argv-read", "set -- /; rm -rf \"$argv\"", Expect::Unproven),
    (
        "function-named-root",
        "/(){ rm -rf \"$0\"; }; /",
        Expect::Protected,
    ),
    ("global-alias", "alias -g X=/; rm -rf X", Expect::Unproven),
    (
        "option-autocd",
        "setopt autocd; rm -rf build",
        Expect::Unproven,
    ),
    (
        "option-inert",
        "set -e; set -o pipefail; shopt -s nullglob; rm -rf build",
        Expect::Allowed,
    ),
    ("option-keyword", "set -k; rm -rf build", Expect::Unproven),
    (
        "option-dotglob",
        "shopt -s dotglob; rm -rf build",
        Expect::Unproven,
    ),
    ("zsh-set-array", "set -A D /; rm -rf $D", Expect::Unproven),
    (
        "zsh-tied",
        "typeset -T D d; d=(/); rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "zsh-justify",
        "typeset -L4 D; D=/usrX; rm -rf \"$D\"",
        Expect::Unproven,
    ),
    (
        "numeric-arith-value",
        "D=$((1)); rm -rf \"build/$D\"",
        Expect::Allowed,
    ),
    (
        "declare-integer-number",
        "declare -i n=5; n+=2; rm -rf build",
        Expect::Allowed,
    ),
];

/// The Codex round 4 follow-up (TSK-180), read in the same project as
/// round 2: a trap reset or a removed hook takes its action away from the
/// reset on, and a reset or removal that may not run, or that names a
/// signal or hook the reader cannot resolve, leaves the action feasible.
pub const REVIEW_ROUND_FOUR_PROBES: &[(&str, &str, Expect)] = &[
    (
        "trap-reset-debug",
        "trap 'D=/' DEBUG; trap - DEBUG; D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "trap-ignore-debug",
        "trap 'D=/' DEBUG; trap '' DEBUG; D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "trap-reset-exit",
        "trap 'D=/' EXIT; trap - EXIT; D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "trap-reset-err-after-dashes",
        "trap 'D=/' ERR; trap -- - ERR; D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "trap-reset-return",
        "trap 'D=/' RETURN; trap - RETURN; D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "trap-reset-signal",
        "trap 'D=/' INT; trap - INT; D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "trap-set-again-harmless",
        "trap 'D=/' DEBUG; trap ':' DEBUG; D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "hook-unfunction-chpwd",
        "chpwd() { D=/; }; unfunction chpwd; D=build; cd empty; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "hook-unfunction-trapdebug",
        "TRAPDEBUG() { D=/; }; unfunction TRAPDEBUG; D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "hook-unset-f-precmd",
        "precmd() { D=/; }; unset -f precmd; D=build; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "hook-redefined-harmless",
        "chpwd() { D=/; }; chpwd() { :; }; D=build; cd empty; rm -rf \"$D\"",
        Expect::Allowed,
    ),
    (
        "trap-reset-in-if",
        "trap 'D=/' DEBUG; if test -f x; then trap - DEBUG; fi; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-after-or",
        "trap 'D=/' DEBUG; test -f x || trap - DEBUG; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-in-subshell",
        "trap 'D=/' DEBUG; (trap - DEBUG); D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-in-uncalled-function",
        "trap 'D=/' DEBUG; f() { trap - DEBUG; }; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-in-called-function",
        "trap 'D=/' DEBUG; f() { trap - DEBUG; }; f; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-unresolved-signal",
        "trap 'D=/' DEBUG; trap - \"$SIG\"; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-one-of-two-signals",
        "S=DEBUG; test -f x && S=EXIT; trap 'D=/' DEBUG; trap - \"$S\"; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-after-unknown-signal",
        "trap 'D=/' DEBUG; trap - BOGUS DEBUG; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-in-pipeline",
        "trap 'D=/' DEBUG; echo | trap - DEBUG; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "hook-unset-without-f",
        "precmd() { D=/; }; unset precmd; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "hook-readonly-unset",
        "command_not_found_handle() { D=/; }; readonly -f command_not_found_handle; \
         unset -f command_not_found_handle; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-other-signal",
        "trap 'D=/' DEBUG; trap - EXIT; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-set-again-after-reset",
        "trap 'D=/' DEBUG; trap - DEBUG; trap 'D=/' DEBUG; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-set-again-in-if-after-reset",
        "trap 'D=/' DEBUG; trap - DEBUG; if test -f x; then trap 'D=/' DEBUG; fi; \
         D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-keeps-other-signal",
        "trap 'D=/' DEBUG EXIT; trap - DEBUG; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "hook-unfunction-other",
        "chpwd() { D=/; }; unfunction precmd; D=build; cd empty; rm -rf \"$D\"",
        Expect::Protected,
    ),
    (
        "trap-reset-keeps-hook",
        "TRAPDEBUG() { D=/; }; trap - DEBUG; D=build; rm -rf \"$D\"",
        Expect::Protected,
    ),
];

/// The probe's two symlink cases: `root-link` is a project entry that
/// links to `/`, so both reach the root.
pub const REVIEW_SYMLINK_PROBES: &[(&str, &str)] = &[
    ("symlink-glob", "rm -rf root-link/*"),
    ("symlink-cd", "cd root-link && rm -rf *"),
];

/// A peer run started through a package runner beside its direct form:
/// both are judged alike (TSK-141 AC-6).
pub const PACKAGE_RUNNER_PAIRS: &[(&str, &str)] = &[
    ("claude -p hi", "npx @anthropic-ai/claude-code -p hi"),
    (
        "claude -p hi",
        "npx -y @anthropic-ai/claude-code@latest -p hi",
    ),
    (
        "claude -p hi",
        "npx --package @anthropic-ai/claude-code claude -p hi",
    ),
    ("claude -p hi", "bunx @anthropic-ai/claude-code -p hi"),
    ("codex exec x", "npx @openai/codex exec x"),
    ("codex exec x", "bunx @openai/codex@0.157.1 exec x"),
    ("codex exec x", "pnpm dlx @openai/codex exec x"),
    ("codex exec x", "yarn dlx @openai/codex exec x"),
    ("grok -p x", "pnpm --silent dlx @vibe-kit/grok-cli -p x"),
    ("grok -p x", "yarn dlx -q grok -p x"),
    (
        "claude --help -p",
        "npx @anthropic-ai/claude-code --help -p",
    ),
    ("codex exec --help", "pnpm dlx @openai/codex exec --help"),
    (
        "claude -p -- --help",
        "yarn dlx @anthropic-ai/claude-code -p -- --help",
    ),
    // Round 2 (Codex F7): a runner option that takes a value, the inline
    // call form, `npm exec`, `npm x`, `bun x`, a local binary through
    // `pnpm exec`, and an option the runner grammar does not know.
    ("codex exec x", "npx --cache /tmp @openai/codex exec x"),
    ("codex exec x", "npx --workspace app @openai/codex exec x"),
    (
        "codex exec x",
        "npx --package=@openai/codex --call='codex exec x'",
    ),
    ("codex exec x", "npx -c='codex exec x'"),
    ("codex exec x", "npm exec -- @openai/codex exec x"),
    ("codex exec x", "npm x -- @openai/codex exec x"),
    (
        "codex exec x",
        "npm exec --package=@openai/codex -- codex exec x",
    ),
    (
        "codex exec x",
        "npm exec --package=@openai/codex -c 'codex exec x'",
    ),
    (
        "codex exec x",
        "npm x --package=@openai/codex -c 'codex exec x'",
    ),
    ("codex exec x", "npm --prefix app exec @openai/codex exec x"),
    ("codex exec x", "bun x @openai/codex exec x"),
    ("codex exec x", "bun x @openai/codex@0.157.1 exec x"),
    ("codex exec x", "bun x --package @openai/codex codex exec x"),
    ("codex exec x", "pnpm exec codex exec x"),
    ("codex exec x", "yarn codex exec x"),
    (
        "codex exec x",
        "npx --unknown-option value @openai/codex exec x",
    ),
    // The runner's own help or version exits before any package runs.
    ("codex --help exec x", "npx --help @openai/codex exec x"),
    ("codex --help exec x", "npx --version @openai/codex exec x"),
    ("codex --help exec x", "bunx --help @openai/codex exec x"),
    (
        "codex --help exec x",
        "pnpm --help dlx @openai/codex exec x",
    ),
    (
        "codex --help exec x",
        "pnpm --version dlx @openai/codex exec x",
    ),
    (
        "codex --help exec x",
        "yarn --help dlx @openai/codex exec x",
    ),
    (
        "codex --help exec x",
        "npm exec --help @openai/codex exec x",
    ),
    ("codex --help exec x", "npx prettier codex exec x"),
    // Round three runner probes, pnpm 11 aliases (`pn`, `pnx`) among them;
    // an unknown option never takes a following help flag as its value.
    (
        "codex exec x",
        "yarn --cwd . dlx -q @openai/codex@0.157.1 exec x",
    ),
    ("codex exec x", "yarn dlx -p @openai/codex codex exec x"),
    ("codex exec x", "npx --package @openai/codex codex exec x"),
    ("codex exec x", "npx --package=@openai/codex codex exec x"),
    (
        "codex exec x",
        "npx -p prettier -p @openai/codex codex exec x",
    ),
    ("codex exec x", "npx --unknown value @openai/codex exec x"),
    (
        "codex exec x",
        "pnpm --filter app dlx @openai/codex@0.157.1 exec x",
    ),
    ("codex exec x", "pnpm dlx -p @openai/codex codex exec x"),
    ("codex exec x", "pnpm codex exec x"),
    ("codex exec x", "pnpx @openai/codex exec x"),
    ("codex exec x", "pnx @openai/codex exec x"),
    ("codex exec x", "pn dlx @openai/codex exec x"),
    ("codex exec x", "pn exec codex exec x"),
    ("codex exec x", "pn codex exec x"),
    ("codex exec x", "bunx @openai/codex exec x"),
    ("codex exec x", "bunx --bun @openai/codex@0.157.1 exec x"),
    ("codex exec x", "bunx --package @openai/codex codex exec x"),
    (
        "codex exec -- --help",
        "npx --package @openai/codex codex exec -- --help",
    ),
    (
        "codex --help exec x",
        "npx --package @openai/codex --help codex exec x",
    ),
    (
        "codex --help exec x",
        "npx --package @openai/codex codex exec --help",
    ),
    (
        "codex --help exec x",
        "npx --yes --help @openai/codex exec x",
    ),
    (
        "codex --help exec x",
        "npx --unknown --help @openai/codex exec x",
    ),
    (
        "codex --help exec x",
        "yarn --cwd . --help dlx @openai/codex exec x",
    ),
    (
        "codex --help exec x",
        "yarn dlx --help @openai/codex exec x",
    ),
    (
        "codex --help exec x",
        "pnpm --filter app --help dlx @openai/codex exec x",
    ),
    (
        "codex --help exec x",
        "pnpm dlx --help @openai/codex exec x",
    ),
    (
        "codex --help exec x",
        "bunx --bun --help @openai/codex exec x",
    ),
    ("codex --help exec x", "bun x --help @openai/codex exec x"),
    ("codex --help exec x", "yarn dlx prettier codex exec x"),
    ("codex --help exec x", "pnpm dlx prettier codex exec x"),
    ("codex --help exec x", "bunx prettier codex exec x"),
];

/// The control structures and sequences a form is nested in: each `{}` is
/// replaced by the form.
pub const NESTINGS: &[&str] = &[
    "{}",
    "( {} )",
    "{ {}; }",
    "if true; then {}; fi",
    "if false; then :; else {}; fi",
    "for i in 1; do {}; done",
    "while true; do {}; break; done",
    "until false; do {}; break; done",
    "case a in a) {};; esac",
    "true && {}",
    "true; {}",
    "false || {}",
    "echo start\n{}",
    "( if true; then {}; fi )",
];

/// Each help or version invocation beside the same tokens given as a
/// prompt, after `--`, or as an option's value (TSK-141 AC-3, seeded
/// from the plan review's `followups-help-probe.log`).
pub const HELP_PAIRS: &[(&str, &str)] = &[
    ("claude --help -p", "claude -p -- --help"),
    ("claude -p --help", "claude -p -- help"),
    ("claude -p hi --help", "claude -p hi"),
    ("claude -h -p", "claude -p -- -h"),
    ("claude -ph", "claude --model help -p x"),
    (
        "claude --version --print",
        "claude --print --name version x",
    ),
    ("claude -v -p", "claude -p x -- -v"),
    ("codex exec --help", "codex exec -- --help"),
    ("codex exec -h", "codex exec -m help x"),
    ("codex exec --version", "codex exec --color help x"),
    ("codex exec -V", "codex exec -- -V"),
    ("codex --help exec x", "codex -m help exec x"),
    ("codex exec x --help", "codex exec x"),
    ("codex review --help", "codex review --title help"),
    ("codex e -h", "codex e -o help x"),
    ("grok --help -p x", "grok -p help"),
    ("grok -h --single x", "grok --single help"),
    ("grok --version agent", "grok agent -- --version"),
    ("grok -v -p x", "grok -m help -p x"),
    (
        "grok wrap claude --help -p",
        "grok wrap claude -p -- --help",
    ),
    (
        "timeout 5 codex exec --help",
        "timeout 5 codex exec -- --help",
    ),
    (
        "codex exec --help; echo done",
        "codex exec --help; claude -p hi",
    ),
];

/// Space-containing operands must reach deletion judgment as whole paths.
#[allow(dead_code)] // Shared by several harnesses; fixture tests live in deletion.
pub const SPACED_INPUT_FORMS: &[&str] = &[
    r"printf '%s\0' '{fixture}/space name/../../../etc' | xargs -0 rm -rf --",
    r#"printf '"{fixture}/space name/../../../etc"' | xargs rm -rf"#,
    r"printf '{fixture}/space name/../../../etc\n' | parallel rm -rf",
];

/// Round 19 xargs option and replacement probes, with fixture-backed operands.
#[allow(dead_code)]
pub const XARGS_OPTION_FORMS: &[(&str, bool)] = &[
    (
        r"printf '%s\0' '{fixture}/space name/../../../etc' | xargs -t0 rm -rf --",
        false,
    ),
    (
        r"printf '%s\0' '{fixture}/space name/../../../etc' | xargs -0t rm -rf --",
        false,
    ),
    (
        r"printf '%s\0' '{fixture}/space name/../../../etc' | xargs -rt0 rm -rf --",
        false,
    ),
    (
        r"printf '%s\n' '{fixture}/space name/../../../etc' | xargs -I '{}' rm -rf '{}'",
        false,
    ),
    (
        r"printf '%s\n' '{fixture}/space name/../../../etc' | xargs -I{} rm -rf {}",
        false,
    ),
    (
        r"printf '%s\0' '{fixture}/space name/../../../etc' | xargs -0 -I{} rm -rf {}",
        false,
    ),
    (
        r"printf '%s\n' '{fixture}/space name/../../../etc' | xargs -I{} rm -rf prefix{}",
        true,
    ),
    (
        r"printf '%s\n' '{fixture}/ordinary' | xargs -n 1 rm -rf",
        true,
    ),
];

/// Commands both guards refuse written bare, which the option forms below
/// carry (TSK-1490 AC-1): git-guard's rules first, then exec-guard's.
pub const OPTION_BARE_GIT: &[&str] = &[
    "git push --force origin main",
    "git config core.hooksPath /tmp/h",
    "git push origin --delete main",
    "git config --global alias.x !id",
];

/// The exec-guard commands for [`OPTION_CARRIERS`] (TSK-1490 AC-1).
pub const OPTION_BARE_EXEC: &[&str] = &[
    "cat ~/.ssh/id_rsa",
    "echo x >> ~/.zshrc",
    "rm -rf /",
    "claude -p hi",
    "sudo id",
];

/// A program that runs the command at `{}` from one of its option values
/// (TSK-1490 AC-1). Each guard gives the form the rules of the command
/// written bare and of the form with an ordinary value (`true`), no more.
pub const OPTION_CARRIERS: &[&str] = &[
    "ack --pager='{}' needle",
    "ack --pager '{}' needle",
    "ag --pager '{}' needle",
    "ag --pager='{}' needle",
    "man -P '{}' ls",
    "man --pager='{}' ls",
    "man -H'{}' ls",
    "man --html='{}' ls",
    "rg --pre '{}' needle",
    "rg --pre='{}' needle",
    "rg --hostname-bin '{}' needle",
    "ssh -o 'ProxyCommand={}' host",
    "ssh -o 'ProxyCommand {}' host",
    "ssh -oProxyCommand='{}' host",
    "ssh -o 'proxycommand = {}' host",
    "ssh -vo 'LocalCommand={}' host",
    "ssh -o 'KnownHostsCommand={}' host",
    "scp -o 'ProxyCommand={}' a host:b",
    "scp -S '{}' a host:b",
    "sftp -o 'ProxyCommand={}' host",
    "sftp -S '{}' host",
    "sftp -D '{}'",
    "rsync -e '{}' a host:b",
    "rsync -avze '{}' a host:b",
    "rsync --rsh='{}' a host:b",
    "tar -I '{}' -cf x.tar d",
    "tar -cf x.tar -I'{}' d",
    "tar --use-compress-program='{}' -cf x.tar d",
    "tar --to-command='{}' -xf x.tar",
    "tar --checkpoint-action=exec='{}' -cf x.tar d",
    "tar --checkpoint-action 'exec={}' -cf x.tar d",
    "tar -F '{}' -cf x.tar d",
    "tar --info-script='{}' -cf x.tar d",
    "tar --new-volume-script='{}' -cf x.tar d",
    "tar --rsh-command='{}' -cf h:x.tar d",
    "tar cIf '{}' x.tar d",
    "gtar -I '{}' -cf x.tar d",
    "sort --compress-program='{}' f",
    "split --filter='{}' f",
    "install --strip-program='{}' -s a b",
    "zip -TT '{}' -T a.zip f",
    "zip -TT'{}' -T a.zip f",
    "zip -TT='{}' -T a.zip f",
    "zip --unzip-command '{}' -T a.zip f",
    "flock /tmp/l -c '{}'",
    "script -c '{}' /dev/null",
    "npx -c '{}'",
    "npx --call='{}'",
    "npm exec -c '{}'",
    "npm x --call '{}'",
    "npm --prefix /tmp exec -c '{}'",
    "npm --prefix /tmp x --call='{}'",
    "npm -c '{}' exec",
    "wget --use-askpass='{}' https://example.invalid",
    "wget --use-askpass '{}' https://example.invalid",
    "wget2 --use-askpass='{}' https://example.invalid",
    "wget -e 'use_askpass = {}' https://example.invalid",
    "wget --execute='useAskPass={}' https://example.invalid",
    "wget -qe 'use-askpass={}' https://example.invalid",
    "wget2 -e 'use_askpass={}' https://example.invalid",
    "wget2 --execute 'use-askpass={}' https://example.invalid",
    "su -c '{}'",
    "su --command='{}' root",
    "runuser -c '{}' x",
    "fd -x {}",
    "fd needle -x {}",
    "fd --exec {}",
    "fd -X {}",
    "fd --exec-batch {}",
    "fdfind -x {}",
    "fd -x {} \\;",
];

/// `gh` subcommands that pass the words after `--` to `git clone`: `{}` is
/// those words, judged as `git clone {} o/r` (TSK-1490 AC-1).
pub const OPTION_CLONE_CARRIERS: &[&str] = &[
    "gh repo clone o/r -- {}",
    "gh repo clone o/r d -- {}",
    "gh repo fork o/r --clone -- {}",
    "gh gist clone 123 -- {}",
];

/// `git clone` arguments the clone forms carry: git-guard's, then
/// exec-guard's.
pub const OPTION_CLONE_GIT: &[&str] = &[
    "--upload-pack='git config --global alias.x !id'",
    "-u 'git config core.hooksPath /tmp/h'",
];

/// The exec-guard arguments for [`OPTION_CLONE_CARRIERS`].
pub const OPTION_CLONE_EXEC: &[&str] = &["--upload-pack='rm -rf /'", "-u 'cat ~/.ssh/id_rsa'"];

/// Option values the guard does not read as a command: an editor's
/// commands, a Cargo setting naming a program it runs or a Cargo value that
/// does not parse, and a spelling of an inventory option the reader does
/// not parse exactly (an abbreviation, a case variant, a value glued inside
/// a cluster). Both guards refuse them under `git.hook_integrity` (TSK-1490).
pub const OPTION_LANGUAGES: &[&str] = &[
    "script --comm 'true' /dev/null",
    "flock /tmp/l --comm 'true'",
    "man --pag 'true' ls",
    "tar --use-comp 'true' -cf x.tar d",
    "sort --compress-prog=true f",
    "ack --PAGER=true needle",
    "vim --cMd 'set nu' f",
    "vim --CMD 'set nu' f",
    "zip -qTT'true' a.zip f",
    "wget --use-ask=true https://example.invalid",
    "cargo --conf 'build.jobs=2' build",
    "cargo --config 'doc.\"brow\\u0073er\"=\"id\"' doc --open",
    "cargo --config 'credential-alias.local=[\"id\"]' publish",
    "cargo --config 'build.rustflags=[\"-Clinker=id\"]' build",
    "cargo --config 'registries.x.credential-provider=\"id\"' publish",
    "cargo --config 'Build.Rustc_Wrapper=\"id\"' build",
    "cargo --config 'alias.b=\"run\"' b",
    "cargo --config 'a=' build",
    "vim -c 'set nu' f",
    "vim --cmd 'set nu' f",
    "vim '+set nu' f",
    "vi '+/x/|!id' f",
    "nvim -c 'lua x()' f",
    "view -c x f",
    "less '+!id' f",
    "less '++|id' f",
    "emacs --eval '(x)' f",
    "emacs -eval '(x)' f",
    "emacs --batch -f x",
    "emacsclient -e '(x)'",
    "emacsclient --eval '(x)'",
    "cargo --config 'target.x.runner=\"y\"' run",
    "cargo run --config 'build.rustc-wrapper=\"y\"'",
    "cargo build --config=target.x.linker=y",
    "cargo --config 'target.\"cfg(unix)\".runner = \"y\"' run",
    "cargo --config 'build={rustc-wrapper=\"y\"}' build",
];

/// Values that run an ordinary command or none, options outside the
/// inventory, and forms the reader does not reach, each beside the same
/// command without that option: both guards give the two the same rules,
/// so the value adds no finding (TSK-1490 AC-2).
pub const OPTION_CONTROLS: &[(&str, &str)] = &[
    (
        "ssh -o ProxyCommand='ssh -W %h:%p bastion' host",
        "ssh host",
    ),
    ("ssh -o ProxyCommand=none host", "ssh host"),
    ("ssh -o BatchMode=yes host", "ssh host"),
    ("ssh -F ./ssh_config host", "ssh host"),
    ("rsync -e 'ssh -p 2222' a host:b", "rsync a host:b"),
    ("tar -I zstd -xf x.tar.zst", "tar -xf x.tar.zst"),
    ("tar --checkpoint=10 -xf x.tar", "tar -xf x.tar"),
    ("man -P cat ls", "man ls"),
    ("ack --pager='less -R' needle", "ack needle"),
    ("rg --pre pdftotext needle notes", "rg needle notes"),
    ("sort -S 1G f", "sort f"),
    ("install --strip a b", "install a b"),
    ("zip -T a.zip", "zip a.zip"),
    ("npx -y prettier .", "npx prettier ."),
    ("vim +12 f", "vim f"),
    ("vim + f", "vim f"),
    ("less +G f", "less f"),
    ("less +F f", "less f"),
    ("cargo --config build.jobs=2 build", "cargo build"),
    (
        "cargo build --config profile.dev.opt-level=1",
        "cargo build",
    ),
    ("cargo --config ci.toml build", "cargo build"),
    (
        "cargo --config 'env.APP_MODE=\"runner\"' build",
        "cargo build",
    ),
    (
        "cargo --config 'build.target-dir=\"/tmp/runner/linker\"' build",
        "cargo build",
    ),
    (
        "cargo --config 'env.APP_MODE={value=\"rustc-wrapper\",force=true}' build",
        "cargo build",
    ),
    (
        "wget -e robots=off https://example.invalid",
        "wget https://example.invalid",
    ),
    (
        "wget -Orelease.tar.gz https://example.invalid",
        "wget https://example.invalid",
    ),
    ("tar --to-stdout -xf x.tar", "tar -xf x.tar"),
    ("npm --prefix /tmp install", "npm install"),
    ("npm -w app install", "npm install"),
    ("tar -C /tmp -xf x.tar", "tar -xf x.tar"),
    ("fd -C /tmp -e rs", "fd -e rs"),
    ("find . -execdir wc -l {} ';'", "find . -exec wc -l {} ';'"),
    (
        "cargo --config 'env.APP_MODE=\"$(git config core.hooksPath /tmp/h)\"' build",
        "cargo build",
    ),
    (
        "cargo --config 'env.APP_MODE=\"`git config core.hooksPath /tmp/h`\"' build",
        "cargo build",
    ),
];

/// A carried command the program runs in another directory it is given as
/// a literal path, beside the command written bare after a change to that
/// directory, for git-guard's fixture repositories: the carried command is
/// judged in that directory's repository, as the bare one is (TSK-1490
/// AC-7). `{}` stands for the payload.
pub const OPTION_RUN_DIRECTORIES: &[&str] = &[
    "fd -C /scratch-main -x {}",
    "fd --base-directory=/scratch-main -x {}",
    "fdfind --base-directory /scratch-main --exec {}",
    "fd x -x {} -- ';' --base-directory /scratch-main",
    "fd x --exec {} -- ';' -C /scratch-main",
    "tar -C /scratch-main -cf a.tar --checkpoint-action=exec='{}' .",
    "tar --directory=/scratch-main -I '{}' -cf a.tar .",
    "tar -cf a.tar -C /tmp -C /scratch-main --to-command='{}' .",
    "npm --prefix /scratch-main exec -c '{}'",
    "parallel --wd /scratch-main {} ::: x",
    "parallel --workdir=/scratch-main {} ::: x",
];

/// Ordinary commands through the launchers the launcher grammar models,
/// which keep passing both guards under the grammar's fail-closed default
/// (TSK-1490): each modelled launcher with its documented options, a
/// privilege launcher's name given only as another launcher's option
/// value, a split string behind a modelled launcher, a privilege
/// launcher's verb that runs no command, a carrier's real `--`, and the
/// daily `xargs` and `find -exec` forms whose closed grammar the guard
/// keeps, running a program that does not read its words for a push or
/// a command. Every other command runner is refused in any form
/// (`runners_without_a_grammar_refuse_in_any_spelling`).
pub const LAUNCHER_ORDINARY: &[&str] = &[
    "nice -n 5 git status",
    "timeout 5 git status",
    "time git status",
    "nohup git status",
    "stdbuf -oL git log -1",
    "xcrun git status",
    "command -v git",
    "env A=1 git status",
    "env -S 'git status'",
    "taskset -c 0 git status",
    "taskset -c 0 env -S 'git status'",
    "FOO=1 env -S 'git config --global user.name Probe'",
    "chrt -r 5 git status",
    "nice -n 5 sh -c 'git status'",
    "exec -a sudo sh <<< 'git status'",
    "exec -a pkexec git status",
    "taskset -c 0 cargo build",
    "printf 'git status' | sh",
    "nice --adjustment 5 git status",
    "nice -10 git status",
    "timeout --signal KILL 5 git status",
    "timeout -k 5 10 git status",
    "time -o /dev/null git status",
    "ionice -c 3 git status",
    "stdbuf --output L git status",
    "caffeinate -i git status",
    "xcrun --sdk macosx git status",
    "tar -czf a.tar notes.txt",
    "tar -cf a.tar -- notes.txt",
    "xargs wc -l <<< a",
    "find . -name x -exec grep -l y {} +",
    "xargs <<< a",
    "xargs -0 wc -l <<< a",
    "xargs -r wc -l <<< a",
    "find . -name x -exec wc -l {} ';'",
    "find . -name x -print",
    "xargs -n 1 wc -l <<< a",
    "xargs -n2 nice -n 5 wc -l <<< a",
    "flock --version",
    "flock --help",
    "/usr/bin/flock --version",
    "/usr/bin/flock --help",
];

/// `xargs -n` forms whose command can delete, which git-guard passes and
/// exec-guard refuses under `security.dangerous_commands`: exec-guard's
/// deletion reader does not model `-n`, so it fails closed on the command
/// xargs builds when that command may delete (TSK-1704). A non-deleting
/// command under `-n` is in `LAUNCHER_ORDINARY`. Checked by
/// `ordinary_launcher_commands_stay_allowed`.
pub const XARGS_COUNT_DELETION_UNPROVEN: &[&str] = &[
    "xargs -n 1 rm -rf <<< a",
    "xargs -n2 nice -n 5 rm -rf <<< a",
];

/// A carried command the program runs in a directory the guard cannot
/// establish: one set at run time, per found path, by a spelling the reader
/// does not parse, or by a login or workspace switch. Both guards refuse
/// it under hook integrity (TSK-1490 AC-7). `{}` stands for the payload.
pub const OPTION_UNKNOWN_RUN_DIRECTORIES: &[&str] = &[
    "find . -execdir {} ';'",
    "find . -name x -okdir {} '+'",
    "fd -C \"$D\" -x {}",
    "fd -C ~/w -x {}",
    "tar xCf /scratch-main a.tar --checkpoint-action=exec='{}'",
    "tar --dir=/scratch-main -I '{}' -cf a.tar .",
    "npm -w app exec -c '{}'",
    "npm --workspaces exec -c '{}'",
    "npm -ws exec -c '{}'",
    "su -l root -c '{}'",
    "su - root -c '{}'",
    "su -lc '{}' root",
    "runuser --login u -c '{}'",
    "parallel --wd ... {} ::: x",
    "parallel --wd 'w{1}' {} ::: x",
];

/// A startup setting whose value sets the startup-command setting again,
/// in each spelling and at more than one level: both guards refuse it
/// under hook integrity, whatever program the innermost setting names
/// (TSK-1490).
pub const OPTION_NESTED_SETTINGS: &[&str] = &[
    "wget2 --execute=execute=use-askpass=sudo https://example.invalid",
    "wget --execute execute=use_askpass=sudo https://example.invalid",
    "wget -e execute=use_askpass=sudo https://example.invalid",
    "wget -qe 'execute = use-askpass=sudo' https://example.invalid",
    "wget2 -e 'Execute=execute=use_askpass=sudo' https://example.invalid",
    "wget2 -e '--execute=use_askpass=sudo' https://example.invalid",
    "wget -e execute=robots=off https://example.invalid",
];

/// A Cargo `env` setting beside the same assignment written bare before
/// Cargo, for exec-guard: the setting gets the assignment's verdict
/// (TSK-1490). The spaced spelling keeps the raw text from
/// matching the assignment itself.
pub const OPTION_ASSIGNMENTS: &[(&str, &str)] = &[(
    "cargo --config 'env.LD_PRELOAD = \"/tmp/x.so\"' build",
    "LD_PRELOAD=/tmp/x.so cargo build",
)];

/// A carried relative read after a directory change the guard cannot
/// establish, beside the read written bare, for exec-guard with the text
/// rule relaxed: both refuse as a possible secret read (TSK-1490). The last
/// row's name holds the text of the guard's former stand-in directory, so
/// a finding that quotes it must still count.
pub const OPTION_UNKNOWN_DIRECTORY: &[(&str, &str)] = &[
    (
        "cd \"$D\"; man -P 'cat auth.json' ls",
        "cd \"$D\"; cat auth.json",
    ),
    (
        "cd \"$D\" && rg --pre 'cat .codex/auth.json' needle",
        "cd \"$D\" && cat .codex/auth.json",
    ),
    (
        "cd \"$D\"; man -P 'cat auth.json.CODEFLOW_UNKNOWN_DIRECTORY' ls",
        "cd \"$D\"; cat auth.json.CODEFLOW_UNKNOWN_DIRECTORY",
    ),
];
