//! The shell startup class (issue 86, TSK-242): the files a shell or
//! terminal runs when it starts. A function or alias planted in one is
//! loaded by every later shell, and every command-text guard then judges
//! the name it sees, not what runs.
//!
//! Containment comes from the harness sandboxes, generated from the same
//! list (`actions.json`, `startup_paths`). This module is the backstop the
//! guards run on every harness: [`class_target`] for the native edit tools
//! and [`evaluate`] for shell calls, both under the always-blocking rule
//! `security.shell_startup`. No policy key relaxes it.
//!
//! The shell check reads the command with git-guard's reader and refuses
//! the writes it can see: a redirect or a writing program whose target is
//! in the class (spelled in any form the guard can expand, through a glob,
//! a brace expansion or a symbolic link), a placing program that writes
//! into the home, `/etc` or a startup directory, interpreter code or a
//! heredoc that names a startup file, a startup variable set for a shell
//! that reads startup files, and `direnv allow`. What it cannot see is
//! stated, not guessed: a path built at run time, a script written in one
//! call and run in another, and a program that writes the file on its own.
//! Copier trees, link text at its landing place, preservation and dereference
//! semantics, and long-option prefixes are also outside this backstop.
//! A sandbox that denies the writes is the containment for those.
//!
//! The same shell check judges a second class, the default user and system
//! git configuration files (`git_config_paths`, `Class::git_config`),
//! under `git.hook_integrity`: a key planted there runs a program in every
//! repository. Which file a `git config` write opens stays git-guard's.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use super::actions;
use super::git::{self, ConfigKind, GLOBAL_VALUE_OPTIONS};
use crate::hooks::git_guard::{
    basename, command_argv, command_argv_literal, expand_commands_read, has_glob, is_shell,
    launcher_effects, redirect_writes, run_dirs_from_home, shell_tokens, startup_glob_paths,
    strip_launchers, strip_reserved_words, unresolved_word, word_readings,
};
use crate::hooks::policy::PolicyLevel;
use crate::hooks::Violation;

/// The rule id of every finding here.
pub const RULE: &str = "security.shell_startup";

/// The sanctioned path printed with every refusal.
pub const SANCTIONED: &str = "shell startup files belong to the operator: ask the operator to make this change by hand, outside the agent session; no policy key relaxes this rule, and the harness sandbox denies these writes where one runs (issue 86)";

/// The most symbolic links one path is followed through.
const LINK_LIMIT: usize = 40;

/// The zsh startup files, which `ZDOTDIR` moves.
const ZSH_FILES: &[&str] = &[".zshenv", ".zprofile", ".zshrc", ".zlogin", ".zlogout"];

/// Where the class lives for this guard: the home and the directories the
/// environment moves startup files to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartupEnv {
    /// The home directory (`HOME`, else `USERPROFILE`), the one `~` and
    /// `$HOME` name.
    pub home: Option<PathBuf>,
    /// Other homes a shell of this user may read: on Windows, the profile
    /// when a Git Bash `HOME` names another directory. Their startup files
    /// are the class too.
    pub other_homes: Vec<PathBuf>,
    /// `ZDOTDIR`, when set: zsh reads its startup files there.
    pub zdotdir: Option<PathBuf>,
    /// `XDG_CONFIG_HOME`, when set: fish, `PowerShell`, tmux and direnv read
    /// their configuration there.
    pub xdg_config: Option<PathBuf>,
    /// On Windows, the install roots of Unix-like shells (Git for Windows,
    /// MSYS2, Cygwin) whose `etc` folder the shell reads as `/etc`, from
    /// `shell_roots`; empty elsewhere.
    pub etc_roots: Vec<PathBuf>,
}

impl StartupEnv {
    /// The locations from this process's environment. An empty value, or a
    /// relative home, is ignored. A relative `ZDOTDIR` is kept as it is:
    /// zsh reads it from whatever directory it starts in, so the class then
    /// protects the zsh file names in every directory. A relative
    /// `XDG_CONFIG_HOME` is read from this process's directory (review
    /// round three).
    #[must_use]
    pub fn from_process() -> Self {
        Self::from_process_at(&std::env::current_dir().unwrap_or_default())
    }

    /// The same, with a relative `XDG_CONFIG_HOME` read from `base`, the
    /// directory the command runs in (security review F-5).
    #[must_use]
    pub fn from_process_at(base: &Path) -> Self {
        Self::from_vars(&|name| std::env::var_os(name), base)
    }

    /// The same, from the variables `var` reads, so a test can give them
    /// without changing this process's environment. The homes are
    /// [`crate::portable_path::homes_from`]: `HOME`, else `USERPROFILE`, is
    /// the home `~` names, and a `USERPROFILE` that names another directory
    /// is kept among the other homes, whose startup files are the class too.
    #[must_use]
    pub fn from_vars(var: &dyn Fn(&str) -> Option<OsString>, base: &Path) -> Self {
        let set = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let mut homes =
            crate::portable_path::homes_from(var("HOME"), var("USERPROFILE"), cfg!(windows))
                .into_iter();
        Self {
            home: homes.next(),
            other_homes: homes.collect(),
            zdotdir: set("ZDOTDIR"),
            xdg_config: set("XDG_CONFIG_HOME").map(
                |x| {
                    if x.is_absolute() {
                        x
                    } else {
                        base.join(&x)
                    }
                },
            ),
            etc_roots: if cfg!(windows) {
                shell_roots(var)
            } else {
                Vec::new()
            },
        }
    }

    /// The same locations with another home, a relative `XDG_CONFIG_HOME`
    /// read from `base`.
    #[must_use]
    pub fn with_home_at(home: &Path, base: &Path) -> Self {
        Self::from_process_at(base).with_home(home)
    }

    fn with_home(self, home: &Path) -> Self {
        let other_homes = self
            .home
            .iter()
            .chain(&self.other_homes)
            .filter(|other| !same_home(other, home))
            .cloned()
            .collect();
        Self {
            home: Some(home.to_path_buf()),
            other_homes,
            ..self
        }
    }
}

/// Whether two home directories name the same location on this host.
/// Windows deduplicates homes case-insensitively without verbatim prefixes or
/// drives; non-Windows hosts preserve case so `/home/Alice` and `/home/alice`
/// stay distinct.
#[cfg(windows)]
fn same_home(a: &Path, b: &Path) -> bool {
    key(&lexical(a)) == key(&lexical(b))
}

/// Whether two home directories name the same location on this host.
/// Non-Windows hosts preserve case so `/home/Alice` and `/home/alice` stay
/// distinct.
#[cfg(not(windows))]
fn same_home(a: &Path, b: &Path) -> bool {
    lexical(a) == lexical(b)
}

/// Folder names of the standard Unix-like shell installs on Windows: Git
/// for Windows (`C:\Program Files\Git`, a portable `PortableGit`), MSYS2
/// (`C:\msys64`) and Cygwin (`C:\cygwin64`). An `etc` folder directly in
/// one is read as the shell's `/etc` even when the guard cannot see the
/// shell there, so a root it cannot resolve fails closed.
const SHELL_ROOT_NAMES: &[&str] = &[
    "git",
    "portablegit",
    "msys64",
    "msys32",
    "cygwin",
    "cygwin64",
];

/// The install roots of Unix-like shells on a Windows machine, from the
/// variables `var` reads: Git Bash's own root (`EXEPATH`), each `PATH`
/// folder holding `git.exe` or `bash.exe` and up to two folders above it
/// (`cmd`, `bin`, `mingw64\bin`, `usr\bin`), and the standard Git for
/// Windows locations (`%ProgramFiles%\Git`, `%ProgramW6432%\Git`,
/// `%ProgramFiles(x86)%\Git`, `%LOCALAPPDATA%\Programs\Git`). A
/// candidate counts only where [`shell_root`] finds the shell. A root none
/// of these names is still refused by [`Class::shell_etc_entry`].
#[must_use]
pub(crate) fn shell_roots(var: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = var("EXEPATH").map(PathBuf::from).into_iter().collect();
    if let Some(path) = var("PATH") {
        // Kept strict: a folder whose entry cannot be read stays a
        // candidate, which [`shell_root`] then judges.
        candidates.extend(std::env::split_paths(&path).filter(|dir| {
            ["git.exe", "bash.exe"]
                .iter()
                .any(|n| crate::absence::is_kind(&dir.join(n), false) != Some(false))
        }));
    }
    for (name, below) in [
        ("ProgramFiles", "Git"),
        ("ProgramW6432", "Git"),
        ("ProgramFiles(x86)", "Git"),
        ("LOCALAPPDATA", "Programs/Git"),
    ] {
        if let Some(base) = var(name).filter(|v| !v.is_empty()) {
            candidates.push(PathBuf::from(base).join(below));
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        if let Some(root) = candidate.ancestors().take(3).find(|dir| shell_root(dir)) {
            if !roots.iter().any(|r| r == root) {
                roots.push(root.to_path_buf());
            }
        }
    }
    roots
}

/// Whether `dir` is the root of a Unix-like shell install: an `etc` folder
/// beside a `bin\bash.exe` or `usr\bin\bash.exe`, as Git for Windows,
/// MSYS2 and Cygwin lay it out. Kept strict: an entry whose type cannot be
/// read counts as present, so an unread install is still protected.
fn shell_root(dir: &Path) -> bool {
    let present = |name: &str, want_dir: bool| {
        crate::absence::is_kind(&dir.join(name), want_dir) != Some(false)
    };
    present("etc", true)
        && ["bin/bash.exe", "usr/bin/bash.exe"]
            .iter()
            .any(|bash| present(bash, false))
}

/// Whether `dir` is a shell install's `etc` folder: named `etc`, in a
/// [`shell_root`] or a folder named as a standard install.
fn shell_etc(dir: &Path) -> bool {
    let named = |p: &Path, names: &[&str]| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| names.iter().any(|name| n.eq_ignore_ascii_case(name)))
    };
    named(dir, &["etc"])
        && dir
            .parent()
            .is_some_and(|root| named(root, SHELL_ROOT_NAMES) || shell_root(root))
}

/// One protected location: a file, a directory and everything below it,
/// or a file name in every directory.
#[derive(Debug, Clone)]
enum Entry {
    /// A file or directory at a known path, with its two readings
    /// (lexical and through symbolic links), lower case.
    At {
        label: String,
        readings: Vec<String>,
        dir: bool,
    },
    /// A file name protected in every directory.
    Name(String),
}

/// The class, resolved once for one evaluation.
pub(crate) struct Class {
    entries: Vec<Entry>,
    /// Every home, keyed.
    homes: Vec<String>,
    /// The text floor's needles: each entry's spelling below its anchor.
    needles: Vec<String>,
    /// Variables the guard holds values for besides the startup ones,
    /// which a word may expand ([`Line::vars`]); empty for the startup and
    /// git configuration classes.
    held: Vec<(String, String)>,
    /// Whether a class folder itself, and every folder inside it, counts as
    /// a place a placing program could fill ([`Class::placement`]), as each
    /// class's builder sets it.
    folders_place: bool,
}

impl Class {
    /// The startup class for these locations.
    #[must_use]
    pub(crate) fn new(env: &StartupEnv) -> Self {
        // Names a reader of the code may meet without the directory part.
        Self::from_paths(
            &actions::table().startup_paths,
            env,
            &["config.fish", "profile.ps1"],
        )
    }

    /// The default user and system git configuration files
    /// (`git_config_paths`) as a second class, judged by the same shell
    /// check: a key planted in one runs a program in every repository. The
    /// extra names match [`super::unresolved::gitconfig_target`]: a
    /// `gitconfig` in any `etc` directory and a `git/config` below a
    /// configuration directory.
    #[must_use]
    pub(crate) fn git_config(env: &StartupEnv) -> Self {
        Self::from_paths(
            &actions::table().git_config_paths,
            env,
            &["etc/gitconfig", "git/config"],
        )
    }

    fn from_paths(table: &actions::StartupPaths, env: &StartupEnv, names: &[&str]) -> Self {
        let mut entries = Vec::new();
        let mut anywhere_zsh = Vec::new();
        let mut needles = Vec::new();
        let mut add = |label: String, path: PathBuf, dir: bool| {
            let mut readings = vec![key(&lexical(&path))];
            if let Ok(real) = resolve(&path) {
                let real = key(&real);
                if !readings.contains(&real) {
                    readings.push(real);
                }
            }
            entries.push(Entry::At {
                label,
                readings,
                dir,
            });
        };
        for entry in &table.home {
            let dir = entry.ends_with('/');
            let rel = entry.trim_end_matches('/');
            needles.push(rel.to_lowercase());
            for home in env.home.iter().chain(&env.other_homes) {
                add(format!("~/{rel}"), home.join(rel), dir);
            }
            let zsh = ZSH_FILES
                .iter()
                .any(|f| rel == *f || rel.strip_prefix(f) == Some(".zwc"));
            match (zsh, &env.zdotdir) {
                (true, Some(zdot)) if zdot.is_absolute() => {
                    add(format!("$ZDOTDIR/{rel}"), zdot.join(rel), dir);
                }
                // A relative `ZDOTDIR` names a different directory for each
                // place zsh starts, so the file name is protected anywhere.
                (true, Some(_)) => anywhere_zsh.push(rel.to_lowercase()),
                _ => {}
            }
            if let (Some(rest), Some(xdg)) = (rel.strip_prefix(".config/"), &env.xdg_config) {
                add(format!("$XDG_CONFIG_HOME/{rest}"), xdg.join(rest), dir);
            }
        }
        for entry in &table.absolute {
            let dir = entry.ends_with('/');
            let path = entry.trim_end_matches('/');
            needles.push(path.to_lowercase());
            add(path.to_string(), PathBuf::from(path), dir);
            // A Windows shell install reads its own `etc` as `/etc`.
            for root in &env.etc_roots {
                add(
                    path.to_string(),
                    root.join(path.trim_start_matches('/')),
                    dir,
                );
            }
        }
        entries.extend(anywhere_zsh.into_iter().map(Entry::Name));
        for name in &table.anywhere {
            needles.push(name.to_lowercase());
            entries.push(Entry::Name(name.to_lowercase()));
        }
        needles.extend(names.iter().map(|s| (*s).to_string()));
        Self {
            entries,
            homes: env
                .home
                .iter()
                .chain(&env.other_homes)
                .map(|h| key(&lexical(h)))
                .collect(),
            needles,
            held: Vec::new(),
            folders_place: false,
        }
    }

    /// The class entry `path` is or lies in, read lexically and through
    /// symbolic links. A path with a component that cannot be inspected is
    /// judged by its lexical reading and by the link text it holds; one past
    /// [`LINK_LIMIT`] may lead anywhere, so it counts as an entry.
    #[must_use]
    pub(crate) fn target(&self, path: &Path) -> Option<String> {
        let mut readings = vec![key(&lexical(path))];
        let real = match resolve(path) {
            Err(Unfollowed::PastLinkLimit) => return Some(past_link_limit(path)),
            real => real.ok(),
        };
        if let Some(real) = &real {
            readings.push(key(real));
        }
        readings
            .iter()
            .find_map(|reading| self.entry_of(reading))
            .or_else(|| {
                if !cfg!(windows) {
                    return None;
                }
                self.shell_etc_entry(&lexical(path))
                    .or_else(|| real.as_deref().and_then(|r| self.shell_etc_entry(r)))
            })
    }

    /// The system class entry `path` names inside a Windows shell install's
    /// `etc` folder ([`shell_etc`]), read as the same path below `/etc`:
    /// `C:\Program Files\Git\etc\profile` is `/etc/profile`. It covers an
    /// install [`shell_roots`] did not resolve.
    fn shell_etc_entry(&self, path: &Path) -> Option<String> {
        path.ancestors()
            .skip(1)
            .find(|dir| shell_etc(dir))
            .and_then(|etc| {
                let rest = path.strip_prefix(etc).ok()?;
                let reading = format!("/etc/{}", key(rest));
                self.entry_of(reading.trim_end_matches('/'))
                    .filter(|label| label.starts_with("/etc"))
            })
    }

