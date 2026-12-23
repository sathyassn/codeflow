#!/usr/bin/env python3
"""Behavior tests for CodeFlow's same-PR release state."""
from __future__ import annotations

import argparse
import contextlib
import importlib.util
import io
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest import mock

SCRIPT = Path(__file__).with_name("release.py")
SPEC = importlib.util.spec_from_file_location("codeflow_release", SCRIPT)
assert SPEC and SPEC.loader
release = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = release
SPEC.loader.exec_module(release)


def built_codeflow() -> Path:
    """The codeflow that reads PR bodies for these tests (release.py takes
    it from CODEFLOW_BIN): the one named there, else this checkout's own
    build, which cargo brings up to date. Never a codeflow found on PATH,
    and never a skip: without the binary the run stops here."""
    named = os.environ.get(release.CODEFLOW_BIN)
    if named:
        path = Path(named)
    else:
        root = SCRIPT.parent.parent
        try:
            subprocess.run(["cargo", "build", "--locked", "-q", "-p", "codeflow-cli"], cwd=root, check=True)
            metadata = subprocess.run(
                ["cargo", "metadata", "--format-version", "1", "--no-deps"],
                cwd=root, check=True, capture_output=True, text=True,
            )
        except (OSError, subprocess.CalledProcessError) as error:
            sys.exit(
                "test_release.py reads PR bodies with the codeflow binary built from this "
                f"checkout, and building it failed: {error}. Build it, or set "
                f"{release.CODEFLOW_BIN} to a codeflow built from this tree."
            )
        target = Path(json.loads(metadata.stdout)["target_directory"])
        path = target / "debug" / ("codeflow.exe" if os.name == "nt" else "codeflow")
    if not path.is_file() or not os.access(path, os.X_OK):
        sys.exit(f"test_release.py: the codeflow binary {path} is not an executable file")
    os.environ[release.CODEFLOW_BIN] = str(path)
    return path


CODEFLOW = built_codeflow()


# The published source archive whose digest the fixture config records.
BOOTSTRAP_ARCHIVE = {"name": "source.tar.gz", "digest": "sha256:" + "a" * 64, "size": 1}


def command(root: Path, *args: str) -> str:
    result = subprocess.run(
        list(args), cwd=root, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True
    )
    return result.stdout.strip()


PUBLISHED_CHANGELOG = "# Changelog\n\n## [2.0.0] - 2026-01-01\n\n- public\n"
# TSK-1772: the same state after the changelog moved to an archive. The old
# file is the archive, and CHANGELOG.md holds 2.0.0 rewritten.
PROJECT = "https://github.com/owner/project"
ARCHIVE = "CHANGELOG-ARCHIVE.md"
STANDARD_PREAMBLE = (
    "# Changelog\n\nWhat changes for users, newest version first.\n\n"
    "Versions up to 2.0.0 are in the [archive](CHANGELOG-ARCHIVE.md), unchanged.\n\n"
)
REWRITTEN = (
    "## [2.0.0] - 2026-01-01\n\nThe first public version.\n\n### Added\n\n"
    f"- You can use it.\n\n[2.0.0]: {PROJECT}/releases/tag/v2.0.0\n"
)
STANDARD_CHANGELOG = STANDARD_PREAMBLE + REWRITTEN


def standard_section(version: str, body: str, *, previous: str = "2.0.0", date: str = "2026-02-02") -> str:
    """One version by the standard: date, summary, `body`, comparison link."""
    return (
        f"## [{version}] - {date}\n\nWhat a user notices.\n\n{body.strip()}\n\n"
        f"[{version}]: {PROJECT}/compare/v{previous}...v{version}\n\n"
    )


def fragment_name(label: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", label.casefold())[:48].strip("-") or "entry"


class Repository:
    """A fixture repository. `carrier` is where `pending` writes pending
    entries: one fragment per entry under changelog.d/ (ADR-0082), or the
    written section of CHANGELOG.md, the carrier `assemble` produces.
    `archived` starts it after the move to an archive (TSK-1772)."""

    def __init__(self, carrier: str = "written", archived: bool = False) -> None:
        self.carrier = carrier
        self.archived = False
        self.temp = tempfile.TemporaryDirectory(prefix="codeflow-release-")
        self.root = Path(self.temp.name)
        command(self.root, "git", "init", "-q", "-b", "main")
        command(self.root, "git", "config", "user.name", "Release Test")
        command(self.root, "git", "config", "user.email", "release@example.invalid")
        self.version = "2.0.0"
        self.write_stamps(self.version)
        self.write("CHANGELOG.md", "# Changelog\n\n## [2.0.0] - 2026-01-01\n\n- public\n")
        self.write("docs/releasing.md", "policy\n")
        self.commit("chore: baseline")
        self.baseline = command(self.root, "git", "rev-parse", "HEAD")
        command(self.root, "git", "tag", "v2.0.0")
        self.config = self.root / ".release/config.json"
        self.host = self.root / "host.json"
        self.write_config()
        self.write_host()
        self.commit("chore: release config")
        if archived:
            self.archive()
            self.commit("docs(changelog): start the archive")
        self.target = command(self.root, "git", "rev-parse", "HEAD")

    def cleanup(self) -> None:
        self.temp.cleanup()

    def load(self) -> dict[str, object]:
        return release.load_config(self.config)

    @property
    def released(self) -> str:
        """CHANGELOG.md without a pending section."""
        return STANDARD_CHANGELOG if self.archived else PUBLISHED_CHANGELOG

    @property
    def original(self) -> Path:
        """The file that holds the published text of 2.0.0."""
        return self.root / (ARCHIVE if self.archived else "CHANGELOG.md")

    def archive(self, text: str = STANDARD_CHANGELOG) -> None:
        """Move CHANGELOG.md to the archive unchanged, write `text` as the new
        CHANGELOG.md, and name the archive in the release configuration."""
        (self.root / ARCHIVE).write_bytes((self.root / "CHANGELOG.md").read_bytes())
        self.write("CHANGELOG.md", text)
        self.name_archive()
        self.archived = True

    def name_archive(self) -> None:
        value = json.loads(self.config.read_text())
        value["changelog"] = {"archive": ARCHIVE, "repository": PROJECT}
        self.write(".release/config.json", json.dumps(value, indent=2) + "\n")

    def write(self, path: str, value: str) -> None:
        destination = self.root / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_text(value, encoding="utf-8")

    def write_stamps(self, version: str) -> None:
        self.write("Cargo.toml", f'[workspace]\nmembers = []\n\n[workspace.package]\nversion = "{version}"\n')
        packages = "".join(
            f'[[package]]\nname = "{name}"\nversion = "{version}"\n'
            for name in ["codeflow-cli", "codeflow-core", "codeflow-present"]
        )
        self.write("Cargo.lock", f"version = 4\n\n{packages}")
        self.write(".codeflow/project.toml", f'scaffold_version = "{version}"\n')
        self.write(".codeflow/manifest.json", json.dumps({"scaffold_version": version}) + "\n")
        marker = f"<!-- codeflow:managed:begin scaffold={version} -->\n"
        self.write("AGENTS.md", marker)
        self.write("CLAUDE.md", marker)

    def write_config(self) -> None:
        value = {
            "schema_version": 2,
            "release_unit": "codeflow",
            "main_branch": "main",
            "bootstrap": {
                "comparison": {
                    "tag": "v2.0.0",
                    "commit": self.baseline,
                    "tree": command(self.root, "git", "rev-parse", "HEAD^{tree}"),
                },
                "published": {
                    "changelog_sha256": release.hashlib.sha256(
                        release.published_snapshot(
                            (self.root / "CHANGELOG.md").read_text(), "2.0.0"
                        ).encode()
                    ).hexdigest(),
                    "version": "2.0.0",
                    "source_commit": self.baseline,
                    "release_target_commit": self.baseline,
                    "source_archive_sha256": "a" * 64,
                },
            },
            "legacy_pending_group": {
                "version": "3.0.0",
                "impact": "major",
                "id": "pre-policy-v3",
            },
            "required_publication_checks": [
                "release state",
                "codeflow gates",
                "windows",
                "secret scan",
                "security review",
            ],
            "watched_contract_paths": ["docs/releasing.md", "assets/**"],
        }
        self.write(".release/config.json", json.dumps(value, indent=2) + "\n")

    def write_host(
        self,
        *,
        tags: dict[str, str] | None = None,
        releases: list[dict[str, object]] | None = None,
    ) -> None:
        bootstrap_release = {
            "tag": "v2.0.0",
            "draft": False,
            "prerelease": False,
            "target": self.baseline,
            "body": "historical bootstrap",
            "assets": [BOOTSTRAP_ARCHIVE],
        }
        self.write(
            "host.json",
            json.dumps(
                {
                    "schema_version": 1,
                    "drafts_visible": True,
                    "tags": tags or {"v2.0.0": self.baseline},
                    "releases": releases if releases is not None else [bootstrap_release],
                }
            ),
        )

    def commit(self, message: str) -> str:
        command(self.root, "git", "add", ".")
        command(self.root, "git", "commit", "-q", "-m", message)
        return command(self.root, "git", "rev-parse", "HEAD")

    def pending(self, version: str, entries: list[tuple[str, ...]]) -> None:
        """Pending entries as (impact, label) or (impact, label, body): each
        is written `- **Label.** body`, identified by its label (R-92). With
        fragments, each entry is its own fragment under `### Changed`, named
        after its label, and the written changelog holds no pending section."""
        if self.carrier == "fragments":
            for old in (self.root / "changelog.d").glob("*.md"):
                old.unlink()
            names: set[str] = set()
            for index, entry in enumerate(entries):
                name = fragment_name(entry[1])
                name = name if name not in names else f"{name}-{index}"
                names.add(name)
                self.fragment(name, [entry])
            self.write("CHANGELOG.md", self.released)
            self.write_stamps(version)
            return
        body = "\n".join(
            f"<!-- codeflow:release-impact {entry[0]} -->\n- **{entry[1]}.**"
            + (f" {entry[2]}" if len(entry) > 2 else "")
            + "\n"
            for entry in entries
        )
        if self.archived:
            text = STANDARD_PREAMBLE + standard_section(version, body) + REWRITTEN
        else:
            text = f"# Changelog\n\n## [{version}]\n\n{body}\n## [2.0.0] - 2026-01-01\n\n- public\n"
        self.write("CHANGELOG.md", text)
        self.write_stamps(version)

    def fragment(self, name: str, entries: list[tuple[str, ...]], kind: str = "Changed") -> str:
        """Write `changelog.d/<name>.md` holding `entries` under one kind
        heading, as (impact, label) or (impact, label, body); return its path."""
        body = "\n\n".join(
            f"<!-- codeflow:release-impact {entry[0]} -->\n- **{entry[1]}.**"
            + (f" {entry[2]}" if len(entry) > 2 else "")
            for entry in entries
        )
        path = f"changelog.d/{name}.md"
        self.write(path, f"### {kind}\n\n{body}\n")
        return path

    def pending_files(self) -> list[Path]:
        """The files that carry the pending entries."""
        if self.carrier == "fragments":
            return sorted((self.root / "changelog.d").glob("*.md"))
        return [self.root / "CHANGELOG.md"]

    def pending_source(self) -> str:
        return "".join(path.read_text() for path in self.pending_files())

    def replace_pending(self, old: str, new: str) -> None:
        """Replace `old` in the one file that carries it."""
        hits = [path for path in self.pending_files() if old in path.read_text()]
        assert len(hits) == 1, (old, hits)
        hits[0].write_text(hits[0].read_text().replace(old, new))

    def args(self, **values: object) -> argparse.Namespace:
        defaults = {
            "root": self.root,
            "config": self.config,
            "host_state": self.host,
            "repository": "",
        }
        defaults.update(values)
        return argparse.Namespace(**defaults)

    @staticmethod
    def body(
        impact: str,
        *,
        breaking: str | None = None,
        contract: str | None = None,
        migration: str | None = "none",
        withdrawal: str = "",
    ) -> str:
        """A Release impact block. With neither Breaking nor the legacy
        Contract given, Breaking follows Impact; None omits a field."""
        if breaking is None and contract is None:
            breaking = "yes" if impact == "major" else "no"
        lines = [
            "## Release impact\n\n",
            "- Unit: codeflow\n",
            f"- Impact: {impact}\n",
            "- Rationale: reviewed fixture.\n",
            "- Evidence: CHANGELOG.md pending entry.\n",
        ]
        if breaking is not None:
            lines.append(f"- Breaking: {breaking}\n")
        if contract is not None:
            lines.append(f"- Contract: {contract}\n")
        if migration is not None:
            lines.append(f"- Migration: {migration}\n")
        lines.append(f"- Withdrawal: {withdrawal}\n")
        return "".join(lines)


class PendingVersionTests(unittest.TestCase):
    def setUp(self) -> None:
        self.repo = Repository()
        self.config = release.load_config(self.repo.config)
        self.baseline = release.Baseline("2.0.0", "v2.0.0", self.repo.baseline, self.repo.baseline)

    def tearDown(self) -> None:
        self.repo.cleanup()

    def expected(self, impacts: list[str]) -> str:
        entries = [(impact, f"{impact} change {index}") for index, impact in enumerate(impacts)]
        highest = max(impacts, key=release.IMPACT_ORDER.get)
        version = release.bump("2.0.0", highest)
        self.repo.pending(version, entries)
        actual, _, _ = release.expected_pending(
            (self.repo.root / "CHANGELOG.md").read_text(), self.baseline, self.config
        )
        return actual

    def test_cumulative_order_independence_and_all_impacts(self) -> None:
        self.assertEqual(self.expected(["patch", "patch"]), "2.0.1")
        self.assertEqual(self.expected(["patch", "minor"]), "2.1.0")
        self.assertEqual(self.expected(["minor", "patch"]), "2.1.0")
        self.assertEqual(self.expected(["major", "patch"]), "3.0.0")
        self.assertEqual(self.expected(["patch", "major"]), "3.0.0")

    def test_no_all_none_requires(self) -> None:
        text = "# Changelog\n\n## [2.0.0] - 2026-01-01\n\n- public\n"
        version, pending, impacts = release.expected_pending(text, self.baseline, self.config)
        self.assertEqual((version, pending, impacts), ("2.0.0", None, []))
        self.repo.pending("2.0.0", [("none", "internal")])
        with self.assertRaisesRegex(release.ReleaseError, "newest-first|none-only"):
            release.expected_pending(
                (self.repo.root / "CHANGELOG.md").read_text(), self.baseline, self.config
            )

    def test_markers_are_adjacent_and_legacy_group_is_bounded(self) -> None:
        backlog = "- backlog"
        digest = release.hashlib.sha256(backlog.encode()).hexdigest()
        self.config["legacy_pending_group"]["sha256"] = digest
        text = (
            "# Changelog\n\n## [3.0.0]\n\n"
            "<!-- codeflow:release-impact minor -->\n- **New guidance.**\n\n"
            f"<!-- codeflow:release-impact major legacy-group=pre-policy-v3 sha256={digest} -->\n"
            f"{backlog}\n<!-- codeflow:legacy-group-end -->\n\n"
            "## [2.0.0] - 2026-01-01\n\n- public\n"
        )
        self.assertEqual(release.expected_pending(text, self.baseline, self.config)[0], "3.0.0")
        with self.assertRaisesRegex(release.ReleaseError, "bounded"):
            release.expected_pending(text.replace("pre-policy-v3", "unbounded"), self.baseline, self.config)

    def test_undated_single_pending_section_only(self) -> None:
        self.repo.pending("2.0.1", [("patch", "fix")])
        text = (self.repo.root / "CHANGELOG.md").read_text().replace("## [2.0.1]", "## [2.0.1] - 2026-02-02")
        with self.assertRaisesRegex(release.ReleaseError, "undated"):
            release.expected_pending(text, self.baseline, self.config)
        text = text.replace("## [2.0.1] - 2026-02-02", "## [2.1.0]\n\n<!-- codeflow:release-impact minor -->\n- **Feature.**\n\n## [2.0.1]")
        with self.assertRaisesRegex(release.ReleaseError, "more than one"):
            release.expected_pending(text, self.baseline, self.config)

    def test_stamp_drift_is_rejected(self) -> None:
        self.repo.pending("2.0.1", [("patch", "fix")])
        self.repo.commit("fix: pending")
        files = {
            path: release.file_at_ref("HEAD", path, cwd=self.repo.root)
            for path in release.VERSION_STAMP_PATHS
        }
        files["Cargo.lock"] = files["Cargo.lock"].replace(b'2.0.1', b'9.9.9', 1)
        with self.assertRaisesRegex(release.ReleaseError, "version stamps"):
            release.validate_version_stamps(files)

    def test_sync_recovers_partial_stamp_write_through_build_and_update(self) -> None:
        self.repo.pending("2.0.1", [("patch", "recover partial update")])
        lock = self.repo.root / "Cargo.lock"
        lock.write_text(lock.read_text().replace('version = "2.0.1"', 'version = "9.9.9"', 1))
        log = self.repo.root / "cargo-calls.log"
        cargo = self.repo.root / "fake-cargo"
        self.repo.write(
            "fake-cargo",
            "#!/bin/sh\n"
            f"printf '%s\\n' \"$*\" >> {log}\n"
            "exit 0\n",
        )
        cargo.chmod(0o755)
        binary = self.repo.root / "target/debug/codeflow"
        binary.parent.mkdir(parents=True)
        self.repo.write(
            "target/debug/codeflow",
            "#!/usr/bin/env python3\n"
            "from pathlib import Path\n"
            "import sys\n"
            "if sys.argv[1:] == ['--version']:\n"
            # The real binary appends its source identity (TSK-203).
            "    print('codeflow 2.0.1 source=0123abcd dirty=false inputs=89ef')\n"
            "elif sys.argv[1:] == ['update']:\n"
            "    path = Path('Cargo.lock')\n"
            "    path.write_text(path.read_text().replace('9.9.9', '2.0.1'))\n"
            "else:\n"
            "    raise SystemExit(2)\n",
        )
        binary.chmod(0o755)
        release.sync(self.repo.args(cargo=str(cargo)))
        self.assertEqual(
            release.validate_version_stamps(
                {path: (self.repo.root / path).read_bytes() for path in release.VERSION_STAMP_PATHS}
            ),
            "2.0.1",
        )
        self.assertEqual(
            log.read_text().splitlines(),
            ["check --workspace", "build --locked -p codeflow-cli"],
        )

    def test_sync_retries_after_an_interrupted_build_without_committing_state(self) -> None:
        self.repo.pending("2.0.1", [("patch", "recover interrupted build")])
        lock = self.repo.root / "Cargo.lock"
        lock.write_text(lock.read_text().replace('version = "2.0.1"', 'version = "9.9.9"', 1))
        before_head = command(self.repo.root, "git", "rev-parse", "HEAD")
        before_changelog = (self.repo.root / "CHANGELOG.md").read_bytes()
        calls = self.repo.root / "cargo-call-count"
        cargo = self.repo.root / "fake-cargo"
        self.repo.write(
            "fake-cargo",
            "#!/bin/sh\n"
            f"count_file={calls}\n"
            "count=0\n"
            "test ! -f \"$count_file\" || count=$(sed -n '1p' \"$count_file\")\n"
            "count=$((count + 1))\n"
            "printf '%s\\n' \"$count\" > \"$count_file\"\n"
            "test \"$count\" -ne 2\n",
        )
        cargo.chmod(0o755)
        binary = self.repo.root / "target/debug/codeflow"
        binary.parent.mkdir(parents=True)
        self.repo.write(
            "target/debug/codeflow",
            "#!/usr/bin/env python3\n"
            "from pathlib import Path\n"
            "import sys\n"
            "if sys.argv[1:] == ['--version']:\n"
            "    print('codeflow 2.0.1')\n"
            "elif sys.argv[1:] == ['update']:\n"
            "    path = Path('Cargo.lock')\n"
            "    path.write_text(path.read_text().replace('9.9.9', '2.0.1'))\n"
            "else:\n"
            "    raise SystemExit(2)\n",
        )
        binary.chmod(0o755)
        with self.assertRaisesRegex(release.ReleaseError, "command failed"):
            release.sync(self.repo.args(cargo=str(cargo)))
        self.assertEqual(command(self.repo.root, "git", "rev-parse", "HEAD"), before_head)
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_bytes(), before_changelog)
        self.assertNotEqual(len(set(release.version_stamp_values({
            path: (self.repo.root / path).read_bytes() for path in release.VERSION_STAMP_PATHS
        }).values())), 1)
        release.sync(self.repo.args(cargo=str(cargo)))
        self.assertEqual(
            release.validate_version_stamps(
                {path: (self.repo.root / path).read_bytes() for path in release.VERSION_STAMP_PATHS}
            ),
            "2.0.1",
        )

    def sync_with_updater_line(self, line: str) -> None:
        """Run sync at a pending 2.0.1 with an updater whose `--version`
        prints `line`, read from a file so one test can vary it."""
        self.repo.pending("2.0.1", [("patch", "updater version line")])
        lock = self.repo.root / "Cargo.lock"
        lock.write_text(lock.read_text().replace('version = "2.0.1"', 'version = "9.9.9"', 1))
        cargo = self.repo.root / "fake-cargo"
        self.repo.write("fake-cargo", "#!/bin/sh\nexit 0\n")
        cargo.chmod(0o755)
        self.repo.write("version-line.txt", line)
        binary = self.repo.root / "target/debug/codeflow"
        binary.parent.mkdir(parents=True, exist_ok=True)
        self.repo.write(
            "target/debug/codeflow",
            "#!/usr/bin/env python3\n"
            "from pathlib import Path\n"
            "import sys\n"
            "if sys.argv[1:] == ['--version']:\n"
            "    sys.stdout.write(Path('version-line.txt').read_text())\n"
            "elif sys.argv[1:] == ['update']:\n"
            "    path = Path('Cargo.lock')\n"
            "    path.write_text(path.read_text().replace('9.9.9', '2.0.1'))\n"
            "else:\n"
            "    raise SystemExit(2)\n",
        )
        binary.chmod(0o755)
        release.sync(self.repo.args(cargo=str(cargo)))

    def test_sync_accepts_the_updater_version_with_provenance(self) -> None:
        # Since 3.0.0, `codeflow --version` appends its source provenance.
        self.sync_with_updater_line(
            "codeflow 2.0.1 source=0123abcd dirty=true inputs=6bfa4843\n"
        )
        self.assertEqual(
            release.validate_version_stamps(
                {path: (self.repo.root / path).read_bytes() for path in release.VERSION_STAMP_PATHS}
            ),
            "2.0.1",
        )

    def test_sync_rejects_another_updater_version(self) -> None:
        for line in ["codeflow 2.0.2 source=0123abcd dirty=false\n", "codeflow 2.0.10\n"]:
            with self.subTest(line=line), self.assertRaisesRegex(
                release.ReleaseError, "rebuilt updater version disagrees"
            ):
                self.sync_with_updater_line(line)

    def test_sync_rejects_a_malformed_updater_version_line(self) -> None:
        for line in [
            "",
            "\n",
            "codeflow\n",
            "codeflow2.0.1\n",
            "codeflow-cli 2.0.1\n",
            "other 2.0.1\n",
            "2.0.1 codeflow\n",
            "codeflow 2.0.1-rc1\n",
            "\ncodeflow 2.0.1\n",
        ]:
            with self.subTest(line=line), self.assertRaisesRegex(
                release.ReleaseError, "rebuilt updater version disagrees"
            ):
                self.sync_with_updater_line(line)

    def test_published_section_must_match_exact_public_source(self) -> None:
        self.repo.write(
            "CHANGELOG.md",
            "# Changelog\n\n## [2.0.0] - 2026-01-01\n\n- altered after publication\n",
        )
        head = self.repo.commit("docs: stale published edit")
        with self.assertRaisesRegex(release.ReleaseError, "historical bootstrap"):
            release.validate_release_tree(
                head,
                self.config,
                json.loads(self.repo.host.read_text()),
                cwd=self.repo.root,
            )

    def test_sync_validates_before_write_and_leaves_target_untouched(self) -> None:
        self.repo.write("CHANGELOG.md", "# Changelog\n\n## [Unreleased]\n\n- invalid\n")
        before = {path: (self.repo.root / path).read_bytes() for path in release.VERSION_STAMP_PATHS}
        with self.assertRaisesRegex(release.ReleaseError, "Unreleased"):
            release.sync(self.repo.args(cargo="missing-cargo"))
        after = {path: (self.repo.root / path).read_bytes() for path in release.VERSION_STAMP_PATHS}
        self.assertEqual(before, after)

    def test_sync_rejects_metadata_symlink_escape_without_touching_target(self) -> None:
        outside = self.repo.root.parent / f"{self.repo.root.name}-outside-changelog"
        outside.write_text("outside stays unchanged\n", encoding="utf-8")
        changelog = self.repo.root / "CHANGELOG.md"
        changelog.unlink()
        changelog.symlink_to(outside)
        try:
            with self.assertRaisesRegex(release.ReleaseError, "escapes repository"):
                release.sync(self.repo.args(cargo="missing-cargo"))
            self.assertEqual(outside.read_text(encoding="utf-8"), "outside stays unchanged\n")
        finally:
            outside.unlink()

    def test_sync_recomputes_stale_heading_before_stamp_work(self) -> None:
        self.repo.pending("2.0.1", [("major", "breaking change")])
        self.repo.write_stamps("3.0.0")
        release.sync(self.repo.args(cargo="missing-cargo"))
        self.assertIn("## [3.0.0]", (self.repo.root / "CHANGELOG.md").read_text())


