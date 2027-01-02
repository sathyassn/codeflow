//! Structural tests for the Codex configuration shipped to consuming repos.
//! The config is product behavior: it must select the guarded permission
//! profile without a legacy sandbox override, enable public research and local
//! verification, protect secret material, and route escalations through the
//! automatic reviewer.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn parse(path: &Path) -> toml::Value {
    let text =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    toml::from_str(&text).unwrap_or_else(|e| panic!("{} is not valid TOML: {e}", path.display()))
}

fn shipped_config() -> toml::Value {
    parse(&root().join("assets/base/codex/config.toml"))
}

fn cf_guard<'a>(cfg: &'a toml::Value, table: &str) -> &'a toml::value::Table {
    cfg.get("permissions")
        .and_then(|p| p.get("cf-guard"))
        .and_then(|g| g.get(table))
        .and_then(toml::Value::as_table)
        .unwrap_or_else(|| panic!("[permissions.cf-guard.{table}] table exists"))
}

#[test]
fn guarded_profile_is_the_only_sandbox_configuration() {
    let cfg = shipped_config();
    assert_eq!(cfg["default_permissions"].as_str(), Some("cf-guard"));
    assert!(
        cfg.get("sandbox_mode").is_none(),
        "legacy sandbox_mode shadows named permission profiles"
    );
    assert!(
        cfg.get("sandbox_workspace_write").is_none(),
        "legacy sandbox_workspace_write must not compete with cf-guard"
    );

    let profile = cfg["permissions"]["cf-guard"]
        .as_table()
        .expect("[permissions.cf-guard] profile exists");
    assert_eq!(profile["extends"].as_str(), Some(":workspace"));
}

#[test]
fn autonomy_and_automatic_review_are_enabled() {
    let cfg = shipped_config();
    assert_eq!(cfg["approval_policy"].as_str(), Some("never"));
    assert_eq!(cfg["approvals_reviewer"].as_str(), Some("auto_review"));
    assert_eq!(cfg["web_search"].as_str(), Some("live"));
    assert!(
        cfg.get("model_reasoning_effort").is_none(),
        "effort is each person's setting; seat launches pass their own (TSK-1028)"
    );
    assert_eq!(cfg["features"]["hooks"].as_bool(), Some(true));
    assert_eq!(
        cfg["shell_environment_policy"]["ignore_default_excludes"].as_bool(),
        Some(false),
        "the built-in KEY/SECRET/TOKEN environment scrub must stay enabled"
    );
}

#[test]
fn network_allows_public_research_and_exact_loopback_only() {
    let cfg = shipped_config();
    let network = cf_guard(&cfg, "network");
    assert_eq!(network["enabled"].as_bool(), Some(true));
    assert_eq!(
        network["mode"].as_str(),
        Some("full"),
        "full subprocess access for public research and tool traffic is intentional"
    );
    assert_eq!(network["allow_local_binding"].as_bool(), Some(false));
    assert_eq!(network["allow_upstream_proxy"].as_bool(), Some(false));
    for key in [
        "dangerously_allow_non_loopback_proxy",
        "dangerously_allow_all_unix_sockets",
    ] {
        assert_eq!(network[key].as_bool(), Some(false), "{key} must stay off");
    }

    let domains = network["domains"]
        .as_table()
        .expect("[permissions.cf-guard.network.domains] table exists");
    for host in ["*", "localhost", "127.0.0.1", "::1"] {
        assert_eq!(
            domains[host].as_str(),
            Some("allow"),
            "network rule missing {host}"
        );
    }
}

#[test]
fn cf_guard_denies_pure_secret_stores_and_workspace_env_files() {
    let cfg = shipped_config();
    let fs = cf_guard(&cfg, "filesystem");
    assert_eq!(fs["glob_scan_max_depth"].as_integer(), Some(6));
    for key in [
        "~/.ssh/**",
        "~/.aws/**",
        "~/.gnupg/**",
        "~/.netrc",
        "~/.codex/auth.json",
    ] {
        assert_eq!(fs[key].as_str(), Some("deny"), "missing deny for {key}");
    }

    let workspace = fs[":workspace_roots"]
        .as_table()
        .expect("workspace-relative filesystem table exists");
    for key in [
        ".env",
        ".env.*",
        "*.pem",
        "*.key",
        "*.p12",
        "*.pfx",
        ".netrc",
        "id_rsa*",
        "id_ed25519*",
    ] {
        assert_eq!(
            workspace[key].as_str(),
            Some("deny"),
            "missing workspace deny for {key}"
        );
    }
}