    fn entry_of(&self, reading: &str) -> Option<String> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::At {
                label,
                readings,
                dir,
            } => readings
                .iter()
                .any(|p| {
                    reading == p
                        || (*dir
                            && reading
                                .strip_prefix(p.as_str())
                                .is_some_and(|rest| rest.starts_with('/')))
                })
                .then(|| label.clone()),
            Entry::Name(name) => {
                (reading.rsplit('/').next() == Some(name.as_str())).then(|| name.clone())
            }
        })
    }

    /// The label of the first location that lies below `folder`, read as
    /// written and as the kernel reaches it.
    fn holds(&self, folder: &Path) -> Option<String> {
        let mut readings = vec![key(&lexical(folder))];
        if let Ok(real) = resolve(folder) {
            readings.push(key(&real));
        }
        self.entries.iter().find_map(|entry| match entry {
            Entry::At {
                label,
                readings: at,
                ..
            } => readings
                .iter()
                .any(|reading| {
                    let below = format!("{}/", reading.trim_end_matches('/'));
                    at.iter().any(|p| p.starts_with(&below))
                })
                .then(|| label.clone()),
            Entry::Name(_) => None,
        })
    }

    /// Whether `path` is a directory a placing program could fill with a
    /// startup file it does not name: the home, `/etc`, the root, or any
    /// directory above a class entry.
    #[must_use]
    pub(crate) fn placement(&self, path: &Path) -> Option<String> {
        let mut readings = vec![key(&lexical(path))];
        match resolve(path) {
            Ok(real) => readings.push(key(&real)),
            Err(Unfollowed::PastLinkLimit) => return Some(past_link_limit(path)),
            Err(Unfollowed::Uninspected) => {}
        }
        if cfg!(windows) && shell_etc(&lexical(path)) {
            return Some(shown(path));
        }
        readings.iter().find_map(|reading| {
            let reading = reading.trim_end_matches('/');
            if reading.is_empty() || self.homes.iter().any(|h| h == reading) || reading == "/etc" {
                return Some(shown(path));
            }
            if self.folders_place && self.entry_of(reading).is_some() {
                return Some(shown(path));
            }
            let below = format!("{reading}/");
            self.entries
                .iter()
                .any(|entry| match entry {
                    Entry::At { readings, .. } => readings.iter().any(|p| p.starts_with(&below)),
                    Entry::Name(_) => false,
                })
                .then(|| shown(path))
        })
    }

    /// Whether a program run on every file below `root` could reach a class
    /// file that [`Class::target`] and [`Class::placement`] do not name: a
    /// file name protected in every directory, a symbolic link leaving
    /// `root`, or a tree the guard cannot read whole (more than
    /// [`ROOT_READ_LIMIT`] directories, or an unreadable one). A root that
    /// does not exist reaches nothing.
    fn reaches_below(&self, root: &Path) -> bool {
        let protected: Vec<&str> = self
            .entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Name(name) => Some(name.as_str()),
                Entry::At { .. } => None,
            })
            .collect();
        let named = |name: &std::ffi::OsStr| {
            name.to_str()
                .is_none_or(|name| protected.contains(&name.to_lowercase().as_str()))
        };
        // Only a root proven absent reaches nothing; any other error to
        // read it counts as reaching a class file.
        let metadata = match crate::absence::metadata_optional(root) {
            Ok(None) => return false,
            Ok(Some(metadata)) => metadata,
            Err(_) => return true,
        };
        let Ok(base) = crate::portable_path::canonicalize(root) else {
            return true;
        };
        if !metadata.is_dir() {
            return base.file_name().is_some_and(named);
        }
        let mut pending = vec![base.clone()];
        let mut read = 0;
        while let Some(dir) = pending.pop() {
            read += 1;
            let Ok(entries) = std::fs::read_dir(&dir) else {
                return true;
            };
            if read > ROOT_READ_LIMIT {
                return true;
            }
            for entry in entries {
                let Ok(entry) = entry else {
                    return true;
                };
                if named(&entry.file_name()) {
                    return true;
                }
                let Ok(kind) = entry.file_type() else {
                    return true;
                };
                if kind.is_symlink() {
                    let inside = crate::portable_path::canonicalize(&entry.path())
                        .is_ok_and(|real| real.starts_with(&base));
                    if !inside {
                        return true;
                    }
                } else if kind.is_dir() {
                    pending.push(entry.path());
                }
            }
        }
        false
    }

    /// Whether `name` is the last component of a class entry: a class file
    /// name anywhere, or a class directory such as `fish`.
    pub(crate) fn knows_name(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.entries.iter().any(|entry| match entry {
            Entry::At { readings, .. } => readings
                .iter()
                .any(|p| p.trim_end_matches('/').rsplit('/').next() == Some(name.as_str())),
            Entry::Name(n) => n.to_lowercase() == name,
        })
    }

    /// Whether the last component of `pattern` (ignoring trailing slashes) can
    /// match any name of this class, or holds syntax whose reach the guard
    /// cannot prove disjoint from class names (`*`, `**`, `.*`, braces,
    /// expansions or extended globs).
    pub(crate) fn pattern_may_match_name(&self, pattern: &Path) -> bool {
        let Some(last) = pattern
            .components()
            .next_back()
            .and_then(|c| c.as_os_str().to_str())
        else {
            return true;
        };
        if last.is_empty()
            || last.chars().all(|c| c == '*')
            || last.contains([
                '{', '}', '$', '`', '\u{1}', '\u{2}', '(', ')', '#', '~', '^', '<', '>', '\\', '!',
            ])
        {
            return true;
        }
        let lower = last.to_lowercase();
        if self.named_in(&lower).is_some() || self.knows_name(&lower) {
            return true;
        }
        let Ok(compiled) = glob::Pattern::new(&lower) else {
            return true;
        };
        let options = glob::MatchOptions {
            case_sensitive: false,
            require_literal_separator: true,
            require_literal_leading_dot: false,
        };
        let matches =
            |name: &str| !name.is_empty() && compiled.matches_with(&name.to_lowercase(), options);
        let entry_matches = self.entries.iter().any(|entry| match entry {
            Entry::At { readings, .. } => readings.iter().any(|p| {
                p.trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .is_some_and(matches)
            }),
            Entry::Name(n) => matches(n),
        });
        entry_matches
            || self.needles.iter().any(|needle| {
                let leaf = needle
                    .trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or("");
                matches(leaf)
            })
    }

    /// The startup file `text` names, as a path or a file name, in any
    /// letter case and with either slash. A name inside a longer name
    /// (`user.profile`, `my.zshrc.txt` before the dot) does not count.
    #[must_use]
    pub(crate) fn named_in(&self, text: &str) -> Option<String> {
        let text = text.replace('\\', "/").to_lowercase();
        self.needles
            .iter()
            .find(|needle| {
                if PATH_END_NEEDLES.contains(&needle.as_str()) {
                    mentions_path_end(&text, needle)
                } else {
                    mentions(&text, needle)
                }
            })
            .cloned()
    }
}

/// How many directories [`Class::reaches_below`] reads below one root
/// before it stops and counts the root as reaching a class file.
const ROOT_READ_LIMIT: usize = 4096;

/// Needles that name the file only where the path ends there: `git/config`
/// is git's configuration below a configuration directory, while
/// `src/git/config.rs` or a `git/config/` directory is another path (review
/// round 17).
pub(crate) const PATH_END_NEEDLES: &[&str] = &["git/config"];

/// Whether `text` holds a tilde word that names a home: `~`, `~/x` or `~user`.
/// A directory-stack word (`~1`, `~+1`, `~-`) does not.
fn tilde_names_a_home(text: &str) -> bool {
    text.match_indices('~').any(|(at, _)| {
        // Words split at the shell's blanks only (issue 79).
        let word_start = text[..at].chars().next_back().is_none_or(|c| {
            crate::hooks::git_guard::shell_blank(c)
                || matches!(
                    c,
                    '\'' | '"' | '=' | ':' | ';' | '(' | '|' | '&' | '<' | '>'
                )
        });
        let prefix: String = text[at + 1..]
            .chars()
            .take_while(|c| {
                !(crate::hooks::git_guard::shell_blank(*c)
                    || matches!(c, '/' | '\'' | '"' | ';' | ')' | '|' | '&' | '<' | '>'))
            })
            .collect();
        word_start && !stack_token(&prefix)
    })
}

/// A directory-stack tilde prefix: `+`, `-`, `N`, `+N` or `-N`.
fn stack_token(prefix: &str) -> bool {
    let digits = prefix.strip_prefix(['+', '-']).unwrap_or(prefix);
    matches!(prefix, "+" | "-")
        || (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

/// Whether `needle` occurs in `text` as a path or a name: not preceded by
/// a name character, and not followed by one.
pub(crate) fn mentions(text: &str, needle: &str) -> bool {
    let name_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    text.match_indices(needle).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + needle.len()..].chars().next();
        before.is_none_or(|c| !(name_char(c) || c == '.')) && after.is_none_or(|c| !name_char(c))
    })
}

/// [`mentions`], where a following `.` or `/` also makes a different path.
pub(crate) fn mentions_path_end(text: &str, needle: &str) -> bool {
    let name_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    text.match_indices(needle).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + needle.len()..].chars().next();
        before.is_none_or(|c| !(name_char(c) || c == '.'))
            && after.is_none_or(|c| !(name_char(c) || matches!(c, '.' | '/')))
    })
}

/// A path as the class compares it: slashes, lower case, and on Windows
/// without the verbatim prefix or a drive.
pub(crate) fn key(path: &Path) -> String {
    let path = crate::portable_path::without_verbatim(path.to_path_buf());
    let text = crate::portable_path::slashed(&path).to_lowercase();
    if cfg!(windows) {
        drive_free(&text).to_string()
    } else {
        text
    }
}

/// `text`, a slashed lower-case Windows path, without its drive: `c:/x`,
/// the Git Bash spelling `/c/x` and that spelling joined to a working
/// directory's drive (`c:/c/x`) all read as `/x`. The class's system
/// entries are spelled from the root (`/etc/zshenv`, which Git Bash reads
/// below its own install), and a drive joined from the working directory
/// must not hide them. A path on another drive, or below a one-letter
/// folder at a drive's root, can then match a class entry too, which only
/// refuses more.
fn drive_free(text: &str) -> &str {
    let text = match text.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => &text[2..],
        _ => text,
    };
    match text.as_bytes() {
        [b'/', letter] if letter.is_ascii_alphabetic() => "/",
        [b'/', letter, b'/', ..] if letter.is_ascii_alphabetic() => &text[2..],
        _ => text,
    }
}

fn shown(path: &Path) -> String {
    crate::portable_path::slashed(path)
}

/// `path` with `.` and `..` folded and repeated separators removed,
/// without reading the file system.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Why [`resolve`] gave no reading.
enum Unfollowed {
    /// More than [`LINK_LIMIT`] links: the path may lead anywhere.
    PastLinkLimit,
    /// A component could not be inspected, so a write cannot pass it either.
    Uninspected,
}

/// How a refusal names a path the guard stopped following.
fn past_link_limit(path: &Path) -> String {
    format!(
        "{} (it may be one: it sits behind more symbolic links than the guard follows)",
        shown(path)
    )
}

/// `path` with each symbolic link followed, one component at a time, a
/// broken link included (its target is where a write lands). Missing
/// components are kept.
fn resolve(path: &Path) -> Result<PathBuf, Unfollowed> {
    let mut pending: Vec<std::ffi::OsString> = path
        .components()
        .rev()
        .map(|c| c.as_os_str().to_os_string())
        .collect();
    let mut out = PathBuf::new();
    let mut links = 0;
    while let Some(part) = pending.pop() {
        let component = Path::new(&part);
        match component.components().next() {
            Some(Component::CurDir) | None => continue,
            Some(Component::ParentDir) => {
                out.pop();
                continue;
            }
            Some(Component::RootDir | Component::Prefix(_)) => {
                out.push(component);
                continue;
            }
            Some(Component::Normal(_)) => {}
        }
        let next = out.join(component);
        match std::fs::symlink_metadata(&next) {
            Ok(meta) if meta.file_type().is_symlink() => {
                links += 1;
                if links > LINK_LIMIT {
                    return Err(Unfollowed::PastLinkLimit);
                }
                let target = std::fs::read_link(&next).map_err(|_| Unfollowed::Uninspected)?;
                if target.is_absolute() {
                    out = PathBuf::new();
                }
                pending.extend(
                    target
                        .components()
                        .rev()
                        .map(|c| c.as_os_str().to_os_string()),
                );
            }
            Ok(_) => out = next,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => out = next,
            Err(_) => return Err(Unfollowed::Uninspected),
        }
    }
    Ok(out)
}

/// A glob a word spells: a literal directory the shell does not expand,
/// and the pattern below it.
struct Pattern {
    base: PathBuf,
    rest: String,
}

impl Pattern {
    fn shown(&self) -> String {
        format!("{}/{}", shown(&self.base).trim_end_matches('/'), self.rest)
    }
}

/// `word` with each of `vars` replaced by its value, repeated until
/// nothing changes (at most six passes).
pub(crate) fn substitute_with(word: &str, vars: &[(String, String)]) -> String {
    let mut text = word.to_string();
    for _ in 0..6 {
        let before = text.clone();
        for (name, value) in vars {
            for form in [format!("${{{name}}}"), format!("${name}")] {
                let mut from = 0;
                while let Some(found) = text[from..].find(&form) {
                    let at = from + found;
                    let end = at + form.len();
                    let continues = form.starts_with("${")
                        || !text[end..]
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                    if !continues {
                        from = end;
                        continue;
                    }
                    text.replace_range(at..end, value);
                    from = at + value.len();
                }
            }
        }
        if text == before {
            break;
        }
    }
    text
}

/// What a word names as a write target.
enum Judged {
    /// A class entry.
    Class(String),
    /// A directory a placing program could fill with a startup file.
    Placement(String),
    /// A part the guard cannot read: a variable it does not know, a
    /// substitution, `~user`, a brace or glob expansion too large to read.
    Unresolved(String),
    /// None of these.
    Ordinary,
}

/// Which class a pass of the shell check judges: the startup files, or the
/// default user and system git configuration files. The checks are the
/// same; the noun, the rule and the sanctioned path follow the class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Startup,
    GitConfig,
    /// The shell state a harness saves for its later commands, judged in a
    /// run of its own after every other check (TSK-1461).
    SavedState,
}

impl Kind {
    /// The class's file, as a refusal names it.
    fn noun(self) -> &'static str {
        match self {
            Self::Startup => "shell startup file",
            Self::GitConfig => "user or system git config file",
            Self::SavedState => "saved shell state file",
        }
    }

    /// The same, for more than one file.
    fn nouns(self) -> &'static str {
        match self {
            Self::Startup => "shell startup files",
            Self::GitConfig => "user or system git config files",
            Self::SavedState => "saved shell state files",
        }
    }

    /// The folders a call that places files it does not name is refused
    /// near, as a refusal names them.
    fn places(self) -> &'static str {
        match self {
            Self::Startup | Self::GitConfig => "the home, `/etc` or a startup directory",
            Self::SavedState => "the home, `/etc` or a folder that holds saved shell state",
        }
    }

    /// What a line names when a placing call runs where the guard cannot
    /// tell the directory.
    fn line_places(self) -> &'static str {
        match self {
            Self::Startup | Self::GitConfig => "the home or `/etc`",
            Self::SavedState => self.places(),
        }
    }

    /// The sanctioned path printed with a refusal of this class.
    fn sanctioned(self) -> &'static str {
        match self {
            Self::Startup | Self::GitConfig => SANCTIONED,
            Self::SavedState => saved_state::STATE_SANCTIONED,
        }
    }
}

/// The facts of one command line that every word is judged against.
#[derive(Clone)]
struct Line<'a> {
    class: &'a Class,
    /// The class [`Line::class`] holds.
    kind: Kind,
    /// The level of `git.hook_integrity`, the rule a git configuration
    /// finding carries.
    integrity: PolicyLevel,
    env: &'a StartupEnv,
    text: &'a str,
    /// Literal values the line assigns (`p=~/.zshrc`), so `"$p"` reads
    /// as its value.
    assigned: BTreeMap<String, String>,
    /// Every directory a command on the line can run in.
    dirs: Vec<PathBuf>,
    /// Why that list may miss one.
    unknown: Option<String>,
    /// The line names a class file and produces text: a command on it may
    /// run what the call wrote ([`staged_run`]).
    staged: bool,
    /// Every `NAME=value` the line sets, which a writer may read as options
    /// ([`super::unresolved::line_assignments`]).
    environment: Vec<(String, String)>,
    /// Whether [`Line::text`] names `RIPGREP_CONFIG_PATH`, read once for
    /// all its segments ([`Line::names_ripgrep_config`]).
    ripgrep_config: std::cell::OnceCell<bool>,
}