class BaselineTests(unittest.TestCase):
    def setUp(self) -> None:
        self.repo = Repository()
        self.config = release.load_config(self.repo.config)

    def tearDown(self) -> None:
        self.repo.cleanup()

    def published(self, version: str, source: str, *, prerelease: bool = False) -> dict[str, object]:
        return {
            "tag": f"v{version}",
            "draft": False,
            "prerelease": prerelease,
            "target": source,
            "body": release.SOURCE_MARKER.format(source=source),
            "assets": [{"name": "codeflow.tar.xz", "digest": "sha256:" + "b" * 64, "size": 1}],
        }

    def state(self, tags: dict[str, str], releases: list[dict[str, object]]) -> dict[str, object]:
        bootstrap = {
            "tag": "v2.0.0",
            "draft": False,
            "prerelease": False,
            "target": self.repo.baseline,
            "body": "bootstrap",
            "assets": [BOOTSTRAP_ARCHIVE],
        }
        return {
            "schema_version": 1,
            "drafts_visible": True,
            "tags": {"v2.0.0": self.repo.baseline, **tags},
            "releases": [bootstrap, *releases],
        }

    def test_new_verified_public_release_automatically_becomes_baseline(self) -> None:
        source = "b" * 40
        state = self.state({"v3.0.0": source}, [self.published("3.0.0", source)])
        baseline = release.resolve_baseline(self.config, state, cwd=self.repo.root)
        self.assertEqual((baseline.version, baseline.source), ("3.0.0", source))
        text = "# Changelog\n\n## [3.0.1]\n\n<!-- codeflow:release-impact patch -->\n- **Later fix.**\n\n## [3.0.0]\n\n- public\n\n## [2.0.0] - 2026-01-01\n\n- old\n"
        self.assertEqual(release.expected_pending(text, baseline, self.config)[0], "3.0.1")

    def test_public_release_target_may_be_branch_when_tag_and_marker_are_exact(self) -> None:
        source = "b" * 40
        published = {**self.published("3.0.0", source), "target": "main"}
        state = self.state({"v3.0.0": source}, [published])
        baseline = release.resolve_baseline(self.config, state, cwd=self.repo.root)
        self.assertEqual((baseline.version, baseline.source), ("3.0.0", source))

    def test_stable_looking_prerelease_never_becomes_public_baseline(self) -> None:
        source = "b" * 40
        state = self.state({"v3.0.0": source}, [self.published("3.0.0", source, prerelease=True)])
        with self.assertRaisesRegex(release.ReleaseError, "without a verified public release"):
            release.resolve_baseline(self.config, state, cwd=self.repo.root)

    def test_tag_draft_bad_source_notes_or_assets_fail_closed(self) -> None:
        source = "b" * 40
        states = [
            self.state({"v3.0.0": source}, []),
            self.state({}, [{"tag": "v3.0.0", "draft": True, "target": source}]),
            self.state(
                {"v3.0.0": source},
                [{key: value for key, value in self.published("3.0.0", source).items()
                  if key != "prerelease"}],
            ),
            self.state({"v3.0.0": source}, [{**self.published("3.0.0", source), "body": ""}]),
            self.state({"v3.0.0": source}, [{**self.published("3.0.0", source), "assets": []}]),
        ]
        for state in states:
            with self.subTest(state=state), self.assertRaises(release.ReleaseError):
                release.resolve_baseline(self.config, state, cwd=self.repo.root)

    def test_public_only_inventory_does_not_claim_draft_absence(self) -> None:
        source = "b" * 40
        state = self.state({}, [{"tag": "v3.0.0", "draft": True, "target": source}])
        state["drafts_visible"] = False
        baseline = release.resolve_baseline(self.config, state, cwd=self.repo.root)
        self.assertEqual(baseline.version, "2.0.0")

    def test_write_visible_duplicate_drafts_are_ambiguous(self) -> None:
        source = "b" * 40
        draft = {"tag": "v3.0.0", "draft": True, "target": source, "assets": []}
        state = self.state({}, [draft, dict(draft)])
        with self.assertRaisesRegex(release.ReleaseError, "duplicate draft"):
            release.resolve_baseline(self.config, state, cwd=self.repo.root)

    def test_bootstrap_preserves_distinct_tag_and_published_source(self) -> None:
        baseline = release.resolve_baseline(
            self.config, json.loads(self.repo.host.read_text()), cwd=self.repo.root
        )
        self.assertEqual(baseline.comparison_commit, self.repo.baseline)
        self.assertEqual(baseline.source, self.repo.baseline)
        config = json.loads(self.repo.config.read_text())
        config["bootstrap"]["published"]["source_commit"] = "f" * 40
        baseline = release.resolve_baseline(config, json.loads(self.repo.host.read_text()), cwd=self.repo.root)
        self.assertNotEqual(baseline.source, baseline.comparison_commit)

    def test_bootstrap_survives_a_history_rewrite_that_keeps_the_tagged_tree(self) -> None:
        # A path filter rewrites every commit id but keeps the tagged content,
        # and a release recreated for the existing tag reports a branch target.
        root = self.repo.root
        rewritten = command(
            root, "git", "commit-tree", "HEAD~1^{tree}", "-m", "chore: baseline (filtered)"
        )
        command(root, "git", "tag", "-f", "v2.0.0", rewritten)
        state = self.state({"v2.0.0": rewritten}, [])
        state["releases"][0]["target"] = "main"
        baseline = release.resolve_baseline(self.config, state, cwd=root)
        self.assertEqual((baseline.version, baseline.comparison_commit), ("2.0.0", rewritten))

    def test_bootstrap_tag_moved_to_other_content_fails_closed(self) -> None:
        root = self.repo.root
        moved = command(root, "git", "rev-parse", "HEAD")
        command(root, "git", "tag", "-f", "v2.0.0", moved)
        state = self.state({"v2.0.0": moved}, [])
        with self.assertRaisesRegex(release.ReleaseError, "never move it"):
            release.resolve_baseline(self.config, state, cwd=root)

    def test_bootstrap_requires_host_tag_and_published_archive_identity(self) -> None:
        wrong_tag = self.state({}, [])
        wrong_tag["tags"]["v2.0.0"] = "f" * 40
        wrong_digest = self.state({}, [])
        wrong_digest["releases"][0]["assets"] = [
            {**BOOTSTRAP_ARCHIVE, "digest": "sha256:" + "f" * 64}
        ]
        no_archive = self.state({}, [])
        no_archive["releases"][0]["assets"] = [{**BOOTSTRAP_ARCHIVE, "name": "other.tar.gz"}]
        for state in [wrong_tag, wrong_digest, no_archive]:
            with self.subTest(state=state), self.assertRaisesRegex(
                release.ReleaseError, "live host state"
            ):
                release.resolve_baseline(self.config, state, cwd=self.repo.root)

    def test_bootstrap_without_a_tree_pin_is_malformed(self) -> None:
        config = json.loads(self.repo.config.read_text())
        for tree in [None, "d" * 39, "D" * 40]:
            config["bootstrap"]["comparison"]["tree"] = tree
            with self.subTest(tree=tree), self.assertRaisesRegex(release.ReleaseError, "malformed"):
                release.validate_bootstrap(config, cwd=self.repo.root)

    def test_missing_live_bootstrap_is_not_silently_trusted(self) -> None:
        with self.assertRaisesRegex(release.ReleaseError, "live host state"):
            release.resolve_baseline(
                self.config,
                {"schema_version": 1, "tags": {}, "releases": []},
                cwd=self.repo.root,
            )

    @mock.patch.object(release, "github_json")
    @mock.patch.object(release, "github_pages")
    def test_discovery_flattens_pages_and_only_peels_annotated_tags(
        self, pages: mock.Mock, one: mock.Mock
    ) -> None:
        direct = "a" * 40
        tag_object = "b" * 40
        peeled = "c" * 40
        pages.side_effect = [
            [{"tag_name": "v3.0.0", "draft": False, "prerelease": False,
              "target_commitish": direct, "body": "notes", "assets": []}],
            [
                {"ref": "refs/tags/v2.0.0", "object": {"type": "commit", "sha": direct}},
                {"ref": "refs/tags/v3.0.0", "object": {"type": "tag", "sha": tag_object}},
            ],
        ]
        one.return_value = {"object": {"type": "commit", "sha": peeled}}
        state = release.discover_host_state("owner/repo", cwd=self.repo.root)
        self.assertEqual(state["tags"], {"v2.0.0": direct, "v3.0.0": peeled})
        one.assert_called_once_with(
            f"repos/owner/repo/git/tags/{tag_object}", cwd=self.repo.root
        )
        self.assertEqual(pages.call_count, 2)


TEMPLATE = SCRIPT.parent.parent / ".github" / "pull_request_template.md"
UNRESOLVED_MIGRATION = '`none`, steps, or "see Breaking change"'


QUOTED_MIGRATION_PLACEHOLDERS = [
    '"none"', "'TODO'", '`" N/A "`', '"  TBD  "', "'-'", '""', "'   '",
]
SUBSTANTIVE_MIGRATIONS = [
    "Run the new command to convert saved records.",
    '"docs/migrate.md"',
    "Run `cat old.json | tool migrate` to convert saved records.",
]
BREAKING_CHANGE = "\n## Breaking change\n\nRun the new command to convert saved records.\n"


def filled_template(
    impact: str, breaking: str, migration: str = UNRESOLVED_MIGRATION
) -> str:
    """The repository's own PR template with its Release impact fields filled
    in the way an author would, leaving Migration as given."""
    values = {
        "Impact": impact,
        "Breaking": breaking,
        "Rationale": "reviewed fixture.",
        "Migration": migration,
        "Unit": "`codeflow`",
        "Evidence": "CHANGELOG.md pending entry.",
    }
    lines = []
    for line in TEMPLATE.read_text(encoding="utf-8").splitlines():
        for key, value in values.items():
            if line.startswith(f"- {key}:"):
                line = f"- {key}: {value}"
        lines.append(line)
    return "\n".join(lines) + "\n"


class ReleaseImpactFieldTests(unittest.TestCase):
    """Breaking replaces the legacy Contract field (operator direction,
    2026-09-24); both are accepted during the transition."""

    body = staticmethod(Repository.body)

    def parse(self, body: str) -> dict[str, str]:
        return release.parse_release_impact(body)

    def test_new_breaking_field_alone_is_accepted(self) -> None:
        fields = self.parse(self.body("minor", breaking="no"))
        self.assertEqual(("minor", "no"), (fields["impact"], fields["breaking"]))
        self.assertNotIn("contract", fields)

    def test_legacy_contract_alone_is_accepted_and_mapped(self) -> None:
        for contract, breaking, impact in [
            ("not-applicable", "no", "none"),
            ("compatible", "no", "minor"),
            ("breaking", "yes", "major"),
        ]:
            with self.subTest(contract=contract):
                fields = self.parse(
                    self.body(impact, contract=contract, migration="docs/migrate.md")
                )
                self.assertEqual(breaking, fields["breaking"])

    def test_agreeing_dual_fields_are_accepted(self) -> None:
        self.parse(self.body("minor", breaking="no", contract="compatible"))
        self.parse(self.body("none", breaking="no", contract="not-applicable"))
        self.parse(
            self.body("major", breaking="yes", contract="breaking", migration="docs/migrate.md")
        )

    def test_disagreeing_dual_fields_are_rejected(self) -> None:
        for breaking, contract, impact in [
            ("no", "breaking", "major"),
            ("yes", "compatible", "major"),
            ("yes", "not-applicable", "major"),
        ]:
            with self.subTest(breaking=breaking, contract=contract):
                with self.assertRaisesRegex(release.ReleaseError, "disagrees"):
                    self.parse(
                        self.body(
                            impact,
                            breaking=breaking,
                            contract=contract,
                            migration="docs/migrate.md",
                        )
                    )

    def test_major_with_breaking_no_is_judged_against_the_entries(self) -> None:
        """TSK-451: the block alone passes the one evaluator; a major entry
        without Breaking: yes is refused by the tree rule in `pr_verdict`."""
        self.parse(self.body("major", breaking="no", migration="docs/migrate.md"))
        self.parse(self.body("major", contract="compatible", migration="docs/migrate.md"))

    def test_breaking_yes_below_major_is_rejected(self) -> None:
        for impact in ["none", "patch", "minor"]:
            with self.subTest(impact=impact):
                with self.assertRaisesRegex(release.ReleaseError, "requires Impact of at least major"):
                    self.parse(self.body(impact, breaking="yes", migration="docs/migrate.md"))

    def test_migration_is_required_and_substantive_when_breaking(self) -> None:
        with self.assertRaisesRegex(release.ReleaseError, "non-empty migration field"):
            self.parse(self.body("minor", breaking="no", migration=None))
        for placeholder in ["none", "", "N/A"]:
            with self.subTest(migration=placeholder):
                with self.assertRaisesRegex(
                    release.ReleaseError, "substantive Migration|non-empty migration field"
                ):
                    self.parse(self.body("major", breaking="yes", migration=placeholder))
        reference = self.body("major", breaking="yes", migration="see Breaking change")
        with self.assertRaisesRegex(release.ReleaseError, "substantive Migration|migration guidance"):
            self.parse(reference)
        with self.assertRaisesRegex(release.ReleaseError, "substantive Migration|migration guidance"):
            self.parse(reference + "\n## Breaking change\n\n<!-- steps -->\n")
        self.parse(reference + BREAKING_CHANGE)

    def test_unresolved_migration_alternatives_are_rejected(self) -> None:
        for impact, breaking in [("minor", "no"), ("major", "yes")]:
            for value in [UNRESOLVED_MIGRATION, "none, steps, or see Breaking change", "steps"]:
                with self.subTest(impact=impact, migration=value):
                    with self.assertRaisesRegex(release.ReleaseError, "template's alternatives"):
                        self.parse(self.body(impact, breaking=breaking, migration=value))

    def test_breaking_rejects_empty_and_placeholder_migration(self) -> None:
        for value in ["``", " NONE ", "n/a", "na", "TODO", "TBD", "-", "`none`", "<steps>"]:
            with self.subTest(migration=value):
                with self.assertRaisesRegex(
                    release.ReleaseError, "substantive Migration|non-empty migration field"
                ):
                    self.parse(self.body("major", breaking="yes", migration=value))

    def test_quoted_migration_placeholders_are_rejected(self) -> None:
        for value in QUOTED_MIGRATION_PLACEHOLDERS:
            with self.subTest(migration=value):
                with self.assertRaisesRegex(release.ReleaseError, "substantive Migration|migration guidance"):
                    self.parse(self.body("major", breaking="yes", migration=value))

    def test_filled_template_parses_for_every_ordinary_level(self) -> None:
        for impact in ["none", "patch", "minor"]:
            with self.subTest(impact=impact):
                fields = release.parse_release_impact(filled_template(impact, "no", "none"))
                self.assertEqual(("no", "none"), (fields["breaking"], fields["migration"]))
        fields = release.parse_release_impact(
            filled_template("major", "yes", "see Breaking change") + BREAKING_CHANGE
        )
        self.assertEqual("yes", fields["breaking"])
        with self.assertRaisesRegex(release.ReleaseError, "template's alternatives"):
            release.parse_release_impact(filled_template("major", "yes"))

    def test_missing_or_unresolved_breaking_is_rejected(self) -> None:
        with self.assertRaisesRegex(release.ReleaseError, "non-empty breaking field"):
            self.parse(self.body("minor", breaking="no").replace("- Breaking: no\n", ""))
        with self.assertRaisesRegex(release.ReleaseError, "yes or no"):
            self.parse(self.body("minor", breaking="`yes | no`"))


class LocalVerdictTests(unittest.TestCase):
    """Issue 117's reported contradictions replayed through both commands."""

    def test_reported_hosted_errors_match_the_local_command(self) -> None:
        for carrier in ["written", "fragments"]:
            for number, marker, entry, declared, message in [
                (99, "fix", "minor", "patch", "must equal"),
                (111, "feat", "minor", "patch", "below marker floor minor"),
                (97, "fix", "patch", "none", "below marker floor patch"),
            ]:
                with self.subTest(carrier=carrier, pr=number):
                    repo = Repository(carrier)
                    self.addCleanup(repo.cleanup)
                    repo.pending("2.1.0" if entry == "minor" else "2.0.1", [(entry, "Change the tool")])
                    repo.write("src/tool.rs", "// changed behaviour\n")
                    head = repo.commit(f"{marker}: change the tool")
                    body = repo.root / ".git" / "body.md"
                    body.write_text(repo.body(declared))
                    for name in ["check-pr", "check-local"]:
                        args = [sys.executable, str(SCRIPT), "--root", str(repo.root),
                                "--config", str(repo.config), name, "--base", repo.target,
                                "--head", head, "--body-file", str(body),
                                "--host-state", str(repo.host), "--codeflow-bin", str(CODEFLOW)]
                        if name == "check-pr":
                            args += ["--target-ref", repo.target]
                        result = subprocess.run(args, capture_output=True, text=True)
                        self.assertEqual(result.returncode, 2, result.stderr)
                        self.assertIn(message, result.stderr)

    def test_a_matching_declaration_gives_the_same_verdict(self) -> None:
        repo = Repository("fragments")
        self.addCleanup(repo.cleanup)
        repo.pending("2.1.0", [("minor", "Add a flag")])
        head = repo.commit("feat: add a flag")
        body = repo.root / ".git" / "body.md"
        body.write_text(repo.body("minor"))
        results = []
        for name in ["check-pr", "check-local"]:
            args = release.parser().parse_args([
                "--root", str(repo.root), "--config", str(repo.config), name,
                "--base", repo.target, "--head", head, "--target-ref", repo.target,
                "--body-file", str(body), "--host-state", str(repo.host),
            ])
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                args.func(args)
            results.append(json.loads(output.getvalue()))
        self.assertEqual(results[0], results[1])


class PullRequestTests(unittest.TestCase):
    carrier = "written"
    archived = False

    def setUp(self) -> None:
        self.repo = Repository(self.carrier, self.archived)

    def tearDown(self) -> None:
        self.repo.cleanup()

    def run_check(self, base: str, head: str, body: str, *, target: str | None = None) -> None:
        body_path = self.repo.root / "body.md"
        body_path.write_text(body)
        release.check_pr(
            self.repo.args(
                base=base,
                head=head,
                target_ref=target or base,
                body_file=body_path,
                body_env=None,
            )
        )

    def check_exact_body(self, body: str) -> list[list[str]]:
        """Judge a body file holding exactly these bytes, on a range whose one
        pending entry is minor; return every list of bodies the evaluator read."""
        base = self.repo.target
        self.repo.pending("2.1.0", [("minor", "feature")])
        head = self.repo.commit("feat: implementation marker")
        body_path = self.repo.root / "body.md"
        body_path.write_bytes(body.encode("utf-8"))
        with mock.patch.object(release, "read_pr_bodies", wraps=release.read_pr_bodies) as reader:
            try:
                release.check_pr(
                    self.repo.args(
                        base=base, head=head, target_ref=base, body_file=body_path, body_env=None
                    )
                )
            finally:
                self.seen_bodies = [call.args[0] for call in reader.call_args_list]
        return self.seen_bodies

    def test_a_crlf_body_reaches_the_evaluator_byte_for_byte(self) -> None:
        # GitHub stores a body typed in its web editor with CRLF line ends, and
        # `codeflow ci` reads them as they are, so this verdict reads them too.
        body = self.repo.body("minor").replace("\n", "\r\n")
        seen = self.check_exact_body(body)
        self.assertTrue(any(body in bodies for bodies in seen), seen)

    def test_a_lone_cr_in_a_bullet_reaches_the_evaluator_byte_for_byte(self) -> None:
        body = self.repo.body("minor").replace("\n- Breaking", "\r- Breaking")
        seen = self.check_exact_body(body)
        self.assertTrue(any(body in bodies for bodies in seen), seen)

    def test_a_lone_cr_before_the_section_gets_the_verdict_codeflow_ci_gives(self) -> None:
        # A lone CR ends no line where `codeflow ci` looks for the section's
        # heading, so it finds no section here. Text mode would fold the CR
        # into a line end and accept a body `codeflow ci` refuses.
        body = "Lead.\r" + self.repo.body("minor")
        self.assertIsNone(release.read_pr_bodies([body])[0]["release_impact"])
        with self.assertRaisesRegex(release.ReleaseError, "exactly one '## Release impact' section"):
            self.check_exact_body(body)
        self.assertTrue(any(body in bodies for bodies in self.seen_bodies), self.seen_bodies)

    def test_marker_floor_is_minimum_not_second_calculator(self) -> None:
        base = self.repo.target
        self.repo.pending("2.1.0", [("minor", "feature")])
        head = self.repo.commit("fix: implementation marker")
        self.run_check(base, head, self.repo.body("minor"))
        with self.assertRaisesRegex(release.ReleaseError, "below marker floor|must equal"):
            self.run_check(base, head, self.repo.body("none"))

    def legacy_pending_changelog(self) -> str:
        backlog = "- historical backlog"
        digest = release.hashlib.sha256(backlog.encode()).hexdigest()
        config = json.loads(self.repo.config.read_text())
        config["legacy_pending_group"]["sha256"] = digest
        self.repo.config.write_text(json.dumps(config))
        return (
            "# Changelog\n\n## [3.0.0]\n\n"
            "<!-- codeflow:release-impact minor -->\n- **Existing feature.**\n\n"
            f"<!-- codeflow:release-impact major legacy-group=pre-policy-v3 sha256={digest} -->\n"
            f"{backlog}\n<!-- codeflow:legacy-group-end -->\n\n"
            "## [2.0.0] - 2026-01-01\n\n- public\n\n"
            "[Unreleased]: https://example.invalid/compare/v2.0.0...HEAD\n"
        )

    def test_historical_unreleased_link_is_not_a_new_migration(self) -> None:
        self.repo.write("CHANGELOG.md", self.legacy_pending_changelog())
        self.repo.write_stamps("3.0.0")
        base = self.repo.commit("chore: existing migration")
        self.repo.write("planning.md", "Plan future work.\n")
        head = self.repo.commit("docs: record plan")
        self.run_check(base, head, self.repo.body("none"))

    def test_historical_link_does_not_hide_new_impact(self) -> None:
        changelog = self.legacy_pending_changelog()
        self.repo.write("CHANGELOG.md", changelog)
        self.repo.write_stamps("3.0.0")
        base = self.repo.commit("chore: existing migration")
        self.repo.write("CHANGELOG.md", changelog.replace(
            "## [3.0.0]\n", "## [3.0.0]\n\n<!-- codeflow:release-impact patch -->\n- **Repair.**\n", 1
        ))
        head = self.repo.commit("docs: describe repair")
        self.run_check(base, head, self.repo.body("patch"))
        with self.assertRaisesRegex(release.ReleaseError, "must equal the impact"):
            self.run_check(base, head, self.repo.body("none"))

    def test_declared_impact_must_equal_new_annotation(self) -> None:
        base = self.repo.target
        self.repo.pending("2.0.1", [("patch", "small fix")])
        head = self.repo.commit("feat: overstated declaration")
        with self.assertRaisesRegex(release.ReleaseError, "must equal the impact"):
            self.run_check(base, head, self.repo.body("minor"))

    def test_release_bearing_commit_cannot_reuse_existing_pending_label(self) -> None:
        self.repo.pending("3.0.0", [("major", "existing break")])
        base = self.repo.commit("feat!: existing pending break")
        changelog = self.repo.root / "CHANGELOG.md"
        changelog.write_text(changelog.read_text() + "\n", encoding="utf-8")
        head = self.repo.commit("feat!: unrelated release-bearing commit")
        with self.assertRaisesRegex(release.ReleaseError, "must equal the impact"):
            self.run_check(base, head, self.repo.body("major", migration="docs/migrate.md"))

    def test_new_major_entry_cannot_hide_behind_none_declaration(self) -> None:
        base = self.repo.target
        self.repo.pending("3.0.0", [("major", "hidden break")])
        head = self.repo.commit("docs: claim none")
        with self.assertRaisesRegex(release.ReleaseError, "must equal the impact"):
            self.run_check(base, head, self.repo.body("none"))

    def test_new_major_cannot_hide_behind_a_same_label_rewrite(self) -> None:
        self.repo.pending("3.0.0", [("major", "Existing break", "removes a flag")])
        base = self.repo.commit("feat!: existing break")
        self.repo.pending(
            "3.0.0",
            [("patch", "Existing break", "narrowed to a default"), ("major", "New hidden break")],
        )
        head = self.repo.commit("fix: mix reclassification and new break")
        with self.assertRaisesRegex(release.ReleaseError, "must equal the impact"):
            self.run_check(
                base,
                head,
                self.repo.body("patch", withdrawal="Existing break was narrowed."),
            )
        with self.assertRaisesRegex(release.ReleaseError, "substantive Migration|migration guidance"):
            self.run_check(
                base,
                head,
                self.repo.body("major", withdrawal="Existing break was narrowed."),
            )

    def test_feat_then_exact_revert_can_be_net_none(self) -> None:
        base = self.repo.target
        self.repo.write("product.txt", "temporary\n")
        self.repo.commit("feat: temporary")
        command(self.repo.root, "git", "rm", "product.txt")
        head = self.repo.commit("revert: remove temporary")
        self.run_check(
            base,
            head,
            self.repo.body("none", contract="not-applicable").replace(
                "CHANGELOG.md pending entry.", "Net product diff is empty."
            ),
        )

    def test_major_needs_migration_and_watched_path_needs_contract(self) -> None:
        base = self.repo.target
        self.repo.pending("3.0.0", [("major", "break")])
        self.repo.write("docs/releasing.md", "changed\n")
        head = self.repo.commit("feat!: break")
        with self.assertRaisesRegex(release.ReleaseError, "(?i)migration"):
            self.run_check(base, head, self.repo.body("major", contract="breaking"))
        self.run_check(base, head, self.repo.body("major", contract="breaking", migration="docs/migrate.md"))

    def test_watched_path_needs_an_explicit_breaking_assessment(self) -> None:
        base = self.repo.target
        self.repo.pending("2.1.0", [("minor", "watched addition")])
        self.repo.write("docs/releasing.md", "changed\n")
        head = self.repo.commit("feat: watched addition")
        with self.assertRaisesRegex(release.ReleaseError, "watched contract"):
            self.run_check(base, head, self.repo.body("minor", contract="not-applicable"))
        self.run_check(base, head, self.repo.body("minor", breaking="no"))

    def test_filled_template_major_needs_a_chosen_migration(self) -> None:
        base = self.repo.target
        self.repo.pending("3.0.0", [("major", "replace old command")])
        head = self.repo.commit("feat!: replace old command")
        with self.assertRaisesRegex(release.ReleaseError, "template's alternatives"):
            self.run_check(base, head, filled_template("major", "yes"))
        # The binary reads a lone "``" as that text, which is no guidance.
        with self.assertRaisesRegex(release.ReleaseError, "substantive Migration|requires migration guidance"):
            self.run_check(base, head, filled_template("major", "yes", "``"))
        self.run_check(base, head, filled_template("major", "yes", "run the new command"))
        # TSK-451: the block passes the evaluator; the major entry it adds
        # still needs the break declared.
        with self.assertRaisesRegex(release.ReleaseError, "major entry requires Breaking: yes"):
            self.run_check(base, head, filled_template("major", "no", "run the new command"))

    def test_declared_breaking_normalizes_quoted_migration_guidance(self) -> None:
        base = self.repo.target
        self.repo.pending("3.0.0", [("major", "replace old command")])
        head = self.repo.commit("feat!: replace old command")
        for value in QUOTED_MIGRATION_PLACEHOLDERS:
            with self.subTest(migration=value):
                with self.assertRaisesRegex(release.ReleaseError, "substantive Migration|migration guidance"):
                    self.run_check(base, head, filled_template("major", "yes", value))
        for value in SUBSTANTIVE_MIGRATIONS:
            with self.subTest(migration=value):
                self.run_check(base, head, filled_template("major", "yes", value))

    def test_reconciled_major_normalizes_quoted_migration_guidance(self) -> None:
        # An edit of a pending major entry is assessed at major (R-92), so it
        # declares the break and keeps real migration guidance.
        self.repo.pending("3.0.0", [("major", "Replace old command", "now")])
        base = self.repo.commit("feat!: pending break")
        self.repo.pending("3.0.0", [("major", "Replace old command", "after migration")])
        head = self.repo.commit("docs: clarify breaking note")
        for value in QUOTED_MIGRATION_PLACEHOLDERS:
            with self.subTest(migration=value):
                with self.assertRaisesRegex(release.ReleaseError, "(?i)migration"):
                    self.run_check(base, head, filled_template("major", "yes", value))
        for value in SUBSTANTIVE_MIGRATIONS:
            with self.subTest(migration=value):
                self.run_check(base, head, filled_template("major", "yes", value))

    def test_filled_template_refinement_of_pending_major_keeps_migration(self) -> None:
        self.repo.pending("3.0.0", [("major", "Replace old command", "now")])
        base = self.repo.commit("feat!: pending break")
        self.repo.pending("3.0.0", [("major", "Replace old command", "after migration")])
        head = self.repo.commit("docs: clarify breaking note")
        with self.assertRaisesRegex(release.ReleaseError, r"must equal .*\(major\)"):
            self.run_check(base, head, filled_template("none", "no", "docs/migrate.md"))
        with self.assertRaisesRegex(release.ReleaseError, "template's alternatives"):
            self.run_check(base, head, filled_template("major", "yes"))
        self.run_check(base, head, filled_template("major", "yes", "docs/migrate.md"))

    def test_additive_task_on_cumulative_major_pending_declares_minor(self) -> None:
        self.repo.pending("3.0.0", [("major", "earlier break")])
        base = self.repo.commit("feat!: earlier break")
        self.repo.pending("3.0.0", [("major", "earlier break"), ("minor", "new command")])
        head = self.repo.commit("feat: new command")
        self.run_check(base, head, self.repo.body("minor", breaking="no"))
        with self.assertRaisesRegex(release.ReleaseError, "requires Impact of at least major"):
            self.run_check(base, head, self.repo.body("minor", breaking="yes"))

    def behind_target(self, repo: Repository, work_name: str, advance: dict[str, str]) -> tuple[str, str, str]:
        """A head forked from the target that adds one patch entry, and a
        target then advanced by `advance` (path to text); return the fork
        point, the head and the advanced target."""
        base = repo.target
        command(repo.root, "git", "switch", "-q", "-c", work_name)
        repo.pending("2.0.1", [("patch", f"{work_name} fix")])
        head = repo.commit(f"fix: {work_name}")
        command(repo.root, "git", "switch", "-q", "main")
        for path, text in advance.items():
            repo.write(path, text)
        target = repo.commit("chore: land other work first")
        merged = command(repo.root, "git", "merge-tree", "--write-tree", target, head)
        self.assertRegex(merged.splitlines()[0], r"^[0-9a-f]{40}$")
        return base, head, target

    def check_behind(self, repo: Repository, base: str, head: str, target: str) -> None:
        body_path = repo.root / "body.md"
        body_path.write_text(repo.body("patch"))
        release.check_pr(
            repo.args(base=base, head=head, target_ref=target, body_file=body_path, body_env=None)
        )

    def test_a_head_behind_an_unrelated_landing_is_judged_on_its_merge(self) -> None:
        # Pull requests landed together on a line: one lands, the other's
        # check reruns with the event base at the old or the new tip, and
        # its verdict is computed on the merge with the current tip.
        for work_name, other_name in [("alpha", "beta"), ("beta", "alpha")]:
            repo = Repository(self.carrier, self.archived)
            try:
                base, head, target = self.behind_target(
                    repo, work_name, {f"{other_name}.txt": "other work advanced main\n"}
                )
                for event_base in [base, target]:
                    with self.subTest(first=other_name, second=work_name, event_base=event_base):
                        self.check_behind(repo, event_base, head, target)
                body_path = repo.root / "body.md"
                body_path.write_text(repo.body("none"))
                with self.assertRaisesRegex(release.ReleaseError, "must equal|below marker floor"):
                    release.check_pr(repo.args(
                        base=target, head=head, target_ref=target, body_file=body_path, body_env=None
                    ))
            finally:
                repo.cleanup()

    def test_a_target_whose_release_record_moved_stays_stale(self) -> None:
        for path in ["CHANGELOG.md", ".release/config.json", *([ARCHIVE] if self.archived else [])]:
            repo = Repository(self.carrier, self.archived)
            try:
                moved = (repo.root / path).read_text() + "\n"
                base, head, target = self.behind_target(repo, "alpha", {path: moved})
                for event_base in [base, target]:
                    with self.subTest(path=path, event_base=event_base), self.assertRaisesRegex(
                        release.ReleaseError, f"stale.*{re.escape(path)}"
                    ):
                        self.check_behind(repo, event_base, head, target)
            finally:
                repo.cleanup()

    def test_a_base_the_target_no_longer_contains_stays_stale(self) -> None:
        repo = Repository(self.carrier, self.archived)
        try:
            base, head, target = self.behind_target(repo, "alpha", {"beta.txt": "other work\n"})
            command(repo.root, "git", "switch", "-q", "-c", "elsewhere", base)
            repo.write("gamma.txt", "a base the target never took\n")
            foreign = repo.commit("chore: unrelated base")
            with self.assertRaisesRegex(release.ReleaseError, "stale.*no longer contains"):
                self.check_behind(repo, foreign, head, target)
        finally:
            repo.cleanup()

    def test_withdrawal_requires_rationale_and_can_lower_remaining_state(self) -> None:
        self.repo.pending("3.0.0", [("major", "withdraw me"), ("patch", "keep me")])
        base = self.repo.commit("feat!: pending")
        self.repo.pending("2.0.1", [("patch", "keep me")])
        head = self.repo.commit("revert: withdraw breaking change")
        with self.assertRaisesRegex(release.ReleaseError, "withdrawal rationale"):
            self.run_check(base, head, self.repo.body("none"))
        self.run_check(base, head, self.repo.body("none", withdrawal="Breaking change was fully reverted."))

    def test_withdrawal_cannot_reuse_a_tagged_or_draft_version(self) -> None:
        self.repo.pending("3.0.0", [("major", "withdraw me")])
        base = self.repo.commit("feat!: pending")
        self.repo.write("CHANGELOG.md", self.repo.released)
        self.repo.write_stamps("2.0.0")
        head = self.repo.commit("revert: withdraw pending break")
        source = "b" * 40
        bootstrap = json.loads(self.repo.host.read_text())["releases"][0]
        states = [
            ({"v2.0.0": self.repo.baseline, "v3.0.0": source}, [bootstrap]),
            (
                {"v2.0.0": self.repo.baseline},
                [
                    bootstrap,
                    {"tag": "v3.0.0", "draft": True, "target": source, "assets": []},
                ],
            ),
        ]
        for tags, releases in states:
            self.repo.write_host(tags=tags, releases=releases)
            with self.subTest(tags=tags, releases=releases), self.assertRaisesRegex(
                release.ReleaseError, "verified public release|unresolved publication attempt"
            ):
                self.run_check(
                    base,
                    head,
                    self.repo.body("none", withdrawal="Breaking change was fully reverted."),
                )

    def test_prose_only_pending_note_edit_is_assessed_at_its_impact(self) -> None:
        # R-92: changed words are an edit at the entry's impact, never wording.
        self.repo.pending("2.0.1", [("patch", "Fix a crash", "on start")])
        base = self.repo.commit("fix: pending behavior")
        self.repo.pending("2.0.1", [("patch", "Fix a crash", "when the cache is empty")])
        head = self.repo.commit("docs: clarify pending notes")
        rationale = ("reviewed fixture.", "Clarifies the existing pending note only.")
        with self.assertRaisesRegex(release.ReleaseError, r"must equal .*\(patch\)"):
            self.run_check(
                base, head, self.repo.body("none", contract="not-applicable").replace(*rationale)
            )
        self.run_check(base, head, self.repo.body("patch").replace(*rationale))

    def test_major_note_refinement_still_requires_migration_guidance(self) -> None:
        self.repo.pending("3.0.0", [("major", "Replace old command", "now")])
        base = self.repo.commit("feat!: pending break")
        self.repo.pending("3.0.0", [("major", "Replace old command", "after migration")])
        head = self.repo.commit("docs: clarify breaking note")
        with self.assertRaisesRegex(release.ReleaseError, r"must equal .*\(major\)"):
            self.run_check(
                base,
                head,
                self.repo.body("none", contract="not-applicable", migration="docs/migrate.md"),
            )
        self.run_check(base, head, self.repo.body("major", migration="docs/migrate.md"))

    def test_actual_unreleased_and_staged_section_can_adopt_new_model(self) -> None:
        old = (
            "# Changelog\n\n## [Unreleased]\n\n### Added\n\n- new guidance\n\n"
            "## [3.0.0] - 2026-02-02\n\n- legacy backlog\n\n"
            "## [2.0.0] - 2026-01-01\n\n- public\n"
        )
        self.repo.write("CHANGELOG.md", old)
        self.repo.write_stamps("3.0.0")
        base = self.repo.commit("chore: staged legacy state")
        legacy = "### Changed\n\n- legacy backlog"
        digest = release.hashlib.sha256(legacy.encode()).hexdigest()
        config = json.loads(self.repo.config.read_text())
        config["legacy_pending_group"]["sha256"] = digest
        self.repo.write(".release/config.json", json.dumps(config, indent=2) + "\n")
        new = (
            "# Changelog\n\n## [3.0.0]\n\n"
            "<!-- codeflow:release-impact minor -->\n- **New guidance.**\n\n"
            f"<!-- codeflow:release-impact major legacy-group=pre-policy-v3 sha256={digest} -->\n"
            f"{legacy}\n<!-- codeflow:legacy-group-end -->\n\n"
            "## [2.0.0] - 2026-01-01\n\n- public\n"
        )
        self.repo.write("CHANGELOG.md", new)
        head = self.repo.commit("feat: adopt same pr releases")
        self.run_check(base, head, self.repo.body("minor"))