/// TSK-190 AC-1: a wildcard in a directory component of a workspace deny
/// (`**/.env`, `*/.env`) makes Codex 0.159.1 deny unlinking the directories
/// it could match, so a seat cannot `rmdir`, rename or `cargo build`. The
/// secret denies stay at the workspace root only.
#[test]
fn cf_guard_workspace_denies_keep_directory_deletes() {
    let cfg = shipped_config();
    for profile in ["cf-guard", "cf-builder"] {
        let Some(workspace) = cfg["permissions"][profile]
            .get("filesystem")
            .and_then(|fs| fs.get(":workspace_roots"))
            .and_then(toml::Value::as_table)
        else {
            continue;
        };
        for key in workspace.keys() {
            let dirs = key.rsplit_once('/').map_or("", |(dirs, _)| dirs);
            assert!(
                !dirs.contains(['*', '?', '[']),
                "{profile} workspace entry {key:?} has a wildcard directory; it blocks directory deletes"
            );
        }
    }
}

/// TSK-190 AC-2: the launch text follows ADR-0075 D1 and D2. A builder runs
/// the `cf-builder` profile (D1 as amended on 2026-10-05, TSK-242); a
/// reviewer runs `never` with no `--sandbox` flag, so the project's
/// `cf-guard` profile applies.
/// TSK-213 (ADR-0077): the flags have one home, the transport rule's posture
/// table, which cf-herdr and the orchestrator cite.
#[test]
fn codex_launch_text_follows_the_builder_and_reviewer_decisions() {
    let transport =
        "assets/base/agents/skills/cf-model-orchestrator/resources/routing/transport.md";
    for relative in [
        transport,
        "assets/base/agents/skills/cf-herdr/SKILL.md",
        "assets/base/agents/skills/cf-model-orchestrator/SKILL.md",
    ] {
        let text = std::fs::read_to_string(root().join(relative)).expect("read skill");
        let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let required: &[&str] = if relative == transport {
            &[
                "`--ask-for-approval never -c 'permissions.cf-builder.description=\"CodeFlow builder seat\"' -c 'permissions.cf-builder.filesystem={\"~/.codeflow/locks\"=\"write\"}' -c permissions.cf-builder.network.allow_local_binding=false -c default_permissions=\"cf-builder\"`, no `--sandbox` flag",
                "The Codex builder posture is ADR-0075 D1 as amended on 2026-10-05",
                "`--ask-for-approval never`, no `--sandbox` flag, so the project's `cf-guard` profile applies",
            ]
        } else {
            &["routing/transport.md"]
        };
        for required in required {
            assert!(
                normalized.contains(required),
                "{relative} lost launch text: {required}"
            );
        }
        for retired in [
            "--sandbox workspace-write",
            "--ask-for-approval on-request",
            "danger-full-access",
        ] {
            assert!(
                !normalized.contains(retired),
                "{relative} still names the retired reviewer launch {retired}"
            );
        }
    }
}

/// TSK-1690 AC-3: every Codex launch line sets `TMPDIR` to a folder of the
/// seat's own on disk, outside `/tmp`, since `cf-guard` makes `/tmp` read
/// only. The posture table carries it in both columns, and the Herdr launch
/// runbook creates the folder and exports it in the seat's pane.
#[test]
fn codex_launch_sets_tmpdir_outside_slash_tmp() {
    let folder = "$HOME/.cache/codeflow/seat-tmp/";
    assert!(!folder.starts_with("/tmp") && !folder.starts_with("/private/tmp"));
    let transport = std::fs::read_to_string(
        root()
            .join("assets/base/agents/skills/cf-model-orchestrator/resources/routing/transport.md"),
    )
    .unwrap();
    let row = transport
        .lines()
        .find(|line| line.starts_with("| Codex |") && line.contains("--ask-for-approval"))
        .expect("transport.md has a Codex posture row");
    let setting = format!(
        "`TMPDIR=\"{folder}<seat>\"` in the seat's environment, then `--ask-for-approval never"
    );
    assert_eq!(
        row.matches(&setting).count(),
        2,
        "both Codex launch columns set TMPDIR before the flags"
    );
    let normalized = transport.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        normalized.contains("outside `/tmp` and outside any checkout"),
        "transport.md lost the TMPDIR posture"
    );

    let herdr = std::fs::read_to_string(root().join("assets/base/agents/skills/cf-herdr/SKILL.md"))
        .unwrap();
    let seat = "cf-<repo>-<work>-<k><nn>";
    assert!(
        herdr.contains(&format!(
            "mkdir -p -m 700 \"{folder}{seat}\" && chmod 700 \"{folder}{seat}\" && export TMPDIR=\"{folder}{seat}\""
        )),
        "the Herdr launch runbook does not set the Codex seat's TMPDIR"
    );

    let cfg = shipped_config();
    assert_eq!(
        cf_guard(&cfg, "filesystem")
            .get(":slash_tmp")
            .and_then(toml::Value::as_str),
        Some("read")
    );
}