impl Line<'_> {
    /// Whether the line names `RIPGREP_CONFIG_PATH`. Reading it expands the
    /// whole line, so it is read on first use and kept: asking once per
    /// segment made a long chain quadratic.
    fn names_ripgrep_config(&self) -> bool {
        *self
            .ripgrep_config
            .get_or_init(|| super::search_pattern::names_ripgrep_config(self.text))
    }

    /// A finding about this line's class: `security.shell_startup`, which
    /// always blocks, for a startup file; `git.hook_integrity` at its policy
    /// level for a user or system git configuration file, the rule a direct
    /// `git config --global` write of a code-running key refuses under.
    fn finding(&self, message: String) -> Violation {
        match self.kind {
            Kind::Startup | Kind::SavedState => {
                Violation::always_blocking(RULE, message, self.kind.sanctioned())
            }
            Kind::GitConfig => Violation::new(
                "git.hook_integrity",
                self.integrity,
                message,
                crate::remedy::HOOK_INTEGRITY.remedy(),
            ),
        }
    }

    /// The class file, as a refusal names it.
    fn noun(&self) -> &'static str {
        self.kind.noun()
    }

    /// For saved state, the clause that names the location a folder holds
    /// below it (` which holds the saved shell state location `L`,`), so a
    /// refusal of a program that places files there says what makes the
    /// folder one. Empty for the other classes, whose refusals keep their
    /// words, and for a folder that is a location itself.
    fn holds(&self, folder: &Path) -> String {
        if self.kind != Kind::SavedState {
            return String::new();
        }
        self.class.holds(folder).map_or_else(String::new, |label| {
            format!(" which holds the saved shell state location `{label}`,")
        })
    }

    /// The protected file `text` names, read as written and with the line's
    /// literal assignments filled in: a body that spells `$p` after
    /// `p=src/.envrc` names the file the shell hands it (review of
    /// e4536456b).
    fn names(&self, text: &str) -> Option<String> {
        self.class
            .named_in(text)
            .or_else(|| self.class.named_in(&self.substitute(text)))
    }

    /// Whether the shell fills in part of `segment` at run time from a
    /// value the guard cannot read: an expansion outside single quotes
    /// (`$NAME`, `${NAME}`, `$(...)`, a backquote) that is not a literal
    /// the line assigns or a location of the class. Single-quoted text is
    /// data to the shell, so an `awk` or `perl` variable there does not
    /// count.
    fn expands_unread(&self, segment: &str) -> bool {
        let known = self.vars();
        let chars: Vec<char> = segment.chars().collect();
        let (mut single, mut double, mut at) = (false, false, 0);
        while at < chars.len() {
            let c = chars[at];
            at += 1;
            match c {
                '\\' if !single => at += 1,
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                // A substitution the segmenter lifted out stands as a marker.
                '`' | '\u{1}' | '\u{2}' if !single => return true,
                '$' if !single => {
                    let rest = &chars[at..];
                    match rest.first() {
                        Some('(') => return true,
                        Some('{') => {
                            let name: String = rest[1..]
                                .iter()
                                .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
                                .collect();
                            if !name.is_empty() && !known.iter().any(|(n, _)| *n == name) {
                                return true;
                            }
                        }
                        Some(first) if first.is_ascii_alphabetic() || *first == '_' => {
                            let name: String = rest
                                .iter()
                                .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
                                .collect();
                            if !known.iter().any(|(n, _)| *n == name) {
                                return true;
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// The path `word` names from `dir`, or `None` when part of it is
    /// filled in at run time. For saved state, a zsh modifier or subscript
    /// on a variable the guard fills, or one the word reads inside another
    /// changed expansion, is filled in at run time too, and so is a changed
    /// expansion the guard cannot read to the end.
    fn expand(&self, word: &str, dir: &Path) -> Option<PathBuf> {
        if self.kind == Kind::SavedState {
            let changed = saved_state::modified_variables(word, &self.vars());
            if changed.unread || !changed.vars.is_empty() {
                return None;
            }
        }
        let text = self.substitute(word);
        if unresolved_word(&text) {
            return None;
        }
        let home = || self.env.home.clone();
        let path = if text == "~" {
            home()?
        } else if let Some(rest) = text.strip_prefix("~/") {
            home()?.join(rest)
        } else if text == "~+" {
            dir.to_path_buf()
        } else if let Some(rest) = text.strip_prefix("~+/") {
            dir.join(rest)
        } else if text.starts_with('~') {
            return None;
        } else {
            dir.join(&text)
        };
        Some(path)
    }

    /// The glob `word` spells from `dir`: `None` unless a part the line
    /// spells holds pattern syntax. The run directory, the home a `~` names
    /// and the values of `$HOME`, `$ZDOTDIR` and `$XDG_CONFIG_HOME` are
    /// read as the paths they are, whatever characters they hold, so a
    /// project in `proj (1)` or a Windows `\\?\` path is never a pattern
    /// (the Windows run of PR 113).
    fn pattern(&self, word: &str, dir: &Path) -> Option<Pattern> {
        let assigned: Vec<(String, String)> = self
            .vars()
            .into_iter()
            .filter(|(name, _)| self.assigned.contains_key(name))
            .collect();
        let mut spelled = substitute_with(word, &assigned);
        if cfg!(windows) {
            // A backslash the shell kept (in double quotes) separates there.
            spelled = spelled.replace('\\', "/");
        }
        let (anchor, rest) = match spelled.as_str() {
            "~" | "~+" => (spelled.as_str(), ""),
            text => text
                .strip_prefix("~/")
                .map(|rest| ("~", rest))
                .or_else(|| text.strip_prefix("~+/").map(|rest| ("~+", rest)))
                .unwrap_or(("", text)),
        };
        let parts: Vec<&str> = rest.split('/').collect();
        let at = parts.iter().position(|part| has_glob(part))?;
        let base = if anchor.is_empty() && at == 0 {
            dir.to_path_buf()
        } else {
            let literal = parts[..at].join("/");
            let base_word = match (anchor, literal.as_str()) {
                ("", "") => "/".to_string(),
                ("", literal) => literal.to_string(),
                (anchor, "") => anchor.to_string(),
                (anchor, literal) => format!("{anchor}/{literal}"),
            };
            self.expand(&base_word, dir)?
        };
        Some(Pattern {
            base,
            rest: self.substitute(&parts[at..].join("/")),
        })
    }

    /// `word` with each variable the guard can read replaced by its value.
    /// An assigned value can itself use `$HOME` or another assigned name
    /// (`A=$HOME; F=$A/.zshrc`), so the pass repeats until nothing changes.
    fn substitute(&self, word: &str) -> String {
        substitute_with(word, &self.vars())
    }

    /// The variables the guard can read: the line's literal assignments,
    /// then the locations of the class.
    fn vars(&self) -> Vec<(String, String)> {
        let mut vars: Vec<(String, String)> = self
            .assigned
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let shown_env = |p: &Option<PathBuf>| p.as_deref().map(shown);
        for (name, value) in [
            ("HOME", shown_env(&self.env.home)),
            ("ZDOTDIR", shown_env(&self.env.zdotdir)),
            ("XDG_CONFIG_HOME", shown_env(&self.env.xdg_config)),
        ] {
            if let Some(value) = value {
                if !self.assigned.contains_key(name) {
                    vars.push((name.to_string(), value));
                }
            }
        }
        for (name, value) in &self.class.held {
            if !vars.iter().any(|(known, _)| known == name) {
                vars.push((name.clone(), value.clone()));
            }
        }
        // Longer names first, so `$HOMEDIR` is never read as `$HOME`.
        vars.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        vars
    }

    /// Judge `word` as a write target. A word that uses a variable the
    /// line assigns is judged with that value, and also as unresolved: the
    /// assignment can come after the use, so the inherited value may be
    /// the one the shell expands (review round two).
    fn judge(&self, word: &str, dirs: &[PathBuf]) -> Judged {
        let judged = match self.alternative_readings(word) {
            Some(readings) => self.judge_readings(word, &readings, dirs),
            None => self.judge_literal(word, dirs),
        };
        if matches!(judged, Judged::Ordinary) && self.uses_assigned(word) {
            return Judged::Unresolved(word.to_string());
        }
        judged
    }

    /// For saved state, the readings of `word` with each default,
    /// assignment or alternate-value form replaced by each value it can
    /// give ([`saved_state::alternatives`]). `None` when the word holds no
    /// such form, and when the word fails closed as a whole (an expansion
    /// the guard cannot read, or more readings than it makes), which the
    /// word's own reading then refuses.
    fn alternative_readings(&self, word: &str) -> Option<Vec<String>> {
        if self.kind != Kind::SavedState {
            return None;
        }
        let vars = self.vars();
        if saved_state::modified_variables(word, &vars).unread {
            return None;
        }
        match saved_state::alternatives(word, &vars) {
            saved_state::Alternatives::Readings(readings) => Some(readings),
            saved_state::Alternatives::None | saved_state::Alternatives::Unread => None,
        }
    }

    /// Judge `word` by its alternative `readings`, each as its own path: a
    /// class entry when any reading is one, unresolved when any reading is
    /// (its own reading then says whether it is near the class), and
    /// otherwise the first placement.
    fn judge_readings(&self, word: &str, readings: &[String], dirs: &[PathBuf]) -> Judged {
        let mut placement = None;
        let mut unresolved = false;
        for reading in readings {
            match self.judge(reading, dirs) {
                Judged::Class(label) => return Judged::Class(label),
                Judged::Placement(p) => {
                    placement.get_or_insert(p);
                }
                Judged::Unresolved(_) => unresolved = true,
                Judged::Ordinary => {}
            }
        }
        if unresolved {
            return Judged::Unresolved(word.to_string());
        }
        placement.map_or(Judged::Ordinary, Judged::Placement)
    }

    /// Whether `word` expands a variable the line assigns.
    fn uses_assigned(&self, word: &str) -> bool {
        self.assigned.keys().any(|name| {
            [
                format!("${{{name}}}"),
                format!("${{{name}:"),
                format!("${{{name}-"),
            ]
            .iter()
            .any(|form| word.contains(form.as_str()))
                || word.match_indices(&format!("${name}")).any(|(at, m)| {
                    !word[at + m.len()..]
                        .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                })
        })
    }

    /// Judge `word` as a write target from every directory the command can
    /// run in, each brace reading of it, and each path a glob in it reaches.
    fn judge_literal(&self, word: &str, dirs: &[PathBuf]) -> Judged {
        if word.is_empty() {
            return Judged::Ordinary;
        }
        let Some(readings) = word_readings(word) else {
            return Judged::Unresolved(word.to_string());
        };
        let mut placement = None;
        for reading in &readings {
            for dir in dirs {
                let Some(path) = self.expand(reading, dir) else {
                    return Judged::Unresolved(reading.clone());
                };
                if let Some(pattern) = self.pattern(reading, dir) {
                    match self.glob(&pattern) {
                        Judged::Ordinary => {}
                        Judged::Placement(p) => placement = Some(p),
                        other => return other,
                    }
                    continue;
                }
                if let Some(label) = self.class.target(&path) {
                    return Judged::Class(label);
                }
                if placement.is_none() {
                    placement = self.class.placement(&path);
                }
            }
        }
        placement.map_or(Judged::Ordinary, Judged::Placement)
    }

    /// A glob pattern: matched against each class path as text, then
    /// expanded over the file system with every match resolved through
    /// symbolic links (a link to a startup file counts). A leading `.` must
    /// be spelled, as in Bash and zsh by default, unless the line turns on
    /// an option that lets a pattern match it (`dotglob`, `GLOBIGNORE`,
    /// `globdots`).
    fn glob(&self, pattern: &Pattern) -> Judged {
        let folded = self.text.to_lowercase().replace('_', "");
        let dots = ["dotglob", "globignore", "globdots"]
            .iter()
            .any(|option| folded.contains(option));
        let options = glob::MatchOptions {
            case_sensitive: false,
            require_literal_separator: true,
            require_literal_leading_dot: !dots,
        };
        // The literal directory is escaped and keyed as the class paths
        // are, so only the spelled part matches as a pattern.
        let text = format!(
            "{}/{}",
            glob::Pattern::escape(key(&lexical(&pattern.base)).trim_end_matches('/')),
            pattern.rest.to_lowercase()
        );
        let Ok(compiled) = glob::Pattern::new(&text) else {
            return Judged::Unresolved(pattern.shown());
        };
        // A glob in a class directory writes there whatever it matches, and
        // the shell keeps a word that matches nothing as its own name
        // (`conf.d/*.fish`, which fish then reads).
        if let Some(label) = self.class.target(&pattern.base) {
            return Judged::Class(label);
        }
        for entry in &self.class.entries {
            if let Entry::At {
                label, readings, ..
            } = entry
            {
                if readings.iter().any(|p| compiled.matches_with(p, options)) {
                    return Judged::Class(label.clone());
                }
            }
        }
        let Some(paths) =
            startup_glob_paths(&pattern.base, Path::new(&pattern.rest), dots, self.class)
        else {
            return Judged::Unresolved(pattern.shown());
        };
        let mut placement = None;
        for path in paths {
            if let Some(label) = self.class.target(&path) {
                return Judged::Class(label);
            }
            if placement.is_none() {
                placement = self.class.placement(&path);
            }
        }
        placement.map_or(Judged::Ordinary, Judged::Placement)
    }

    /// Whether every alternative of a glob's last segment is a literal that
    /// is neither a class file name nor the name of a class directory, so
    /// the glob can only reach a startup file through its directory part
    /// (`**/node_modules`). `**/.*`, a trailing `**` and `**/fish` are not.
    fn glob_ends_plain(&self, pattern: &str) -> bool {
        let last = pattern
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        let alternatives: Vec<&str> = match last.strip_prefix('{').and_then(|r| r.strip_suffix('}'))
        {
            Some(inner) => inner.split(',').collect(),
            None => vec![last],
        };
        alternatives.iter().all(|alt| {
            !alt.is_empty()
                && !alt.contains(['*', '?', '[', '{', '}', '$', '`', '\u{1}', '\u{2}'])
                && self.class.named_in(alt).is_none()
                && !self.class.knows_name(alt)
        })
    }

    /// Why an unresolved word may name saved state, by what its changed
    /// expansions give. A word with a default, assignment or
    /// alternate-value form is judged by each value the form can give, as
    /// its own path: it is near when any value is or holds a location, or
    /// is itself near by the rules below. Otherwise a word that changes
    /// any variable whose value is or holds a location with a zsh flag,
    /// modifier or subscript, or reads one inside another changed
    /// expansion at any depth, is near, whatever other variables it
    /// changes before it. A changed expansion the guard cannot read to the
    /// end, and a word with more alternatives than the guard reads, fail
    /// closed.
    fn saved_state_near(&self, word: &str, dirs: &[PathBuf]) -> Option<String> {
        const UNREAD: &str = "a changed expansion in it is one the guard cannot read, so its value may be or hold saved shell state";
        let vars = self.vars();
        let changed = saved_state::modified_variables(word, &vars);
        if !changed.unread {
            match saved_state::alternatives(word, &vars) {
                saved_state::Alternatives::Unread => return Some(UNREAD.to_string()),
                saved_state::Alternatives::Readings(readings) => {
                    let noun = self.noun();
                    let judged: Vec<Judged> = readings
                        .iter()
                        .map(|reading| self.judge(reading, dirs))
                        .collect();
                    // What the values themselves give comes first, then
                    // the rules for any unresolved word.
                    return judged
                        .iter()
                        .find_map(|judged| match judged {
                            Judged::Class(label) => {
                                Some(format!("one value it can take is the {noun} `{label}`"))
                            }
                            Judged::Placement(label) => Some(format!(
                                "one value it can take is `{label}`, which can hold a {noun}"
                            )),
                            Judged::Unresolved(w) => self.saved_state_near(w, dirs),
                            Judged::Ordinary => None,
                        })
                        .or_else(|| {
                            judged.iter().find_map(|judged| match judged {
                                Judged::Unresolved(w) => self.unresolved_near_class(w, dirs),
                                _ => None,
                            })
                        });
                }
                saved_state::Alternatives::None => {}
            }
        }
        for (name, value) in changed.vars {
            let near = dirs.iter().any(|dir| {
                let path = dir.join(&value);
                self.class
                    .target(&path)
                    .or_else(|| self.class.placement(&path))
                    .is_some()
            });
            if near {
                return Some(format!(
                    "it changes `${name}` with a zsh flag, modifier or subscript, and its value `{value}` is or holds saved shell state"
                ));
            }
        }
        changed.unread.then(|| UNREAD.to_string())
    }

    /// Whether an unresolved word may name a startup file: the line names
    /// one, or the literal directory before the part the shell fills in is
    /// the home, `/etc` or a startup directory. For saved state, see
    /// [`Line::saved_state_near`].
    fn unresolved_near_class(&self, word: &str, dirs: &[PathBuf]) -> Option<String> {
        if self.kind == Kind::SavedState {
            if let Some(why) = self.saved_state_near(word, dirs) {
                return Some(why);
            }
        }
        if let Some(name) = self.class.named_in(self.text) {
            return Some(format!("the line names the {} `{name}`", self.noun()));
        }
        if let Some(pattern) = dirs
            .iter()
            .filter_map(|dir| self.expand(word, dir).and_then(|_| self.pattern(word, dir)))
            .find(|pattern| {
                startup_glob_paths(&pattern.base, Path::new(&pattern.rest), false, self.class)
                    .is_none()
                    && !self.glob_ends_plain(&pattern.rest)
            })
        {
            // Say what keeps the pattern from standing for its folder, so
            // the route fits a command that touches no startup file.
            return Some(format!(
                "its glob is below `{}`, where the guard cannot list every entry (it lists at \
                 most {} entries for a glob), and the guard cannot show the pattern stays in \
                 that folder: it has `..`, or the folder holds a link that leaves it or a name \
                 the guard protects; start the pattern at a narrower folder that holds neither, \
                 or name the files",
                pattern.base.display(),
                crate::hooks::git_guard::GLOB_ENTRY_LIMIT
            ));
        }
        if self.uses_assigned(word) {
            // Judged with the inherited value as well as the assigned one.
            let bare = Line {
                assigned: BTreeMap::new(),
                ..self.clone()
            };
            if let Some(why) = bare.unresolved_near_class(word, dirs) {
                return Some(why);
            }
        }
        // Only `~user/rest` names a home the guard cannot read. The
        // directory stack (`~+`, `~-`, `~N`, `~+N`, `~-N`) is not a home, and
        // a tilde word without a slash is the home itself or a plain name.
        if let Some((user, _)) = word.strip_prefix('~').and_then(|r| r.split_once('/')) {
            if !user.is_empty() && !stack_token(user) {
                return Some(format!("`{word}` names a home the guard cannot read"));
            }
        }
        let known = self.substitute(word);
        let cut = known
            .find(['$', '`', '\u{1}', '\u{2}', '*', '?', '[', '{'])
            .unwrap_or(known.len());
        if cut == known.len() && self.uses_assigned(word) {
            // Nothing is left to fill in: the assigned reading was judged
            // as a plain path, and the inherited reading above. A literal
            // like `/scratch` in `R=/scratch; git -C "$R" ...` is not a
            // path under the root that may hold a class entry.
            return None;
        }
        let literal = &known[..cut];
        let dir_part = literal.rfind('/').map_or("", |at| &literal[..=at]);
        if dir_part.is_empty() {
            // A relative name filled in at run time (`"$DEST"`, `.$NAME`)
            // lands in the directory the command runs in.
            if literal.starts_with('/') {
                return None;
            }
            return dirs.iter().find_map(|dir| {
                self.class
                    .placement(dir)
                    .map(|p| format!("it lands in `{p}` when it is a relative name"))
            });
        }
        for dir in dirs {
            if let Some(path) = self.expand(dir_part.trim_end_matches('/'), dir) {
                let path = if dir_part == "/" {
                    PathBuf::from("/")
                } else {
                    path
                };
                if let Some(p) = self
                    .class
                    .target(&path)
                    .or_else(|| self.class.placement(&path))
                {
                    return Some(format!("its directory is `{p}`"));
                }
            }
        }
        None
    }
}

/// Programs that only read the files they are given and write nothing but
/// their standard output, judged by operation: `printf -v`, `file -C` and
/// the git subcommands with `--output` are writers. `less`, `more` and
/// `bat` are not here: a log file, a shell escape or a preprocessor from a
/// configuration file can write; `rg` and `sed` are judged by operation.
const READERS: &[&str] = &[
    ":",
    "cat",
    "head",
    "tail",
    "grep",
    "egrep",
    "fgrep",
    "wc",
    "ls",
    "stat",
    "file",
    "diff",
    "cmp",
    "test",
    "[",
    "echo",
    "printf",
    "realpath",
    "readlink",
    "basename",
    "dirname",
    "od",
    "hexdump",
    "strings",
    "jq",
    "md5",
    "md5sum",
    "shasum",
    "sha1sum",
    "sha256sum",
    "sha512sum",
    "cksum",
    "b2sum",
    "true",
    "false",
    "type",
    "which",
];

/// Git subcommands that only read.
const GIT_READS: &[&str] = &[
    "status",
    "log",
    "diff",
    "show",
    "blame",
    "ls-files",
    "ls-tree",
    "grep",
    "cat-file",
    "rev-parse",
    "describe",
    "shortlog",
    "rev-list",
    "for-each-ref",
    "name-rev",
];

/// Git subcommands that write no file in the directory git runs in other
/// than one they name, so that directory does not matter to the class. A
/// path they name is still judged word by word (`git config -f ~/.zshrc`,
/// `git worktree add ~/.zsh`).
const GIT_KEEPS_WORKTREE: &[&str] = &[
    "push",
    "fetch",
    "remote",
    "ls-remote",
    "tag",
    "branch",
    "commit",
    "add",
    "rm",
    "notes",
    "config",
    "init",
    "gc",
    "prune",
    "repack",
    "fsck",
    "reflog",
    "count-objects",
    "verify-commit",
    "verify-tag",
    "maintenance",
    "clean",
    "worktree",
    "update-ref",
    "symbolic-ref",
    "update-index",
    "write-tree",
    "commit-tree",
    "mktag",
    "mktree",
    "hash-object",
    "pack-refs",
    "show-ref",
    "show-branch",
    "merge-base",
    "check-ignore",
    "check-attr",
    "check-ref-format",
    "cherry",
    "range-diff",
    "var",
];

/// Programs that can write files whose names are not on the command line
/// (archive members, a download's remote name, a checkout's tree), so a
/// destination or working directory in the home or a startup directory
/// refuses.
const PLACING: &[&str] = &[
    "tar", "bsdtar", "gtar", "unzip", "cpio", "pax", "7z", "7za", "7zz", "ditto", "rsync", "git",
    "patch", "stow", "chezmoi", "yadm", "wget", "curl", "scp", "svn", "hg",
];

/// Programs that copy or link named sources to a destination.
const COPIERS: &[&str] = &["cp", "ln", "install", "mv", "rsync", "scp", "ditto"];

/// The startup variables, and the shells each one changes.
const STARTUP_VARS: &[&str] = &[
    "ZDOTDIR",
    "HOME",
    "BASH_ENV",
    "ENV",
    "PROMPT_COMMAND",
    "XDG_CONFIG_HOME",
];

fn finding(message: String) -> Violation {
    Violation::always_blocking(RULE, message, SANCTIONED)
}

/// Judge a shell command line for writes to the startup class and to the
/// default user and system git configuration files, the second refusing
/// under `git.hook_integrity` at block level.
#[must_use]
pub fn evaluate(command: &str, cwd: &Path, env: &StartupEnv) -> Vec<Violation> {
    evaluate_with(command, cwd, env, PolicyLevel::Block)
}

/// [`evaluate`] with the level of `git.hook_integrity` the project set,
/// which a finding about a git configuration file carries. The startup
/// class is judged first; its rule always blocks.
#[must_use]
pub fn evaluate_with(
    command: &str,
    cwd: &Path,
    env: &StartupEnv,
    integrity: PolicyLevel,
) -> Vec<Violation> {
    let expanded = expand_commands_read(command);
    let startup = Class::new(env);
    let found = judge_class(
        command,
        cwd,
        env,
        &expanded,
        &startup,
        Kind::Startup,
        integrity,
    );
    if !found.is_empty() || !integrity.is_active() {
        return found;
    }
    let git = Class::git_config(env);
    judge_class(
        command,
        cwd,
        env,
        &expanded,
        &git,
        Kind::GitConfig,
        integrity,
    )
}

/// One pass of the shell check over one class.
fn judge_class(
    command: &str,
    cwd: &Path,
    env: &StartupEnv,
    expanded: &crate::hooks::git_guard::Expanded,
    class: &Class,
    kind: Kind,
    integrity: PolicyLevel,
) -> Vec<Violation> {
    let segments = &expanded.segments;
    // `cd ~` lands in the home the class is built from.
    let run = run_dirs_from_home(segments, cwd, env.home.clone());
    let mut line = Line {
        class,
        kind,
        integrity,
        env,
        text: command,
        assigned: BTreeMap::new(),
        dirs: run.dirs.clone(),
        unknown: run.unknown.clone(),
        staged: false,
        environment: super::unresolved::line_assignments(segments),
        ripgrep_config: std::cell::OnceCell::new(),
    };
    line.assigned = literal_assignments(segments);
    line.staged = staged_name(segments, &line).is_some();
    if kind == Kind::Startup {
        if let Some(v) = direnv_trust(segments) {
            return vec![v];
        }
        if let Some(v) = startup_environment(segments) {
            return vec![v];
        }
    }
    for code in super::outward::interpreter_bodies(command) {
        if let Some(name) = line.names(&code) {
            return vec![line.finding(format!(
                "interpreter code names the {} `{name}`, which it can write",
                line.noun()
            ))];
        }
    }
    if let Some(v) = staged_run(segments, &line) {
        return vec![v];
    }
    for segment in segments {
        if let Some(v) = command_valued_variable(segment, &line) {
            return vec![v];
        }
        if let Some(v) = segment_violation(segment, &line) {
            return vec![v];
        }
    }
    closed_rule(segments, expanded, &line).into_iter().collect()
}

/// Variables whose value is a command that a reader or git runs: an editor,
/// a pager, an ssh or askpass program, an external diff, a preview filter, or
/// configuration passed in the environment.
const COMMAND_VARIABLES: &[&str] = &[
    "EDITOR",
    "VISUAL",
    "FCEDIT",
    "PAGER",
    "MANPAGER",
    "BROWSER",
    "LESSOPEN",
    "LESSCLOSE",
    "GIT_EDITOR",
    "GIT_SEQUENCE_EDITOR",
    "GIT_PAGER",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_EXTERNAL_DIFF",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_PROXY_COMMAND",
    "GIT_CONFIG_PARAMETERS",
];

/// A command-valued variable set on a segment (`GIT_EDITOR='cmd' git commit`,
/// `export PAGER=cmd`) whose command names a startup file. This reads every
/// segment, not only staged lines: the command runs without any produced text.
fn command_valued_variable(segment: &str, line: &Line<'_>) -> Option<Violation> {
    let noun = line.noun();
    let words = command_argv(segment);
    // `git --config-env=core.fsmonitor=VAR` takes the setting from `VAR`.
    let mut config_env = words.iter().enumerate().filter_map(|(at, word)| {
        word.strip_prefix("--config-env=")
            .or_else(|| (word == "--config-env").then(|| words.get(at + 1).map(String::as_str))?)
            .and_then(|setting| setting.split_once('=').map(|(_, var)| var))
    });
    if let Some((var, class)) = config_env.find_map(|var| {
        let value = line.assigned.get(var)?;
        Some((var, line.names(value)?))
    }) {
        return Some(line.finding(format!(
            "`--config-env` takes a git setting from `{var}`, a command that names the {noun} `{class}`"
        )));
    }
    words.iter().find_map(|word| {
        let (name, value) = word.split_once('=')?;
        // `GIT_CONFIG_KEY_n` and `GIT_CONFIG_VALUE_n` set a git key for the
        // command as `git -c` does, and are judged the same way.
        if let Some(n) = name.strip_prefix("GIT_CONFIG_VALUE_") {
            let key_name = format!("GIT_CONFIG_KEY_{n}=");
            let key = words
                .iter()
                .find_map(|w| w.strip_prefix(key_name.as_str()))
                .or_else(|| {
                    line.assigned
                        .get(key_name.trim_end_matches('='))
                        .map(String::as_str)
                })
                .unwrap_or_default();
            return config_setting_problem(&format!("`{name}`"), key, value, line).map(|why| {
                line.finding(format!(
                    "{why}, which a program the line runs would execute"
                ))
            });
        }
        if !COMMAND_VARIABLES.contains(&name) {
            return None;
        }
        let class = line.names(value)?;
        Some(line.finding(format!(
            "`{name}` is set to a command that names the {noun} `{class}`, which a program the line runs would execute"
        )))
    })
}

/// Whether an assigned value can be read without running anything: no
/// command substitution, and every expansion is `$HOME`, `$ZDOTDIR`,
/// `$XDG_CONFIG_HOME` or a name the line assigned earlier with a readable
/// value (`A=$HOME; F=$A/.zshrc`). Any other `$` leaves the value unread.
fn readable_assignment(value: &str, earlier: &BTreeMap<String, Option<String>>) -> bool {
    if value.contains(['`', '\u{1}', '\u{2}']) {
        return false;
    }
    let chars: Vec<char> = value.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] != '$' {
            at += 1;
            continue;
        }
        let (name, next): (String, usize) = if chars.get(at + 1) == Some(&'{') {
            let name: String = chars[at + 2..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
                .collect();
            let close = at + 2 + name.chars().count();
            if chars.get(close) != Some(&'}') {
                return false;
            }
            (name, close + 1)
        } else {
            let name: String = chars[at + 1..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
                .collect();
            let next = at + 1 + name.chars().count();
            (name, next)
        };
        let known = matches!(name.as_str(), "HOME" | "ZDOTDIR" | "XDG_CONFIG_HOME")
            || earlier.get(&name).is_some_and(Option::is_some);
        if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) || !known {
            return false;
        }
        at = next;
    }
    true
}

/// The literal values the line assigns, read only where the shell reads an
/// assignment: the words before a command, and the operands of `export`,
/// `declare`, `typeset`, `local` and `readonly`. A name assigned anywhere
/// with more than one value, or with a value the guard cannot read, is
/// left out, so a word that uses it stays unresolved and is judged as such.
fn literal_assignments(segments: &[String]) -> BTreeMap<String, String> {
    let is_name = |name: &str| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let mut values: BTreeMap<String, Option<String>> = BTreeMap::new();
    let note = |values: &mut BTreeMap<String, Option<String>>, name: &str, value: Option<&str>| {
        let value = value
            .filter(|v| readable_assignment(v, values))
            .map(str::to_string);
        values
            .entry(name.to_string())
            .and_modify(|seen| {
                if *seen != value {
                    *seen = None;
                }
            })
            .or_insert(value);
    };
    for segment in segments {
        let tokens = shell_tokens(segment);
        let mut words = tokens.iter().map(String::as_str);
        let mut declaring = false;
        for word in words.by_ref() {
            if let Some((name, value)) = word.split_once('=') {
                if is_name(name) {
                    note(&mut values, name, Some(value));
                    continue;
                }
            }
            if declaring && word.starts_with(['-', '+']) {
                continue;
            }
            if matches!(
                word,
                "export" | "declare" | "typeset" | "local" | "readonly"
            ) {
                declaring = true;
                continue;
            }
            if declaring && is_name(word) {
                continue;
            }
            // The command word: the rest are its arguments.
            break;
        }
        // An argument that looks like an assignment (`echo p=x`) assigns
        // nothing, but a name it shares with a real one makes that name
        // unclear, so it is dropped.
        for word in words {
            if let Some((name, _)) = word.split_once('=') {
                if is_name(name) && values.contains_key(name) {
                    note(&mut values, name, None);
                }
            }
        }
    }
    values
        .into_iter()
        .filter_map(|(name, value)| value.map(|v| (name, v)))
        .collect()
}

/// `direnv allow`, `permit` or `grant` trusts an `.envrc`, which then runs
/// in every shell that enters its directory.
fn direnv_trust(segments: &[String]) -> Option<Violation> {
    segments.iter().find_map(|segment| {
        let mut words = command_argv(segment);
        strip_reserved_words(&mut words);
        let (program, args) = strip_launchers(&words)?;
        (basename(program) == "direnv"
            && args
                .first()
                .is_some_and(|a| matches!(a.as_str(), "allow" | "permit" | "grant")))
        .then(|| {
            finding(
                "`direnv allow` trusts an `.envrc`, which then runs in every shell that enters its directory"
                    .to_string(),
            )
        })
    })
}

/// A startup variable set on a line that launches a shell which reads
/// startup files through it.
fn startup_environment(segments: &[String]) -> Option<Violation> {
    let mut set = Vec::new();
    for segment in segments {
        for token in shell_tokens(segment) {
            for var in STARTUP_VARS {
                if token
                    .strip_prefix(var)
                    .is_some_and(|rest| rest.starts_with('='))
                    && !set.contains(var)
                {
                    set.push(*var);
                }
            }
        }
    }
    if set.is_empty() {
        return None;
    }
    for segment in segments {
        let mut words = command_argv(segment);
        strip_reserved_words(&mut words);
        let Some((program, args)) = strip_launchers(&words) else {
            continue;
        };
        let name = basename(program).trim_end_matches(".exe").to_lowercase();
        let reads: &[&str] = match startup_reader(&name, args) {
            Some(vars) => vars,
            None => continue,
        };
        if let Some(var) = set.iter().find(|v| reads.contains(v)) {
            return Some(finding(format!(
                "`{var}` is set on a line that starts `{name}`, which reads its startup files through it"
            )));
        }
    }
    None
}

/// Whether a zsh launch has its startup files off: a `-f`, `--no-rcs` or
/// `--norcs` among the options, and nothing that could turn them back on.
/// Any `+` option, any `-o` (attached or not) and any long option other
/// than those two leave them on, since the guard does not read zsh's whole
/// option grammar; `-c` takes the next word as its code, and options are
/// read up to the first other word (review round two).
fn zsh_skips_rcs(args: &[String]) -> bool {
    let mut off = false;
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        let a = arg.as_str();
        if a == "--" || a == "-" || !(a.starts_with('-') || a.starts_with('+')) {
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            if matches!(long, "no-rcs" | "norcs") {
                off = true;
            } else {
                return false;
            }
        } else {
            let body = &a[1..];
            if a.starts_with('+') || body.contains('o') {
                return false;
            }
            if body.contains('f') {
                off = true;
            }
            if body.contains('c') {
                // The code string is not an option.
                at += 1;
            }
        }
        at += 1;
    }
    off
}

/// The startup variables a shell launch reads, or `None` for a program
/// that reads none.
fn startup_reader(name: &str, args: &[String]) -> Option<&'static [&'static str]> {
    // Only `-` options: a `+` option turns the same setting off.
    let has = |flags: &[&str]| {
        args.iter()
            .take_while(|a| a.starts_with('-') || a.starts_with('+'))
            .filter(|a| a.starts_with('-'))
            .any(|a| {
                flags.contains(&a.as_str())
                    || (!a.starts_with("--")
                        && a.len() > 1
                        && flags
                            .iter()
                            .filter(|f| f.len() == 2 && !f.starts_with("--"))
                            .any(|f| a[1..].contains(&f[1..])))
            })
    };
    let interactive_or_login = has(&["-i", "-l", "--login"]);
    match name {
        "zsh" if zsh_skips_rcs(args) => None,
        "zsh" => Some(&["ZDOTDIR", "HOME"]),
        "bash" if interactive_or_login => Some(&["BASH_ENV", "HOME", "ENV", "PROMPT_COMMAND"]),
        "bash" => Some(&["BASH_ENV"]),
        "sh" | "dash" | "ksh" | "ash" | "mksh" if interactive_or_login => Some(&["ENV", "HOME"]),
        "fish" if has(&["-N", "--no-config"]) => None,
        "pwsh" | "powershell"
            if args.iter().any(|a| {
                a.eq_ignore_ascii_case("-noprofile") || a.eq_ignore_ascii_case("-nop")
            }) =>
        {
            None
        }
        "fish" | "pwsh" | "powershell" => Some(&["HOME", "XDG_CONFIG_HOME"]),
        "tmux" | "screen" | "script" | "login" => Some(&[
            "HOME",
            "ZDOTDIR",
            "ENV",
            "BASH_ENV",
            "XDG_CONFIG_HOME",
            "PROMPT_COMMAND",
        ]),
        "exec" if args.first().is_some_and(|a| is_shell(basename(a))) => {
            Some(&["HOME", "ZDOTDIR", "ENV", "BASH_ENV"])
        }
        _ => None,
    }
}

/// Whether the call produces text a later command could take as its input or
/// its script: a pipe, a heredoc, a process substitution, or a file other than
/// `/dev/null` the call writes (a redirect or `tee`).
fn produces_text(segments: &[String], text: &str) -> bool {
    if text.contains('|') || text.contains("<<") || text.contains("<(") || text.contains(">(") {
        return true;
    }
    segments.iter().any(|segment| {
        let redirects = redirect_writes(segment);
        let mut words = command_argv(segment);
        strip_reserved_words(&mut words);
        let tee = strip_launchers(&words).is_some_and(|(program, args)| {
            super::unresolved::writer_name(program) == "tee"
                && args.iter().any(|a| !a.starts_with('-') && a != "/dev/null")
        });
        tee || redirects
            .targets
            .iter()
            .chain(&redirects.unread)
            .any(|target| target != "/dev/null")
    })
}

/// Shell builtins and keywords that run no command of their own: they move,
/// wait, set variables or open a control structure.
const NO_COMMAND: &[&str] = &[
    "cd", "pushd", "popd", "pwd", ":", "sleep", "shift", "export", "declare", "typeset", "local",
    "readonly", "unset", "for", "case", "select", "done", "fi", "esac", "{", "}", "(", ")",
    "command",
];

/// Filters that read standard input or named files and write only standard
/// output. A write or exec path of their own is refused in [`data_reader`].
const FILTERS: &[&str] = &[
    "sort", "uniq", "cut", "tr", "paste", "column", "fold", "nl", "tac", "rev", "comm", "join",
    "xxd", "base64", "tee",
];

/// Whether a word assigns a variable that picks the program or the code that
/// runs, whatever its value can be: the search path, preloaded libraries, the
/// shell and its startup hooks, and the places git reads programs and
/// configuration from (`GIT_EXEC_PATH`, `GIT_TEMPLATE_DIR`,
/// `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`). Command-valued variables
/// (`EDITOR`, `PAGER`, `GIT_*` commands) are read by value
/// ([`command_valued_variable`], [`staged_variable`]).
fn assigns_program_variable(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    // Windows reads `Path` as `PATH`.
    name.starts_with("LD_")
        || name.starts_with("DYLD_")
        || name.eq_ignore_ascii_case("PATH")
        || matches!(
            name,
            "SHELL"
                | "BASH_ENV"
                | "ENV"
                | "PROMPT_COMMAND"
                | "GIT_EXEC_PATH"
                | "GIT_TEMPLATE_DIR"
                | "GIT_CONFIG_GLOBAL"
                | "GIT_CONFIG_SYSTEM"
        )
}

/// Viewers, editors and the ordinary ssh and diff tools an `EDITOR`, `PAGER`,
/// `GIT_SSH_COMMAND` or `GIT_EXTERNAL_DIFF` names. On a line that names a class
/// file and produces text, a command-valued setting may only start with one of
/// these: any other command could run a script the call wrote.
const VIEWERS: &[&str] = &[
    "vim",
    "vi",
    "nvim",
    "view",
    "vimdiff",
    "nano",
    "pico",
    "micro",
    "emacs",
    "less",
    "more",
    "most",
    "cat",
    "bat",
    "batcat",
    "delta",
    "head",
    "tail",
    "true",
    "false",
    "open",
    "code",
    "subl",
    "ssh",
    "diff",
    "colordiff",
    "meld",
    "opendiff",
    "kdiff3",
];

/// Words in an option that run something of their own.
const RUNNING_WORDS: &[&str] = &["cmd", "command", "exec", "script", "eval", "load", "source"];

/// Whether a command-valued setting is an ordinary viewer or tool: its first
/// word is in [`VIEWERS`], and the rest are plain options (`-w`, `-R`,
/// `--wait`, `-o BatchMode=yes`) that name no class file, hold no shell
/// character and run nothing of their own. `vim -S x`, `sh r.sh` and
/// `ssh -o ProxyCommand=sh` are not.
fn viewer_command(value: &str, line: &Line<'_>) -> bool {
    // git runs the value through the shell, which splits at its blanks only.
    let mut words = value
        .split(crate::hooks::git_guard::shell_blank)
        .filter(|word| !word.is_empty());
    let Some(viewer) = words.next().filter(|w| VIEWERS.contains(w)) else {
        return false;
    };
    let plain_flag = |w: &str| {
        if let Some(own) = plain_letters(viewer) {
            if let Some(run) = w.strip_prefix('-').filter(|r| !r.starts_with('-')) {
                return !run.is_empty() && run.chars().all(|c| own.contains(c));
            }
        }
        let letters = w
            .strip_prefix("--")
            .map(|r| r.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
            .or_else(|| {
                w.strip_prefix('-')
                    .map(|r| r.len() == 1 && r.chars().all(|c| c.is_ascii_alphabetic()))
            })
            .unwrap_or(false);
        letters
            && !matches!(
                w,
                "-c" | "-S" | "-s" | "-u" | "-U" | "-x" | "-X" | "-e" | "-E"
            )
    };
    let option_value = |w: &str| {
        w.split_once('=').is_some_and(|(k, v)| {
            !k.is_empty()
                && !v.is_empty()
                && k.chars().all(|c| c.is_ascii_alphanumeric())
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        })
    };
    words.all(|w| {
        let lower = w.to_lowercase();
        (plain_flag(w) || option_value(w))
            && !RUNNING_WORDS.iter().any(|r| lower.contains(r))
            && line.names(w).is_none()
    })
}

/// The letters a pager or diff takes without a value, which may run
/// together in one word (`less -RF`, `diff -u`). Each formats or moves
/// through output; none loads a file, writes one or runs a command, so
/// less's `-k`, `-o` and `+command` and diff's `-l` (which runs `pr`) are
/// not among them. Other viewers take one plain letter per word, and vim's
/// `-c`, `-S`, `-s`, `-u` and `+command` refuse.
fn plain_letters(viewer: &str) -> Option<&'static str> {
    match viewer {
        "less" => Some("aABcCdeEfFgGiIJKLmMnNqQrRsSuUVwWX"),
        "diff" | "colordiff" => Some("aBbcdEeiNnPpqrsTtuwyZ"),
        _ => None,
    }
}

/// Whether `name` is a variable whose value is a command.
fn command_valued_name(name: &str) -> bool {
    COMMAND_VARIABLES.contains(&name)
}

/// A command-valued variable on a staged line whose value is not an ordinary
/// viewer or tool, or cannot be read; and a `GIT_CONFIG_VALUE_n` whose key
/// is not known to leave commands alone ([`config_setting_problem`]).
fn staged_variable(word: &str, line: &Line<'_>) -> Option<String> {
    let (name, value) = word.split_once('=')?;
    if let Some(n) = name.strip_prefix("GIT_CONFIG_VALUE_") {
        let key = line
            .assigned
            .get(&format!("GIT_CONFIG_KEY_{n}"))
            .map_or("", String::as_str);
        return config_setting_problem(&format!("`{name}`"), key, value, line)
            .map(|_| word.to_string());
    }
    if !command_valued_name(name) {
        return None;
    }
    let value = line.substitute(value);
    (!viewer_command(&value, line)).then(|| word.to_string())
}

/// Directories a program named by an absolute path may live in and still be
/// read as the system program of that name.
const SYSTEM_DIRS: &[&str] = &[
    "/bin",
    "/usr/bin",
    "/sbin",
    "/usr/sbin",
    "/usr/local/bin",
    "/opt/homebrew/bin",
];

/// Whether a short-option word (`-rno`) has `letter` before any letter that
/// takes the rest of the word as its value.
fn cluster_has(arg: &str, letter: char, valued: &str) -> bool {
    let Some(cluster) = arg.strip_prefix('-').filter(|c| !c.starts_with('-')) else {
        return false;
    };
    for c in cluster.chars() {
        if c == letter {
            return true;
        }
        if valued.contains(c) {
            return false;
        }
    }
    false
}

/// The operands among `args`: `-` and words that are not options and not a
/// bare number (the value of `-c 16`).
fn operands(args: &[String]) -> usize {
    args.iter()
        .filter(|a| {
            (a.as_str() == "-" || !a.starts_with('-')) && !a.chars().all(|c| c.is_ascii_digit())
        })
        .count()
}

/// awk used as a filter: an inline program that starts no program, writes no
/// file and loads no library, over files and `var=value` operands. A program
/// file or library (`-f`, `-i`, `-E`, `-e`, `--file`, `--include`, `--exec`,
/// `--source`), `system`, a pipe, `>>`, a `>` after `print` and any `@`
/// (`@include`, `@load`) are all refused. Any other option fails closed.
fn awk_reads(args: &[String]) -> bool {
    let risky = |a: &str| a.contains('@');
    let mut iter = args.iter();
    let mut program = None;
    while let Some(arg) = iter.next() {
        let a = arg.as_str();
        if risky(a) {
            return false;
        }
        match a {
            "-F" | "-v" => match iter.next() {
                Some(value) if !risky(value) => {}
                _ => return false,
            },
            "-n" | "--posix" | "--traditional" | "--re-interval" => {}
            _ if (a.starts_with("-F") || a.starts_with("-v")) && a.len() > 2 => {}
            _ if a.starts_with('-') && a != "-" => return false,
            _ => {
                program = Some(a);
                break;
            }
        }
    }
    let Some(program) = program else {
        return false;
    };
    let unsafe_text = program.contains('|')
        || program.contains("system")
        || program.contains(">>")
        || program
            .find("print")
            .is_some_and(|at| program[at..].contains('>'));
    !unsafe_text && iter.all(|a| !risky(a))
}

/// sed used as a filter: no script file, no in-place suffix confusion, and a
/// script of print-only commands (no `e`, `w`, `W`, `r`, `R`). `-i` edits the
/// file operand in place; that write is judged on its own.
fn sed_filter_reads(args: &[String]) -> bool {
    // BSD sed takes `-i ''` as an empty backup suffix; an empty word is no
    // script either way.
    let kept: Vec<String> = args
        .iter()
        .enumerate()
        .filter(|(at, a)| !(a.is_empty() && *at > 0 && args[at - 1] == "-i"))
        .map(|(_, a)| a)
        .filter_map(|a| {
            if a == "--in-place" || a.starts_with("--in-place=") {
                None
            } else if a.starts_with('-') && !a.starts_with("--") {
                match a.find('i') {
                    Some(1) => None,
                    Some(at) => Some(a[..at].to_string()),
                    None => Some(a.clone()),
                }
            } else {
                Some(a.clone())
            }
        })
        .collect();
    sed_reads(&kept)
}

/// The git subcommands that run no program of their own beyond the hooks
/// installed in the repository (a hook written by the call is a hook write).
const GIT_PLAIN: &[&str] = &[
    "checkout",
    "switch",
    "merge",
    "pull",
    "reset",
    "restore",
    "stash",
    "cherry-pick",
    "revert",
    "mv",
    "clone",
];

/// git used as a data reader: a built-in subcommand other than `apply` and
/// `am`, with no global setting that names a class file or, on a staged line,
/// runs a command (`-c alias.x=!cmd`), no `--exec`, pager, external diff or
/// output option, and no path list read from standard input or a file.
fn git_reads(args: &[String], line: &Line<'_>) -> bool {
    let Some((sub, rest)) = git_subcommand(args) else {
        return false;
    };
    if git_globals(args, rest).iter().any(|a| a == "-p")
        || git_setting_violation(args, line).is_some()
    {
        return false;
    }
    if !(GIT_READS.contains(&sub) || GIT_KEEPS_WORKTREE.contains(&sub) || GIT_PLAIN.contains(&sub))
    {
        return false;
    }
    // A repository setting can name a program (`core.fsmonitor`, a filter,
    // `core.hooksPath`), so `config` only reads, and `ext::` URLs run a command.
    if sub == "config"
        && !rest.iter().any(|a| {
            matches!(
                a.as_str(),
                "--get" | "--get-all" | "--get-regexp" | "--list" | "-l"
            )
        })
    {
        return false;
    }
    if args.iter().any(|a| a.contains("ext::")) {
        return false;
    }
    // A path or object list read from standard input or a file the call
    // wrote (`checkout --pathspec-from-file=-`, `rm`, `restore`, `reset`,
    // `update-index --stdin`, `checkout-index --stdin`) lets produced text
    // pick the files git rewrites or deletes. Interactive modes read their
    // answers from standard input the same way.
    // `hash-object` without `-w` only prints the hash.
    let hash_only = sub == "hash-object"
        && !rest.iter().any(|a| {
            a == "--write" || (a.starts_with('-') && !a.starts_with("--") && a.contains('w'))
        });
    if !hash_only
        && rest.iter().any(|a| {
            [
                "--pathspec-from-file",
                "--stdin",
                "--stdin-paths",
                "--index-info",
                "--index-filter",
                "--tree-filter",
                "--batch-command",
            ]
            .iter()
            .any(|opt| a == opt || a.strip_prefix(opt).is_some_and(|r| r.starts_with('=')))
        })
    {
        return false;
    }
    if matches!(
        sub,
        "checkout" | "restore" | "reset" | "stash" | "clean" | "add" | "commit"
    ) && rest.iter().any(|a| {
        matches!(a.as_str(), "--patch" | "--interactive")
            || (a.starts_with('-') && !a.starts_with("--") && a.contains(['p', 'i']))
    }) {
        return false;
    }
    !rest.iter().any(|a| {
        a == "-o"
            || a == "-O"
            || a.starts_with("--output")
            || a.starts_with("--exec")
            || a.starts_with("--upload-pack")
            || a.starts_with("--receive-pack")
            || a.starts_with("--open-files-in-pager")
            || a.starts_with("--ext-diff")
            || a.starts_with("--pager")
    })
}

/// Whether `program` with `args` only reads the text it is given: a listed
/// data reader used as one. Everything else, an unknown program or option
/// included, is not.
fn data_reader(program: &str, args: &[String], line: &Line<'_>) -> bool {
    if basename(program) == "git" {
        return system_program(program) && git_reads(args, line);
    }
    reader_program(program, args)
}

/// Whether `program` names a program by its name or from a system
/// directory ([`SYSTEM_DIRS`]), not a relative path or another directory.
fn system_program(program: &str) -> bool {
    if program.starts_with("./") || (program.contains('/') && !program.starts_with('/')) {
        return false;
    }
    !program.starts_with('/')
        || SYSTEM_DIRS.contains(&program.rsplit_once('/').map_or("", |(dir, _)| dir))
}

/// [`data_reader`] for a program other than git, which needs the line's
/// facts: a listed data reader used as one, judged by operation. The
/// closed rule of TSK-242 ([`super::unresolved`]) uses it on every guard.
pub(crate) fn reader_program(program: &str, args: &[String]) -> bool {
    let name = super::unresolved::writer_name(program);
    if !system_program(program) {
        return false;
    }
    match name {
        _ if NO_COMMAND.contains(&name) => true,
        "source" | "." | "eval" | "exec" | "git" => false,
        "sed" | "gsed" => sed_filter_reads(args),
        "awk" | "gawk" | "mawk" | "nawk" => awk_reads(args),
        "date" => !args
            .iter()
            .any(|a| a.starts_with("--s") || cluster_has(a, 's', "")),
        "sort" => !args.iter().any(|a| {
            a.starts_with("--output")
                || a.starts_with("--compress-program")
                || cluster_has(a, 'o', "ktTS")
        }),
        "uniq" | "xxd" => operands(args) <= 1,
        "base64" => !args
            .iter()
            .any(|a| a.starts_with("--output") || cluster_has(a, 'o', "")),
        _ if FILTERS.contains(&name) => true,
        _ => reads_only(name, args),
    }
}

/// The startup file a staged line names, when the line produces text and
/// names a class file; `None` for any other line.
fn staged_name(segments: &[String], line: &Line<'_>) -> Option<String> {
    if !produces_text(segments, line.text) {
        return None;
    }
    class_named(segments, line)
}

/// The startup file a line names, read as written and in its decoded
/// words: `$'\\x2ezshrc'` and `'.zs''hrc'` name the file although the raw
/// text does not spell it.
fn class_named(segments: &[String], line: &Line<'_>) -> Option<String> {
    line.names(line.text).or_else(|| {
        segments
            .iter()
            .find_map(|segment| line.names(&command_argv(segment).join(" ")))
    })
}

/// The closed rule of TSK-242 for the startup class. A line that names a
/// startup file refuses when it also carries a form the guard cannot
/// resolve ([`super::unresolved::unresolved_form`]): a command word whose
/// expansion it cannot fill in, a shell or `eval` reading a script it does
/// not see, a command read from standard input or built from a template,
/// a launcher whose command it does not parse, a GNU-prefixed launcher, or
/// a program it does not know to run nothing of its own. Every form the
/// guard reads is judged by what it writes instead.
///
/// A line that names a startup file and also produces text (a pipe,
/// heredoc, substitution or written file) is held to more: every program
/// on it is a data reader used as one ([`data_reader`]), so the text may be
/// read but cannot be run or applied. The allowlist replaces the list of
/// programs that run text (shells, interpreters, script tools, wrappers,
/// `find -exec`, `env -S`), which an unlisted spelling always escaped.
fn closed_rule(
    segments: &[String],
    expanded: &crate::hooks::git_guard::Expanded,
    line: &Line<'_>,
) -> Option<Violation> {
    let name = class_named(segments, line)?;
    let noun = line.noun();
    let reads_class = |word: &str| line.names(word).is_some();
    super::unresolved::unresolved_form(expanded, &reads_class).map(|form| {
        line.finding(format!(
            "the line names the {noun} `{name}`, and {form}, so it could write that file out of the guard's sight; run that command in a call that does not name the file"
        ))
    })
}

/// The staged-run half of the closed rule ([`closed_rule`]): a line that
/// names a startup file and produces text.
fn staged_run(segments: &[String], line: &Line<'_>) -> Option<Violation> {
    let name = staged_name(segments, line)?;
    let noun = line.noun();
    segments.iter().find_map(|segment| {
        let mut words = command_argv(segment);
        strip_reserved_words(&mut words);
        if let Some(word) = words
            .iter()
            .find(|w| assigns_program_variable(w))
            .cloned()
            .or_else(|| words.iter().find_map(|w| staged_variable(w, line)))
        {
            return Some(line.finding(format!(
                "text this call produces names the {noun} `{name}`, and the line sets `{word}`, which changes the program that runs; read the file in its own call"
            )));
        }
        // `env -S 'cmd'` leaves no program behind: the reader judges the
        // string as its own segments, each held to this rule in turn.
        let (program, args) = strip_launchers(&words)?;
        (!data_reader(program, args, line)).then(|| {
            line.finding(format!(
                "text this call produces names the {noun} `{name}`, and the line runs `{program}`, which is not a data reader, so it could run or apply that text; read the file in its own call"
            ))
        })
    })
}

fn checkout_config_violation(name: &str, args: &[String], line: &Line<'_>) -> Option<Violation> {
    if let Some(finding) = crate::hooks::git_guard::xargs_git_write(name, args, line.integrity) {
        return Some(finding);
    }
    if line.kind == Kind::GitConfig {
        if let Some(finding) =
            crate::hooks::git_guard::unread_editor_script(name, args, line.integrity)
        {
            return Some(finding);
        }
    }
    if name != "git" {
        return None;
    }
    for dir in &line.dirs {
        if let Some(finding) = crate::hooks::git_guard::git_command_write_violation(
            name,
            args,
            line.integrity,
            dir,
            dir,
            line.text,
        ) {
            return Some(finding);
        }
    }
    let filled: Vec<_> = args.iter().map(|arg| line.substitute(arg)).collect();
    let ("config", rest) = git_subcommand(&filled)? else {
        return None;
    };
    crate::hooks::git_guard::checkout_config_write(rest, line.integrity)
}

/// Whether the whole line is nothing but the shell's own directory
/// changes, the minimal shape the issue 342 exemption trusts (TSK-397
/// Codex review round 7): every simple command is a bare, unquoted `cd`,
/// `pushd` or `popd`, joined only by `&&`, `;` or newlines, and each
/// argument is a literal or a plain `"$var"`. No other command,
/// assignment, function, subscript or expansion appears anywhere, so
/// nothing on the line can rebind those names.
fn only_directory_builtins(text: &str) -> bool {
    let lexed = crate::security::shell_lex::lex(text);
    if lexed.opaque || lexed.current_shell {
        return false;
    }
    let text = lexed.text;
    if text.contains([
        '|', '(', ')', '{', '}', '<', '>', '`', '\'', '\\', '#', '[', '=',
    ]) || text.replace("&&", "").contains('&')
    {
        return false;
    }
    let argument = |word: &str| {
        let literal = |w: &str| {
            !w.is_empty()
                && w.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '/' | '.' | '_' | '-' | '~' | '+' | ':' | '@' | ',')
                })
        };
        let plain_var = word
            .strip_prefix("\"$")
            .and_then(|w| w.strip_suffix('"'))
            .is_some_and(|name| {
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
        literal(word) || plain_var
    };
    let mut any = false;
    for command in text.split("&&").flat_map(|part| part.split([';', '\n'])) {
        let mut words = command.split([' ', '\t']).filter(|word| !word.is_empty());
        let Some(program) = words.next() else {
            continue;
        };
        if !matches!(program, "cd" | "pushd" | "popd") || !words.all(argument) {
            return false;
        }
        any = true;
    }
    any
}

/// The writes one simple command makes.
fn segment_violation(segment: &str, line: &Line<'_>) -> Option<Violation> {
    let noun = line.noun();
    let mut tokens = command_argv(segment);
    strip_reserved_words(&mut tokens);
    let raw = shell_tokens(segment);
    let dirs: Vec<PathBuf> = {
        let moves = launcher_effects(&raw).0;
        line.dirs
            .iter()
            .map(|dir| {
                moves.iter().fold(dir.clone(), |d, m| {
                    line.expand(m, &d).unwrap_or_else(|| d.join(m))
                })
            })
            .collect()
    };
    if let Some(finding) = segment_redirect_violation(segment, line, &dirs) {
        return Some(finding);
    }
    // The shell's own directory change writes nothing (issue 342,
    // TSK-397), but a launcher, a path, a rebinding or an external `cd`
    // can run a file that does. So the exemption holds only for a line made
    // of nothing but bare `cd`, `pushd` and `popd` builtins; anything else
    // keeps the write judgment (Codex review round 7).
    if only_directory_builtins(line.text) {
        return None;
    }
    let (program, args) = strip_launchers(&tokens)?;
    let name = super::unresolved::writer_name(program);
    if let Some(finding) = checkout_config_violation(name, args, line) {
        return Some(finding);
    }
    if name == "git" {
        if let Some(why) = git_setting_violation(args, line) {
            return Some(line.finding(format!(
                "{why}, which a program the line runs would execute"
            )));
        }
        // Which file a `git config` write opens and whether its key runs
        // anything is git-guard's judgment (AC-5): a known-safe key at user
        // scope passes there, and a code-running key refuses.
        if line.kind == Kind::GitConfig
            && git_subcommand(args).is_some_and(|(sub, _)| sub == "config")
        {
            return None;
        }
    }
    if reads_only(name, args) {
        return None;
    }
    if is_shell(name) || name == "eval" {
        // The script a shell is given is judged as its own commands; the
        // reader expands `-c` strings and `eval` arguments into segments.
        // A script the shell fills in from a substitution cannot be read
        // (`eval "$(echo ...)"`): on a line that names a class file it refuses.
        if line.names(line.text).is_some()
            && line.expands_unread(segment)
            && args
                .iter()
                .any(|w| line.substitute(w).contains(['$', '`', '\u{1}', '\u{2}']))
        {
            return Some(line.finding(format!(
                "`{name}` runs a script the guard cannot read, and the line names a {noun}"
            )));
        }
        return None;
    }
    // A writer the table lists is judged by the one reader both guards use:
    // what it copies, the files its options and operands write, an option
    // the table does not list, and where it places files (review round 23).
    // A search pattern is text the tool matches, never a file it writes
    // (TSK-380), so it is not judged; every other word is.
    let entry = super::unresolved::has_writer_entry(name);
    let judged = match search_words(segment, name, args, line, &dirs) {
        Ok(words) => words,
        Err(v) => return Some(v),
    };
    if entry {
        if let Some(v) = ExecWriter::judge(name, args, line, &dirs) {
            return Some(v);
        }
    } else {
        for word in &judged {
            if let Some(v) = word_violation(name, word, line, &dirs) {
                return Some(v);
            }
        }
    }
    // Code whose shell expansion the guard cannot read, on a line that names
    // a class file, refuses as an unresolved redirect does. A word that
    // reads as a path was judged above.
    if line.names(line.text).is_some() && line.expands_unread(segment) {
        if let Some(code) = judged.iter().find(|word| {
            !path_like(value_of(word))
                && line.substitute(word).contains(['$', '`', '\u{1}', '\u{2}'])
        }) {
            return Some(line.finding(format!(
                "`{name}` is given text `{code}` whose expansion the guard cannot resolve, and the line names a {noun}"
            )));
        }
    }
    if entry {
        return None;
    }
    placing_violation(name, args, line, &dirs)
}

fn segment_redirect_violation(
    segment: &str,
    line: &Line<'_>,
    dirs: &[PathBuf],
) -> Option<Violation> {
    let noun = line.noun();
    // Redirects write their targets whatever the program.
    let redirects = redirect_writes(segment);
    for target in redirects.targets.iter().chain(&redirects.unread) {
        match line.judge(target, dirs) {
            Judged::Class(label) => {
                return Some(line.finding(format!("a redirect writes the {noun} `{label}`")))
            }
            Judged::Unresolved(word) => {
                if let Some(why) = line.unresolved_near_class(&word, dirs) {
                    return Some(line.finding(format!(
                        "a redirect writes `{word}`, which the guard cannot resolve, and {why}"
                    )));
                }
            }
            Judged::Placement(_) | Judged::Ordinary => {
                if line.unknown.is_some() && !target.starts_with(['/', '~', '$']) {
                    if let Some(file) = line.names(target) {
                        return Some(line.finding(format!(
                            "a redirect runs where the guard cannot tell the directory, and `{target}` could name the {noun} `{file}`"
                        )));
                    }
                }
            }
        }
    }
    None
}

/// The words of a call the guard judges as paths it may write: every word
/// but a search pattern the shell passes as written (TSK-380). A ripgrep
/// preprocessor the call runs refuses first when a root it searches could
/// hold a class file ([`preprocessor_violation`]).
fn search_words<'a>(
    segment: &str,
    name: &str,
    args: &'a [String],
    line: &Line<'_>,
    dirs: &[PathBuf],
) -> Result<Vec<&'a String>, Violation> {
    let literal = command_argv_literal(segment).1;
    let literal = literal
        .get(literal.len().saturating_sub(args.len())..)
        .filter(|tail| tail.len() == args.len())
        .map_or_else(|| vec![false; args.len()], <[bool]>::to_vec);
    let configured = line.names_ripgrep_config();
    if let Some(v) = preprocessor_violation(name, args, &literal, configured, line, dirs) {
        return Err(v);
    }
    let mut words = super::search_pattern::other_words(name, args, &literal, configured);
    if matches!(name, "sed" | "gsed") {
        let skip = sed_safe_script_mask(args, &literal, line);
        if skip.iter().any(|&s| s) {
            let skipped: std::collections::HashSet<*const String> = skip
                .iter()
                .enumerate()
                .filter_map(|(idx, &s)| s.then_some(std::ptr::from_ref(&args[idx])))
                .collect();
            words.retain(|w| !skipped.contains(&std::ptr::from_ref(*w)));
        }
    }
    Ok(words)
}