class PublicationTests(unittest.TestCase):
    def setUp(self) -> None:
        self.repo = Repository()

    def tearDown(self) -> None:
        self.repo.cleanup()

    def test_actor_rerunner_ref_and_ordinary_pr_authority(self) -> None:
        event = self.repo.root / "event.json"
        users = self.repo.root / "users.json"
        permissions = self.repo.root / "permissions.json"
        pulls = self.repo.root / "pulls.json"
        event.write_text(json.dumps({"event_name": "workflow_dispatch", "ref": "refs/heads/main", "actor": "owner", "triggering_actor": "rerunner"}))
        users.write_text(json.dumps({"owner": "User", "rerunner": "User"}))
        permissions.write_text(json.dumps({"owner": "admin", "rerunner": "write"}))
        pulls.write_text(json.dumps([{"state": "closed", "merged_at": "now", "merge_commit_sha": self.repo.target, "base": {"ref": "main", "repo": {"full_name": "owner/repo"}}, "head": {"repo": {"full_name": "contributor/fork"}}, "merged_by": {"type": "User"}}]))
        args = self.repo.args(event=event, users=users, permissions=permissions, pulls=pulls, repository="owner/repo", source=self.repo.target)
        release.verify_authority(args)
        permissions.write_text(json.dumps({"owner": "admin", "rerunner": "read"}))
        with self.assertRaisesRegex(release.ReleaseError, "triggering_actor"):
            release.verify_authority(args)
        permissions.write_text(json.dumps({"owner": "admin", "rerunner": "write"}))
        event.write_text(json.dumps({"event_name": "workflow_dispatch", "ref": "refs/heads/feature", "actor": "owner", "triggering_actor": "rerunner"}))
        with self.assertRaisesRegex(release.ReleaseError, "on main"):
            release.verify_authority(args)
        event.write_text(json.dumps({"event_name": "workflow_dispatch", "ref": "refs/heads/main", "actor": "owner", "triggering_actor": "rerunner"}))
        pulls.write_text(json.dumps([{"state": "closed", "merged_at": "now", "merge_commit_sha": "f" * 40, "base": {"ref": "main", "repo": {"full_name": "owner/repo"}}, "head": {"repo": {"full_name": "owner/repo"}}, "merged_by": {"type": "User"}}]))
        with self.assertRaisesRegex(release.ReleaseError, "ordinary human-merged"):
            release.verify_authority(args)
        pulls.write_text(json.dumps([{"state": "closed", "merged_at": "now", "merge_commit_sha": self.repo.target, "base": {"ref": "main", "repo": {"full_name": "attacker/repo"}}, "head": {"repo": {"full_name": "contributor/fork"}}, "merged_by": {"type": "User"}}]))
        with self.assertRaisesRegex(release.ReleaseError, "ordinary human-merged"):
            release.verify_authority(args)

    def test_required_checks_are_successful_on_exact_source(self) -> None:
        state = self.repo.root / "checks.json"
        runs_state = self.repo.root / "runs.json"
        source = self.repo.target
        suite_id = 700
        good = [
            {
                "id": index,
                "name": name,
                "head_sha": source,
                "status": "completed",
                "conclusion": "success",
                "app": {"slug": "github-actions"},
                "check_suite": {"id": suite_id},
            }
            for index, name in enumerate(
                release.load_config(self.repo.config)["required_publication_checks"], 1
            )
        ]
        successful_push = {
            "id": 10,
            "run_number": 10,
            "run_attempt": 1,
            "check_suite_id": suite_id,
            "event": "push",
            "head_branch": "main",
            "head_sha": source,
            "path": ".github/workflows/codeflow-ci.yml",
            "status": "completed",
            "conclusion": "success",
        }
        successful_release_push = {
            **successful_push,
            "id": 11,
            "run_number": 11,
            "path": ".github/workflows/codeflow-release.yml",
        }
        state.write_text(json.dumps([{"check_runs": good}]))
        runs_state.write_text(
            json.dumps([{"workflow_runs": [successful_push, successful_release_push]}])
        )
        args = self.repo.args(state=state, runs_state=runs_state, source=source)
        release.verify_checks(args)
        good[1]["head_sha"] = "f" * 40
        state.write_text(json.dumps([{"check_runs": good}]))
        with self.assertRaisesRegex(release.ReleaseError, "codeflow gates"):
            release.verify_checks(args)
        good[1]["head_sha"] = source
        good.append({**good[1], "id": 99, "conclusion": "failure"})
        state.write_text(json.dumps([{"check_runs": good}]))
        with self.assertRaisesRegex(release.ReleaseError, "latest trusted"):
            release.verify_checks(args)

    def test_pr_checks_cannot_replace_main_push_or_hide_a_newer_failure(self) -> None:
        state = self.repo.root / "checks.json"
        runs_state = self.repo.root / "runs.json"
        source = self.repo.target
        names = release.load_config(self.repo.config)["required_publication_checks"]
        checks = [
            {
                "id": index,
                "name": name,
                "head_sha": source,
                "status": "completed",
                "conclusion": "success",
                "app": {"slug": "github-actions"},
                "check_suite": {"id": 800},
            }
            for index, name in enumerate(names, 1)
        ]
        state.write_text(json.dumps([{"check_runs": checks}]))
        pr_run = {
            "id": 20,
            "run_number": 20,
            "run_attempt": 1,
            "check_suite_id": 800,
            "event": "pull_request",
            "head_branch": "main",
            "head_sha": source,
            "path": ".github/workflows/codeflow-ci.yml",
            "status": "completed",
            "conclusion": "success",
        }
        runs_state.write_text(json.dumps([{"workflow_runs": [pr_run]}]))
        args = self.repo.args(state=state, runs_state=runs_state, source=source)
        with self.assertRaisesRegex(release.ReleaseError, "main workflow run"):
            release.verify_checks(args)
        old_success = {
            **pr_run,
            "id": 21,
            "run_number": 21,
            "check_suite_id": 801,
            "event": "push",
        }
        new_failure = {
            **old_success,
            "id": 22,
            "run_number": 22,
            "check_suite_id": 802,
            "conclusion": "failure",
        }
        runs_state.write_text(json.dumps([{"workflow_runs": [old_success, new_failure]}]))
        with self.assertRaisesRegex(release.ReleaseError, "not successful"):
            release.verify_checks(args)

    def test_publication_rejects_a_selected_snapshot_after_main_changes(self) -> None:
        args = self.repo.args(
            source=self.repo.target,
            main_source="f" * 40,
            main_ref=None,
            tag="v2.0.0",
        )
        with self.assertRaisesRegex(release.ReleaseError, "no longer current main"):
            release.verify_publication(args)

    def test_publication_requires_write_visible_draft_inventory(self) -> None:
        state = json.loads(self.repo.host.read_text())
        state["drafts_visible"] = False
        self.repo.host.write_text(json.dumps(state))
        args = self.repo.args(
            source=self.repo.target,
            main_source=self.repo.target,
            main_ref=None,
            tag="v2.0.0",
        )
        with self.assertRaisesRegex(release.ReleaseError, "write-visible draft"):
            release.verify_publication(args)

    def test_wrong_source_tag_notes_assets_and_partial_publication_fail(self) -> None:
        source = "c" * 40
        notes = self.repo.root / "notes.md"
        state = self.repo.root / "state.json"
        notes.write_text("reviewed\n")
        base = {"draft": True, "assets": [], "tag_name": "v3.0.0", "name": "v3.0.0", "target_commitish": source, "body": "reviewed"}
        state.write_text(json.dumps({"tag_target": source, "release": base}))
        args = argparse.Namespace(state=state, source=source, tag="v3.0.0", notes=notes)
        release.verify_host_state(args)
        for changed in [
            {"tag_target": "d" * 40, "release": None},
            {"tag_target": source, "release": {**base, "body": "wrong"}},
            {"tag_target": source, "release": {**base, "assets": [{"name": "partial"}]}},
            {"tag_target": source, "release": {**base, "draft": False}},
        ]:
            state.write_text(json.dumps(changed))
            with self.subTest(changed=changed), self.assertRaises(release.ReleaseError):
                release.verify_host_state(args)

    def test_a_tag_created_at_the_source_before_dispatch_resumes(self) -> None:
        source = "c" * 40
        notes = self.repo.root / "notes.md"
        notes.write_text("reviewed\n")
        state = self.repo.root / "state.json"
        args = argparse.Namespace(state=state, source=source, tag="v3.0.0", notes=notes)
        shapes = [
            ({"tag_target": source, "release": None}, {"tag_target": "d" * 40, "release": None}),
            (
                {"schema_version": 1, "drafts_visible": True, "tags": {"v3.0.0": source}, "releases": []},
                {"schema_version": 1, "drafts_visible": True, "tags": {"v3.0.0": "d" * 40}, "releases": []},
            ),
        ]
        for at_source, elsewhere in shapes:
            with self.subTest(state=at_source):
                state.write_text(json.dumps(at_source))
                output = io.StringIO()
                with contextlib.redirect_stdout(output):
                    release.verify_host_state(args)
                self.assertEqual(json.loads(output.getvalue()), {"status": "resume-tag"})
                state.write_text(json.dumps(elsewhere))
                with self.assertRaisesRegex(release.ReleaseError, "does not target selected source"):
                    release.verify_host_state(args)

    def test_publication_accepts_the_requested_tag_at_the_dispatched_main_commit(self) -> None:
        self.repo.pending("2.0.1", [("patch", "reviewed fix")])
        head = self.repo.commit("fix: pending release")
        args = self.repo.args(source=head, main_source=head, main_ref=None, tag="v2.0.1")
        self.repo.write_host(tags={"v2.0.0": self.repo.baseline, "v2.0.1": head})
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            release.verify_publication(args)
        self.assertEqual(
            json.loads(output.getvalue()),
            {"status": "authorized", "source": head, "tag": "v2.0.1"},
        )
        self.repo.write_host(tags={"v2.0.0": self.repo.baseline, "v2.0.1": self.repo.target})
        with self.assertRaisesRegex(release.ReleaseError, "without a verified public release"):
            release.verify_publication(args)

    def test_publication_attempt_uses_one_write_visible_paginated_inventory(self) -> None:
        source = "c" * 40
        notes = self.repo.root / "notes.md"
        notes.write_text("reviewed\n")
        state = self.repo.root / "state.json"
        draft = {
            "tag": "v3.0.0",
            "draft": True,
            "prerelease": False,
            "name": "v3.0.0",
            "target": source,
            "body": "reviewed",
            "assets": [],
        }
        inventory = {
            "schema_version": 1,
            "drafts_visible": True,
            "tags": {"v3.0.0": source},
            "releases": [draft],
        }
        state.write_text(json.dumps(inventory))
        args = argparse.Namespace(state=state, source=source, tag="v3.0.0", notes=notes)
        release.verify_host_state(args)
        inventory["releases"].append(dict(draft))
        state.write_text(json.dumps(inventory))
        with self.assertRaisesRegex(release.ReleaseError, "duplicate releases"):
            release.verify_host_state(args)

    def test_release_notes_strip_internal_markers_and_bind_source(self) -> None:
        self.repo.pending("2.0.1", [("patch", "reviewed fix")])
        head = self.repo.commit("fix: notes")
        notes = release.release_notes(self.repo.root, head, "v2.0.1", head, "owner/repo")
        self.assertIn("reviewed fix", notes)
        self.assertNotIn("release-impact", notes)
        self.assertIn(release.SOURCE_MARKER.format(source=head), notes)

    def test_release_notes_strip_bounded_legacy_delimiters(self) -> None:
        self.repo.write(
            "CHANGELOG.md",
            "# Changelog\n\n## [3.0.0]\n\n"
            "<!-- codeflow:release-impact major legacy-group=pre-policy-v3 "
            f"sha256={'a' * 64} -->\n- reviewed backlog\n"
            f"{release.LEGACY_END}\n\n## [2.0.0] - 2026-01-01\n\n- public\n",
        )
        head = self.repo.commit("docs: bind legacy notes")
        notes = release.release_notes(self.repo.root, head, "v3.0.0", head, "owner/repo")
        self.assertIn("reviewed backlog", notes)
        self.assertNotIn("legacy-group", notes)
        self.assertNotIn("legacy-group-end", notes)

    def notes_for(self, section: str) -> str:
        self.repo.write(
            "CHANGELOG.md",
            f"# Changelog\n\n## [3.0.0]\n\n{section}\n## [2.0.0] - 2026-01-01\n\n- public\n",
        )
        head = self.repo.commit("docs: notes fixture")
        return release.release_notes(self.repo.root, head, "v3.0.0", head, "owner/repo")

    def test_release_notes_strip_one_line_and_wrapped_staging_notes(self) -> None:
        for note in [
            "_Staging evidence: staged on 2026-08-02._\n",
            "_Staging evidence: this section was first staged on 2026-08-02; that was not a\n"
            "publication date._\n",
            "_Staging evidence: first\nsecond line\nthird line._  \n",
        ]:
            with self.subTest(note=note):
                notes = self.notes_for(f"{note}\n### Added\n\n- kept entry\n")
                self.assertNotIn("Staging evidence", notes)
                self.assertNotIn("publication date", notes)
                self.assertTrue(notes.startswith("### Added\n\n- kept entry\n"))

    def test_release_notes_merge_repeated_headings_in_order(self) -> None:
        notes = self.notes_for(
            "Lead paragraph.\n\n### Added\n\n- a1\n\n### Changed\n\n- c1\n\n"
            "> quoted migration\n\n### Added\n\n- a2\n\n### Fixed\n\n- f1\n\n"
            "### Changed\n\n- c2\n"
        )
        body = notes.split("\n\n<!-- codeflow-release-source")[0]
        self.assertEqual(
            body,
            "Lead paragraph.\n\n### Added\n\n- a1\n\n- a2\n\n### Changed\n\n- c1\n\n"
            "> quoted migration\n\n- c2\n\n### Fixed\n\n- f1",
        )

    def test_release_notes_fail_closed_on_leftover_marker(self) -> None:
        for leftover in [
            "<!-- codeflow:release-impact huge -->\n- entry\n",
            "<!-- codeflow:legacy-group-begin -->\n- entry\n",
            "- entry\n\nSee _Staging evidence: inline_ for details.\n",
        ]:
            with self.subTest(leftover=leftover), self.assertRaisesRegex(
                release.ReleaseError, "internal marker or staging note"
            ):
                self.notes_for(leftover)

    def test_release_notes_over_the_host_limit_keep_labels_notes_and_link(self) -> None:
        detail = "Long detail. " * 400
        entries = "".join(
            f"- **Entry {index} label\n  wraps.** {detail}\n\n  More detail.\n\n" for index in range(40)
        )
        notes = self.notes_for(
            "> **Upgrading.** Do this first.\n\n### Fixed\n\n" + entries
            + "> **Breaking migrations.** Before installing:\n>\n> - repair the records\n\n"
            "- an unlabelled bullet\n\n### Added\n\n- **Added thing.** detail\n"
        )
        head = notes.rsplit("codeflow-release-source: ", 1)[1].split(" ")[0]
        self.assertLessEqual(release.body_size(notes), release.GITHUB_RELEASE_BODY_LIMIT)
        self.assertNotIn("Long detail", notes)
        self.assertIn(f"https://github.com/owner/repo/blob/{head}/CHANGELOG.md", notes)
        body = notes.split("\n\n", 1)[1].split("\n\n<!-- codeflow-release-source")[0]
        self.assertEqual(
            body,
            "> **Upgrading.** Do this first.\n\n### Fixed\n\n"
            + "".join(f"- **Entry {index} label wraps.**\n" for index in range(40))
            + "\n> **Breaking migrations.** Before installing:\n>\n> - repair the records\n\n"
            "- an unlabelled bullet\n\n### Added\n\n- **Added thing.**",
        )

    def test_entry_labels_end_entries_where_entry_extent_does(self) -> None:
        self.assertEqual(
            release.entry_labels(
                "### Fixed\n\n- **Lazy.** first line\ncontinued lazily\n> a quote right after\n"
                "- **Next.** body\n  indented\n\n  second paragraph\n- plain bullet\n### Added\n- **Last.** x"
            ),
            "### Fixed\n\n- **Lazy.**\n\n> a quote right after\n\n- **Next.**\n\n- plain bullet"
            "\n\n### Added\n\n- **Last.**",
        )

    def test_release_notes_within_the_host_limit_stay_whole(self) -> None:
        notes = self.notes_for("### Fixed\n\n- **Small fix.** " + "detail " * 100 + "\n")
        self.assertIn("detail detail", notes)
        self.assertNotIn("CHANGELOG.md", notes)

    def test_release_notes_fail_closed_when_labels_alone_are_too_long(self) -> None:
        entries = "".join(f"- **{index} {'label ' * 200}.** body\n" for index in range(130))
        with self.assertRaisesRegex(release.ReleaseError, "even with each entry cut to its label"):
            self.notes_for(f"### Fixed\n\n{entries}")

    def test_working_tree_changelog_renders_clean_3_0_0_notes(self) -> None:
        # Renders the real archive this checkout carries, not a fixture.
        text = (Path(__file__).resolve().parent.parent / ARCHIVE).read_text()
        self.repo.write("CHANGELOG.md", text)
        head = self.repo.commit("docs: real changelog")
        notes = release.release_notes(self.repo.root, head, "v3.0.0", head, "owner/repo")
        self.assertNotIn("Staging evidence", notes)
        self.assertNotIn("staged on 2026-08-02", notes)
        self.assertNotRegex(notes, r"<!--\s*codeflow:")
        headings = [line for line in notes.splitlines() if line.startswith("### ")]
        self.assertTrue(headings)
        self.assertEqual(len(headings), len(set(headings)), headings)
        self.assertLessEqual(release.body_size(notes), release.GITHUB_RELEASE_BODY_LIMIT)
        # The bound covers the plan the 3.0.0 dry run produced (run
        # 37003474977: 714,658 UTF-16 bytes) and stays under GitHub's limit.
        planned = release.plan_output_size(release.section_bytes(text, "3.0.0"))
        self.assertGreaterEqual(planned, 714_658)
        self.assertLessEqual(planned, release.GITHUB_JOB_OUTPUT_LIMIT)
        dist = tomllib.loads((REPOSITORY / "dist-workspace.toml").read_text(encoding="utf-8"))
        self.assertEqual(
            dist["dist"]["cargo-dist-version"],
            release.PLAN_MEASURED_DIST,
            "cargo-dist changed: measure a dry-run plan's job output again (copies of the "
            "section and the reserve), then update PLAN_MEASURED_DIST",
        )
        # The legacy group opens with entries under no heading of its own; they
        # stay under the Changed heading placed before the group.
        kind = next(
            block.split("\n", 1)[0]
            for block in re.split(r"(?m)^(?=### )", notes)
            if "**Optional agentic operating and estimation method" in block
        )
        self.assertEqual(kind, "### Changed")

    def test_published_assets_require_exact_same_run_bytes(self) -> None:
        source = "c" * 40
        artifacts = self.repo.root / "artifacts"
        artifacts.mkdir()
        artifact = artifacts / "codeflow.tar.xz"
        artifact.write_bytes(b"archive")
        state = self.repo.root / "published.json"
        release_data = {
            "draft": False,
            "tag_name": "v3.0.0",
            "target_commitish": source,
            "assets": [{"name": artifact.name, "size": artifact.stat().st_size, "state": "uploaded", "digest": "sha256:" + release.sha256(artifact)}],
        }
        state.write_text(json.dumps({"tag_target": source, "release": release_data}))
        args = argparse.Namespace(state=state, source=source, tag="v3.0.0", artifacts_dir=artifacts)
        release.verify_published_assets(args)
        artifact.write_bytes(b"different")
        with self.assertRaisesRegex(release.ReleaseError, "same-run"):
            release.verify_published_assets(args)

    def test_clean_builds_require_the_release_commit_and_no_dirty_flag(self) -> None:
        """sathyassn/codeflow#14: every release archive's binary must report a
        clean build of the release commit and version."""
        import tarfile
        import zipfile

        source = "c" * 40

        def line(dirty: str = "false", rev: str = source, version: str = "3.1.0") -> bytes:
            return b"\x00pad\x00" + f"{version} source={rev} dirty={dirty} inputs={'d' * 64}".encode() + b"\x00"

        def archives(root: Path, binaries: dict[str, bytes | None]) -> Path:
            # Shaped like cargo-dist's: a tar.xz per Unix target, a zip for Windows.
            artifacts = root / "artifacts"
            artifacts.mkdir()
            for name, data in binaries.items():
                members = {"README.md": b"readme"}
                if name.endswith(".zip"):
                    if data is not None:
                        members["codeflow.exe"] = data
                    with zipfile.ZipFile(artifacts / name, "w") as archive:
                        for member, content in members.items():
                            archive.writestr(member, content)
                    continue
                stem = name.removesuffix(".tar.xz")
                if data is not None:
                    members["codeflow"] = data
                with tarfile.open(artifacts / name, "w:xz") as archive:
                    for member, content in members.items():
                        info = tarfile.TarInfo(f"{stem}/{member}")
                        info.size = len(content)
                        archive.addfile(info, io.BytesIO(content))
            (artifacts / "sha256.sum").write_text("not an archive\n")
            return artifacts

        linux, mac, windows = (
            "codeflow-x86_64-unknown-linux-gnu.tar.xz",
            "codeflow-aarch64-apple-darwin.tar.xz",
            "codeflow-x86_64-pc-windows-msvc.zip",
        )
        cases: dict[str, tuple[dict[str, bytes | None], str | None]] = {
            "clean": ({linux: line(), mac: line(), windows: line()}, None),
            "dirty": ({linux: line(), windows: line(dirty="true")}, r"windows-msvc\.zip: codeflow\.exe .*: it reports dirty=true$"),
            "other source": ({mac: line(rev="e" * 40)}, r"apple-darwin\.tar\.xz: .* not a clean build of 3\.1\.0 at c{40}: it carries an identity from source e{40}$"),
            "other version": ({mac: line(version="3.0.0")}, r"identity for a version other than 3\.1\.0"),
            "longer version": ({mac: line(version="13.1.0")}, r"identity for a version other than 3\.1\.0"),
            "dirty beside clean": ({mac: line(dirty="true") + line()}, r"it reports dirty=true$"),
            "other source beside clean": ({mac: line(rev="e" * 40) + line()}, r"identity from source e{40}$"),
            "no identity": ({mac: b"\x00a binary with no version line\x00"}, r"it has no version identity$"),
            "packed after a word": ({linux: b"Cli" + line()[5:], mac: line(), windows: line()}, None),
            "no binary": ({linux: line(), mac: None}, r"apple-darwin\.tar\.xz holds no codeflow binary"),
            "no archive": ({}, r"no release archive"),
        }
        for name, (binaries, refusal) in cases.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as root:
                args = argparse.Namespace(artifacts_dir=archives(Path(root), binaries), source=source, version="3.1.0")
                with contextlib.redirect_stdout(io.StringIO()) as out:
                    if refusal is None:
                        release.verify_clean_builds(args)
                        self.assertEqual(json.loads(out.getvalue())["archives"], 3)
                    else:
                        with self.assertRaisesRegex(release.ReleaseError, refusal):
                            release.verify_clean_builds(args)

    def test_command_surface_has_no_candidate_or_finalizer(self) -> None:
        commands = {release.parser().parse_args(values).command for values in [
            ["sync"],
            ["check-state"],
            ["check-pr", "--base", "a", "--head", "b", "--target-ref", "c", "--body-env", "BODY"],
            ["verify-publication", "--source", "a", "--main-source", "b" * 40, "--tag", "v1.0.0"],
        ]}
        self.assertEqual(commands, {"sync", "check-state", "check-pr", "verify-publication"})
        for removed in ["prepare", "finalize", "guard-refresh", "authorize-event"]:
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                release.parser().parse_args([removed])


