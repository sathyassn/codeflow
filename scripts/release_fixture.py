"""The fixture repository of the release tests, and what they share.

`test_release.py` and `test_release_archive.py` import it. It holds no test."""
from __future__ import annotations

import argparse
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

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
                "the release tests read PR bodies with the codeflow binary built from this "
                f"checkout, and building it failed: {error}. Build it, or set "
                f"{release.CODEFLOW_BIN} to a codeflow built from this tree."
            )
        target = Path(json.loads(metadata.stdout)["target_directory"])
        path = target / "debug" / ("codeflow.exe" if os.name == "nt" else "codeflow")
    if not path.is_file() or not os.access(path, os.X_OK):
        sys.exit(f"release tests: the codeflow binary {path} is not an executable file")
    os.environ[release.CODEFLOW_BIN] = str(path)
    return path


CODEFLOW = built_codeflow()


# The published source archive whose digest the fixture config records.
BOOTSTRAP_ARCHIVE = {"name": "source.tar.gz", "digest": "sha256:" + "a" * 64, "size": 1}


# Each git command gets its identity on its own command line, so no fixture
# writes one into a git configuration or depends on the one of the host.
IDENTITY = ("-c", "user.name=Release Test", "-c", "user.email=release@example.invalid")


def command(root: Path, *args: str) -> str:
    if args[0] == "git":
        args = ("git", *IDENTITY, *args[1:])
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
        """Name the archive as it now is, its digest included."""
        archive = self.root / ARCHIVE
        data = archive.read_bytes() if archive.is_file() else b""
        value = json.loads(self.config.read_text())
        value["changelog"] = {
            "archive": ARCHIVE,
            "archive_sha256": release.hashlib.sha256(data).hexdigest(),
            "repository": PROJECT,
        }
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