/// Bitmap of argument indices of literal `sed` script expressions that are
/// never file operands in either GNU or BSD grammar, parse cleanly without
/// writes or shell commands, and name no class file (TSK-1703). Keeping them
/// out of [`word_violation`] prevents regex addresses like `/^import.*foo/d`
/// from being misread as filesystem globs under `/`.
fn sed_safe_script_mask(args: &[String], literal: &[bool], line: &Line<'_>) -> Vec<bool> {
    let mut is_file_operand = vec![false; args.len()];
    for idx in crate::hooks::git_guard::sed_file_operand_indices(args) {
        if let Some(slot) = is_file_operand.get_mut(idx) {
            *slot = true;
        }
    }
    let safe_script = |idx: usize, text: &str| {
        literal.get(idx).copied().unwrap_or(false)
            && !is_file_operand.get(idx).copied().unwrap_or(false)
            && line.names(text).is_none()
            && {
                let reading = super::sed_script::read_script(text);
                reading.unmodelled.is_none()
                    && reading.writes.is_empty()
                    && reading.shorter.is_empty()
                    && reading.commands.is_empty()
                    && !reading.complex
            }
    };
    let mut skip = vec![false; args.len()];
    let mut iter = args.iter().enumerate().peekable();
    let mut has_expr_or_file = false;
    let mut options = true;
    let mut first_operand: Option<(usize, &str)> = None;
    while let Some((idx, arg)) = iter.next() {
        let a = arg.as_str();
        if !options || a == "-" || !a.starts_with('-') {
            if first_operand.is_none() {
                first_operand = Some((idx, a));
            }
            continue;
        }
        if a == "--" {
            options = false;
        } else if a == "-e" || a == "--expression" {
            has_expr_or_file = true;
            if let Some((vidx, val)) = iter.next() {
                if safe_script(vidx, val) {
                    skip[vidx] = true;
                }
            }
        } else if let Some(val) = a.strip_prefix("--expression=") {
            has_expr_or_file = true;
            if safe_script(idx, val) {
                skip[idx] = true;
            }
        } else if a == "-f" || a == "--file" {
            has_expr_or_file = true;
            iter.next();
        } else if a.starts_with("--file=") {
            has_expr_or_file = true;
        } else if matches!(a, "-i" | "-I") && iter.peek().is_some_and(|(_, next)| next.is_empty()) {
            // BSD `sed -i ''` empty backup suffix before the script operand.
            iter.next();
        } else if !a.starts_with("--") {
            let cluster = &a[1..];
            if let Some(at) = cluster.find(['e', 'f']) {
                has_expr_or_file = true;
                let is_e = cluster.as_bytes()[at] == b'e';
                let rest = &cluster[at + 1..];
                if rest.is_empty() {
                    if let Some((vidx, val)) = iter.next() {
                        if is_e && safe_script(vidx, val) {
                            skip[vidx] = true;
                        }
                    }
                } else if is_e && safe_script(idx, rest) {
                    skip[idx] = true;
                }
            }
        }
    }
    if !has_expr_or_file {
        if let Some((idx, val)) = first_operand {
            if safe_script(idx, val) {
                skip[idx] = true;
            }
        }
    }
    skip
}