/// The shell state a harness saves for its later commands is read only in
/// `cf-guard`, named here by hand and not from the action table.
#[test]
fn cf_guard_keeps_the_saved_shell_state_read_only() {
    let cfg = shipped_config();
    let fs = cf_guard(&cfg, "filesystem");
    for path in [
        "~/.claude/session-env",
        "~/.claude/shell-snapshots",
        "~/.codex/shell_snapshots",
        "~/.config/herdr-core/templates",
        "~/AppData/Roaming/herdr-core/templates",
    ] {
        assert_eq!(
            fs.get(path).and_then(toml::Value::as_str),
            Some("read"),
            "cf-guard leaves {path} writable"
        );
    }
}

/// TSK-242: every shell startup path, saved shell state path (TSK-1461) and
/// default git configuration path in the action table is read only in
/// `cf-guard`, which `cf-builder` extends
/// without reopening any of them, and the workspace root's `.envrc` is read
/// only.
#[test]
fn cf_guard_and_cf_builder_keep_shell_startup_files_read_only() {
    let cfg = shipped_config();
    let fs = cf_guard(&cfg, "filesystem");
    let actions = codeflow_core::security::actions::table();
    let table = &actions.startup_paths;
    let expected: Vec<String> = [table, &actions.saved_state_paths, &actions.git_config_paths]
        .iter()
        .flat_map(|class| {
            class
                .home
                .iter()
                .map(|e| format!("~/{}", e.trim_end_matches('/')))
                .chain(
                    class
                        .absolute
                        .iter()
                        .map(|e| e.trim_end_matches('/').to_string()),
                )
        })
        .collect();
    assert!(expected.iter().any(|p| p.ends_with("etc/gitconfig")));
    for path in &expected {
        assert_eq!(
            fs.get(path).and_then(toml::Value::as_str),
            Some("read"),
            "cf-guard leaves {path} writable"
        );
    }
    let roots = fs[":workspace_roots"].as_table().unwrap();
    for name in &table.anywhere {
        assert_eq!(
            roots.get(name).and_then(toml::Value::as_str),
            Some("read"),
            "{name}"
        );
    }
    let builder = cfg["permissions"]["cf-builder"].as_table().unwrap();
    assert_eq!(builder["extends"].as_str(), Some("cf-guard"));
    let builder_fs = builder["filesystem"].as_table().unwrap();
    for (key, value) in builder_fs {
        if let Some(table) = value.as_table() {
            for (path, mode) in table {
                assert!(
                    mode.as_str() != Some("write") || !expected.contains(path),
                    "cf-builder reopens {key}.{path}"
                );
            }
        } else {
            assert!(!expected.contains(key), "cf-builder sets {key}");
        }
    }
}

#[test]
fn cf_guard_preserves_authenticated_tool_carveouts() {
    let cfg = shipped_config();
    let fs = cf_guard(&cfg, "filesystem");
    for carveout in ["~/.config/gh", "~/.config/gh/**", "~/.docker/config.json"] {
        assert!(
            !fs.contains_key(carveout),
            "cf-guard must not deny {carveout:?}; the authenticated tool reads it"
        );
    }
}

#[test]
fn dogfood_codex_config_matches_the_shipped_posture() {
    let shipped = shipped_config();
    let dogfood = parse(&root().join(".codex/config.toml"));
    for key in [
        "approval_policy",
        "approvals_reviewer",
        "web_search",
        "default_permissions",
        "model_reasoning_effort",
        "features",
        "permissions",
    ] {
        assert_eq!(
            dogfood.get(key),
            shipped.get(key),
            "dogfood Codex config drifted at {key}"
        );
    }
    assert!(dogfood.get("sandbox_mode").is_none());
}

#[test]
fn customization_distinguishes_technical_permissions_from_task_authority() {
    let cfg = shipped_config();
    assert_eq!(cfg["approval_policy"].as_str(), Some("never"));

    let customize =
        std::fs::read_to_string(root().join("assets/base/agents/skills/cf-customize/SKILL.md"))
            .expect("read cf-customize");
    let normalized = customize.split_whitespace().collect::<Vec<_>>().join(" ");
    for required in [
        "without prompts inside the operating system's sandbox under the `cf-builder` profile",
        "guards, hooks, and CI remain floors, not task authority",
        "settings alone neither authorize external communication nor protect arbitrary PII/public queries",
        "operator authority in the authenticated conversation without a global mode change",
        "approval never waives an agent-blocked floor",
        "missing required hard control withholds that risky lane, not safe work",
        "durability pushes (backup, not merge)",
    ] {
        assert!(
            normalized.contains(required),
            "customization lost permission/authority distinction: {required}"
        );
    }
}