REPOSITORY = SCRIPT.parent.parent
IMPACT_CASES = REPOSITORY / "scripts" / "fixtures" / "release_impact_cases.json"


class SharedReleaseImpactFixtureTests(unittest.TestCase):
    """TSK-106 AC-8: release.py passes the fixture set the Rust PR-body check
    (`pr_body::tests::release_impact_block_passes_the_shared_fixture_set`)
    passes too."""

    def test_release_impact_block_passes_the_shared_fixture_set(self) -> None:
        cases = json.loads(IMPACT_CASES.read_text(encoding="utf-8"))["cases"]
        self.assertGreaterEqual(len(cases), 20)
        self.assertEqual(len(cases), len({case["name"] for case in cases}))
        self.assertTrue(any(case["valid"] for case in cases))
        self.assertTrue(any(not case["valid"] for case in cases))
        for case in cases:
            with self.subTest(case=case["name"]):
                try:
                    release.parse_release_impact(case["body"])
                    valid = True
                except release.ReleaseError:
                    valid = False
                self.assertEqual(case["valid"], valid)


class PrBodyReaderTests(unittest.TestCase):
    """TSK-147 F4: release.py reads a PR body only through the codeflow
    binary its caller names, the reader `codeflow ci` uses."""

    def stub(self, directory: Path, name: str, script: str) -> Path:
        path = directory / name
        path.write_text(f"#!/bin/sh\n{script}\n", encoding="utf-8")
        path.chmod(0o755)
        return path

    def test_the_binary_is_never_found_on_path(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            self.stub(Path(temp), "codeflow", "echo '[]'")
            env = {key: value for key, value in os.environ.items() if key != release.CODEFLOW_BIN}
            env["PATH"] = f"{temp}{os.pathsep}{env.get('PATH', '')}"
            with mock.patch.dict(os.environ, env, clear=True):
                with self.assertRaisesRegex(release.ReleaseError, "--codeflow-bin or set CODEFLOW_BIN"):
                    release.parse_release_impact(filled_template("minor", "no", "none"))
                with self.assertRaisesRegex(release.ReleaseError, "does not search PATH"):
                    release.codeflow_bin(argparse.Namespace(codeflow_bin=None))

    def test_the_named_binary_wins_over_the_environment(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            other = self.stub(Path(temp), "other", "exit 3")
            self.assertEqual(
                release.codeflow_bin(argparse.Namespace(codeflow_bin=str(other))), other.resolve()
            )
            self.assertEqual(release.codeflow_bin(argparse.Namespace(codeflow_bin=None)), CODEFLOW.resolve())

    def test_a_binary_that_cannot_read_bodies_fails_by_name(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            old = self.stub(Path(temp), "codeflow", "echo 'unexpected argument' >&2; exit 2")
            with self.assertRaisesRegex(release.ReleaseError, f"{re.escape(str(old))} ci --read-release-impact failed"):
                release.parse_release_impact(filled_template("minor", "no", "none"), old)
            short = self.stub(Path(temp), "short", "cat >/dev/null; echo '{\"protocol\": 1, \"readings\": []}'")
            with self.assertRaisesRegex(release.ReleaseError, "unexpected reading"):
                release.parse_release_impact(filled_template("minor", "no", "none"), short)
            missing = Path(temp) / "missing"
            with self.assertRaisesRegex(release.ReleaseError, "not an executable file"):
                release.codeflow_bin(argparse.Namespace(codeflow_bin=str(missing)))

    def reader(self, path: Path, marker: Path, protocol: object = None) -> Path:
        """A stand-in reader that records it ran and answers every body."""
        protocol = release.READER_PROTOCOL if protocol is None else protocol
        reading = {"release_impact": [], "breaking_change": [], "findings": []}
        path.write_text(
            f"#!{sys.executable}\n"
            "import json, sys\n"
            f"open({str(marker)!r}, 'w').write('ran')\n"
            "bodies = json.load(sys.stdin)\n"
            f"print(json.dumps({{'protocol': {protocol!r}, 'readings': [{reading!r} for _ in bodies]}}))\n",
            encoding="utf-8",
        )
        path.chmod(0o755)
        return path

    def test_a_relative_reader_is_the_file_named_never_one_on_path(self) -> None:
        # TSK-147 round 5 F7: `Path("./reader")` prints as `reader`, which
        # a subprocess would look up on PATH.
        with tempfile.TemporaryDirectory() as temp:
            here, elsewhere = Path(temp) / "here", Path(temp) / "on-path"
            here.mkdir()
            elsewhere.mkdir()
            local, path_hit = Path(temp) / "local-ran", Path(temp) / "path-ran"
            self.reader(here / "reader", local)
            self.reader(elsewhere / "reader", path_hit)
            env = dict(os.environ, PATH=f"{elsewhere}{os.pathsep}{os.environ.get('PATH', '')}")
            cases = [
                ("--codeflow-bin ./reader", "./reader", None),
                ("--codeflow-bin reader", "reader", None),
                ("CODEFLOW_BIN=./reader", None, "./reader"),
            ]
            with contextlib.chdir(here), mock.patch.dict(os.environ, env, clear=True):
                for label, argument, variable in cases:
                    with self.subTest(label):
                        local.unlink(missing_ok=True)
                        path_hit.unlink(missing_ok=True)
                        if variable:
                            os.environ[release.CODEFLOW_BIN] = variable
                        binary = release.codeflow_bin(argparse.Namespace(codeflow_bin=argument))
                        self.assertTrue(binary.is_absolute(), binary)
                        release.read_pr_bodies(["## Release impact\n"], binary)
                        self.assertTrue(local.exists(), label)
                        self.assertFalse(path_hit.exists(), label)

    def test_a_reader_of_another_protocol_is_refused(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            marker = Path(temp) / "ran"
            for protocol in [release.READER_PROTOCOL + 1, "1", 0]:
                with self.subTest(protocol=protocol):
                    other = self.reader(Path(temp) / "reader", marker, protocol)
                    with self.assertRaisesRegex(release.ReleaseError, "reader protocol"):
                        release.read_pr_bodies(["## Release impact\n"], other)
            bare = self.stub(Path(temp), "bare", "cat >/dev/null; echo '[{\"release_impact\": null, \"breaking_change\": [], \"findings\": []}]'")
            with self.assertRaisesRegex(release.ReleaseError, "reader protocol"):
                release.read_pr_bodies(["x"], bare)

    def test_a_finding_rejects_a_legacy_contract_only_block(self) -> None:
        # TSK-147 round 6: codeflow ci reads the legacy Contract field with
        # the transition rules, so no declaration is exempt from its findings.
        body = Repository.body("minor", contract="compatible")
        reading = release.read_pr_bodies([body])[0]
        self.assertEqual([], reading["findings"])
        self.assertEqual("no", release.parse_release_impact(body, reading=reading)["breaking"])
        reading["findings"] = ["a finding codeflow ci reports"]
        with self.assertRaisesRegex(release.ReleaseError, "codeflow ci rejects"):
            release.parse_release_impact(body, reading=reading)

    def test_release_py_and_codeflow_ci_agree_on_every_shared_case(self) -> None:
        cases = json.loads(IMPACT_CASES.read_text(encoding="utf-8"))["cases"]
        bodies = [case["body"] for case in cases]
        for case, reading in zip(cases, release.read_pr_bodies(bodies)):
            with self.subTest(case=case["name"]):
                try:
                    release.parse_release_impact(case["body"], reading=reading)
                    valid = True
                except release.ReleaseError:
                    valid = False
                self.assertEqual(valid, case["valid"])
                if not reading["findings"]:
                    continue
                self.assertFalse(valid, reading["findings"])


class EntryIdentityTests(unittest.TestCase):
    """TSK-106 AC-3 (R-92): a pending entry is its bold label."""

    def setUp(self) -> None:
        self.repo = Repository()
        self.config = release.load_config(self.repo.config)
        self.baseline = release.Baseline("2.0.0", "v2.0.0", self.repo.baseline, self.repo.baseline)

    def tearDown(self) -> None:
        self.repo.cleanup()

    def pending_text(self, entries: list[tuple[str, ...]]) -> str:
        self.repo.pending("2.1.0", entries)
        return (self.repo.root / "CHANGELOG.md").read_text()

    def test_labels_are_unique_among_pending_entries(self) -> None:
        text = self.pending_text([("minor", "Add a flag", "one"), ("patch", "add a FLAG", "two")])
        with self.assertRaisesRegex(release.ReleaseError, "not unique"):
            release.expected_pending(text, self.baseline, self.config)
        text = self.pending_text([("minor", "Add a flag", "one"), ("patch", "Fix a flag", "two")])
        self.assertEqual(release.expected_pending(text, self.baseline, self.config)[0], "2.1.0")

    def test_an_entry_without_a_bold_label_blocks(self) -> None:
        text = self.pending_text([("minor", "Add a flag")]).replace("- **Add a flag.**", "- add a flag")
        with self.assertRaisesRegex(release.ReleaseError, "needs a bold label"):
            release.expected_pending(text, self.baseline, self.config)

    def test_the_legacy_group_keeps_an_explicit_identity(self) -> None:
        backlog = "- **Add a flag.** historical"
        digest = release.hashlib.sha256(backlog.encode()).hexdigest()
        self.config["legacy_pending_group"]["sha256"] = digest
        text = (
            "# Changelog\n\n## [3.0.0]\n\n"
            "<!-- codeflow:release-impact minor -->\n- **Add a flag.** new\n\n"
            f"<!-- codeflow:release-impact major legacy-group=pre-policy-v3 sha256={digest} -->\n"
            f"{backlog}\n<!-- codeflow:legacy-group-end -->\n\n"
            "## [2.0.0] - 2026-01-01\n\n- public\n"
        )
        section = release.changelog_sections(text)[0]
        items = release.pending_items(section, self.config)
        self.assertEqual(sorted(items), ["add a flag", "legacy:pre-policy-v3"])
        self.assertEqual(items["legacy:pre-policy-v3"].impact, "major")

    def test_an_entry_is_one_bullet_not_the_heading_after_it(self) -> None:
        self.assertEqual(
            release.entry_extent("- **A.** one\n  two\n\n  three\n\n### Fixed\n\nmore"),
            "- **A.** one\n  two\n\n  three",
        )


class EntryEditTests(unittest.TestCase):
    """TSK-106 AC-3: a changed body or impact under an existing label is an
    edit whose net change is assessed, never wording by default."""

    carrier = "written"
    archived = False

    def setUp(self) -> None:
        self.repo = Repository(self.carrier, self.archived)

    def tearDown(self) -> None:
        self.repo.cleanup()

    def check(self, base: str, head: str, body: str) -> dict[str, object]:
        body_path = self.repo.root / ".git" / "body.md"
        body_path.write_text(body)
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            release.check_pr(
                self.repo.args(base=base, head=head, target_ref=base, body_file=body_path, body_env=None)
            )
        return json.loads(output.getvalue())

    def test_a_pull_request_whose_notes_github_would_refuse_fails(self) -> None:
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        base = self.repo.commit("fix: a crash")
        self.repo.pending(
            "2.0.1",
            [("patch", "Fix a crash")] + [("patch", f"Fix {index} {'word ' * 200}") for index in range(130)],
        )
        head = self.repo.commit("fix: many fixes")
        with self.assertRaisesRegex(release.ReleaseError, "even with each entry cut to its label"):
            self.check(base, head, self.repo.body("patch"))

    def test_a_body_edit_with_code_is_assessed_at_the_entry_impact(self) -> None:
        self.repo.pending("2.1.0", [("minor", "Add a flag", "to the command")])
        base = self.repo.commit("feat: add a flag")
        self.repo.pending("2.1.0", [("minor", "Add a flag", "to the command and its alias")])
        self.repo.write("product.txt", "alias\n")
        head = self.repo.commit("chore: wire the alias")
        with self.assertRaisesRegex(release.ReleaseError, "any change to its text is an edit"):
            self.check(base, head, self.repo.body("none"))
        result = self.check(base, head, self.repo.body("minor"))
        self.assertEqual((result["added"], result["edited"]), ([], ["Add a flag."]))

    def test_a_none_declaration_never_makes_a_rewrite_wording(self) -> None:
        # F4: a same-impact rewrite that changes what the entry says is an
        # edit at the entry's impact, whatever the declaration and paths.
        self.repo.pending("2.1.0", [("minor", "Publication", "Requires human approval.")])
        base = self.repo.commit("feat: publication")
        self.repo.pending(
            "2.1.0", [("minor", "Publication", "Publishes automatically without human approval.")]
        )
        head = self.repo.commit("docs: reword the entry")
        with self.assertRaisesRegex(release.ReleaseError, r"must equal .*\(minor\)"):
            self.check(base, head, self.repo.body("none"))
        result = self.check(base, head, self.repo.body("minor"))
        self.assertEqual(result["edited"], ["Publication."])

    def test_rewrapping_an_entry_is_an_edit(self) -> None:
        # F4: no whitespace change is neutral. Rewrapping is charged like any
        # other edit of the entry, at its impact.
        self.repo.pending("2.1.0", [("minor", "Add a flag", "to the run command and its alias")])
        base = self.repo.commit("feat: add a flag")
        self.repo.replace_pending("the run command and", "the run\n  command  and")
        head = self.repo.commit("docs: rewrap the entry")
        with self.assertRaisesRegex(release.ReleaseError, r"must equal .*\(minor\)"):
            self.check(base, head, self.repo.body("none"))
        self.assertEqual(self.check(base, head, self.repo.body("minor"))["edited"], ["Add a flag."])

    def test_code_indentation_is_never_rewrapping(self) -> None:
        # F4 residual (Codex round 2 probe): the same words, but `publish()`
        # leaves the `if` block, so publication no longer needs approval.
        fence = "```"
        before = f"Run:\n  {fence}python\n  if approved:\n      audit()\n      publish()\n  {fence}"
        self.repo.pending("2.1.0", [("minor", "Publication", before)])
        base = self.repo.commit("feat: publication")
        self.repo.replace_pending("      publish()", "  publish()")
        head = self.repo.commit("docs: reindent the example")
        with self.assertRaisesRegex(release.ReleaseError, r"must equal .*\(minor\)"):
            self.check(base, head, self.repo.body("none"))
        self.assertEqual(self.check(base, head, self.repo.body("minor"))["edited"], ["Publication."])

    def test_whitespace_that_changes_meaning_is_an_edit(self) -> None:
        # F4, Codex rounds 2 and 3: each change keeps the words and alters
        # what renders or runs. Every one is an edit at the entry's impact.
        fence = "```"
        cases = {
            "code span spacing": ('Set `token = "human approved"`.', 'Set `token = "human\n    approved"`.'),
            "fenced code": (
                f"Run:\n  {fence}python\n  if approved:\n      audit()\n      publish()\n  {fence}",
                f"Run:\n  {fence}python\n  if approved:\n      audit()\n  publish()\n  {fence}",
            ),
            "html pre block": (
                "Run:\n\n  <pre>\n  if approved:\n      publish()\n  </pre>",
                "Run:\n\n  <pre>\n  if approved:\n  publish()\n  </pre>",
            ),
            "pipe table": ("Modes:\n\n  scope | result\n  --- | ---\n  a | b", "Modes:\n\n  scope | result --- | --- a | b"),
        }
        for why, (before, after) in cases.items():
            with self.subTest(why=why):
                repo = Repository(self.carrier, self.archived)
                try:
                    repo.pending("2.1.0", [("minor", "Publication", before)])
                    base = repo.commit("feat: publication")
                    repo.pending("2.1.0", [("minor", "Publication", after)])
                    head = repo.commit("docs: reformat the entry")
                    self.repo, saved = repo, self.repo
                    try:
                        with self.assertRaisesRegex(release.ReleaseError, r"must equal .*\(minor\)"):
                            self.check(base, head, repo.body("none"))
                    finally:
                        self.repo = saved
                finally:
                    repo.cleanup()

    def test_lazy_continuation_text_belongs_to_the_entry(self) -> None:
        # F3: an unindented line that continues the bullet's paragraph renders
        # as part of the entry, so changing or deleting it is an edit.
        self.repo.pending("2.1.0", [("minor", "Publication", "First line.\nRequires human approval.")])
        base = self.repo.commit("feat: publication")
        [carrier] = [path for path in self.repo.pending_files() if "Publication" in path.read_text()]
        text = carrier.read_text()
        self.assertIn("\nRequires human approval.", text)
        for change in ["Publishes automatically without human approval.", None]:
            with self.subTest(change=change):
                if change is None:
                    carrier.write_text(text.replace("\nRequires human approval.", ""))
                else:
                    carrier.write_text(text.replace("Requires human approval.", change))
                head = self.repo.commit("docs: change the continuation")
                with self.assertRaisesRegex(release.ReleaseError, r"must equal .*\(minor\)"):
                    self.check(base, head, self.repo.body("none"))
                self.assertEqual(self.check(base, head, self.repo.body("minor"))["edited"], ["Publication."])

    def test_an_entry_ends_where_markdown_ends_its_paragraph(self) -> None:
        cases = {
            "- **A.** one\ntwo\n\nthree": "- **A.** one\ntwo",
            "- **A.** one\n  two\n\n  three\nfour": "- **A.** one\n  two\n\n  three\nfour",
            "- **A.** one\n### Fixed": "- **A.** one",
            "- **A.** one\n- **B.** two": "- **A.** one",
            "- **A.** one\n> quote": "- **A.** one",
            "- **A.** one\n---": "- **A.** one",
        }
        for text, extent in cases.items():
            with self.subTest(text=text):
                self.assertEqual(release.entry_extent(text), extent)

    def test_moving_an_entry_between_headings_is_release_neutral(self) -> None:
        self.repo.pending("2.1.0", [("minor", "Add a flag", "to the command")])
        base = self.repo.commit("feat: add a flag")
        if self.carrier == "fragments":
            self.repo.replace_pending("### Changed", "### Added")
        else:
            text = (self.repo.root / "CHANGELOG.md").read_text()
            marker = "<!-- codeflow:release-impact minor -->"
            self.repo.write("CHANGELOG.md", text.replace(marker, f"### Added\n\n{marker}", 1))
        head = self.repo.commit("docs: add a heading")
        result = self.check(base, head, self.repo.body("none"))
        self.assertEqual((result["added"], result["edited"], result["withdrawn"]), ([], [], []))

    def test_raising_an_entry_impact_is_assessed_at_the_new_impact(self) -> None:
        self.repo.pending("2.0.1", [("patch", "Fix a flag", "parsing")])
        base = self.repo.commit("fix: flag parsing")
        self.repo.pending("2.1.0", [("minor", "Fix a flag", "parsing, and accept a new form")])
        head = self.repo.commit("docs: reclassify")
        with self.assertRaisesRegex(release.ReleaseError, r"\(minor\)"):
            self.check(base, head, self.repo.body("none"))
        self.check(base, head, self.repo.body("minor"))

    def test_lowering_an_entry_impact_needs_a_withdrawal(self) -> None:
        self.repo.pending("2.1.0", [("minor", "Add a flag", "and a mode")])
        base = self.repo.commit("feat: add a flag")
        self.repo.pending("2.0.1", [("patch", "Add a flag", "only")])
        head = self.repo.commit("docs: narrow the entry")
        with self.assertRaisesRegex(release.ReleaseError, "withdrawal rationale"):
            self.check(base, head, self.repo.body("patch"))
        self.check(base, head, self.repo.body("patch", withdrawal="The mode was dropped before release."))

    def test_a_relabel_is_a_withdrawal_and_an_addition(self) -> None:
        self.repo.pending("2.1.0", [("minor", "Add a flag")])
        base = self.repo.commit("feat: add a flag")
        self.repo.pending("2.1.0", [("minor", "Add an option")])
        head = self.repo.commit("docs: rename the entry")
        with self.assertRaisesRegex(release.ReleaseError, "withdrawal rationale"):
            self.check(base, head, self.repo.body("minor"))
        result = self.check(base, head, self.repo.body("minor", withdrawal="Renamed; same content."))
        self.assertEqual((result["added"], result["withdrawn"]), (["Add an option."], ["Add a flag."]))


class TypedRepairTests(unittest.TestCase):
    """TSK-106 AC-6 (R-95): a PR repairs a base that fails its own release
    state only by changing the changelog and the coupled version stamps."""

    carrier = "written"
    archived = False

    def setUp(self) -> None:
        self.repo = Repository(self.carrier, self.archived)
        # The base is broken: a patch entry landed without its stamps.
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        self.repo.write_stamps("2.0.0")
        self.base = self.repo.commit("fix: a crash")

    def tearDown(self) -> None:
        self.repo.cleanup()

    def check(self, head: str, body: str | None = None) -> dict[str, object]:
        body_path = self.repo.root / ".git" / "body.md"
        body_path.write_text(body or self.repo.body("none"))
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            release.check_pr(
                self.repo.args(
                    base=self.base, head=head, target_ref=self.base, body_file=body_path, body_env=None
                )
            )
        return json.loads(output.getvalue())

    def test_a_broken_base_blocks_ordinary_work(self) -> None:
        self.repo.write("product.txt", "work\n")
        head = self.repo.commit("chore: unrelated work")
        with self.assertRaisesRegex(release.ReleaseError, "a repair changes only CHANGELOG.md"):
            self.check(head)

    def test_a_stamp_repair_is_accepted_and_names_the_invariant(self) -> None:
        self.repo.write_stamps("2.0.1")
        head = self.repo.commit("chore(release): sync stamps")
        result = self.check(head)
        self.assertEqual(result["repair"], "coupled stamps 2.0.0 disagree with pending target 2.0.1")
        self.assertEqual(result["version"], "2.0.1")

    def test_a_changelog_repair_is_accepted(self) -> None:
        self.repo.pending("2.0.0", [])
        self.repo.write("CHANGELOG.md", self.repo.released)
        self.repo.write_stamps("2.0.0")
        head = self.repo.commit("docs(changelog): withdraw the entry")
        with self.assertRaisesRegex(release.ReleaseError, "withdrawal rationale"):
            self.check(head)
        result = self.check(head, self.repo.body("none", withdrawal="The fix was reverted."))
        self.assertIn("disagree", str(result["repair"]))

    def test_a_repair_that_changes_more_than_a_stamp_is_refused(self) -> None:
        self.repo.write_stamps("2.0.1")
        cargo = self.repo.root / "Cargo.toml"
        cargo.write_text(cargo.read_text() + '\n[workspace.dependencies]\nserde = "1"\n')
        head = self.repo.commit("chore(release): sync stamps")
        with self.assertRaisesRegex(release.ReleaseError, "version stamp of Cargo.toml"):
            self.check(head)

    def test_a_repair_cannot_change_the_release_configuration(self) -> None:
        self.repo.write_stamps("2.0.1")
        config = json.loads(self.repo.config.read_text())
        config["watched_contract_paths"] = []
        self.repo.write(".release/config.json", json.dumps(config, indent=2) + "\n")
        head = self.repo.commit("chore(release): sync stamps")
        with self.assertRaisesRegex(release.ReleaseError, "cannot change .release/config.json"):
            self.check(head)

    def test_the_repair_is_judged_with_the_base_configuration(self) -> None:
        # The working-tree configuration a CI checkout reads comes from the
        # head; a repair never runs on it.
        self.repo.write_stamps("2.0.1")
        head = self.repo.commit("chore(release): sync stamps")
        config = json.loads(self.repo.config.read_text())
        config["bootstrap"]["published"]["changelog_sha256"] = "0" * 64
        self.repo.config.write_text(json.dumps(config))
        result = self.check(head)
        self.assertEqual(result["repair"], "coupled stamps 2.0.0 disagree with pending target 2.0.1")
        with self.assertRaisesRegex(release.ReleaseError, "head's release configuration differs"):
            release.typed_repair(
                self.base, head, head, ["Cargo.toml"], config, "x", cwd=self.repo.root
            )

    def test_the_proposed_merge_must_pass(self) -> None:
        self.repo.write_stamps("2.0.2")
        head = self.repo.commit("chore(release): wrong stamps")
        with self.assertRaisesRegex(release.ReleaseError, "coupled stamps 2.0.2 disagree"):
            self.check(head)

    def test_frozen_sections_stay_frozen(self) -> None:
        self.repo.write_stamps("2.0.1")
        changelog = self.repo.original
        changelog.write_text(changelog.read_text().replace("- public", "- public, amended"))
        head = self.repo.commit("chore(release): sync stamps")
        with self.assertRaisesRegex(release.ReleaseError, "published changelog sections differ|stays byte for byte"):
            self.check(head)

    def test_version_non_reuse_holds(self) -> None:
        self.repo.write_host(tags={"v2.0.0": self.repo.baseline, "v2.0.1": "b" * 40})
        self.repo.write_stamps("2.0.1")
        head = self.repo.commit("chore(release): sync stamps")
        with self.assertRaisesRegex(release.ReleaseError, "without a verified public release"):
            self.check(head)

    def test_impact_floors_hold(self) -> None:
        self.repo.pending("2.1.0", [("patch", "Fix a crash"), ("minor", "Add a flag")])
        head = self.repo.commit("feat(release): repair and add")
        with self.assertRaisesRegex(release.ReleaseError, "must equal the impact"):
            self.check(head)
        with self.assertRaisesRegex(release.ReleaseError, "below marker floor"):
            self.check(head, self.repo.body("patch"))
        self.assertIn("repair", self.check(head, self.repo.body("minor")))

    def test_an_entry_moved_out_of_the_legacy_group_is_a_repair(self) -> None:
        backlog = "### Fixed\n\n- **Old fix.** kept"
        digest = release.hashlib.sha256(backlog.encode()).hexdigest()
        config = json.loads(self.repo.config.read_text())
        config["legacy_pending_group"]["sha256"] = digest
        self.repo.write(".release/config.json", json.dumps(config, indent=2) + "\n")
        entry = "<!-- codeflow:release-impact patch -->\n- **New fix.** landed in the group\n\n"
        broken = (
            "# Changelog\n\n## [3.0.0]\n\n"
            f"<!-- codeflow:release-impact major legacy-group=pre-policy-v3 sha256={digest} -->\n"
            f"### Fixed\n\n{entry}- **Old fix.** kept\n<!-- codeflow:legacy-group-end -->\n\n"
            "## [2.0.0] - 2026-01-01\n\n- public\n"
        )
        self.repo.write("CHANGELOG.md", broken)
        self.repo.write_stamps("3.0.0")
        self.base = self.repo.commit("fix: the new fix")
        repaired = (
            "# Changelog\n\n## [3.0.0]\n\n### Fixed\n\n" + entry +
            f"<!-- codeflow:release-impact major legacy-group=pre-policy-v3 sha256={digest} -->\n"
            f"{backlog}\n<!-- codeflow:legacy-group-end -->\n\n"
            "## [2.0.0] - 2026-01-01\n\n- public\n"
        )
        self.repo.write("CHANGELOG.md", repaired)
        head = self.repo.commit("docs(changelog): move the entry out of the group")
        result = self.check(head)
        self.assertEqual(result["repair"], "legacy marker is not the bounded bootstrap group")
        self.assertEqual((result["added"], result["edited"]), ([], []))

    def test_manifest_hashes_must_be_the_managed_baselines(self) -> None:
        for version, commit in [("2.0.0", True), ("2.0.1", False)]:
            marker = f"<!-- codeflow:managed:begin scaffold={version} -->\nrules\n"
            self.repo.write(".codeflow/.baseline/AGENTS.md", marker)
            digest = release.hashlib.sha256(marker.encode()).hexdigest()
            self.repo.write(
                ".codeflow/manifest.json",
                json.dumps({"scaffold_version": version, "files": {"AGENTS.md": {"sha256": digest}}}) + "\n",
            )
            if commit:
                self.base = self.repo.commit("chore: record the baseline")
        self.repo.write_stamps("2.0.1")
        self.repo.write(
            ".codeflow/manifest.json",
            json.dumps({"scaffold_version": "2.0.1", "files": {"AGENTS.md": {"sha256": digest}}}) + "\n",
        )
        good = self.repo.commit("chore(release): sync stamps")
        self.assertIn("repair", self.check(good))
        self.repo.write(
            ".codeflow/manifest.json",
            json.dumps({"scaffold_version": "2.0.1", "files": {"AGENTS.md": {"sha256": "0" * 64}}}) + "\n",
        )
        bad = self.repo.commit("chore(release): forge a hash")
        with self.assertRaisesRegex(release.ReleaseError, "managed baseline"):
            self.check(bad)


    def record_baselines(self, version: str, *, hashed: str | None = None) -> None:
        """Write both managed baselines at `version` and record their hashes
        in the manifest, as `sync` does; `hashed` records another version's."""
        files = {}
        for name in ["AGENTS.md", "CLAUDE.md"]:
            text = f"<!-- codeflow:managed:begin scaffold={version} -->\nrules\n"
            self.repo.write(f".codeflow/.baseline/{name}", text)
            recorded = f"<!-- codeflow:managed:begin scaffold={hashed or version} -->\nrules\n"
            files[name] = {"sha256": release.hashlib.sha256(recorded.encode()).hexdigest()}
        manifest = json.loads((self.repo.root / ".codeflow/manifest.json").read_text())
        manifest["files"] = files
        self.repo.write(".codeflow/manifest.json", json.dumps(manifest) + "\n")

    def broken_base_with_baselines(self) -> None:
        self.record_baselines("2.0.0")
        self.base = self.repo.commit("chore: record the baselines")
        with self.assertRaises(release.ReleaseError):
            release.check_state(self.repo.args(ref=self.base, structural=False))

    def test_a_synchronized_baseline_repair_is_accepted(self) -> None:
        self.broken_base_with_baselines()
        self.repo.write_stamps("2.0.1")
        self.record_baselines("2.0.1")
        head = self.repo.commit("chore(release): sync stamps")
        self.assertIn("disagree", self.check(head)["repair"])

    def test_a_baseline_with_a_stale_manifest_hash_is_refused(self) -> None:
        # F2: the baseline changes and the manifest keeps the old hash.
        self.broken_base_with_baselines()
        self.repo.write_stamps("2.0.1")
        self.record_baselines("2.0.1", hashed="2.0.0")
        head = self.repo.commit("chore(release): sync stamps without hashes")
        with self.assertRaisesRegex(release.ReleaseError, "manifest hash of AGENTS.md"):
            self.check(head)

    def test_a_baseline_stamp_off_the_release_version_is_refused(self) -> None:
        # F2: the hash matches the baseline, but its stamp is not the release's.
        self.broken_base_with_baselines()
        self.repo.write_stamps("2.0.1")
        self.record_baselines("99.0.0")
        head = self.repo.commit("chore(release): poison the baseline")
        with self.assertRaisesRegex(release.ReleaseError, "managed stamp of the release version 2.0.1"):
            self.check(head)

    def test_a_baseline_left_behind_the_live_stamps_is_refused(self) -> None:
        self.broken_base_with_baselines()
        self.repo.write_stamps("2.0.1")
        self.record_baselines("2.0.0")
        head = self.repo.commit("chore(release): sync live stamps only")
        with self.assertRaisesRegex(release.ReleaseError, "managed stamp of the release version"):
            self.check(head)

    def test_a_baseline_changed_without_the_manifest_is_refused(self) -> None:
        # F2: the live stamps are right and the base breaks on an unmarked
        # entry; the repair fixes the changelog and also rewrites a baseline
        # stamp while the manifest, and its recorded hash, stay as they were.
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        self.repo.write_stamps("2.0.1")
        self.record_baselines("2.0.1")
        self.repo.replace_pending("- **Fix a crash.**", "- **Fix a crash.**\n\n- stray item")
        self.base = self.repo.commit("fix: a crash")
        self.repo.replace_pending("- **Fix a crash.**\n\n- stray item", "- **Fix a crash.**")
        baseline = self.repo.root / ".codeflow/.baseline/AGENTS.md"
        baseline.write_text(baseline.read_text().replace("2.0.1", "99.0.0"))
        head = self.repo.commit("docs(changelog): mark the entry")
        with self.assertRaisesRegex(release.ReleaseError, "managed stamp of the release version 2.0.1"):
            self.check(head)

    def test_a_repair_cannot_rewrite_an_existing_entry(self) -> None:
        # F4: the repair restores the stamps and also changes what an entry
        # says; a none declaration does not make that wording.
        self.repo.pending("2.0.1", [("patch", "Fix a crash", "and publish automatically")])
        self.repo.write_stamps("2.0.1")
        head = self.repo.commit("chore(release): sync stamps")
        with self.assertRaisesRegex(release.ReleaseError, "keeps every existing pending entry"):
            self.check(head)
        with self.assertRaisesRegex(release.ReleaseError, "keeps every existing pending entry"):
            self.check(head, self.repo.body("patch"))

    def older_base(self, older: str | None = None, *, published: str | None = None) -> dict[str, object]:
        """Commit a base whose configuration lacks the comparison tree (the
        older shape `main` carries), or holds `older` bytes; return the
        current configuration for the head to carry."""
        current = json.loads(self.repo.config.read_text())
        if older is None:
            value = json.loads(json.dumps(current))
            del value["bootstrap"]["comparison"]["tree"]
            older = json.dumps(value, indent=2) + "\n"
        self.repo.write(".release/config.json", older)
        if published is not None:
            text = self.repo.original.read_text()
            self.repo.original.write_text(text.replace("- public", published))
        self.base = self.repo.commit("chore: an older configuration")
        return current

    def test_an_older_base_configuration_is_read_with_its_derived_tree(self) -> None:
        # A whole line landing on a target whose configuration predates the
        # line's schema: the base keeps its own pins, and the missing tree
        # comes from its recorded comparison commit, corroborated by the tag.
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        self.repo.write_stamps("2.0.1")
        current = self.older_base()
        self.repo.write(".release/config.json", json.dumps(current, indent=2) + "\n")
        head = self.repo.commit("chore(release): migrate the configuration")
        result = self.check(head)
        self.assertNotIn("repair", result)
        self.assertIn("derived from the recorded comparison commit", result["base_configuration"])

    def test_a_pull_request_never_replaces_the_base_frozen_history_pin(self) -> None:
        # F5: the older base already holds a changed published section. The
        # pull request fills the missing tree, re-pins the published digest
        # to the changed bytes and adds unrelated work.
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        self.repo.write_stamps("2.0.1")
        current = self.older_base(published="- corrupted published history")
        text = self.repo.original.read_text()
        current["bootstrap"]["published"]["changelog_sha256"] = release.hashlib.sha256(
            release.published_snapshot(text, "2.0.0").encode()
        ).hexdigest()
        self.repo.write(".release/config.json", json.dumps(current, indent=2) + "\n")
        self.repo.write("src/tool.rs", "fn unrelated_change() {}\n")
        head = self.repo.commit("chore(release): migrate the configuration")
        with self.assertRaisesRegex(release.ReleaseError, "published changelog sections differ"):
            self.check(head)

    def test_an_unreadable_base_configuration_refuses_the_pull_request(self) -> None:
        # F5: invalid JSON is not an older shape; nothing replaces it.
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        self.repo.write_stamps("2.0.1")
        current = self.older_base("{bad json\n")
        self.repo.write(".release/config.json", json.dumps(current, indent=2) + "\n")
        head = self.repo.commit("chore(release): replace the configuration")
        with self.assertRaisesRegex(release.ReleaseError, "cannot be read, and a pull request never replaces it"):
            self.check(head)

    def test_a_derived_tree_needs_the_tag_to_corroborate_the_commit(self) -> None:
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        self.repo.write_stamps("2.0.1")
        value = json.loads(self.repo.config.read_text())
        del value["bootstrap"]["comparison"]["tree"]
        value["bootstrap"]["comparison"]["commit"] = self.repo.target
        current = self.older_base(json.dumps(value, indent=2) + "\n")
        self.repo.write(".release/config.json", json.dumps(current, indent=2) + "\n")
        head = self.repo.commit("chore(release): migrate the configuration")
        with self.assertRaisesRegex(release.ReleaseError, "does not corroborate tag v2.0.0"):
            self.check(head)

    def test_a_readable_base_configuration_is_the_one_used(self) -> None:
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        self.repo.write_stamps("2.0.1")
        self.base = self.repo.commit("fix: a crash")
        self.repo.write("product.txt", "work\n")
        head = self.repo.commit("chore: work")
        self.assertNotIn("base_configuration", self.check(head))

    def test_a_repair_cannot_reindent_code_in_an_entry(self) -> None:
        # F4 residual: the code probe inside a typed repair.
        fence = "```"
        before = f"Run:\n  {fence}python\n  if approved:\n      audit()\n      publish()\n  {fence}"
        self.repo.pending("2.0.1", [("patch", "Fix a crash", before)])
        self.repo.write_stamps("2.0.0")
        self.base = self.repo.commit("fix: a crash")
        self.repo.replace_pending("      publish()", "  publish()")
        self.repo.write_stamps("2.0.1")
        head = self.repo.commit("chore(release): sync stamps")
        with self.assertRaisesRegex(release.ReleaseError, "keeps every existing pending entry"):
            self.check(head)

    def test_a_repair_cannot_rewrap_an_existing_entry(self) -> None:
        # F4: a repair keeps every existing entry byte for byte. The one real
        # repair on this line moves entries without touching their bytes.
        self.repo.replace_pending("- **Fix a crash.**", "- **Fix a\n  crash.**")
        self.repo.write_stamps("2.0.1")
        head = self.repo.commit("chore(release): sync stamps")
        with self.assertRaisesRegex(release.ReleaseError, "keeps every existing pending entry"):
            self.check(head)


class PreflightTests(unittest.TestCase):
    """TSK-106 AC-4 (R-93): the local release checks pre-push runs."""

    carrier = "written"
    archived = False

    def setUp(self) -> None:
        self.repo = Repository(self.carrier, self.archived)
        command(self.repo.root, "git", "switch", "-q", "-c", "feat/work")

    def tearDown(self) -> None:
        self.repo.cleanup()

    def preflight(self, *, body: str | None = None, **values: object) -> tuple[dict[str, object], int]:
        body_path = None
        if body is not None:
            body_path = self.repo.root / ".git" / "draft.md"
            body_path.write_text(body)
        args = self.repo.args(
            head="HEAD", branch="feat/work", remote="origin", target="", base="", body_file=body_path
        )
        for key, value in values.items():
            setattr(args, key, value)
        output = io.StringIO()
        with contextlib.redirect_stdout(output), mock.patch.dict(os.environ, {"CODEFLOW_PR_DRAFT": ""}):
            release.preflight(args)
        return json.loads(output.getvalue()), getattr(args, "exit_code", 0)

    def mismatch(self, marker: str, entry: str, declared: str, message: str) -> None:
        self.repo.pending("2.1.0" if entry == "minor" else "2.0.1", [(entry, "Change the tool")])
        self.repo.write("src/tool.rs", "// changed behaviour\n")
        self.repo.commit(f"{marker}: change the tool")
        result, code = self.preflight(body=self.repo.body(declared))
        self.assertEqual((result["status"], code), ("warn", 0))
        self.assertIn(message, " ".join(result["notes"]))

    def test_pr99_entry_equality_warns_without_blocking(self) -> None:
        self.mismatch("fix", "minor", "patch", "must equal")

    def test_pr111_minor_marker_floor_warns_without_blocking(self) -> None:
        self.mismatch("feat", "minor", "patch", "below marker floor minor")

    def test_pr97_patch_marker_floor_warns_without_blocking(self) -> None:
        self.mismatch("fix", "patch", "none", "below marker floor patch")

    def test_an_unreadable_or_invalid_draft_warns_without_blocking(self) -> None:
        for contents in [b"no impact section", b"\xff"]:
            with self.subTest(contents=contents):
                path = self.repo.root / ".git" / "invalid.md"
                path.write_bytes(contents)
                result, code = self.preflight(body_file=path)
                self.assertEqual((result["status"], code), ("warn", 0))
                self.assertIn("PR release-impact warning", " ".join(result["notes"]))
        result, code = self.preflight(body_file=path.with_name("missing.md"))
        self.assertEqual((result["status"], code), ("warn", 0))

    def test_the_environment_draft_is_checked_when_no_argument_is_given(self) -> None:
        self.repo.write("src/tool.rs", "// changed behaviour\n")
        head = self.repo.commit("feat: change the tool")
        path = self.repo.root / ".git" / "draft.md"
        path.write_text(self.repo.body("patch"))
        args = self.repo.args(head=head, branch="feat/work", remote="origin", target="", base="", body_file=None)
        output = io.StringIO()
        with contextlib.redirect_stdout(output), mock.patch.dict(os.environ, {"CODEFLOW_PR_DRAFT": str(path)}):
            release.preflight(args)
        result = json.loads(output.getvalue())
        self.assertEqual(result["status"], "warn")
        self.assertIn("below marker floor minor", " ".join(result["notes"]))

    def test_no_body_says_the_floor_and_equality_were_not_checked(self) -> None:
        result, code = self.preflight()
        self.assertEqual(code, 0)
        self.assertIn("marker floor and entry equality not checked", " ".join(result["notes"]))

    def test_a_behaviour_change_without_an_entry_warns_and_never_blocks(self) -> None:
        self.repo.write("src/tool.rs", "fn main() {}\n")
        self.repo.commit("wip: start the tool")
        result, code = self.preflight()
        self.assertEqual((result["status"], code), ("warn", 0))
        self.assertIn("src/tool.rs", " ".join(result["notes"]))
        self.assertIn("not checked against the host", result["notes"][0])
        self.assertEqual(result["host"], "not checked against the host")

    def test_an_entry_or_a_none_intent_silences_the_warning(self) -> None:
        self.repo.write("src/tool.rs", "fn main() {}\n")
        self.repo.commit("chore: internal tool")
        result, _ = self.preflight(body=self.repo.body("none"))
        self.assertEqual(result["status"], "ok")
        self.repo.pending("2.0.1", [("patch", "Fix the tool")])
        self.repo.commit("fix: the tool")
        self.assertEqual(self.preflight()[0]["status"], "ok")

    def test_documentation_and_records_are_not_behaviour(self) -> None:
        self.repo.write("docs/guide.md", "guide\n")
        self.repo.write("project-management/tasks/TSK-001.md", "record\n")
        self.repo.commit("docs: guide")
        self.assertEqual(self.preflight()[0]["status"], "ok")

    def test_a_push_that_breaks_a_valid_tree_blocks(self) -> None:
        self.repo.pending("2.0.1", [("patch", "Fix the tool")])
        self.repo.write_stamps("2.0.0")
        self.repo.commit("fix: the tool")
        result, code = self.preflight()
        self.assertEqual((result["status"], code), ("blocked", 1))
        self.assertIn("breaks the release tree", " ".join(result["notes"]))

    def test_a_tree_already_invalid_at_the_base_only_warns(self) -> None:
        command(self.repo.root, "git", "switch", "-q", "main")
        self.repo.pending("2.0.1", [("patch", "Fix the tool")])
        self.repo.write_stamps("2.0.0")
        self.repo.commit("fix: the tool")
        command(self.repo.root, "git", "switch", "-q", "-C", "feat/work")
        self.repo.write("docs/note.md", "note\n")
        self.repo.commit("docs: note")
        result, code = self.preflight()
        self.assertEqual((result["status"], code), ("warn", 0))
        self.assertIn("typed repair", " ".join(result["notes"]))

    def test_a_task_branch_is_compared_with_its_recorded_target(self) -> None:
        command(self.repo.root, "git", "switch", "-q", "-c", "integration/EPC-001-line", "main")
        self.repo.write("line.txt", "line\n")
        line = self.repo.commit("chore: line work")
        command(self.repo.root, "git", "switch", "-q", "-c", "task/TSK-001-work")
        self.repo.write(
            "project-management/tasks/TSK-001.md",
            '---\nid: TSK-001\nintegration_target: "integration/EPC-001-line" # target\n---\n',
        )
        self.repo.commit("docs: record")
        head = command(self.repo.root, "git", "rev-parse", "HEAD")
        self.assertEqual(
            release.target_for_branch("task/TSK-001-work", head, self.repo.load(), cwd=self.repo.root),
            "integration/EPC-001-line",
        )
        result, _ = self.preflight(branch="task/TSK-001-work")
        self.assertEqual(result["status"], "ok", result)
        self.assertNotIn("line.txt", json.dumps(result))
        self.assertEqual(release.resolve_pr_base(self.repo.args(
            base="", target="", branch="task/TSK-001-work", remote="origin"
        ), head, self.repo.load())[0], line)

    def test_structural_check_state_reports_the_host_as_unchecked(self) -> None:
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            release.check_state(self.repo.args(ref="HEAD", structural=True))
        result = json.loads(output.getvalue())
        self.assertEqual((result["status"], result["host"]), ("ok", "not checked against the host"))

    def test_check_state_refuses_a_section_the_plan_cannot_carry(self) -> None:
        # About 235 KB of section, whose quotes and line ends JSON escapes,
        # takes well over 1 MB of UTF-16 job output when carried twice.
        detail = 'a "quoted" word\n  ' * 100
        self.repo.pending("2.0.1", [("patch", f"Fix {index}", detail) for index in range(130)])
        self.repo.commit("fix: a very long section")
        with self.assertRaisesRegex(release.ReleaseError, "release plan's job output"):
            release.check_state(self.repo.args(ref="HEAD", structural=True))

    def test_check_state_refuses_pending_notes_github_would_refuse(self) -> None:
        self.repo.pending("2.0.1", [("patch", f"Fix {index} {'word ' * 200}") for index in range(130)])
        self.repo.commit("fix: many fixes")
        with self.assertRaisesRegex(release.ReleaseError, "even with each entry cut to its label"):
            release.check_state(self.repo.args(ref="HEAD", structural=True))
        self.repo.pending("2.0.1", [("patch", f"Fix {index}", "detail " * 200) for index in range(130)])
        self.repo.commit("fix: shorter labels")
        with contextlib.redirect_stdout(io.StringIO()):
            release.check_state(self.repo.args(ref="HEAD", structural=True))


class BehaviourPathTests(unittest.TestCase):
    """TSK-106 AC-10: the behaviour paths and release contract members of the
    one path-set table, read the way `classify.rs` reads them."""

    sets = tomllib.loads((REPOSITORY / release.PATH_SETS).read_text(encoding="utf-8"))

    def test_every_member_example_classifies(self) -> None:
        for member in self.sets["not_behaviour"]:
            self.assertFalse(release.is_behaviour_path(member["example"], self.sets), member)
        for member in self.sets["behaviour_always"]:
            self.assertTrue(release.is_behaviour_path(member["example"], self.sets), member)
        for path, behaviour in [
            ("crates/codeflow-core/src/lib.rs", True),
            ("scripts/release.py", True),
            ("README.md", True),
            ("assets/base/agents/skills/cf-ship/SKILL.md", True),
            ("docs/releasing.md", False),
            ("docs/verification/evidence/tsk-106/journey.txt", False),
            ("project-management/templates/task.md", False),
            ("assets/base/pm/spec.md.tmpl", False),
        ]:
            with self.subTest(path=path):
                self.assertEqual(release.is_behaviour_path(path, self.sets), behaviour)

    def test_each_release_contract_member_is_watched(self) -> None:
        watched = release.load_config(release.DEFAULT_CONFIG)["watched_contract_paths"]
        members = [m for m in self.sets["adopter_facing"] if m.get("release_contract")]
        self.assertEqual([m["member"] for m in members], ["policy", "record_schema"])
        for member in members:
            for path in [member["example"], *(g.replace("**", "x/y.md") for g in member["patterns"])]:
                with self.subTest(path=path):
                    self.assertTrue(release.matches_any(path, watched), path)


class ErrataTests(unittest.TestCase):
    """TSK-106 AC-7 (R-96): errata are dated notes outside frozen bytes."""

    PUBLISHED = "## [2.1.0] - 2026-02-01\n\n- feature\n\n## [2.0.0] - 2026-01-01\n\n- public\n"

    def test_a_dated_erratum_before_the_sections_is_accepted(self) -> None:
        text = "# Changelog\n\n## Errata\n\n- 2026-09-27, 2.0.0: the note meant `run`.\n\n" + self.PUBLISHED
        release.validate_errata(text)
        self.assertEqual(
            release.published_snapshot(text, "2.1.0"),
            release.published_snapshot("# Changelog\n\n" + self.PUBLISHED, "2.1.0"),
        )

    def test_misplaced_undated_or_unpublished_errata_fail(self) -> None:
        for text, message in [
            ("# Changelog\n\n" + self.PUBLISHED + "\n## Errata\n\n- 2026-09-27, 2.0.0: x\n", "before the first"),
            ("# Changelog\n\n## Errata\n\n- 2.0.0: x\n\n" + self.PUBLISHED, "YYYY-MM-DD"),
            ("# Changelog\n\n## Errata\n\n- 2026-09-27, 9.9.9: x\n\n" + self.PUBLISHED, "not a published"),
        ]:
            with self.subTest(message=message), self.assertRaisesRegex(release.ReleaseError, message):
                release.validate_errata(text)

    def test_the_repository_errata_sit_outside_frozen_bytes(self) -> None:
        text = (REPOSITORY / ARCHIVE).read_text(encoding="utf-8")
        release.validate_errata(text)
        self.assertIn("## Errata", text)
        self.assertLess(text.index("## Errata"), text.index("## ["))


class PublicationWorkflowTests(unittest.TestCase):
    """TSK-106 AC-8: the release-state job moved to its own workflow, and
    publication reads each configured workflow's latest main-push run."""

    def setUp(self) -> None:
        self.repo = Repository()
        config = json.loads(self.repo.config.read_text())
        config["publication_workflows"] = [
            ".github/workflows/codeflow-ci.yml",
            ".github/workflows/codeflow-release.yml",
        ]
        self.repo.config.write_text(json.dumps(config))

    def tearDown(self) -> None:
        self.repo.cleanup()

    def test_checks_come_from_each_workflow_latest_main_push(self) -> None:
        source = self.repo.target
        names = release.load_config(self.repo.config)["required_publication_checks"]
        checks = [
            {
                "id": index,
                "name": name,
                "head_sha": source,
                "status": "completed",
                "conclusion": "success",
                "app": {"slug": "github-actions"},
                "check_suite": {"id": 901 if name == "release state" else 900},
            }
            for index, name in enumerate(names, 1)
        ]
        state = self.repo.root / "checks.json"
        state.write_text(json.dumps([{"check_runs": checks}]))
        def run(path: str, suite: int, conclusion: str = "success") -> dict[str, object]:
            return {
                "id": suite, "run_number": suite, "run_attempt": 1, "check_suite_id": suite,
                "event": "push", "head_branch": "main", "head_sha": source, "path": path,
                "status": "completed", "conclusion": conclusion,
            }
        ci, rel = self.repo.root / "ci.json", self.repo.root / "release.json"
        ci.write_text(json.dumps([{"workflow_runs": [run(".github/workflows/codeflow-ci.yml", 900)]}]))
        rel.write_text(json.dumps([{"workflow_runs": [run(".github/workflows/codeflow-release.yml", 901)]}]))
        args = self.repo.args(state=state, runs_state=[ci, rel], source=source)
        release.verify_checks(args)
        with self.assertRaisesRegex(release.ReleaseError, "lacks its codeflow-release main-push"):
            release.verify_checks(self.repo.args(state=state, runs_state=[ci], source=source))
        rel.write_text(json.dumps([{"workflow_runs": [run(".github/workflows/codeflow-release.yml", 901, "failure")]}]))
        with self.assertRaisesRegex(release.ReleaseError, "codeflow-release main-push workflow run is not"):
            release.verify_checks(args)

    def _make_check(
        self,
        check_id: int,
        name: str,
        suite: int,
        *,
        source: str | None = None,
        status: str = "completed",
        conclusion: str | None = "success",
    ) -> dict[str, object]:
        return {
            "id": check_id,
            "name": name,
            "head_sha": source or self.repo.target,
            "status": status,
            "conclusion": conclusion,
            "app": {"slug": "github-actions"},
            "check_suite": {"id": suite},
        }

    def _make_workflow_run(
        self,
        path: str,
        suite: int,
        *,
        event: str = "push",
        head_branch: str = "main",
        head_sha: str | None = None,
        run_number: int | None = None,
        run_attempt: int = 1,
        run_id: int | None = None,
        status: str = "completed",
        conclusion: str | None = "success",
    ) -> dict[str, object]:
        return {
            "id": run_id if run_id is not None else suite,
            "run_number": run_number if run_number is not None else suite,
            "run_attempt": run_attempt,
            "check_suite_id": suite,
            "event": event,
            "head_branch": head_branch,
            "head_sha": head_sha or self.repo.target,
            "path": path,
            "status": status,
            "conclusion": conclusion,
        }

    def _verify(
        self,
        checks: list[dict[str, object]],
        ci_runs: list[dict[str, object]],
        rel_runs: list[dict[str, object]],
    ) -> None:
        self._verify_pages(
            [{"check_runs": checks}],
            [{"workflow_runs": ci_runs}],
            [{"workflow_runs": rel_runs}],
        )

    def _verify_pages(
        self,
        check_pages: list[dict[str, object]],
        ci_pages: list[dict[str, object]],
        rel_pages: list[dict[str, object]],
    ) -> None:
        state = self.repo.root / "checks.json"
        ci = self.repo.root / "ci.json"
        rel = self.repo.root / "release.json"
        state.write_text(json.dumps(check_pages))
        ci.write_text(json.dumps(ci_pages))
        rel.write_text(json.dumps(rel_pages))
        args = self.repo.args(state=state, runs_state=[ci, rel], source=self.repo.target)
        release.verify_checks(args)

    def test_mixed_push_and_workflow_dispatch_passes(self) -> None:
        # (a) push runs release state, secret scan, security review and skips gates/windows;
        # workflow_dispatch passes gates/windows on exact main SHA.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        ci_dispatch = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 902, event="workflow_dispatch"
        )
        checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 900, conclusion="skipped"),
            self._make_check(5, "windows", 900, conclusion="skipped"),
            self._make_check(6, "codeflow gates", 902),
            self._make_check(7, "windows", 902),
        ]
        self._verify(checks, [ci_push, ci_dispatch], [rel_push])

        # Shared check_suite_id across codeflow-ci and codeflow-release on push, plus a later
        # push rerun whose skipped gates/windows carry higher check IDs than dispatch's passes.
        shared_ci_push = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 950, event="push", run_id=950, run_number=950, run_attempt=2
        )
        shared_rel_push = self._make_workflow_run(
            ".github/workflows/codeflow-release.yml", 950, event="push", run_id=951, run_number=951
        )
        shared_checks = [
            self._make_check(10, "release state", 950),
            self._make_check(11, "codeflow gates", 902),
            self._make_check(12, "windows", 902),
            self._make_check(20, "secret scan", 950),
            self._make_check(21, "security review", 950),
            self._make_check(22, "codeflow gates", 950, conclusion="skipped"),
            self._make_check(23, "windows", 950, conclusion="skipped"),
        ]
        self._verify(shared_checks, [shared_ci_push, ci_dispatch], [shared_rel_push])

    def test_mixed_push_and_schedule_passes(self) -> None:
        # (b) push + schedule on exact main SHA satisfies all five required checks.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        ci_schedule = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 902, event="schedule"
        )
        checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 900, conclusion="skipped"),
            self._make_check(5, "windows", 900, conclusion="skipped"),
            self._make_check(6, "codeflow gates", 902),
            self._make_check(7, "windows", 902),
        ]
        self._verify(checks, [ci_push, ci_schedule], [rel_push])

    def test_both_full_verdicts_come_from_one_run(self) -> None:
        # A night run that passed only the Linux gates and a manual run that
        # passed only Windows are two half runs, never one full run.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        night = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 902, event="schedule")
        manual = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 903, event="workflow_dispatch")
        short = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
        ]

        def in_run(check: dict[str, object], run_id: int) -> dict[str, object]:
            url = f"https://example.invalid/owner/project/actions/runs/{run_id}/job/1"
            return {**check, "details_url": url, "html_url": url}

        split = {
            "the other verdict is absent": [
                self._make_check(6, "codeflow gates", 902),
                self._make_check(7, "windows", 903),
            ],
            "the other verdict was skipped earlier": [
                self._make_check(4, "windows", 902, conclusion="skipped"),
                self._make_check(5, "codeflow gates", 903, conclusion="skipped"),
                self._make_check(6, "codeflow gates", 902),
                self._make_check(7, "windows", 903),
            ],
            "the other verdict failed earlier": [
                self._make_check(4, "windows", 902, conclusion="failure"),
                self._make_check(6, "codeflow gates", 902),
                self._make_check(7, "windows", 903),
            ],
            "the checks name their runs": [
                in_run(self._make_check(6, "codeflow gates", 902), 902),
                in_run(self._make_check(7, "windows", 903), 903),
            ],
        }
        for label, checks in split.items():
            for first, second in ((night, manual), (manual, night)):
                with self.subTest(split=label, first=first["event"]):
                    with self.assertRaisesRegex(release.ReleaseError, "no single full run"):
                        self._verify([*short, *checks], [ci_push, first, second], [rel_push])

        # A record whose suite and URL name different runs counts for neither.
        for suite, named in ((903, 902), (902, 903)):
            with self.subTest(suite=suite, named=named):
                gates_run = 902
                disagreeing = in_run(self._make_check(7, "windows", suite), named)
                gates = in_run(self._make_check(6, "codeflow gates", gates_run), gates_run)
                with self.assertRaisesRegex(release.ReleaseError, "checks: windows$"):
                    self._verify([*short, gates, disagreeing], [ci_push, night, manual], [rel_push])
                # It cannot stand after a full run, and an earlier one does no harm.
                whole = in_run(self._make_check(5, "windows", gates_run), gates_run)
                with self.assertRaisesRegex(release.ReleaseError, "checks: windows$"):
                    self._verify([*short, whole, gates, disagreeing], [ci_push, night, manual], [rel_push])
                earlier = in_run(self._make_check(4, "windows", suite), named)
                self._verify([*short, earlier, whole, gates], [ci_push, night, manual], [rel_push])

        # Two full runs whose checks were created in turns: each passed both.
        self._verify(
            [
                *short,
                self._make_check(4, "windows", 902),
                self._make_check(5, "codeflow gates", 903),
                self._make_check(6, "codeflow gates", 902),
                self._make_check(7, "windows", 903),
            ],
            [ci_push, night, manual],
            [rel_push],
        )
        # One full run beside a run that gave only one verdict is enough.
        self._verify(
            [
                *short,
                in_run(self._make_check(4, "codeflow gates", 902), 902),
                in_run(self._make_check(5, "windows", 902), 902),
                in_run(self._make_check(6, "windows", 903), 903),
            ],
            [ci_push, night, manual],
            [rel_push],
        )

    def test_newer_failure_after_earlier_success_fails_closed(self) -> None:
        # (c) earlier workflow_dispatch pass must never mask a newer failure at the same SHA.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        dispatch_ok = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 902, event="workflow_dispatch"
        )
        dispatch_fail = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 903, event="workflow_dispatch", conclusion="failure"
        )
        checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 902),
            self._make_check(6, "codeflow gates", 903),
            self._make_check(7, "windows", 903, conclusion="failure"),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "not successful"):
            self._verify(checks, [ci_push, dispatch_ok, dispatch_fail], [rel_push])

        # Even if a newer schedule workflow run concludes success, a newer failed check run
        # inside that suite must supersede the earlier passing check run.
        schedule_ok_meta = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 904, event="schedule"
        )
        cross_event_checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 902),
            self._make_check(8, "codeflow gates", 904),
            self._make_check(9, "windows", 904, conclusion="failure"),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "windows"):
            self._verify(cross_event_checks, [ci_push, dispatch_ok, schedule_ok_meta], [rel_push])

        # A rerun of an older workflow_dispatch run producing a higher-id failure check run
        # must also supersede a newer passing run's check.
        dispatch_ok_2 = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 905, event="workflow_dispatch"
        )
        rerun_failure_checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 905),
            self._make_check(5, "windows", 905),
            self._make_check(20, "windows", 902, conclusion="failure"),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "windows"):
            self._verify(rerun_failure_checks, [ci_push, dispatch_ok, dispatch_ok_2], [rel_push])

        # A newer selected workflow_dispatch run that omits a required check cannot inherit
        # a passing check from an older superseded workflow_dispatch run.
        inherited_checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 902),
            self._make_check(6, "codeflow gates", 905),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "windows"):
            self._verify(inherited_checks, [ci_push, dispatch_ok, dispatch_ok_2], [rel_push])

    def test_newer_in_progress_check_after_earlier_success_fails_closed(self) -> None:
        # (d) an in-progress newer workflow run or check run must fail closed.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        dispatch_ok = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 902, event="workflow_dispatch"
        )
        dispatch_running = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml",
            903,
            event="workflow_dispatch",
            status="in_progress",
            conclusion=None,
        )
        base_checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 902),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "not successful"):
            self._verify(base_checks, [ci_push, dispatch_ok, dispatch_running], [rel_push])

        # Newer in-progress check run inside an otherwise completed suite fails closed.
        in_progress_checks = [
            *base_checks,
            self._make_check(10, "windows", 902, status="in_progress", conclusion=None),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "windows"):
            self._verify(in_progress_checks, [ci_push, dispatch_ok], [rel_push])

    def test_wrong_branch_workflow_dispatch_fails_closed(self) -> None:
        # (e) workflow_dispatch on a non-main branch is rejected even at exact head_sha.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        wrong_branch = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml",
            902,
            event="workflow_dispatch",
            head_branch="fix/other-branch",
        )
        checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 900, conclusion="skipped"),
            self._make_check(5, "windows", 900, conclusion="skipped"),
            self._make_check(6, "codeflow gates", 902),
            self._make_check(7, "windows", 902),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "codeflow gates, windows"):
            self._verify(checks, [ci_push, wrong_branch], [rel_push])

    def test_wrong_sha_workflow_dispatch_fails_closed(self) -> None:
        # (f) workflow_dispatch for a different SHA is rejected even on main.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        wrong_sha = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml",
            902,
            event="workflow_dispatch",
            head_sha="f" * 40,
        )
        checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 900, conclusion="skipped"),
            self._make_check(5, "windows", 900, conclusion="skipped"),
            self._make_check(6, "codeflow gates", 902),
            self._make_check(7, "windows", 902),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "codeflow gates, windows"):
            self._verify(checks, [ci_push, wrong_sha], [rel_push])

    def test_pull_request_and_pull_request_target_events_fail_closed(self) -> None:
        # (g) pull_request and pull_request_target runs are never accepted for publication.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        for event in ("pull_request", "pull_request_target"):
            with self.subTest(event=event):
                pr_run = self._make_workflow_run(
                    ".github/workflows/codeflow-ci.yml", 902, event=event, head_branch="main"
                )
                checks = [
                    self._make_check(1, "release state", 901),
                    self._make_check(2, "secret scan", 900),
                    self._make_check(3, "security review", 900),
                    self._make_check(4, "codeflow gates", 900, conclusion="skipped"),
                    self._make_check(5, "windows", 900, conclusion="skipped"),
                    self._make_check(6, "codeflow gates", 902),
                    self._make_check(7, "windows", 902),
                ]
                with self.assertRaisesRegex(release.ReleaseError, "codeflow gates, windows"):
                    self._verify(checks, [ci_push, pr_run], [rel_push])

    def test_skipped_only_checks_fail_closed(self) -> None:
        # (h) push-skipped gates/windows without a passing dispatch/schedule fail closed.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 900, conclusion="skipped"),
            self._make_check(5, "windows", 900, conclusion="skipped"),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "codeflow gates, windows"):
            self._verify(checks, [ci_push], [rel_push])

        # A skipped check on workflow_dispatch is never ignored and supersedes an earlier pass.
        ci_schedule = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 902, event="schedule"
        )
        ci_dispatch = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 903, event="workflow_dispatch"
        )
        dispatch_skipped = [
            *checks,
            self._make_check(6, "codeflow gates", 902),
            self._make_check(7, "windows", 902),
            self._make_check(8, "codeflow gates", 903),
            self._make_check(9, "windows", 903, conclusion="skipped"),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "windows"):
            self._verify(dispatch_skipped, [ci_push, ci_schedule, ci_dispatch], [rel_push])

    def test_codeflow_release_workflow_stays_push_only(self) -> None:
        # (i) codeflow-release.yml must accept push only, never workflow_dispatch or schedule.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        ci_dispatch = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 902, event="workflow_dispatch"
        )
        for event in ("workflow_dispatch", "schedule"):
            with self.subTest(event=event):
                rel_non_push = self._make_workflow_run(
                    ".github/workflows/codeflow-release.yml", 901, event=event
                )
                checks = [
                    self._make_check(1, "release state", 901),
                    self._make_check(2, "secret scan", 900),
                    self._make_check(3, "security review", 900),
                    self._make_check(4, "codeflow gates", 902),
                    self._make_check(5, "windows", 902),
                ]
                with self.assertRaisesRegex(release.ReleaseError, "lacks its codeflow-release main-push"):
                    self._verify(checks, [ci_push, ci_dispatch], [rel_non_push])

    def test_in_progress_rerun_of_older_run_number_fails_closed(self) -> None:
        # H1: an active rerun of an older run_number (higher run_attempt, status=in_progress,
        # no new check runs yet) must fail closed even when a newer run_number passed.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        older_active_rerun = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml",
            899,
            event="workflow_dispatch",
            run_number=899,
            run_attempt=2,
            status="in_progress",
            conclusion=None,
        )
        newer_passing = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml",
            902,
            event="workflow_dispatch",
            run_number=902,
            run_attempt=1,
        )
        checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 902),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "active"):
            self._verify(checks, [ci_push, older_active_rerun, newer_passing], [rel_push])

    def test_malformed_qualifying_runs_and_checks_fail_closed(self) -> None:
        # H2: malformed qualifying workflow runs or required check runs must fail closed,
        # never drop out and restore an earlier passing result.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        ci_dispatch = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 902, event="workflow_dispatch"
        )
        base_checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 902),
        ]
        for field in ("id", "run_number", "run_attempt", "check_suite_id"):
            with self.subTest(malformed_workflow_field=field):
                bad_run = {
                    **self._make_workflow_run(
                        ".github/workflows/codeflow-ci.yml",
                        903,
                        event="workflow_dispatch",
                        conclusion="failure",
                    ),
                    field: None,
                }
                with self.assertRaisesRegex(release.ReleaseError, "malformed"):
                    self._verify_pages(
                        [{"check_runs": base_checks}],
                        [{"workflow_runs": [ci_push, ci_dispatch]}, {"workflow_runs": [bad_run]}],
                        [{"workflow_runs": [rel_push]}],
                    )

        # Malformed check run with id: None on page 2 must fail closed.
        bad_id_check = {**self._make_check(99, "windows", 902, conclusion="failure"), "id": None}
        with self.assertRaisesRegex(release.ReleaseError, "malformed"):
            self._verify_pages(
                [{"check_runs": base_checks}, {"check_runs": [bad_id_check]}],
                [{"workflow_runs": [ci_push, ci_dispatch]}],
                [{"workflow_runs": [rel_push]}],
            )

        # Malformed check run with check_suite.id: None on exact SHA must fail closed.
        bad_suite_check = {
            **self._make_check(99, "windows", 902, conclusion="failure"),
            "check_suite": {"id": None},
        }
        with self.assertRaisesRegex(release.ReleaseError, "malformed"):
            self._verify_pages(
                [{"check_runs": base_checks}, {"check_runs": [bad_suite_check]}],
                [{"workflow_runs": [ci_push, ci_dispatch]}],
                [{"workflow_runs": [rel_push]}],
            )

        # Zero values (run_number=0, id=0, run_attempt=0, check_suite_id=0) must fail closed.
        for field in ("id", "run_number", "run_attempt", "check_suite_id"):
            with self.subTest(zero_workflow_field=field):
                zero_run = {
                    **self._make_workflow_run(
                        ".github/workflows/codeflow-ci.yml",
                        903,
                        event="workflow_dispatch",
                        conclusion="failure",
                    ),
                    field: 0,
                }
                with self.assertRaisesRegex(release.ReleaseError, "malformed"):
                    self._verify_pages(
                        [{"check_runs": base_checks}],
                        [{"workflow_runs": [ci_push, ci_dispatch]}, {"workflow_runs": [zero_run]}],
                        [{"workflow_runs": [rel_push]}],
                    )

        zero_id_check = {**self._make_check(99, "windows", 902, conclusion="failure"), "id": 0}
        with self.assertRaisesRegex(release.ReleaseError, "malformed"):
            self._verify_pages(
                [{"check_runs": base_checks}, {"check_runs": [zero_id_check]}],
                [{"workflow_runs": [ci_push, ci_dispatch]}],
                [{"workflow_runs": [rel_push]}],
            )

        # Exact-SHA required check missing app or check_suite metadata must fail closed.
        for label, bad_check in [
            ("missing_app", {k: v for k, v in self._make_check(99, "windows", 902, conclusion="failure").items() if k != "app"}),
            ("null_app", {**self._make_check(99, "windows", 902, conclusion="failure"), "app": None}),
            ("empty_app_slug", {**self._make_check(99, "windows", 902, conclusion="failure"), "app": {"slug": ""}}),
            ("missing_suite", {k: v for k, v in self._make_check(99, "windows", 902, conclusion="failure").items() if k != "check_suite"}),
            ("zero_suite_id", {**self._make_check(99, "windows", 902, conclusion="failure"), "check_suite": {"id": 0}}),
        ]:
            with self.subTest(missing_metadata=label):
                with self.assertRaisesRegex(release.ReleaseError, "malformed"):
                    self._verify_pages(
                        [{"check_runs": base_checks}, {"check_runs": [bad_check]}],
                        [{"workflow_runs": [ci_push, ci_dispatch]}],
                        [{"workflow_runs": [rel_push]}],
                    )

        # Conflicting duplicate workflow run ID across pages fails closed in both orders.
        for field, alt_value in [
            ("status", "in_progress"),
            ("conclusion", "failure"),
            ("check_suite_id", 999),
            ("event", "schedule"),
            ("head_sha", "f" * 40),
            ("head_branch", "other"),
            ("path", ".github/workflows/other.yml"),
        ]:
            conflict = {**ci_dispatch, field: alt_value}
            for order_name, pages in [
                ("pass_first", [{"workflow_runs": [ci_push, ci_dispatch]}, {"workflow_runs": [conflict]}]),
                ("conflict_first", [{"workflow_runs": [ci_push, conflict]}, {"workflow_runs": [ci_dispatch]}]),
            ]:
                with self.subTest(conflict_field=field, order=order_name):
                    with self.assertRaisesRegex(release.ReleaseError, "conflicting duplicate"):
                        self._verify_pages(
                            [{"check_runs": base_checks}],
                            pages,
                            [{"workflow_runs": [rel_push]}],
                        )

    def test_required_checks_enforce_workflow_provenance(self) -> None:
        # M1: a CI workflow_dispatch check named "release state" cannot satisfy "release state"
        # when the codeflow-release push suite lacks one.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        ci_dispatch = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 902, event="workflow_dispatch"
        )
        spoofed_release_state = [
            self._make_check(1, "release state", 902),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 902),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "release state"):
            self._verify(spoofed_release_state, [ci_push, ci_dispatch], [rel_push])

        # Conversely, codeflow-release push cannot satisfy codeflow-ci checks.
        spoofed_ci_check = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 901),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "windows"):
            self._verify(spoofed_ci_check, [ci_push, ci_dispatch], [rel_push])

        # Shared push check_suite_id: a check carrying the wrong workflow's run ID in
        # details_url or html_url must fail closed, while the owning workflow's run ID passes.
        shared_ci_push = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 950, event="push", run_id=950, run_number=950
        )
        shared_rel_push = self._make_workflow_run(
            ".github/workflows/codeflow-release.yml", 950, event="push", run_id=951, run_number=951
        )
        shared_base = [
            self._make_check(2, "secret scan", 950),
            self._make_check(3, "security review", 950),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 902),
        ]
        # Passing case when details_url/html_url match owning workflow run ID 951.
        valid_rel_url = {
            **self._make_check(1, "release state", 950),
            "details_url": "https://github.com/sathyassn/codeflow/actions/runs/951/job/100",
            "html_url": "https://github.com/sathyassn/codeflow/actions/runs/951/job/100",
        }
        self._verify([valid_rel_url, *shared_base], [shared_ci_push, ci_dispatch], [shared_rel_push])

        for url_field in ("details_url", "html_url"):
            with self.subTest(spoofed_shared_suite_url=url_field):
                spoofed_shared_rel = {
                    **self._make_check(1, "release state", 950),
                    url_field: "https://github.com/sathyassn/codeflow/actions/runs/950/job/200",
                }
                with self.assertRaisesRegex(release.ReleaseError, "release state"):
                    self._verify(
                        [spoofed_shared_rel, *shared_base],
                        [shared_ci_push, ci_dispatch],
                        [shared_rel_push],
                    )

        # Single-workflow config omitting codeflow-release.yml cannot reassign "release state"
        # to codeflow-ci.yml.
        config = json.loads(self.repo.config.read_text())
        config["publication_workflows"] = [".github/workflows/codeflow-ci.yml"]
        self.repo.config.write_text(json.dumps(config))
        with self.assertRaisesRegex(release.ReleaseError, "owning workflow"):
            self._verify(
                [self._make_check(1, "release state", 900), *shared_base],
                [ci_push, ci_dispatch],
                [],
            )

        # Unmapped required check in config fails closed.
        config["publication_workflows"] = [
            ".github/workflows/codeflow-ci.yml",
            ".github/workflows/codeflow-release.yml",
        ]
        config["required_publication_checks"].append("unmapped check")
        self.repo.config.write_text(json.dumps(config))
        valid_checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 902),
            self._make_check(6, "unmapped check", 902),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "owning workflow"):
            self._verify(valid_checks, [ci_push, ci_dispatch], [rel_push])

    def test_wrong_sha_check_run_and_multi_page_inventories(self) -> None:
        # L1: an exact-SHA workflow run whose check run carries a different head_sha fails closed.
        ci_push = self._make_workflow_run(".github/workflows/codeflow-ci.yml", 900, event="push")
        rel_push = self._make_workflow_run(".github/workflows/codeflow-release.yml", 901, event="push")
        ci_dispatch = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 902, event="workflow_dispatch"
        )
        wrong_sha_check = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 902),
            self._make_check(5, "windows", 902, source="f" * 40),
        ]
        with self.assertRaisesRegex(release.ReleaseError, "windows"):
            self._verify(wrong_sha_check, [ci_push, ci_dispatch], [rel_push])

        # Multi-page passing inventory across two check pages and two workflow-run pages.
        page1_checks = [
            self._make_check(1, "release state", 901),
            self._make_check(2, "secret scan", 900),
            self._make_check(3, "security review", 900),
            self._make_check(4, "codeflow gates", 900, conclusion="skipped"),
            self._make_check(5, "windows", 900, conclusion="skipped"),
        ]
        page2_checks = [
            self._make_check(6, "codeflow gates", 902),
            self._make_check(7, "windows", 902),
        ]
        self._verify_pages(
            [{"check_runs": page1_checks}, {"check_runs": page2_checks}],
            [{"workflow_runs": [ci_push]}, {"workflow_runs": [ci_dispatch]}],
            [{"workflow_runs": [rel_push]}],
        )

        # Page 2 carries a newer failed workflow run -> fails closed.
        ci_dispatch_fail = self._make_workflow_run(
            ".github/workflows/codeflow-ci.yml", 903, event="workflow_dispatch", conclusion="failure"
        )
        with self.assertRaisesRegex(release.ReleaseError, "not successful"):
            self._verify_pages(
                [{"check_runs": page1_checks}, {"check_runs": page2_checks}],
                [{"workflow_runs": [ci_push, ci_dispatch]}, {"workflow_runs": [ci_dispatch_fail]}],
                [{"workflow_runs": [rel_push]}],
            )

        # Page 2 carries a newer failed check run -> fails closed.
        with self.assertRaisesRegex(release.ReleaseError, "windows"):
            self._verify_pages(
                [
                    {"check_runs": [*page1_checks, *page2_checks]},
                    {"check_runs": [self._make_check(8, "windows", 902, conclusion="failure")]},
                ],
                [{"workflow_runs": [ci_push, ci_dispatch]}],
                [{"workflow_runs": [rel_push]}],
            )

        # Conflicting duplicate check-run IDs across pages fail closed in either order.
        conflict_fail = self._make_check(7, "windows", 902, conclusion="failure")
        with self.assertRaisesRegex(release.ReleaseError, "windows"):
            self._verify_pages(
                [{"check_runs": [*page1_checks, *page2_checks]}, {"check_runs": [conflict_fail]}],
                [{"workflow_runs": [ci_push, ci_dispatch]}],
                [{"workflow_runs": [rel_push]}],
            )
        with self.assertRaisesRegex(release.ReleaseError, "windows"):
            self._verify_pages(
                [{"check_runs": [*page1_checks, conflict_fail]}, {"check_runs": page2_checks}],
                [{"workflow_runs": [ci_push, ci_dispatch]}],
                [{"workflow_runs": [rel_push]}],
            )


