//! The shipped scaffold, embedded via rust-embed (charter §10).
//!
//! Debug builds read `assets/` from disk (rust-embed's default) for instant
//! scaffold iteration; release builds embed the bytes, keeping init offline,
//! instant, and version-locked: scaffold version ≡ binary version.

use codeflow_core::scaffold::AssetSource;

#[derive(rust_embed::RustEmbed)]
#[folder = "../../assets/"]
#[exclude = "docs-portal/starter/node_modules/**"]
struct Raw;

/// The shared `cf-ui` module embedded straight from `ui/` (no hand-kept copy).
/// Only consumer files are embedded; tests, reference pages, scripts, lock
/// files and `ui/skill/` (the unshipped skill source) are excluded. Debug
/// builds read `ui/` from disk, so only release builds and tests use it.
#[cfg(any(not(debug_assertions), test))]
#[derive(rust_embed::RustEmbed)]
#[folder = "../../ui/"]
#[exclude = "node_modules/**"]
#[exclude = "dist/**"]
#[exclude = "skill/**"]
#[exclude = "parts/reference/**"]
#[exclude = "parts/tests/**"]
#[exclude = "scripts/**"]
#[exclude = "README.md"]
#[exclude = "package-lock.json"]
#[exclude = ".gitignore"]
#[exclude = ".node-version"]
struct RawUi;

/// Paths beneath `ui/` that are never embedded or served (mirrors `RawUi`
/// excludes in debug builds, where assets read directly from disk).
#[cfg(debug_assertions)]
fn is_excluded_ui_path(rel: &str) -> bool {
    const EXCLUDED_PREFIXES: &[&str] = &[
        "node_modules/",
        "dist/",
        "skill/",
        "parts/reference/",
        "parts/tests/",
        "scripts/",
    ];
    const EXCLUDED_FILES: &[&str] = &[
        "node_modules",
        "dist",
        "skill",
        "README.md",
        "package-lock.json",
        ".gitignore",
        ".node-version",
    ];
    EXCLUDED_PREFIXES.iter().any(|p| rel.starts_with(p)) || EXCLUDED_FILES.contains(&rel)
}

/// [`AssetSource`] over the embedded `assets/` and `ui/` trees.
pub struct EmbeddedAssets;

impl AssetSource for EmbeddedAssets {
    fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
        #[cfg(debug_assertions)]
        {
            let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let file = if let Some(rel) = path.strip_prefix("ui/") {
                if is_excluded_ui_path(rel) {
                    return Ok(None);
                }
                repo.join("ui").join(rel)
            } else {
                repo.join("assets").join(path)
            };
            match std::fs::read(file) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            }
        }
        #[cfg(not(debug_assertions))]
        {
            let found = match path.strip_prefix("ui/") {
                Some(rel) => RawUi::get(rel),
                None => Raw::get(path),
            };
            Ok(found.map(|file| file.data.into_owned()))
        }
    }
}

const TEST_TEMPLATE_PREFIX: &str = "base/testing/templates/";

/// Sorted names of test-config templates embedded in this binary.
pub fn test_template_names() -> Vec<String> {
    let mut names: Vec<String> = Raw::iter()
        .filter_map(|path| path.strip_prefix(TEST_TEMPLATE_PREFIX).map(str::to_string))
        .filter(|name| {
            !name.contains('/')
                && std::path::Path::new(name)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        })
        .collect();
    names.sort();
    names
}

/// Read one embedded test-config template by basename.
///
/// # Errors
/// Returns why a present template cannot be read or decoded.
pub fn read_test_template(name: &str) -> Result<Option<String>, String> {
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Ok(None);
    }
    let Some(bytes) = EmbeddedAssets
        .read(&format!("{TEST_TEMPLATE_PREFIX}{name}"))
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|error| format!("cannot decode embedded template {name}: {error}"))
}

#[cfg(test)]
mod tests {

    #[cfg(debug_assertions)]
    #[test]
    fn r16_embedded_debug_read_error_is_not_missing() {
        assert!(super::EmbeddedAssets.read("base").is_err());
    }

    use super::*;

    #[test]
    fn shipped_test_templates_are_embedded_and_sorted() {
        let names = test_template_names();
        assert!(names.len() >= 9, "embedded templates: {names:?}");
        assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
        for name in names {
            let content = read_test_template(&name)
                .expect("listed template is readable")
                .expect("listed template exists");
            let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
            assert_eq!(parsed["schema_version"], "1.0", "template {name}");
        }
    }

    #[test]
    fn embedded_template_read_rejects_paths() {
        for name in ["../minimal.json", "/minimal.json", "x\\minimal.json"] {
            assert!(
                read_test_template(name).unwrap().is_none(),
                "accepted {name}"
            );
        }
    }

    #[test]
    fn embedded_asset_inventory_excludes_portal_dependency_trees() {
        assert!(Raw::iter().all(|path| !path.starts_with("docs-portal/starter/node_modules/")));
    }

    #[test]
    fn embedded_ui_assets_match_ui_manifest_json() {
        let manifest_bytes = EmbeddedAssets
            .read("ui/MANIFEST.json")
            .expect("ui/MANIFEST.json reads")
            .expect("ui/MANIFEST.json is embedded");
        let manifest: serde_json::Value =
            serde_json::from_slice(&manifest_bytes).expect("ui/MANIFEST.json parses");
        let files = manifest["files"]
            .as_object()
            .expect("ui/MANIFEST.json has files map");
        assert!(!files.is_empty());
        for (rel, expected_sha) in files {
            let bytes = EmbeddedAssets
                .read(&format!("ui/{rel}"))
                .unwrap_or_else(|e| panic!("read ui/{rel}: {e}"))
                .unwrap_or_else(|| panic!("ui/{rel} is embedded"));
            assert_eq!(
                codeflow_core::scaffold::sha256_hex(&bytes),
                expected_sha.as_str().unwrap(),
                "embedded sha256 mismatch for ui/{rel}"
            );
        }
    }

    #[test]
    fn embedded_ui_excludes_non_consumer_files() {
        let excluded_prefixes = [
            "node_modules/",
            "dist/",
            "skill/",
            "parts/reference/",
            "parts/tests/",
            "scripts/",
        ];
        let excluded_files = [
            "README.md",
            "package-lock.json",
            ".gitignore",
            ".node-version",
        ];
        for path in RawUi::iter() {
            assert!(
                !excluded_prefixes.iter().any(|p| path.starts_with(p))
                    && !excluded_files.contains(&path.as_ref()),
                "non-consumer ui path leaked into RawUi: {path}"
            );
        }
        assert!(EmbeddedAssets.read("ui/README.md").unwrap().is_none());
        assert!(EmbeddedAssets.read("ui/skill/SKILL.md").unwrap().is_none());
        assert!(EmbeddedAssets
            .read("ui/scripts/look.mjs")
            .unwrap()
            .is_none());
    }
}