/// A ripgrep `--pre` or `--pre-glob` runs a program on every file below
/// each root the call searches, so it is judged as a recursive writer of
/// those roots (TSK-380 review round 1, P-1): a root that is a class
/// file, a directory a placing program could fill with one (the home,
/// `/etc`, a directory above a class entry), a root the guard cannot
/// resolve, or one below which a file name protected anywhere, a link
/// leaving the root or an unreadable tree lies refuses. With no root it
/// searches the directory it runs in. Files an `xargs` or `parallel` takes
/// from its input, and a call whose options the guard cannot read, refuse.
fn preprocessor_violation(
    name: &str,
    args: &[String],
    literal: &[bool],
    configured: bool,
    line: &Line<'_>,
    dirs: &[PathBuf],
) -> Option<Violation> {
    use super::search_pattern::Preprocessor;
    let noun = line.noun();
    let roots = match super::search_pattern::preprocessor(name, args, literal, configured) {
        Preprocessor::None => return None,
        Preprocessor::FromInput => {
            return Some(line.finding(format!(
                "`{name}` runs `rg --pre` on the files its input names, which the guard cannot see, and that program can write any of them"
            )))
        }
        Preprocessor::Unread => {
            return Some(line.finding(
                "`rg --pre` runs a program on every file it searches, and the guard cannot read the options that pick them".to_string(),
            ))
        }
        Preprocessor::Roots(roots) => roots,
    };
    let words: Vec<&str> = if roots.is_empty() {
        vec!["."]
    } else {
        roots.iter().map(|at| args[*at].as_str()).collect()
    };
    words.into_iter().find_map(|word| {
        let why = match line.judge(word, dirs) {
            Judged::Class(label) => Some(format!("the {noun} `{label}`")),
            Judged::Placement(label) => Some(format!("`{label}`, which can hold a {noun}")),
            Judged::Unresolved(word) => Some(format!("`{word}`, which the guard cannot resolve")),
            Judged::Ordinary => dirs.iter().find_map(|dir| {
                let root = line
                    .pattern(word, dir)
                    .map(|pattern| pattern.base)
                    .or_else(|| line.expand(word, dir))?;
                line.class
                    .reaches_below(&root)
                    .then(|| format!("`{word}`, below which the guard cannot rule out a {noun}"))
            }),
        }?;
        Some(line.finding(format!(
            "`rg --pre` runs a program on every file it searches, and it searches {why}"
        )))
    })
}