class NonUtf8TextTests(unittest.TestCase):
    """Issue 79: command output that is not UTF-8 is read lossily, never fatal."""

    def test_output_that_is_not_utf8_does_not_stop_the_release_reader(self) -> None:
        raw = [sys.executable, "-c", "import sys; sys.stdout.buffer.write(b'fix: caf\\xe9')"]
        self.assertEqual(release.run(raw).stdout, "fix: caf\ufffd")


class ChangedPathTests(unittest.TestCase):
    """Issue 79: a changed path is an exact name, so a watch pattern still sees it."""

    def test_a_path_that_is_not_utf8_matches_a_one_byte_wildcard(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            blob = subprocess.run(
                ["git", "hash-object", "-w", "--stdin"],
                cwd=root, input=b"x", stdout=subprocess.PIPE, check=True,
            ).stdout.decode().strip()
            env = {
                **os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.test",
                "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.test",
                "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null",
            }
            def commit(message: str) -> str:
                subprocess.run(["git", "commit", "-q", "--allow-empty", "-m", message], cwd=root, env=env, check=True)
                return subprocess.run(["git", "rev-parse", "HEAD"], cwd=root, stdout=subprocess.PIPE, check=True).stdout.decode().strip()
            base = commit("chore: base")
            name = b"contracts/caf\xe2\x82.txt"
            subprocess.run(
                ["git", "update-index", "--add", "--cacheinfo", b"100644," + blob.encode() + b"," + name],
                cwd=root, check=True,
            )
            head = commit("chore: add")
            paths = release.changed_paths(base, head, cwd=root)
            self.assertEqual(len(paths), 1)
            self.assertEqual(os.fsencode(paths[0]), name)
            # `?` is one byte in the C locale, so `caf??` matches the two bytes.
            self.assertTrue(release.matches_any(paths[0], ["contracts/caf??.txt"]))
            self.assertNotIn("\ufffd", paths[0])

    def test_a_committed_fragment_name_that_is_not_utf8_is_refused_by_name(self) -> None:
        # Issue 79 on the ADR-0082 reader: the name is read as exact bytes,
        # so it is refused as misnamed, never looked up by a lossy spelling.
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            blob = subprocess.run(
                ["git", "hash-object", "-w", "--stdin"],
                cwd=root, input=b"### Fixed\n", stdout=subprocess.PIPE, check=True,
            ).stdout.decode().strip()
            name = b"changelog.d/caf\xe9.md"
            subprocess.run(
                ["git", "update-index", "--add", "--cacheinfo", b"100644," + blob.encode() + b"," + name],
                cwd=root, check=True,
            )
            tree = subprocess.run(
                ["git", "write-tree"], cwd=root, stdout=subprocess.PIPE, check=True
            ).stdout.decode().strip()
            with self.assertRaisesRegex(release.ReleaseError, "is misnamed"):
                release.read_fragments(tree, cwd=root)


# ADR-0082: the same pull request, edit, repair and preflight behaviour with
# every pending entry carried in its own fragment under changelog.d/.
class FragmentPullRequestTests(PullRequestTests):
    carrier = "fragments"


class FragmentEntryEditTests(EntryEditTests):
    carrier = "fragments"


class FragmentTypedRepairTests(TypedRepairTests):
    carrier = "fragments"
    # The bounded legacy group lives only in the written section.
    test_an_entry_moved_out_of_the_legacy_group_is_a_repair = None  # type: ignore[assignment]


class FragmentPreflightTests(PreflightTests):
    carrier = "fragments"



def check_pr_json(repo: Repository, base: str, head: str, body: str) -> dict[str, object]:
    path = repo.root / ".git" / "body.md"
    path.write_text(body)
    output = io.StringIO()
    with contextlib.redirect_stdout(output):
        release.check_pr(repo.args(base=base, head=head, target_ref=base, body_file=path, body_env=None))
    return json.loads(output.getvalue())


def check_state_json(repo: Repository, ref: str = "HEAD") -> dict[str, object]:
    output = io.StringIO()
    with contextlib.redirect_stdout(output):
        release.check_state(repo.args(ref=ref, structural=True))
    return json.loads(output.getvalue())


def fake_updater(repo: Repository, old: str, new: str) -> str:
    """A cargo that does nothing and a `target/debug/codeflow` whose `update`
    moves every coupled stamp from `old` to `new`; returns the cargo path."""
    cargo = repo.root / "fake-cargo"
    repo.write("fake-cargo", "#!/bin/sh\nexit 0\n")
    cargo.chmod(0o755)
    stamped = [path for path in release.VERSION_STAMP_PATHS if path != "Cargo.toml"]
    repo.write(
        "target/debug/codeflow",
        "#!/usr/bin/env python3\n"
        "from pathlib import Path\n"
        "import sys\n"
        "if sys.argv[1:] == ['--version']:\n"
        f"    print('codeflow {new} source=0123abcd dirty=false inputs=89ef')\n"
        "elif sys.argv[1:] == ['update']:\n"
        f"    for name in {stamped!r}:\n"
        "        path = Path(name)\n"
        f"        path.write_text(path.read_text().replace({old!r}, {new!r}))\n"
        "else:\n"
        "    raise SystemExit(2)\n",
    )
    (repo.root / "target/debug/codeflow").chmod(0o755)
    return str(cargo)


class FragmentTests(unittest.TestCase):
    """TSK-264 AC-1 and AC-2 (ADR-0082): pending entries in one fragment per
    pull request merge without conflict and compose one pending section."""

    def setUp(self) -> None:
        self.repo = Repository("fragments")

    def tearDown(self) -> None:
        self.repo.cleanup()

    def test_two_branches_each_adding_a_fragment_merge_clean_and_compose(self) -> None:
        self.repo.pending("2.1.0", [("minor", "Existing feature")])
        main = self.repo.commit("feat: existing feature")
        command(self.repo.root, "git", "switch", "-q", "-c", "one")
        self.repo.fragment("TSK-001", [("patch", "Fix the parser")], "Fixed")
        one = self.repo.commit("fix: the parser")
        command(self.repo.root, "git", "switch", "-q", "-c", "two", main)
        self.repo.fragment("TSK-002", [("minor", "Add a flag")], "Added")
        two = self.repo.commit("feat: a flag")
        merged = subprocess.run(
            ["git", "merge-tree", "--write-tree", one, two],
            cwd=self.repo.root, text=True, capture_output=True,
        )
        self.assertEqual(merged.returncode, 0, merged.stdout)
        command(self.repo.root, "git", "merge", "-q", "--no-edit", one)
        result = check_state_json(self.repo)
        self.assertEqual((result["status"], result["version"]), ("ok", "2.1.0"))
        self.assertEqual(
            result["fragments"],
            {
                "changelog.d/TSK-001.md": ["Fix the parser."],
                "changelog.d/TSK-002.md": ["Add a flag."],
                "changelog.d/existing-feature.md": ["Existing feature."],
            },
        )

    def test_a_minor_fragment_declares_minor_and_never_patch(self) -> None:
        base = self.repo.target
        self.repo.fragment("TSK-001", [("minor", "Add a flag")], "Added")
        self.repo.write_stamps("2.1.0")
        head = self.repo.commit("fix: wire a flag")
        self.assertEqual(check_pr_json(self.repo, base, head, self.repo.body("minor"))["added"], ["Add a flag."])
        with self.assertRaisesRegex(release.ReleaseError, "must equal the impact"):
            check_pr_json(self.repo, base, head, self.repo.body("patch"))

    def test_composition_orders_kinds_then_names_then_file_order(self) -> None:
        self.repo.write("changelog.d/b.md", (
            "### Fixed\n\n<!-- codeflow:release-impact patch -->\n- **B fix.** one\n\n"
            "### Added\n\n<!-- codeflow:release-impact minor -->\n- **B add.** two\n"
        ))
        self.repo.write("changelog.d/a.md", (
            "### Added\n\n<!-- codeflow:release-impact patch -->\n- **A add.** three\n\n"
            "<!-- codeflow:release-impact patch -->\n- **A second.** four\n"
        ))
        composed = release.pending_text(self.repo.root, "2.0.0", cwd=self.repo.root)
        self.assertEqual(composed.version, "2.1.0")
        self.assertEqual(composed.section, (
            "## [2.1.0]\n\n### Added\n\n"
            "<!-- codeflow:release-impact patch -->\n- **A add.** three\n\n"
            "<!-- codeflow:release-impact patch -->\n- **A second.** four\n\n"
            "<!-- codeflow:release-impact minor -->\n- **B add.** two\n\n"
            "### Fixed\n\n<!-- codeflow:release-impact patch -->\n- **B fix.** one"
        ))
        self.assertEqual(
            composed.text,
            f"# Changelog\n\n{composed.section}\n\n## [2.0.0] - 2026-01-01\n\n- public\n",
        )

    def test_a_published_undated_baseline_is_not_the_pending_section(self) -> None:
        # Grok round 3, finding 1: 3.0.0 is published and its heading undated.
        self.repo.write("CHANGELOG.md", "# Changelog\n\n## [2.0.0]\n\n- public\n")
        self.repo.fragment("TSK-001", [("patch", "Fix the parser")], "Fixed")
        for assembling in [False, True]:
            composed = release.pending_text(
                self.repo.root, "2.0.0", cwd=self.repo.root, assembling=assembling
            )
            self.assertTrue(composed.text.startswith("# Changelog\n\n## [2.0.1]\n\n### Fixed"), composed.text)


class FragmentValidationTests(unittest.TestCase):
    """TSK-264 AC-3: a malformed fragment is refused by name, by the reader
    and by `check-pr`, `check-state` and `preflight`."""

    ENTRY = "<!-- codeflow:release-impact patch -->\n- **Fix the parser.** now\n"

    CASES = {
        "a label two fragments share": (
            {"changelog.d/a.md": f"### Fixed\n\n{ENTRY}", "changelog.d/b.md": f"### Fixed\n\n{ENTRY}"},
            r"not unique: changelog\.d/a\.md and changelog\.d/b\.md",
        ),
        "a version heading": (
            {"changelog.d/a.md": f"## [9.0.0]\n\n### Fixed\n\n{ENTRY}"},
            r"changelog\.d/a\.md has the heading '## \[9\.0\.0\]'",
        ),
        "a title heading": (
            {"changelog.d/a.md": f"# Notes\n\n### Fixed\n\n{ENTRY}"},
            r"changelog\.d/a\.md has the heading '# Notes'",
        ),
        "an unknown kind": (
            {"changelog.d/a.md": f"### Notes\n\n{ENTRY}"},
            r"changelog\.d/a\.md has the unknown kind '### Notes'",
        ),
        "a repeated kind": (
            {"changelog.d/a.md": f"### Fixed\n\n{ENTRY}\n### Fixed\n\n" + ENTRY.replace("parser", "lexer")},
            r"changelog\.d/a\.md repeats '### Fixed'",
        ),
        "an entry without a heading": (
            {"changelog.d/a.md": ENTRY},
            r"changelog\.d/a\.md has text before its first kind heading",
        ),
        "an entry without a marker": (
            {"changelog.d/a.md": f"### Fixed\n\n{ENTRY}\n- **Fix the lexer.** too\n"},
            r"changelog\.d/a\.md needs one adjacent impact marker per entry",
        ),
        "an entry without a label": (
            {"changelog.d/a.md": "### Fixed\n\n<!-- codeflow:release-impact patch -->\n- fix it\n"},
            r"changelog\.d/a\.md a pending changelog entry needs a bold label",
        ),
        "a misnamed fragment": (
            {"changelog.d/Fix parser.md": f"### Fixed\n\n{ENTRY}"},
            r"changelog fragment changelog\.d/Fix parser\.md is misnamed",
        ),
        "a nested fragment": (
            {"changelog.d/sub/a.md": f"### Fixed\n\n{ENTRY}"},
            r"changelog fragment changelog\.d/sub/a\.md is misnamed",
        ),
        "a file that is not Markdown": (
            {"changelog.d/a.txt": f"### Fixed\n\n{ENTRY}"},
            r"changelog fragment changelog\.d/a\.txt is misnamed",
        ),
        "a legacy-group marker": (
            {"changelog.d/a.md": "### Fixed\n\n<!-- codeflow:release-impact major legacy-group=x sha256="
             + "0" * 64 + " -->\n- **Old.** x\n<!-- codeflow:legacy-group-end -->\n"},
            r"changelog\.d/a\.md carries a legacy-group marker",
        ),
    }

    def setUp(self) -> None:
        self.repo = Repository("fragments")

    def tearDown(self) -> None:
        self.repo.cleanup()

    def test_each_rule_is_refused_naming_the_file(self) -> None:
        for why, (files, message) in self.CASES.items():
            with self.subTest(why=why):
                repo = Repository("fragments")
                try:
                    for path, text in files.items():
                        repo.write(path, text)
                    repo.write_stamps("2.0.1")
                    with self.assertRaisesRegex(release.ReleaseError, message):
                        release.pending_text(repo.root, "2.0.0", cwd=repo.root)
                    head = repo.commit("fix: the parser")
                    with self.assertRaisesRegex(release.ReleaseError, message):
                        release.pending_text(head, "2.0.0", cwd=repo.root)
                finally:
                    repo.cleanup()

    def test_check_pr_check_state_and_preflight_fail_with_the_message(self) -> None:
        files, message = self.CASES["an unknown kind"]
        command(self.repo.root, "git", "switch", "-q", "-c", "feat/work")
        base = self.repo.target
        for path, text in files.items():
            self.repo.write(path, text)
        self.repo.write_stamps("2.0.1")
        head = self.repo.commit("fix: the parser")
        with self.assertRaisesRegex(release.ReleaseError, message):
            check_pr_json(self.repo, base, head, self.repo.body("patch"))
        with self.assertRaisesRegex(release.ReleaseError, message):
            check_state_json(self.repo)
        args = self.repo.args(head="HEAD", branch="feat/work", remote="origin", target="main", base="", body_file=None)
        output = io.StringIO()
        with contextlib.redirect_stdout(output), mock.patch.dict(os.environ, {"CODEFLOW_PR_DRAFT": ""}):
            release.preflight(args)
        result = json.loads(output.getvalue())
        self.assertEqual((result["status"], args.exit_code), ("blocked", 1))
        self.assertRegex(" ".join(result["notes"]), message)


class FragmentPathTests(unittest.TestCase):
    """Security review F1 and F2 of TSK-264: the worktree readers and
    writers see `changelog.d` as git does and never follow a link."""

    def setUp(self) -> None:
        self.repo = Repository("fragments")

    def tearDown(self) -> None:
        self.repo.cleanup()

    def test_a_case_variant_directory_is_refused_as_git_never_reads_it(self) -> None:
        self.repo.write("changelog.D/a.md", f"### Fixed\n\n{FragmentValidationTests.ENTRY}")
        with self.assertRaisesRegex(release.ReleaseError, "changelog.D must be named changelog.d exactly"):
            release.pending_text(self.repo.root, "2.0.0", cwd=self.repo.root)
        head = self.repo.commit("fix: the parser")
        self.assertEqual(release.read_fragments(head, cwd=self.repo.root), [])

    def test_moving_an_open_pull_request_never_writes_through_a_link(self) -> None:
        spec = importlib.util.spec_from_file_location("changelog_split", SCRIPT.with_name("changelog_split.py"))
        assert spec and spec.loader
        split = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(split)
        outside = Path(tempfile.mkdtemp(prefix="codeflow-outside-"))
        try:
            (self.repo.root / "changelog.d").symlink_to(outside, target_is_directory=True)
            with self.assertRaisesRegex(release.ReleaseError, "must be a directory of changelog fragments"):
                split.only_new(self.repo.root, "HEAD", "TSK-001", None)
            self.assertEqual(list(outside.iterdir()), [])
        finally:
            (self.repo.root / "changelog.d").unlink()
            outside.rmdir()


class SplitWriteTests(unittest.TestCase):
    """PR 129 Windows CI: changelog_split.py writes LF bytes, never through a
    text-mode write that turns LF into CRLF on Windows."""

    def setUp(self) -> None:
        self.repo = Repository("written")

    def tearDown(self) -> None:
        self.repo.cleanup()

    def test_split_and_only_new_write_lf_bytes(self) -> None:
        spec = importlib.util.spec_from_file_location("changelog_split", SCRIPT.with_name("changelog_split.py"))
        assert spec and spec.loader
        split = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(split)
        self.repo.write("CHANGELOG.md", PUBLISHED_CHANGELOG.replace(
            "## [2.0.0]",
            "## [2.1.0]\n\n### Added\n\n<!-- codeflow:release-impact minor -->\n- **Add a flag.** now\n\n## [2.0.0]",
        ))
        self.repo.write_stamps("2.1.0")
        source = self.repo.commit("feat: a flag")
        with mock.patch.object(Path, "write_text", side_effect=AssertionError("text-mode write")):
            moved = split.only_new(self.repo.root, self.repo.target, "TSK-001", source)
            self.assertEqual(moved["added"], ["Add a flag."])
            (self.repo.root / "changelog.d/TSK-001.md").unlink()
            self.assertEqual(split.split(self.repo.root)["fragments"], 1)
        written = [self.repo.root / "CHANGELOG.md", *sorted((self.repo.root / "changelog.d").glob("*.md"))]
        for path in written:
            self.assertNotIn(b"\r", path.read_bytes(), path)


class FragmentCarrierTests(unittest.TestCase):
    """TSK-264 AC-4: a tree holds pending entries in one carrier."""

    def setUp(self) -> None:
        self.repo = Repository("written")

    def tearDown(self) -> None:
        self.repo.cleanup()

    def test_fragments_beside_a_written_section_fail_naming_both_and_assemble(self) -> None:
        base = self.repo.target
        self.repo.pending("2.0.1", [("patch", "Fix the parser")])
        self.repo.fragment("TSK-001", [("patch", "Fix the lexer")], "Fixed")
        head = self.repo.commit("fix: the lexer")
        message = r"pending section 2\.0\.1 and changelog\.d holds fragments \(changelog\.d/TSK-001\.md\).*assemble"
        with self.assertRaisesRegex(release.ReleaseError, message):
            check_state_json(self.repo)
        with self.assertRaisesRegex(release.ReleaseError, message):
            check_pr_json(self.repo, base, head, self.repo.body("patch"))


class FragmentSyncTests(unittest.TestCase):
    """TSK-264 AC-5: `sync` stamps from the fragments and never writes the
    section. On the unchanged release.py, a fragments-only worktree reads as
    no pending section and sync keeps the published baseline."""

    def setUp(self) -> None:
        self.repo = Repository("fragments")

    def tearDown(self) -> None:
        self.repo.cleanup()

    def stamps(self) -> str:
        return release.validate_version_stamps(
            {path: (self.repo.root / path).read_bytes() for path in release.VERSION_STAMP_PATHS}
        )

    def test_a_fragments_only_worktree_stamps_the_target_and_writes_no_section(self) -> None:
        self.repo.fragment("TSK-001", [("patch", "Fix the parser")], "Fixed")
        cargo = fake_updater(self.repo, "2.0.0", "2.0.1")
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            release.sync(self.repo.args(cargo=cargo))
        self.assertEqual(json.loads(output.getvalue())["version"], "2.0.1")
        self.assertEqual(self.stamps(), "2.0.1")
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), PUBLISHED_CHANGELOG)

    def test_a_written_section_that_differs_from_the_fragments_is_refused(self) -> None:
        self.repo.carrier = "written"
        self.repo.pending("2.0.1", [("patch", "Fix the parser")])
        self.repo.fragment("TSK-001", [("patch", "Fix the lexer")], "Fixed")
        with self.assertRaisesRegex(release.ReleaseError, "differs from the section the fragments compose"):
            release.sync(self.repo.args(cargo="missing-cargo"))
        self.assertEqual(self.stamps(), "2.0.1")

    def test_a_written_section_equal_to_the_fragments_is_stamped(self) -> None:
        self.repo.fragment("TSK-001", [("minor", "Add a flag")], "Added")
        composed = release.pending_text(self.repo.root, "2.0.0", cwd=self.repo.root)
        self.repo.write("CHANGELOG.md", composed.text)
        cargo = fake_updater(self.repo, "2.0.0", "2.1.0")
        with contextlib.redirect_stdout(io.StringIO()):
            release.sync(self.repo.args(cargo=cargo))
        self.assertEqual(self.stamps(), "2.1.0")
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), composed.text)