/// TSK-1003: Codex 0.163 and later load config at TUI startup without the
/// project file, so the builder launch passes the profile's description as
/// an override before selecting it. The launch text carries exactly the
/// overrides `codeflow doctor --preflight` probes, and the shipped profile's
/// description is the same value, so the session merge changes nothing.
#[test]
fn codex_builder_launch_carries_the_probed_overrides() {
    let transport = std::fs::read_to_string(
        root()
            .join("assets/base/agents/skills/cf-model-orchestrator/resources/routing/transport.md"),
    )
    .unwrap();
    let [description, grants, network, select] = codeflow_core::doctor::CODEX_BUILDER_OVERRIDES;
    assert!(
        transport.contains(&format!(
            "-c '{description}' -c '{grants}' -c {network} -c {select}`"
        )),
        "transport.md launch differs from the probed overrides"
    );
    let cfg = shipped_config();
    let builder = cfg["permissions"]["cf-builder"].as_table().unwrap();
    let value = description
        .strip_prefix("permissions.cf-builder.description=")
        .unwrap()
        .trim_matches('"');
    assert_eq!(builder["description"].as_str(), Some(value));
}

/// TSK-337: the launch's filesystem override names exactly the shipped
/// profile's home grants, so a main checkout whose profile predates them
/// still gets them, and the override can never widen the profile.
#[test]
fn the_launch_grant_override_equals_the_shipped_home_grants() {
    let [_, grants, _, _] = codeflow_core::doctor::CODEX_BUILDER_OVERRIDES;
    let (key, value) = grants.split_once('=').unwrap();
    assert_eq!(key, "permissions.cf-builder.filesystem");
    let parsed: toml::Table = format!("x = {value}").parse().unwrap();
    let overridden = parsed["x"].as_table().unwrap();
    let cfg = shipped_config();
    let shipped: toml::value::Table = cfg["permissions"]["cf-builder"]["filesystem"]
        .as_table()
        .unwrap()
        .iter()
        .filter(|(key, _)| !key.starts_with(':'))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    assert_eq!(overridden, &shipped);
}

/// TSK-337: a builder seat refuses private, link-local and metadata
/// destinations as a review seat does. Codex skips the proxy's
/// private-network checks when local binding is on, so `cf-builder` keeps it
/// off and otherwise matches `cf-guard`'s network table, and the launch
/// override carries the same value for a main checkout whose older table had
/// it on.
#[test]
fn cf_builder_network_refuses_private_destinations_like_cf_guard() {
    let cfg = shipped_config();
    let builder = cfg["permissions"]["cf-builder"]["network"]
        .as_table()
        .expect("[permissions.cf-builder.network] table exists");
    assert_eq!(builder["allow_local_binding"].as_bool(), Some(false));
    assert_eq!(builder, cf_guard(&cfg, "network"));
    let [_, _, network, _] = codeflow_core::doctor::CODEX_BUILDER_OVERRIDES;
    let (key, value) = network.split_once('=').unwrap();
    assert_eq!(key, "permissions.cf-builder.network.allow_local_binding");
    assert_eq!(
        Some(value.parse::<bool>().unwrap()),
        builder["allow_local_binding"].as_bool()
    );
}

/// TSK-1003, TSK-337: the builder writes `~/.codeflow/locks` for `codeflow
/// reserve` and quick-mode heavy targets, and nothing else under the home
/// folder; `~/.codeflow/gate-runs` stays unwritable, since full gates and
/// their evidence stay with the primary; `cf-guard` writes neither.
#[test]
fn cf_builder_home_writes_are_only_the_lock_folder() {
    let cfg = shipped_config();
    let fs = cfg["permissions"]["cf-builder"]["filesystem"]
        .as_table()
        .unwrap();
    let mut writes: Vec<&str> = fs
        .iter()
        .filter(|(key, value)| !key.starts_with(':') && value.as_str() == Some("write"))
        .map(|(key, _)| key.as_str())
        .collect();
    writes.sort_unstable();
    assert_eq!(writes, ["~/.codeflow/locks"]);
    assert!(
        !fs.keys().any(|key| key.contains("gate-runs")),
        "cf-builder names the gate evidence folder"
    );
    // `cf-guard` keeps `~/.codeflow/authority` read-only (TSK-397 H-5);
    // it grants no write under the CodeFlow home.
    let guard = cf_guard(&cfg, "filesystem");
    assert!(
        !guard
            .iter()
            .any(|(key, value)| key.starts_with("~/.codeflow") && value.as_str() == Some("write")),
        "cf-guard grants a CodeFlow home folder"
    );
    let roots = fs[":workspace_roots"].as_table().unwrap();
    assert_eq!(roots[".git"].as_str(), Some("write"));
    assert_eq!(roots[".git/hooks"].as_str(), Some("read"));
    assert_eq!(roots[".git/config"].as_str(), Some("read"));
}