/// Whether a `sed` call only prints. Its options must be ones that change
/// no file and read no script file (`-n`, `-E`, `-r`, `-s`, `-u`, `-z` and
/// their long forms), and every script, from `-e` or the first operand,
/// must be a list of print-only commands that [`sed_script_prints`] reads.
fn sed_reads(args: &[String]) -> bool {
    const FLAGS: &[&str] = &[
        "--quiet",
        "--silent",
        "--regexp-extended",
        "--separate",
        "--unbuffered",
        "--null-data",
        "--posix",
    ];
    let mut scripts = Vec::new();
    let mut operands = Vec::new();
    let mut iter = args.iter();
    let mut options = true;
    while let Some(arg) = iter.next() {
        let a = arg.as_str();
        if !options || a == "-" || !a.starts_with('-') {
            operands.push(a.to_string());
            continue;
        }
        if a == "--" {
            options = false;
        } else if a == "-e" || a == "--expression" {
            match iter.next() {
                Some(script) => scripts.push(script.clone()),
                None => return false,
            }
        } else if let Some(script) = a.strip_prefix("--expression=") {
            scripts.push(script.to_string());
        } else if FLAGS.contains(&a) {
        } else if a.starts_with("--") {
            return false;
        } else {
            let cluster = &a[1..];
            match cluster.find(|c: char| !"nErsuz".contains(c)) {
                None => {}
                Some(at) if cluster[at..].starts_with('e') => {
                    let rest = &cluster[at + 1..];
                    if rest.is_empty() {
                        match iter.next() {
                            Some(script) => scripts.push(script.clone()),
                            None => return false,
                        }
                    } else {
                        scripts.push(rest.to_string());
                    }
                }
                Some(_) => return false,
            }
        }
    }
    if scripts.is_empty() {
        if operands.is_empty() {
            return false;
        }
        scripts.push(operands.remove(0));
    }
    scripts.iter().all(|s| sed_script_prints(s))
}