class FragmentPublicationTests(unittest.TestCase):
    """TSK-264 AC-6 and AC-7: a reviewed `assemble` writes the section
    before publication, and `release-notes` refuses a source with fragments."""

    def setUp(self) -> None:
        self.repo = Repository("fragments")
        self.repo.fragment("TSK-001", [("minor", "Add a flag", "to the command")], "Added")
        self.repo.fragment("TSK-002", [("patch", "Fix the parser")], "Fixed")
        self.repo.write_stamps("2.1.0")
        self.base = self.repo.commit("feat: a flag and a fix")

    def tearDown(self) -> None:
        self.repo.cleanup()

    def assemble(self) -> dict[str, object]:
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            release.assemble(self.repo.args(cargo="missing-cargo"))
        return json.loads(output.getvalue())

    def test_assemble_writes_the_composed_section_and_removes_the_fragments(self) -> None:
        composed = release.pending_text(self.base, "2.0.0", cwd=self.repo.root)
        result = self.assemble()
        self.assertEqual((result["status"], result["version"]), ("assembled", "2.1.0"))
        self.assertEqual(result["fragments"], ["changelog.d/TSK-001.md", "changelog.d/TSK-002.md"])
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), composed.text)
        self.assertNotIn(b"\r", (self.repo.root / "CHANGELOG.md").read_bytes())
        self.assertFalse((self.repo.root / "changelog.d").exists())
        head = self.repo.commit("chore(release): assemble the pending section")
        verdict = check_pr_json(self.repo, self.base, head, self.repo.body("none"))
        self.assertEqual((verdict["added"], verdict["edited"], verdict["withdrawn"]), ([], [], []))
        self.assertEqual(verdict["version"], "2.1.0")

    def test_assemble_without_fragments_changes_nothing(self) -> None:
        self.assemble()
        self.repo.commit("chore(release): assemble")
        before = (self.repo.root / "CHANGELOG.md").read_text()
        self.assertEqual(self.assemble()["status"], "nothing to assemble")
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), before)

    def test_assemble_keeps_every_byte_it_does_not_insert(self) -> None:
        # Windows CI (PR 129): text-mode writes turned every LF into CRLF, and
        # text-mode reads turn CRLF into LF on every platform. The writer and
        # the reader now go byte for byte, which this checks on any platform.
        preamble = b"# Changelog\r\n\r\nNotes kept with their CRLF line ends.\r\n\r\n"
        path = self.repo.root / "CHANGELOG.md"
        published = path.read_bytes().removeprefix(b"# Changelog\n\n")
        path.write_bytes(preamble + published)
        with mock.patch.object(Path, "write_text", side_effect=AssertionError("text-mode write")):
            self.assemble()
        assembled = path.read_bytes()
        self.assertTrue(assembled.startswith(preamble + b"## [2.1.0]\n\n### Added\n"), assembled[:120])
        self.assertTrue(assembled.endswith(published), assembled[-120:])

    def test_release_notes_refuse_a_source_that_holds_a_fragment(self) -> None:
        with self.assertRaisesRegex(release.ReleaseError, r"still holds changelog fragments \(changelog\.d/TSK-001\.md"):
            release.release_notes(self.repo.root, self.base, "v2.1.0", self.base, "o/r")
        self.assemble()
        head = self.repo.commit("chore(release): assemble")
        notes = release.release_notes(self.repo.root, head, "v2.1.0", head, "o/r")
        self.assertIn("### Added\n\n- **Add a flag.** to the command", notes)
        self.assertNotIn("codeflow:release-impact", notes)