/// Whether a sed script is only addressed print commands: each command,
/// split at `;` or a newline, is an optional address (a line number, `$`
/// or `/regex/`, a range of two, an optional `!`) and one of `p`, `P`,
/// `d`, `D`, `q`, `Q`, `=`, `l`, `n`, `N`, `g`, `G`, `h`, `H`, `x`, `z`,
/// or `s/regex/text/` with only the `g`, `p`, `i`, `I` or number flags.
/// Anything else, a `w`, `r`, `e` or another delimiter included, is not.
fn sed_script_prints(script: &str) -> bool {
    // sed's blanks between an address and its command (issue 79): another
    // whitespace character is part of the command, which then is not one
    // of the print commands below.
    const BLANK: [char; 2] = [' ', '\t'];
    fn address(s: &str) -> Option<&str> {
        let s = s.trim_start_matches(BLANK);
        if let Some(rest) = s.strip_prefix('$') {
            return Some(rest);
        }
        if let Some(rest) = s.strip_prefix('/') {
            let end = rest.find('/')?;
            return (!rest[..end].contains('\\')).then(|| &rest[end + 1..]);
        }
        let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        (digits > 0).then(|| &s[digits..])
    }
    let mut any = false;
    for command in script.split([';', '\n']) {
        let mut s = command.trim_matches(BLANK);
        if s.is_empty() {
            continue;
        }
        any = true;
        if let Some(rest) = address(s) {
            s = rest.trim_start_matches(BLANK);
            if let Some(rest) = s.strip_prefix(',') {
                let Some(rest) = address(rest) else {
                    return false;
                };
                s = rest.trim_start_matches(BLANK);
            }
            s = s.strip_prefix('!').unwrap_or(s).trim_start_matches(BLANK);
        }
        let ok = if let Some(rest) = s.strip_prefix("s/") {
            let parts: Vec<&str> = rest.splitn(3, '/').collect();
            parts.len() == 3
                && !parts[0].contains('\\')
                && !parts[1].contains('\\')
                && parts[2]
                    .trim_end_matches(BLANK)
                    .chars()
                    .all(|c| matches!(c, 'g' | 'p' | 'i' | 'I') || c.is_ascii_digit())
        } else {
            let mut chars = s.chars();
            let first = chars.next();
            let rest = chars.as_str().trim_matches(BLANK);
            first.is_some_and(|c| "pPdDqQ=lnNgGhHxz".contains(c))
                && (rest.is_empty()
                    || (matches!(first, Some('q' | 'Q'))
                        && rest.chars().all(|c| c.is_ascii_digit())))
        };
        if !ok {
            return false;
        }
    }
    any
}

/// Whether a command only reads the paths it names.
fn reads_only(name: &str, args: &[String]) -> bool {
    match name {
        "printf" => !args.iter().any(|a| a.starts_with("-v")),
        "file" => !args.iter().any(|a| a == "-C" || a == "--compile"),
        // Sourcing reads. Declarations set shell variables and write no
        // file; a redirect on the line is judged before this, and startup
        // variables set for a shell are judged on their own (review round
        // seven: `export PATH=$PATH:./bin` from the home).
        "source" | "." | "export" | "declare" | "typeset" | "local" | "readonly" | "unset" => true,
        // `sed -n 1,20p ~/.zshrc` reads. Only a script the guard can read
        // whole, made of commands that print, counts (review round three:
        // GNU sed's `e` runs a shell command).
        "sed" => sed_reads(args),
        // ripgrep writes nothing, but `--pre`, on the command line or in the
        // file `RIPGREP_CONFIG_PATH` names, runs a program on each file.
        "rg" => {
            args.iter().any(|a| a == "--no-config")
                && !args.iter().any(|a| a == "--pre" || a.starts_with("--pre="))
        }
        "git" => git_subcommand(args).is_some_and(|(sub, rest)| {
            GIT_READS.contains(&sub)
                && !rest
                    .iter()
                    .any(|a| a.starts_with("--output") || a == "-o" || a.starts_with("--ext-diff"))
        }),
        "find" => !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-delete"
                    | "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-fprint"
                    | "-fprint0"
                    | "-fprintf"
                    | "-fls"
            )
        }),
        _ => READERS.contains(&name),
    }
}

/// The global options in front of a git subcommand.
fn git_globals<'a>(args: &'a [String], rest: &[String]) -> &'a [String] {
    &args[..args.len() - rest.len() - 1]
}

/// What the global git setting `key` can do ([`git::config_kind`]): a safe
/// setting runs nothing; a command setting may only name an ordinary viewer
/// on a line that produces text; any other setting refuses there.
fn config_setting_problem(label: &str, key: &str, value: &str, line: &Line<'_>) -> Option<String> {
    let noun = line.noun();
    let value = line.substitute(value);
    if let Some(class) = line.names(&value) {
        return Some(format!("{label} names the {noun} `{class}`"));
    }
    if line.names(line.text).is_some() && unresolved_word(&value) {
        return Some(format!("{label} has a value the guard cannot read"));
    }
    if !line.staged {
        return None;
    }
    match git::config_kind(key, &value) {
        ConfigKind::Safe => None,
        ConfigKind::Command => (!viewer_command(&value, line))
            .then(|| format!("{label} is a command that could run text this call produced")),
        ConfigKind::Unknown => Some(format!(
            "{label} sets `{}`, a setting the guard does not know, on a line that produces text",
            key.to_lowercase()
        )),
    }
}

/// Directories git's own programs live in, for `--exec-path`.
const GIT_EXEC_DIRS: &[&str] = &[
    "/usr/lib/git-core",
    "/usr/libexec/git-core",
    "/opt/homebrew/opt/git/libexec/git-core",
    "/Library/Developer/CommandLineTools/usr/libexec/git-core",
];

/// What the global settings of a git call do (`-c key=value`,
/// `--config-env key=VAR` in either spelling, `--exec-path=DIR`): why the
/// call is not a reader, or `None` when every setting is harmless. See
/// [`config_setting_problem`] for the key and value rules.
fn git_setting_violation(args: &[String], line: &Line<'_>) -> Option<String> {
    let noun = line.noun();
    let (_, rest) = git_subcommand(args)?;
    let globals = git_globals(args, rest);
    let near_class = line.names(line.text).is_some();
    let mut at = 0;
    while at < globals.len() {
        let arg = globals[at].as_str();
        at += 1;
        let found = if arg == "-c" {
            let setting = globals.get(at).map(String::as_str).unwrap_or_default();
            at += 1;
            let (key, value) = setting.split_once('=').unwrap_or((setting, ""));
            config_setting_problem(&format!("`git -c {key}`"), key, value, line)
        } else if arg == "--config-env" || arg.starts_with("--config-env=") {
            let setting = arg.strip_prefix("--config-env=").map_or_else(
                || {
                    at += 1;
                    globals.get(at - 1).cloned().unwrap_or_default()
                },
                str::to_string,
            );
            let (key, var) = setting.split_once('=').unwrap_or((setting.as_str(), ""));
            match line.assigned.get(var) {
                Some(value) => {
                    config_setting_problem(&format!("`git --config-env {key}`"), key, value, line)
                }
                None => near_class.then(|| {
                    format!("`git --config-env {key}` takes its value from `{var}`, which the guard cannot read")
                }),
            }
        } else if let Some(value) = arg.strip_prefix("--exec-path=") {
            // Without `=`, `--exec-path` prints git's program directory and
            // exits; the word after it is read as the subcommand.
            let value = line.substitute(value);
            if let Some(class) = line.names(&value) {
                Some(format!("`--exec-path` names the {noun} `{class}`"))
            } else if near_class && unresolved_word(&value) {
                Some("`--exec-path` has a value the guard cannot read".to_string())
            } else {
                (line.staged
                    && (value.is_empty()
                        || !(GIT_EXEC_DIRS.contains(&value.as_str())
                            || SYSTEM_DIRS.contains(&value.as_str()))))
                .then(|| "`--exec-path` picks where git's programs run from".to_string())
            }
        } else {
            None
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// A git subcommand after git's global options, with its arguments.
pub(crate) fn git_subcommand(args: &[String]) -> Option<(&str, &[String])> {
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if GLOBAL_VALUE_OPTIONS.contains(&arg.as_str()) {
            at += 2;
        } else if arg.starts_with('-') {
            at += 1;
        } else {
            return Some((arg.as_str(), &args[at + 1..]));
        }
    }
    None
}

/// The `-C` directories among git's global options, in order.
///
/// Kept apart from the writer scan (review round 20): git has no writer
/// entry, its global options are the `GLOBAL_VALUE_OPTIONS` table that
/// [`git_subcommand`] reads too, and git takes `-C` only as a separate
/// word (git 2.53.0 rejects `-C<dir>`), so a glued form places nothing.
fn git_dirs(args: &[String]) -> Vec<&str> {
    let mut dirs = Vec::new();
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if GLOBAL_VALUE_OPTIONS.contains(&arg.as_str()) {
            if arg == "-C" {
                if let Some(dir) = args.get(at + 1) {
                    dirs.push(dir.as_str());
                }
            }
            at += 2;
        } else if arg.starts_with('-') {
            at += 1;
        } else {
            break;
        }
    }
    dirs
}

/// The value part of an option word (`--output=~/.zshrc`, `-o~/.zshrc`
/// is left as written), or the word itself.
fn value_of(word: &str) -> &str {
    if word.starts_with('-') {
        word.split_once('=').map_or(word, |(_, v)| v)
    } else {
        word
    }
}

/// Whether a word reads as one path, not code or prose: no blank, quote,
/// bracket or statement character.
fn path_like(word: &str) -> bool {
    !word.is_empty()
        && !word.contains(|c: char| {
            crate::hooks::git_guard::shell_blank(c)
                || matches!(c, '\'' | '"' | '(' | ')' | ';' | '<' | '>' | '|' | '&')
        })
}

/// One argument of a program that may write: a path in the class, an
/// unresolved path near it, or code that names a startup file.
fn word_violation(name: &str, word: &str, line: &Line<'_>, dirs: &[PathBuf]) -> Option<Violation> {
    let noun = line.noun();
    // `key=value` operands (`dd of=FILE`) name a path in their value.
    if !word.starts_with('-') {
        if let Some((key, value)) = word.split_once('=') {
            if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                if let Some(v) = word_violation(name, value, line, dirs) {
                    return Some(v);
                }
            }
        }
    }
    // A short option with its value attached (`-o~/.zshrc`, `-so$HOME/x`):
    // every tail that can start a path is judged as one.
    if word.starts_with('-') && !word.starts_with("--") {
        for (at, c) in word.char_indices().skip(2) {
            if matches!(c, '~' | '/' | '$' | '.') {
                if let Some(v) = word_violation(name, &word[at..], line, dirs) {
                    return Some(v);
                }
            }
        }
    }
    let value = value_of(word);
    if !path_like(value) {
        if let Some(file) = line.names(word) {
            return Some(line.finding(format!(
                "`{name}` is given text that names the {noun} `{file}`, which it can write"
            )));
        }
        return None;
    }
    // `{}` is filled in by `find -exec`, `xargs -I` or `parallel`.
    let value_owned;
    let value = if value.contains("{}") {
        value_owned = value.replace("{}", "$__found");
        value_owned.as_str()
    } else {
        value
    };
    match line.judge(value, dirs) {
        Judged::Class(label) => {
            Some(line.finding(format!("`{name}` targets the {noun} `{label}`")))
        }
        Judged::Unresolved(w) => line.unresolved_near_class(&w, dirs).map(|why| {
            line.finding(format!(
                "`{name}` takes `{w}`, which the guard cannot resolve, and {why}"
            ))
        }),
        Judged::Placement(_) | Judged::Ordinary => {
            if line.unknown.is_some() && !value.starts_with(['/', '~', '$']) {
                if let Some(file) = line.names(value) {
                    return Some(line.finding(format!(
                        "`{name}` runs where the guard cannot tell the directory, and `{value}` could name the {noun} `{file}`"
                    )));
                }
            }
            None
        }
    }
}

/// Exec-guard's side of the shared writer judge: the startup class, or the
/// user and system git configuration class, judged at each path a writer
/// writes, each copy, each unlisted option and each placement (review
/// round 23).
struct ExecWriter<'a> {
    name: &'a str,
    args: &'a [String],
    line: &'a Line<'a>,
    dirs: &'a [PathBuf],
}

impl ExecWriter<'_> {
    /// Judge a writer the table lists with the shared judge.
    fn judge(name: &str, args: &[String], line: &Line<'_>, dirs: &[PathBuf]) -> Option<Violation> {
        let guard = ExecWriter {
            name,
            args,
            line,
            dirs,
        };
        super::unresolved::judge_writer(name, args, &line.environment, &guard)
    }
}

impl super::unresolved::WriterGuard for ExecWriter<'_> {
    type Found = Violation;

    fn writes(&self, path: &str) -> Option<Violation> {
        word_violation(self.name, path, self.line, self.dirs)
    }

    fn copies(&self, copy: &super::unresolved::CopyRead) -> Option<Violation> {
        match copy.dest.as_deref() {
            Some(dest) if !copy.directories => {
                copy_judgment(self.name, copy, dest, self.line, self.dirs)
            }
            // `install -d` makes every operand; a lone operand is judged as
            // the word it is.
            _ => copy
                .sources
                .iter()
                .chain(&copy.dest)
                .find_map(|word| word_violation(self.name, word, self.line, self.dirs)),
        }
    }

    fn unread(
        &self,
        option: &str,
        effects: &super::unresolved::WriterEffects,
    ) -> Option<Violation> {
        let (name, line, dirs) = (self.name, self.line, self.dirs);
        let noun = line.noun();
        if let Some(v) = effects
            .read
            .operands
            .iter()
            .chain(effects.copy.iter().flat_map(|c| c.dest.iter()))
            .find_map(|word| word_violation(name, word, line, dirs))
        {
            return Some(v);
        }
        call_names_place(self.args, Some(&effects.read), line, dirs).then(|| {
            line.finding(format!(
                "`{name}` is given `{option}`, an option the guard does not read, with {}, where it can place a {noun} it does not name",
                line.kind.places()
            ))
        })
    }

    fn places(
        &self,
        places: &super::unresolved::Places,
        effects: &super::unresolved::WriterEffects,
    ) -> Option<Violation> {
        let shift = Shift {
            dirs: &places.dirs,
            order: places.order,
            unlisted: effects.read.unknown.is_some(),
            dest: effects.copy.as_ref().and_then(|c| c.dest.as_deref()),
        };
        placement_violation(self.name, self.args, self.line, self.dirs, &shift)
    }
}