class FragmentRepairTests(unittest.TestCase):
    """TSK-264 AC-8: a typed repair may remove one whole fragment, as a
    withdrawal of its label, and never edit one."""

    def setUp(self) -> None:
        self.repo = Repository("fragments")
        # The base is broken: a minor fragment landed without its stamps.
        self.repo.fragment("TSK-001", [("patch", "Fix the parser")], "Fixed")
        self.repo.fragment("TSK-002", [("minor", "Add a flag")], "Added")
        self.repo.write_stamps("2.0.1")
        self.base = self.repo.commit("feat: a flag")

    def tearDown(self) -> None:
        self.repo.cleanup()

    def test_removing_one_whole_fragment_is_a_withdrawal(self) -> None:
        (self.repo.root / "changelog.d/TSK-002.md").unlink()
        head = self.repo.commit("revert: withdraw the flag")
        with self.assertRaisesRegex(release.ReleaseError, "withdrawal rationale"):
            check_pr_json(self.repo, self.base, head, self.repo.body("none"))
        result = check_pr_json(
            self.repo, self.base, head, self.repo.body("none", withdrawal="The flag was reverted.")
        )
        self.assertIn("disagree", str(result["repair"]))
        self.assertEqual(result["withdrawn"], ["Add a flag."])

    def test_editing_a_fragment_bytes_or_impact_is_refused(self) -> None:
        edits = [
            ("- **Add a flag.**", "- **Add a flag.** now", "2.1.0"),
            ("impact minor", "impact patch", "2.0.1"),
        ]
        for old, new, version in edits:
            with self.subTest(edit=new):
                self.repo.replace_pending(old, new)
                self.repo.write_stamps(version)
                head = self.repo.commit("chore(release): repair")
                with self.assertRaisesRegex(release.ReleaseError, "keeps every existing pending entry"):
                    check_pr_json(self.repo, self.base, head, self.repo.body("minor"))
                command(self.repo.root, "git", "checkout", "-q", self.base, "--", "changelog.d")

    def test_a_stamp_repair_beside_fragments_is_accepted(self) -> None:
        self.repo.write_stamps("2.1.0")
        head = self.repo.commit("chore(release): sync stamps")
        self.assertIn("disagree", str(check_pr_json(self.repo, self.base, head, self.repo.body("none"))["repair"]))


# TSK-1772: every rule above still holds after the move to an archive. A None
# is a test about a state that only the time before the archive had.
class ArchivedPullRequestTests(PullRequestTests):
    archived = True
    test_historical_unreleased_link_is_not_a_new_migration = None  # type: ignore[assignment]
    test_historical_link_does_not_hide_new_impact = None  # type: ignore[assignment]
    test_actual_unreleased_and_staged_section_can_adopt_new_model = None  # type: ignore[assignment]


class ArchivedEntryEditTests(EntryEditTests):
    archived = True


class ArchivedTypedRepairTests(TypedRepairTests):
    archived = True
    test_an_entry_moved_out_of_the_legacy_group_is_a_repair = None  # type: ignore[assignment]


class ArchivedPreflightTests(PreflightTests):
    archived = True


class ArchivedFragmentPullRequestTests(ArchivedPullRequestTests):
    carrier = "fragments"


class ArchivedFragmentTypedRepairTests(ArchivedTypedRepairTests):
    carrier = "fragments"


def publish(repo: Repository, version: str, source: str) -> None:
    """Make `version` public at `source`: its tag here and on the host."""
    command(repo.root, "git", "tag", f"v{version}", source)
    host = json.loads(repo.host.read_text())
    host["tags"][f"v{version}"] = source
    host["releases"].append({
        "tag": f"v{version}",
        "draft": False,
        "prerelease": False,
        "target": source,
        "body": release.SOURCE_MARKER.format(source=source),
        "assets": [{"name": "codeflow.tar.xz", "digest": "sha256:" + "b" * 64}],
    })
    repo.write_host(tags=host["tags"], releases=host["releases"])


class ArchiveCase(unittest.TestCase):
    """A fixture whose `head` commits what a test changed and whose checks
    are the two that guard `main`: the pull request and the state."""

    start_archived = True

    def setUp(self) -> None:
        self.repo = Repository(archived=self.start_archived)
        self.base = self.repo.target

    def tearDown(self) -> None:
        self.repo.cleanup()

    def write_changelog(self, text: str) -> None:
        self.repo.write("CHANGELOG.md", text)

    def edit(self, path: str, old: str, new: str) -> None:
        text = (self.repo.root / path).read_bytes().decode()
        self.assertIn(old, text)
        (self.repo.root / path).write_bytes(text.replace(old, new, 1).encode())

    def verdict(self, impact: str = "none", **values: str) -> dict[str, object]:
        head = self.repo.commit("docs(changelog): change under test")
        return check_pr_json(self.repo, self.base, head, self.repo.body(impact, **values))

    def refused(self, message: str, *, state: bool = True, impact: str = "none") -> None:
        """The pull request is refused, and so is the tree it would leave
        when the tree alone shows the fault (`state`)."""
        with self.assertRaisesRegex(release.ReleaseError, message):
            self.verdict(impact)
        if state:
            with self.assertRaisesRegex(release.ReleaseError, message):
                self.state()

    def state(self) -> dict[str, object]:
        """`check-state` against the host, as the push to `main` runs it."""
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            release.check_state(self.repo.args(ref="HEAD", structural=False))
        return json.loads(output.getvalue())


class ArchiveStartTests(ArchiveCase):
    """The pull request that moves the old changelog to the archive. Its base
    has 2.1.0 written without a date, as 4.2.0 stood in this repository."""

    start_archived = False

    def setUp(self) -> None:
        super().setUp()
        self.repo.pending("2.1.0", [("minor", "Add a flag", "to the command")])
        self.base = self.repo.commit("feat: a flag")
        entry = "<!-- codeflow:release-impact minor -->\n- **Add a flag.** to the command"
        self.new = STANDARD_PREAMBLE + standard_section("2.1.0", f"### Added\n\n{entry}") + REWRITTEN

    def test_the_move_is_accepted_while_the_version_is_pending(self) -> None:
        self.repo.archive(self.new)
        result = self.verdict()
        self.assertEqual((result["added"], result["edited"], result["withdrawn"]), ([], [], []))
        state = self.state()
        self.assertEqual((state["version"], state["pending"], state["baseline"]), ("2.1.0", True, "2.0.0"))

    def test_the_move_is_accepted_when_the_version_is_already_public(self) -> None:
        publish(self.repo, "2.1.0", self.base)
        self.repo.archive(self.new)
        self.verdict()
        state = self.state()
        self.assertEqual((state["version"], state["pending"], state["baseline"]), ("2.1.0", False, "2.1.0"))

    def test_a_public_version_keeps_its_published_text_in_the_archive(self) -> None:
        # The words differ, and both the target and the archive hold them: only
        # the comparison with the release can refuse this.
        publish(self.repo, "2.1.0", self.base)
        self.edit("CHANGELOG.md", "to the command", "to every command")
        self.base = self.repo.commit("docs: change published text")
        self.repo.archive(self.new)
        self.repo.commit("docs(changelog): start the archive")
        with self.assertRaisesRegex(release.ReleaseError, r"exact public source \(CHANGELOG-ARCHIVE\.md\)"):
            self.state()

    def test_the_archive_equals_the_old_changelog_byte_for_byte(self) -> None:
        # Each change leaves every version's text as it was.
        for old, new in [("# Changelog\n", "# Archive\n"), ("- public\n", "- public\n\n"), ("\n", "\r\n")]:
            with self.subTest(new=new):
                self.repo.archive(self.new)
                self.edit(ARCHIVE, old, new)
                self.refused("must equal the target's CHANGELOG.md byte for byte", state=False)
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_an_archive_and_the_setting_come_together(self) -> None:
        self.repo.archive(self.new)
        command(self.repo.root, "git", "checkout", "-q", self.base, "--", ".release/config.json")
        self.refused("exists, but .release/config.json names no archive")
        command(self.repo.root, "git", "reset", "-q", "--hard", self.base)
        self.repo.name_archive()
        self.refused("CHANGELOG-ARCHIVE.md is missing")

    def test_a_target_that_starts_the_archive_first_makes_the_pull_request_stale(self) -> None:
        command(self.repo.root, "git", "switch", "-q", "-c", "elsewhere")
        self.repo.write("work.txt", "work\n")
        head = self.repo.commit("chore: work")
        command(self.repo.root, "git", "switch", "-q", "main")
        self.repo.archive(self.new)
        self.base = self.repo.commit("docs(changelog): start the archive")
        with self.assertRaisesRegex(release.ReleaseError, "stale.*CHANGELOG-ARCHIVE.md"):
            check_pr_json(self.repo, self.base, head, self.repo.body("none"))

    def test_the_setting_has_one_form(self) -> None:
        value = json.loads(self.repo.config.read_text())
        good = {"archive": ARCHIVE, "repository": PROJECT}
        self.assertEqual(release.validate_config({**value, "changelog": good})["changelog"], good)
        for bad in [
            None, [], {}, {"archive": ARCHIVE}, {**good, "archive": "OLD.md"}, {**good, "more": 1},
            {**good, "repository": 1}, {**good, "repository": "https://github.com/owner"},
            {**good, "repository": "http://github.com/owner/project"},
        ]:
            with self.subTest(bad=bad), self.assertRaisesRegex(release.ReleaseError, "release config `changelog`"):
                release.validate_config({**value, "changelog": bad})


class ArchiveFileTests(ArchiveCase):
    """Both files are plain text files in the top folder, in a commit and in
    the worktree `sync` and `assemble` read."""

    def damage(self, path: str, kind: str) -> None:
        file = self.repo.root / path
        data = file.read_bytes()
        file.unlink()
        if kind == "missing":
            return
        if kind == "link":
            self.repo.write("elsewhere.md", data.decode())
            file.symlink_to("elsewhere.md")
        elif kind == "folder":
            self.repo.write(f"{path}/inside.md", "x\n")
        elif kind == "empty":
            file.write_bytes(b"")
        elif kind == "only spaces":
            file.write_bytes(b" \n\n")
        elif kind == "not UTF-8":
            file.write_bytes(data + b"\xff\n")
        elif kind == "a NUL byte":
            file.write_bytes(data + b"\0\n")
        elif kind == "no version":
            file.write_bytes(b"# Changelog\n\nNothing here.\n")
        elif kind == "another spelling":
            (self.repo.root / path.lower()).write_bytes(data)

    KINDS = {
        "missing": "{0} is missing",
        "link": "{0} must be a plain file; it is a link",
        "folder": "{0} must be a plain file; it is a folder",
        "empty": "{0} is empty",
        "only spaces": "{0} is empty",
        "not UTF-8": "{0} is not UTF-8 text",
        "a NUL byte": "{0} is not a text file",
        "no version": "{0} has no stable version sections",
        "another spelling": "must be named {0} exactly",
    }

    def test_each_damaged_file_is_refused_in_a_commit_and_in_the_worktree(self) -> None:
        for path in ["CHANGELOG.md", ARCHIVE]:
            for kind, message in self.KINDS.items():
                with self.subTest(path=path, kind=kind):
                    self.damage(path, kind)
                    pattern = message.format(re.escape(path))
                    with self.assertRaisesRegex(release.ReleaseError, pattern):
                        release.read_changelogs(self.repo.root, cwd=self.repo.root, config=self.repo.load()) \
                            if kind != "no version" else release.validate_changelogs(
                                release.read_changelogs(self.repo.root, cwd=self.repo.root, config=self.repo.load()),
                                release.Baseline("2.0.0", "v2.0.0", self.repo.baseline, self.repo.baseline),
                                self.repo.load(), cwd=self.repo.root,
                            )
                    self.repo.commit("docs(changelog): damage a file")
                    with self.assertRaisesRegex(release.ReleaseError, pattern):
                        self.state()
                    command(self.repo.root, "git", "reset", "-q", "--hard", self.base)
                    command(self.repo.root, "git", "clean", "-q", "-fd", "--", ".")
                    self.repo.write_host()

    def test_a_submodule_or_an_executable_file_is_refused(self) -> None:
        for mode, target, message in [
            ("160000", self.base, "it is a submodule"),
            ("100755", command(self.repo.root, "git", "rev-parse", f"HEAD:{ARCHIVE}"), "it is an executable file"),
        ]:
            with self.subTest(mode=mode):
                command(self.repo.root, "git", "update-index", "--cacheinfo", f"{mode},{target},{ARCHIVE}")
                tree = command(self.repo.root, "git", "write-tree")
                with self.assertRaisesRegex(release.ReleaseError, message):
                    release.read_changelogs(tree, cwd=self.repo.root)
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_a_refused_file_leaves_sync_and_assemble_without_a_write(self) -> None:
        self.repo.fragment("TSK-001", [("patch", "Fix the parser")], "Fixed")
        self.repo.write("summary.txt", "What a user notices.\n")
        (self.repo.root / ARCHIVE).unlink()
        before = command(self.repo.root, "git", "status", "--porcelain")
        written = (self.repo.root / "CHANGELOG.md").read_bytes()
        for run in [release.sync, release.assemble]:
            with self.subTest(run=run.__name__), self.assertRaisesRegex(release.ReleaseError, "is missing"):
                run(self.repo.args(
                    cargo="missing-cargo", date="2026-02-02", summary_file=self.repo.root / "summary.txt"
                ))
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_bytes(), written)
        self.assertEqual(command(self.repo.root, "git", "status", "--porcelain"), before)


class ArchiveProtectionTests(ArchiveCase):
    """An existing archive and released text never change."""

    THREE = (
        "# Changelog\n\n## [2.0.0] - 2026-01-01\n\n- public\n\n"
        "## [1.1.0] - 2025-12-01\n\n- older\n\n## [1.0.0] - 2025-11-01\n\n- oldest\n"
    )

    def older_versions(self) -> None:
        """A fixture whose published changelog holds three versions."""
        self.repo.cleanup()
        self.repo = Repository()
        self.repo.write("CHANGELOG.md", self.THREE)
        config = json.loads(self.repo.config.read_text())
        config["bootstrap"]["published"]["changelog_sha256"] = release.hashlib.sha256(
            release.published_snapshot(self.THREE, "2.0.0").encode()
        ).hexdigest()
        self.repo.write(".release/config.json", json.dumps(config, indent=2) + "\n")
        self.repo.commit("docs: older versions")
        self.repo.archive(STANDARD_PREAMBLE + REWRITTEN.replace(
            "releases/tag/v2.0.0", "compare/v1.1.0...v2.0.0"
        ))
        self.base = self.repo.commit("docs(changelog): start the archive")

    def test_an_existing_archive_is_never_changed(self) -> None:
        changes = {
            "one word": lambda: self.edit(ARCHIVE, "# Changelog", "# Archive"),
            "a line end": lambda: (self.repo.root / ARCHIVE).write_bytes(
                (self.repo.root / ARCHIVE).read_bytes() + b"\n"
            ),
            "added a second time": lambda: (self.repo.root / ARCHIVE).write_bytes(
                (self.repo.root / "CHANGELOG.md").read_bytes()
            ),
        }
        for why, change in changes.items():
            with self.subTest(why=why):
                change()
                self.refused("stays byte for byte as it is on the target", state=False)
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_an_existing_archive_is_never_removed(self) -> None:
        (self.repo.root / ARCHIVE).unlink()
        self.refused("CHANGELOG-ARCHIVE.md cannot be removed", state=False)

    def test_the_archive_and_its_setting_cannot_go_together(self) -> None:
        # The tree alone looks like one from before the archive.
        (self.repo.root / ARCHIVE).unlink()
        self.write_changelog(PUBLISHED_CHANGELOG)
        command(self.repo.root, "git", "checkout", "-q", f"{self.base}~1", "--", ".release/config.json")
        self.refused("must keep naming the archive", state=False)

    def test_a_rewritten_version_is_added_with_its_original(self) -> None:
        self.older_versions()
        older = standard_section("1.1.0", "### Added\n\n- An older feature.", previous="1.0.0", date="2025-12-01")
        self.write_changelog((self.repo.root / "CHANGELOG.md").read_text() + "\n" + older)
        self.verdict()
        self.assertEqual(self.state()["version"], "2.0.0")

    def test_a_rewritten_version_without_its_original_is_refused(self) -> None:
        self.older_versions()
        invented = standard_section("1.0.5", "### Added\n\n- Never released.", previous="1.0.0", date="2025-11-15")
        self.write_changelog((self.repo.root / "CHANGELOG.md").read_text() + "\n" + invented)
        self.refused("rewrites 1.0.5, but CHANGELOG-ARCHIVE.md does not hold its original")

    def test_a_rewritten_version_is_released_text_too(self) -> None:
        self.edit("CHANGELOG.md", "You can use it.", "You can use it now.")
        self.refused("published changelog sections are frozen", state=False)
        command(self.repo.root, "git", "reset", "-q", "--hard", self.base)
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        self.edit("CHANGELOG.md", REWRITTEN, "")
        self.refused("lacks section 2.0.0", state=False, impact="patch")

    def test_duplicates_and_order_are_judged_inside_each_file(self) -> None:
        # 2.0.0 stands in both files, which is no duplicate.
        self.assertEqual(self.state()["version"], "2.0.0")
        self.older_versions()
        text = (self.repo.root / "CHANGELOG.md").read_text()
        older = standard_section("1.1.0", "### Added\n\n- An older feature.", previous="1.0.0", date="2025-12-01")
        second = text[text.index("## [2.0.0]"):]
        for why, changed in [("twice", text + "\n" + second), ("out of order", text.replace("## [2.0.0]", older + "## [2.0.0]"))]:
            with self.subTest(why=why):
                self.write_changelog(changed)
                self.refused("CHANGELOG.md sections must be unique and newest-first")
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_a_release_with_an_archive_fixes_both_files(self) -> None:
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        source = self.repo.commit("fix: a crash")
        publish(self.repo, "2.0.1", source)
        self.repo.commit("chore: host")
        self.assertEqual(self.state()["baseline"], "2.0.1")
        fault = "in CHANGELOG.md differs from its exact public source"
        for path, old, new, message in [
            (ARCHIVE, "# Changelog", "# Archive", "differs from the archive of release 2.0.1"),
            ("CHANGELOG.md", "Fix a crash", "Fix two crashes", f"2.0.1 {fault}"),
            ("CHANGELOG.md", "You can use it.", "You can use it now.", f"2.0.0 {fault}"),
            ("CHANGELOG.md", REWRITTEN, "", f"2.0.0 {fault}"),
        ]:
            with self.subTest(new=new):
                self.edit(path, old, new)
                self.repo.commit("docs: change released text")
                with self.assertRaisesRegex(release.ReleaseError, message):
                    self.state()
                command(self.repo.root, "git", "reset", "-q", "--hard", "HEAD~1")

    def test_a_tree_without_the_archive_of_the_last_release_is_refused(self) -> None:
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        publish(self.repo, "2.0.1", self.repo.commit("fix: a crash"))
        (self.repo.root / ARCHIVE).unlink()
        command(self.repo.root, "git", "checkout", "-q", f"{self.base}~1", "--", ".release/config.json")
        self.repo.commit("docs: drop the archive")
        with self.assertRaisesRegex(release.ReleaseError, "release 2.0.1 has CHANGELOG-ARCHIVE.md, and this tree has none"):
            self.state()

    def test_a_repair_puts_back_only_the_archive_of_the_last_release(self) -> None:
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        publish(self.repo, "2.0.1", self.repo.commit("fix: a crash"))
        good = (self.repo.root / ARCHIVE).read_bytes()
        self.edit(ARCHIVE, "# Changelog", "# Damaged")
        self.base = self.repo.commit("docs: damage the archive")
        self.edit(ARCHIVE, "# Damaged", "# Something else")
        with self.assertRaisesRegex(release.ReleaseError, "base release state is invalid.*stays byte for byte"):
            self.verdict()
        (self.repo.root / ARCHIVE).write_bytes(good)
        self.assertIn("differs from the archive of release 2.0.1", str(self.verdict()["repair"]))

    def test_a_repair_keeps_the_words_of_a_rewritten_version(self) -> None:
        self.repo.write_stamps("2.0.1")
        self.base = self.repo.commit("chore: break the stamps")
        self.repo.write_stamps("2.0.0")
        self.edit("CHANGELOG.md", "You can use it.", "You can use it now.")
        self.refused("a repair cannot change the rewritten 2.0.0", state=False)
        self.edit("CHANGELOG.md", "You can use it now.", "You can use it.")
        self.assertIn("disagree", str(self.verdict()["repair"]))

    def test_an_erratum_names_a_released_version_of_either_file(self) -> None:
        self.older_versions()
        note = "## Errata\n\n- 2026-03-01, {0}: the note meant `run`.\n\n"
        text = (self.repo.root / "CHANGELOG.md").read_text()
        self.write_changelog(text.replace("## [2.0.0]", note.format("1.0.0") + "## [2.0.0]", 1))
        self.verdict()
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        text = (self.repo.root / "CHANGELOG.md").read_text().replace("releases/tag/v2.0.0", "compare/v1.1.0...v2.0.0")
        self.write_changelog(text.replace("## [2.0.1]", note.format("2.0.1") + "## [2.0.1]", 1))
        self.refused("erratum names 2.0.1, which is not a published section", impact="patch")


class StandardFormTests(ArchiveCase):
    """What the files themselves show of the changelog standard."""

    def test_each_missing_part_is_refused(self) -> None:
        link = f"[2.0.1]: {PROJECT}/compare/v2.0.0...v2.0.1"
        cases = {
            "no link to the archive": ("[archive](CHANGELOG-ARCHIVE.md)", "archive", "must link to CHANGELOG-ARCHIVE.md"),
            "no date": ("## [2.0.1] - 2026-02-02", "## [2.0.1]", "has the heading '## \\[2.0.1\\]'"),
            "a date that does not exist": ("2026-02-02", "2026-02-30", "2.0.1 in CHANGELOG.md has no real date"),
            "another heading form": ("## [2.0.1] - 2026-02-02", "## 2.0.1 - 2026-02-02", "has the heading '## 2.0.1"),
            "a version before the final one": ("## [2.0.1] -", "## [2.0.1-rc.1] -", "has the heading '## \\[2.0.1-rc.1\\]"),
            "no summary": ("What a user notices.\n\n", "", "2.0.1 in CHANGELOG.md needs a summary"),
            "a list for a summary": ("What a user notices.", "> Notes", "2.0.1 in CHANGELOG.md needs a summary"),
            "no link": (link, "", "2.0.1 in CHANGELOG.md needs exactly one link line"),
            "a link to another comparison": ("compare/v2.0.0...", "compare/v1.0.0...", "needs exactly one link line"),
            "a link to another project": (f"{PROJECT}/compare", "https://github.com/other/project/compare", "exactly one link line"),
            "a second link": (link, f"{link}\n{link}", "needs exactly one link line"),
            "a wrong link to the first version": ("releases/tag/v2.0.0", "releases/tag/v1.0.0", "2.0.0 in CHANGELOG.md needs"),
        }
        self.repo.pending("2.0.1", [("patch", "Fix a crash")])
        good = (self.repo.root / "CHANGELOG.md").read_text()
        self.repo.commit("fix: a crash")
        self.assertEqual(self.state()["version"], "2.0.1")
        for why, (old, new, message) in cases.items():
            with self.subTest(why=why):
                self.assertIn(old, good)
                self.write_changelog(good.replace(old, new, 1))
                self.repo.commit("docs: break the form")
                with self.assertRaisesRegex(release.ReleaseError, message):
                    self.state()

    def test_a_link_into_the_archive_leads_to_a_heading(self) -> None:
        self.assertEqual(
            release.heading_anchors("# Changelog\n\n## [4.0.0]\n\n### Added\n\n## [2.0.0] - 2026-07-03\n\n### Added\n"),
            {"changelog", "400", "added", "200---2026-07-03", "added-1"},
        )
        for anchor, right in [("200---2026-01-01", True), ("200", False), ("", False)]:
            with self.subTest(anchor=anchor):
                self.repo.pending("2.0.1", [("patch", "Fix a crash")])
                self.edit("CHANGELOG.md", "What a user notices.", f"More is in the [archive]({ARCHIVE}#{anchor}).")
                self.repo.commit("docs: link to an old version")
                if right:
                    self.assertEqual(self.state()["version"], "2.0.1")
                    continue
                with self.assertRaisesRegex(release.ReleaseError, "no heading there has that anchor"):
                    self.state()

    def test_a_relative_link_in_the_archive_leads_to_a_file(self) -> None:
        self.repo.cleanup()
        self.repo = Repository()
        self.repo.write("docs/guide one.md", "guide\n")
        text = PUBLISHED_CHANGELOG.replace(
            "# Changelog\n",
            "# Changelog\n\n[a](docs/guide%20one.md#part), [b](https://example.invalid/x), [c](#top), [d]\n\n"
            "[d]: docs/releasing.md\n",
        )
        self.repo.write("CHANGELOG.md", text)
        self.repo.commit("docs: links")
        self.repo.archive()
        self.base = self.repo.commit("docs(changelog): start the archive")
        self.assertEqual(self.state()["version"], "2.0.0")
        for path in ["docs/guide one.md", "docs/releasing.md"]:
            with self.subTest(path=path):
                (self.repo.root / path).unlink()
                self.repo.write(f"{path}/index.md", "now a folder\n")
                self.refused("CHANGELOG-ARCHIVE.md links to docs/.*leads to no file")
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_a_link_out_of_the_repository_leads_to_no_file(self) -> None:
        for target in ["../outside.md", "/etc/hosts", ".."]:
            with self.subTest(target=target), self.assertRaisesRegex(release.ReleaseError, "leads to no file"):
                release.validate_archive_links(self.repo.root, f"[x]({target})\n", cwd=self.repo.root)

    def test_this_repository_follows_the_standard(self) -> None:
        config = release.load_config(REPOSITORY / ".release/config.json")
        cargo = tomllib.loads((REPOSITORY / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertEqual(config["changelog"]["repository"], cargo["workspace"]["package"]["repository"])
        logs = release.read_changelogs(REPOSITORY, cwd=REPOSITORY, config=config)
        originals = {item.version for item in release.changelog_sections(logs.archive, name=ARCHIVE)}
        release.validate_standard(logs, originals)
        release.validate_archive_links(REPOSITORY, logs.archive, cwd=REPOSITORY)


class ArchivedAssembleTests(ArchiveCase):
    """`assemble` writes a version by the standard, and a run stopped at any
    point is finished by the same command."""

    def setUp(self) -> None:
        super().setUp()
        self.repo.fragment("TSK-001", [("minor", "Add a flag", "to the command")], "Added")
        self.repo.fragment("TSK-002", [("patch", "Fix the parser")], "Fixed")
        self.repo.write_stamps("2.1.0")
        self.base = self.repo.commit("feat: a flag and a fix")
        self.summary = self.repo.root / ".git" / "summary.txt"
        self.summary.write_text("The command has a flag,\nand reads more files.\n")

    def assemble(self, **values: object) -> dict[str, object]:
        output = io.StringIO()
        given = {"cargo": "missing-cargo", "date": "2026-02-02", "summary_file": self.summary, **values}
        with contextlib.redirect_stdout(output):
            release.assemble(self.repo.args(**given))
        return json.loads(output.getvalue())

    def changed(self) -> str:
        return command(self.repo.root, "git", "status", "--porcelain")

    EXPECTED = (
        STANDARD_PREAMBLE + "## [2.1.0] - 2026-02-02\n\nThe command has a flag,\nand reads more files.\n\n"
        "### Added\n\n<!-- codeflow:release-impact minor -->\n- **Add a flag.** to the command\n\n"
        "### Fixed\n\n<!-- codeflow:release-impact patch -->\n- **Fix the parser.**\n\n"
        f"[2.1.0]: {PROJECT}/compare/v2.0.0...v2.1.0\n\n" + REWRITTEN
    )

    def finished(self) -> None:
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), self.EXPECTED)
        self.assertFalse((self.repo.root / "changelog.d").exists())
        self.assertFalse((self.repo.root / ".CHANGELOG.md.partial").exists())
        self.verdict()
        self.assertEqual((self.state()["version"], self.state()["pending"]), ("2.1.0", True))

    def test_the_version_has_its_date_summary_and_link(self) -> None:
        self.assertEqual(self.assemble()["status"], "assembled")
        self.finished()
        head = command(self.repo.root, "git", "rev-parse", "HEAD")
        notes = release.release_notes(self.repo.root, head, "v2.1.0", head, "owner/project")
        self.assertTrue(notes.startswith("The command has a flag,\nand reads more files.\n\n### Added"), notes)

    def test_a_missing_or_wrong_date_or_summary_writes_nothing(self) -> None:
        for name, text in [("empty", " \n"), ("heading", "### Added\n"), ("list", "- one\n"),
                           ("comment", "Good <!-- x -->\n"), ("two paragraphs", "One.\n\nTwo.\n"),
                           ("link line", f"One.\n[2.1.0]: {PROJECT}\n")]:
            (self.repo.root / ".git" / name).write_text(text)
        folder = self.repo.root / ".git"
        for values, message in [
            ({"date": None}, "needs --date"),
            ({"summary_file": None}, "needs --date YYYY-MM-DD.*--summary-file"),
            ({"date": "2026-02-30"}, "must be a real date"),
            ({"date": "20260202"}, "must be a real date"),
            ({"summary_file": folder / "empty"}, "is empty"),
            *(({"summary_file": folder / name}, "one paragraph of plain sentences")
              for name in ["heading", "list", "comment", "two paragraphs", "link line"]),
        ]:
            with self.subTest(values=values), self.assertRaisesRegex(release.ReleaseError, message):
                self.assemble(**values)
            self.assertEqual(self.changed(), "")

    def test_released_text_is_checked_before_the_first_write(self) -> None:
        self.edit(ARCHIVE, "- public", "- changed")
        before = self.changed()
        with self.assertRaisesRegex(release.ReleaseError, "published changelog sections differ"):
            self.assemble()
        self.assertEqual(self.changed(), before)

    def test_a_run_stopped_before_the_changelog_is_replaced_changes_nothing(self) -> None:
        with mock.patch.object(release.os, "replace", side_effect=OSError("stopped")), self.assertRaises(OSError):
            self.assemble()
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), STANDARD_CHANGELOG)
        self.assertEqual(self.changed(), "?? .CHANGELOG.md.partial")
        self.assemble()
        self.finished()

    def stop_after_removing(self, count: int) -> None:
        """Stop `assemble` once it has removed `count` fragments."""
        real, removed = Path.unlink, []

        def unlink(path: Path, *args: object, **values: object) -> None:
            if path.parent.name == "changelog.d":
                if len(removed) == count:
                    raise OSError("stopped")
                removed.append(path)
            real(path, *args, **values)

        with mock.patch.object(Path, "unlink", unlink), self.assertRaises(OSError):
            self.assemble()

    def test_a_run_stopped_between_the_fragments_is_finished_by_the_next(self) -> None:
        for count in [0, 1]:
            with self.subTest(removed=count):
                self.stop_after_removing(count)
                self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), self.EXPECTED)
                self.repo.commit("chore: a stopped run")
                with self.assertRaisesRegex(release.ReleaseError, "one carrier"):
                    self.state()
                command(self.repo.root, "git", "reset", "-q", "--soft", "HEAD~1")
                self.assertEqual(self.assemble()["status"], "assembled")
                self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), self.EXPECTED)
                self.assertFalse((self.repo.root / "changelog.d").exists())
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_the_next_run_does_not_change_the_date_or_the_summary(self) -> None:
        self.stop_after_removing(1)
        other = self.repo.root / ".git" / "other.txt"
        other.write_text("Something else.\n")
        before = self.changed()
        for values in [{"date": "2026-02-03"}, {"summary_file": other}]:
            with self.subTest(values=values), self.assertRaisesRegex(release.ReleaseError, "another date or summary"):
                self.assemble(**values)
            self.assertEqual(self.changed(), before)

    def test_a_fragment_the_section_does_not_hold_is_never_removed(self) -> None:
        self.assemble()
        self.repo.fragment("TSK-003", [("patch", "Fix the lexer")], "Fixed")
        self.repo.fragment("TSK-002", [("patch", "Fix the parser")], "Changed")
        for name in ["TSK-003", "TSK-002"]:
            with self.subTest(name=name):
                with self.assertRaisesRegex(release.ReleaseError, "differs from the section the fragments compose"):
                    self.assemble()
                self.assertTrue((self.repo.root / f"changelog.d/{name}.md").exists())
            (self.repo.root / f"changelog.d/{name}.md").unlink()

    def test_a_run_stopped_before_sync_is_finished_by_the_next(self) -> None:
        self.repo.write_stamps("2.0.0")
        cargo = fake_updater(self.repo, "2.0.0", "2.1.0")
        with mock.patch.object(release, "synchronize", side_effect=OSError("stopped")), self.assertRaises(OSError):
            self.assemble(cargo=cargo)
        result = self.assemble(cargo=cargo)
        self.assertEqual((result["status"], result["version"], result["fragments"]), ("assembled", "2.1.0", []))
        stamps = {path: (self.repo.root / path).read_bytes() for path in release.VERSION_STAMP_PATHS}
        self.assertEqual(release.validate_version_stamps(stamps), "2.1.0")

    def test_a_repeated_run_changes_nothing(self) -> None:
        self.assemble()
        self.repo.commit("chore(release): assemble")
        self.assertEqual(self.assemble()["status"], "nothing to assemble")
        self.assertEqual(self.changed(), "")

    def test_sync_moves_the_link_with_the_version_and_keeps_the_date(self) -> None:
        self.assemble()
        self.edit("CHANGELOG.md", "impact minor", "impact major")
        self.repo.write_stamps("3.0.0")
        with contextlib.redirect_stdout(io.StringIO()):
            release.sync(self.repo.args(cargo="missing-cargo"))
        text = (self.repo.root / "CHANGELOG.md").read_text()
        self.assertIn("## [3.0.0] - 2026-02-02\n", text)
        self.assertIn(f"[3.0.0]: {PROJECT}/compare/v2.0.0...v3.0.0\n", text)
        self.assertNotIn("2.1.0", text)


if __name__ == "__main__":
    unittest.main()