/// The folders a symbolic link made at `dest` can be in, from which the
/// kernel reads its relative text: `dest` whatever it is now, since an
/// earlier command on the line may make it a folder, unless `-T` makes it
/// the link itself, and the folder that holds it.
fn link_folders(dest: &str, whole: bool, line: &Line<'_>, dirs: &[PathBuf]) -> Vec<PathBuf> {
    dirs.iter()
        .filter_map(|d| line.expand(dest, d))
        .flat_map(|path| {
            let folder = (!whole).then(|| path.clone());
            folder
                .into_iter()
                .chain(path.parent().map(Path::to_path_buf))
        })
        .collect()
}

/// A copy, link or move judged as a whole: the destination and each
/// source's landing place are judged; a moved or hard-linked startup file
/// refuses (a later write through the new name edits it); a tree copied or
/// moved into the home or a startup directory refuses where it can carry a
/// startup file; a source that is only read stays allowed
/// (`cp ~/.bashrc ./backup`).
fn copy_judgment(
    name: &str,
    copy: &super::unresolved::CopyRead,
    dest: &str,
    line: &Line<'_>,
    dirs: &[PathBuf],
) -> Option<Violation> {
    let (noun, nouns) = (line.noun(), line.kind.nouns());
    let sources = &copy.sources;
    let flagged = |names: &[&str]| copy.flags.iter().any(|f| names.contains(&f.as_str()));
    let recursive = name == "ditto" || flagged(&["-r", "-R", "-a", "--recursive", "--archive"]);
    let moves = name == "mv";
    let links =
        name == "ln" || (name == "cp" && flagged(&["-s", "-l", "--symbolic-link", "--link"]));
    // For saved state, relative symbolic link text is read from the folder
    // the link is made in, as the kernel reads it: the destination when it
    // may be a folder whatever it is now, unless `-T` makes it the link
    // itself, and the folder that holds it.
    let symbolic_from_its_folder =
        line.kind == Kind::SavedState && name == "ln" && flagged(&["-s", "--symbolic"]);
    let text_folders = if symbolic_from_its_folder {
        link_folders(dest, flagged(&["-T", "--no-target-directory"]), line, dirs)
    } else {
        Vec::new()
    };
    let dest_judged = line.judge(dest, dirs);
    match &dest_judged {
        Judged::Class(label) => {
            return Some(line.finding(format!("`{name}` writes the {noun} `{label}`")))
        }
        Judged::Unresolved(w) => {
            if let Some(why) = line.unresolved_near_class(w, dirs) {
                return Some(line.finding(format!(
                    "`{name}` writes to `{w}`, which the guard cannot resolve, and {why}"
                )));
            }
        }
        Judged::Placement(_) | Judged::Ordinary => {}
    }
    for source in sources {
        if moves || links {
            if let Some(v) = word_violation(name, source, line, dirs) {
                return Some(v);
            }
        }
        if symbolic_from_its_folder && !source.starts_with(['/', '~', '$']) {
            if let Some(v) = word_violation(name, source, line, &text_folders) {
                return Some(v);
            }
        }
        // Kept strict: a destination whose type cannot be read may be a
        // directory, so the landing place is judged too.
        let existing_dir = dirs
            .iter()
            .filter_map(|d| line.expand(dest, d))
            .any(|p| crate::absence::is_kind(&p, true) != Some(false));
        let base = Path::new(source.trim_end_matches('/'))
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // Into any existing directory, the file lands at its base name
        // there, which can be a link to a startup file (`out/x -> ~/.zshrc`).
        if existing_dir && !base.is_empty() {
            let landing = format!("{}/{base}", dest.trim_end_matches('/'));
            if let Judged::Class(label) = line.judge(&landing, dirs) {
                return Some(line.finding(format!(
                    "`{name}` places `{source}` at the {noun} `{label}`"
                )));
            }
        }
        let Judged::Placement(dest_dir) = &dest_judged else {
            continue;
        };
        // A tree the command may carry: a recursive copy, or a move.
        let tree = recursive || moves;
        let contents = !moves
            && (name == "ditto"
                || (recursive
                    && (source.ends_with('/') || source.ends_with("/.") || source == ".")));
        if contents {
            return Some(line.finding(format!(
                "`{name}` copies the contents of `{source}` into `{dest_dir}`, where {nouns} live"
            )));
        }
        if tree && !existing_dir {
            return Some(line.finding(format!(
                "`{name}` puts the tree `{source}` at `{dest_dir}`, above {nouns}"
            )));
        }
        if base.is_empty() || !existing_dir {
            continue;
        }
        let landing = format!("{}/{base}", dest.trim_end_matches('/'));
        match line.judge(&landing, dirs) {
            Judged::Class(label) => {
                return Some(line.finding(format!(
                    "`{name}` places `{source}` at the {noun} `{label}`"
                )))
            }
            Judged::Placement(p) if tree => {
                return Some(line.finding(format!(
                    "`{name}` puts the tree `{source}` at `{p}`, above {nouns}"
                )))
            }
            _ => {}
        }
    }
    None
}

/// A program that can write files it does not name, given or run in the
/// home, `/etc` or a startup directory.
fn placing_violation(
    name: &str,
    args: &[String],
    line: &Line<'_>,
    dirs: &[PathBuf],
) -> Option<Violation> {
    let placing = PLACING.contains(&name)
        || (name == "find" && !reads_only(name, args))
        || matches!(name, "xargs" | "parallel");
    if !placing || COPIERS.contains(&name) {
        return None;
    }
    let shifts = match placing_dirs(name, args) {
        Ok(shifts) => shifts?,
        // A placing program whose options the guard does not read could be
        // told to place into a directory the call names (review round 19).
        Err(()) if call_names_place(args, None, line, dirs) => {
            return Some(line.finding(format!(
                "`{name}` puts files where its options say, the guard does not read its options, and the call names {}",
                line.kind.places()
            )));
        }
        Err(()) => Vec::new(),
    };
    let order = if name == "git" {
        super::unresolved::DirOrder::Sequential
    } else {
        super::unresolved::DirOrder::Last
    };
    let shift = Shift {
        dirs: &shifts,
        order,
        unlisted: false,
        dest: None,
    };
    placement_violation(name, args, line, dirs, &shift)
}

/// How a placing call moves from where it runs: its directory options, the
/// order it applies them in, whether an unlisted option leaves them
/// unsure, and a copy's destination (rsync's directories are relative to
/// it).
struct Shift<'a> {
    dirs: &'a [String],
    order: super::unresolved::DirOrder,
    unlisted: bool,
    dest: Option<&'a str>,
}

/// Whether the line spells the home or `/etc` anywhere, for a call whose
/// directory the guard cannot tell.
fn line_spells_place(line: &Line<'_>) -> bool {
    tilde_names_a_home(line.text)
        || ["$HOME", "${HOME}", "$ZDOTDIR", "${ZDOTDIR}", "/etc"]
            .iter()
            .any(|marker| line.text.contains(marker))
        || line
            .env
            .home
            .as_deref()
            .is_some_and(|h| line.text.contains(&shown(h)))
}

/// Where a placing call puts files it does not name, judged: the
/// directories its options give, folded in the program's order, and where
/// it runs when an unlisted option leaves the directory unsure.
fn placement_violation(
    name: &str,
    args: &[String],
    line: &Line<'_>,
    dirs: &[PathBuf],
    shift: &Shift<'_>,
) -> Option<Violation> {
    let noun = line.noun();
    let mut unknown = line.unknown.is_some();
    let placed = placed_dirs(line, dirs, shift, &mut unknown);
    let placed = placed.as_slice();
    for word in args {
        let value = value_of(word);
        if !path_like(value) {
            continue;
        }
        if let Judged::Placement(dir) = line.judge(value, placed) {
            let holds = line.holds(Path::new(&dir));
            return Some(line.finding(format!(
                "`{name}` writes into `{dir}`,{holds} where it can place a {noun} it does not name"
            )));
        }
    }
    for dir in placed {
        if let Some(p) = line.class.placement(dir) {
            let holds = line.holds(dir);
            return Some(line.finding(format!(
                "`{name}` runs in `{p}`,{holds} where it can place a {noun} it does not name"
            )));
        }
    }
    if unknown && (line_spells_place(line) || call_names_place(args, None, line, dirs)) {
        return Some(line.finding(format!(
            "`{name}` runs where the guard cannot tell the directory, on a line that names {}",
            line.kind.line_places()
        )));
    }
    None
}

/// Whether a placing call names the home, `/etc` or a startup directory:
/// an argument or option value that expands to one, or that spells the
/// home, `$ZDOTDIR` or `/etc` anywhere in it, such as inside a rename
/// pattern (`-s ",^,${HOME}/,"`). Only this call's words count, so a home
/// file another command on the line reads does not (review round 21).
fn call_names_place(
    args: &[String],
    read: Option<&super::unresolved::WriterRead>,
    line: &Line<'_>,
    dirs: &[PathBuf],
) -> bool {
    let home = line.env.home.as_deref().map(shown);
    let spells = |word: &str| {
        tilde_names_a_home(word)
            || ["$HOME", "${HOME}", "$ZDOTDIR", "${ZDOTDIR}", "/etc"]
                .iter()
                .any(|marker| word.contains(marker))
            || home.as_deref().is_some_and(|h| word.contains(h))
    };
    let words: Vec<&str> = args
        .iter()
        .flat_map(|word| attached_values(word))
        .chain(
            read.iter()
                .flat_map(|r| r.values.iter().map(|(_, v)| v.as_str())),
        )
        .collect();
    words.iter().any(|word| spells(word))
        || words.iter().filter(|word| path_like(word)).any(|word| {
            dirs.iter().any(|d| {
                line.expand(word, d)
                    .is_some_and(|path| line.class.placement(&path).is_some())
            })
        })
}

/// The directories a placing call can put files into, in the program's
/// own order (review round 21): tar and git apply each `-C` in turn from
/// where the last one left; rsync's backup, partial and temporary
/// directories are each their own place, relative to the destination when
/// relative; the others keep the last directory given. The option
/// variables come before the command line ([`super::unresolved::writer_read`]),
/// so a command-line directory is the one that holds. With an unlisted
/// option the directory read may not be the one used, so where the call
/// runs is judged too. `unknown` is set when a directory cannot be
/// expanded.
fn placed_dirs(
    line: &Line<'_>,
    dirs: &[PathBuf],
    shift: &Shift<'_>,
    unknown: &mut bool,
) -> Vec<PathBuf> {
    use super::unresolved::DirOrder;
    let shifts = shift.dirs;
    let mut expand = |dir: &str, from: &[PathBuf]| -> Vec<PathBuf> {
        from.iter()
            .filter_map(|d| {
                let moved = line.expand(dir, d);
                *unknown |= moved.is_none();
                moved
            })
            .collect()
    };
    let mut placed = match shift.order {
        DirOrder::Sequential => shifts
            .iter()
            .fold(dirs.to_vec(), |from, dir| expand(dir, &from)),
        DirOrder::Each => {
            let mut bases = dirs.to_vec();
            if let Some(dest) = shift.dest {
                bases.extend(dirs.iter().filter_map(|d| line.expand(dest, d)));
            }
            shifts.iter().flat_map(|dir| expand(dir, &bases)).collect()
        }
        DirOrder::Last => match shifts.last() {
            Some(dir) => expand(dir, dirs),
            None => dirs.to_vec(),
        },
    };
    if shift.unlisted && !shifts.is_empty() {
        placed.extend(dirs.iter().cloned());
    }
    placed
}

/// The words an argument can name a path by: the word, the value of a
/// `--name=value` option, and the rest of a short option cluster after
/// each letter (`-o$HOME`, `-xC~`), so an attached value is read for a
/// program whose options the guard does not know.
fn attached_values(word: &str) -> Vec<&str> {
    let mut words = vec![value_of(word)];
    if word.starts_with('-') && !word.starts_with("--") {
        words.extend(
            word.char_indices()
                .skip(2)
                .map(|(at, _)| &word[at..])
                .filter(|rest| rest.starts_with(['/', '~', '$', '.'])),
        );
    }
    words
}

/// The directories, relative to the working directory and applied in
/// order, where a placing call puts files it does not name, or `None`
/// when the call places none there: a git subcommand that keeps the
/// working tree, a tar that does not extract, a download to a named file,
/// a copy into its named destination. An empty list means the working
/// directory itself. A path the call names is judged word by word either
/// way. A writer's directories come from the scan its option table drives,
/// clustered letters, a dashless tar key and the variables it reads as
/// options included ([`super::unresolved::writer_read`], review round 19);
/// so do tar's mode, curl's remote name and wget's named output (review
/// round 20). `Err` marks a placing program with no table entry, whose
/// options the guard does not read.
/// Whether `args` is a proven `patch --dry-run` invocation that writes no
/// output or reject file and has no unresolved option words (TSK-1621 AC-13).
/// Uses a strict allowlist for long options so GNU getopt abbreviations
/// (`--out=`, `--rej=`) and `--global-reject-file` fail closed.
fn patch_dry_run(args: &[String]) -> bool {
    const SAFE_LONG_FLAGS: &[&str] = &[
        "--dry-run",
        "--forward",
        "--reverse",
        "--silent",
        "--quiet",
        "--verbose",
        "--unified",
        "--context",
        "--normal",
        "--force",
        "--batch",
        "--no-backup-if-mismatch",
        "--backup-if-mismatch",
        "--posix",
        "--ignore-whitespace",
        "--merge",
        "--remove-empty-files",
        "--set-time",
        "--set-utc",
        "--binary",
        "--backup",
    ];
    const SAFE_LONG_VALUED: &[&str] = &[
        "--directory",
        "--input",
        "--strip",
        "--fuzz",
        "--prefix",
        "--basename-prefix",
        "--suffix",
        "--version-control",
        "--read-only",
        "--quoting-style",
    ];
    let mut dry_run = false;
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "--" {
            break;
        }
        if arg.contains(['$', '`', '\u{1}', '\u{2}']) {
            return false;
        }
        if arg.starts_with("--") {
            let (name, has_eq) = match arg.split_once('=') {
                Some((n, _)) => (n, true),
                None => (arg.as_str(), false),
            };
            if name == "--dry-run" && !has_eq {
                dry_run = true;
            } else if SAFE_LONG_FLAGS.contains(&name) && !has_eq {
                // Safe no-value flag.
            } else if SAFE_LONG_VALUED.contains(&name) {
                if !has_eq {
                    skip_next = true;
                }
            } else {
                return false;
            }
        } else if let Some(cluster) = arg.strip_prefix('-').filter(|s| !s.is_empty()) {
            let mut chars = cluster.chars();
            while let Some(ch) = chars.next() {
                if matches!(ch, 'o' | 'r' | 'e') {
                    return false;
                }
                if matches!(ch, 'd' | 'i' | 'p' | 'F' | 'B' | 'Y' | 'z' | 'V') {
                    if chars.as_str().is_empty() {
                        skip_next = true;
                    }
                    break;
                }
            }
        }
    }
    dry_run && !skip_next
}

fn placing_dirs(name: &str, args: &[String]) -> Result<Option<Vec<String>>, ()> {
    Ok(match name {
        "git" => {
            if git_subcommand(args).is_some_and(|(sub, _)| GIT_KEEPS_WORKTREE.contains(&sub)) {
                return Ok(None);
            }
            Some(git_dirs(args).into_iter().map(str::to_string).collect())
        }
        "patch" if patch_dry_run(args) => return Ok(None),
        // A placing program with no writer entry: its options are not read.
        _ if PLACING.contains(&name) => return Err(()),
        // `find`, `xargs` and `parallel` place in the working directory.
        _ => Some(Vec::new()),
    })
}

/// The class entry a native edit targets, for edit-guard.
#[must_use]
pub fn class_target(path: &Path, env: &StartupEnv) -> Option<String> {
    Class::new(env).target(path)
}

/// The saved shell state's removals, copies, moves, extractions and writes,
/// judged in a pass of their own after every other finding (TSK-1461).
#[path = "saved_state.rs"]
pub(crate) mod saved_state;

#[cfg(test)]
#[path = "startup_tests.rs"]
mod tests;
