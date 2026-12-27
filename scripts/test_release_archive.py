#!/usr/bin/env python3
"""Tests of the changelog archive and the changelog standard in release.py
(TSK-1772). That the older rules also hold with an archive is tested by the
`Archived*` classes of test_release.py."""
from __future__ import annotations

from collections.abc import Callable
import contextlib
import errno
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

from release_fixture import (
    ARCHIVE,
    PROJECT,
    PUBLISHED_CHANGELOG,
    REWRITTEN,
    SCRIPT,
    STANDARD_CHANGELOG,
    STANDARD_PREAMBLE,
    Repository,
    check_pr_json,
    check_state_json,
    command,
    fake_updater,
    publish,
    release,
    standard_section,
)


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

    def refused_in_the_worktree(self, message: str) -> None:
        """`sync` and `assemble` refuse the worktree and write nothing."""
        summary = self.repo.root / ".git" / "summary.txt"
        summary.write_text("What a user notices.\n")
        before = command(self.repo.root, "git", "status", "--porcelain")
        written = (self.repo.root / "CHANGELOG.md").read_bytes()
        for run in [release.sync, release.assemble]:
            with self.subTest(run=run.__name__):
                with self.assertRaisesRegex(release.ReleaseError, message):
                    run(self.repo.args(cargo="missing-cargo", date="2026-02-02", summary_file=summary))
                self.assertEqual((self.repo.root / "CHANGELOG.md").read_bytes(), written)
                self.assertEqual(command(self.repo.root, "git", "status", "--porcelain"), before)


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

    def test_the_move_may_reword_an_entry_only_as_the_state_of_its_version_allows(self) -> None:
        # Pending: the new label is an added entry, so its impact and the
        # withdrawal are declared. Public: the archive holds the original.
        self.repo.archive(self.new.replace("**Add a flag.**", "**The command has a flag.**"))
        self.refused("declared impact none must equal the impact of the pending entries", state=False)
        head = command(self.repo.root, "git", "rev-parse", "HEAD")
        with self.assertRaisesRegex(release.ReleaseError, "requires withdrawal rationale"):
            check_pr_json(self.repo, self.base, head, self.repo.body("minor"))
        result = check_pr_json(self.repo, self.base, head, self.repo.body("minor", withdrawal="clearer words"))
        self.assertEqual((result["added"], result["withdrawn"]), (["The command has a flag."], ["Add a flag."]))
        publish(self.repo, "2.1.0", self.base)
        result = check_pr_json(self.repo, self.base, head, self.repo.body("none"))
        self.assertEqual((result["added"], result["withdrawn"]), ([], []))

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

    def test_the_oldest_release_keeps_its_published_text_in_the_archive(self) -> None:
        # Its text is known by the digest in the configuration.
        self.edit("CHANGELOG.md", "- public", "- open to everyone")
        self.base = self.repo.commit("docs: change published text")
        self.repo.archive(self.new)
        self.repo.commit("docs(changelog): start the archive")
        with self.assertRaisesRegex(release.ReleaseError, r"historical bootstrap \(CHANGELOG-ARCHIVE\.md\)"):
            self.state()

    def test_the_archive_holds_the_last_release(self) -> None:
        publish(self.repo, "2.1.0", self.base)
        self.repo.write("CHANGELOG.md", PUBLISHED_CHANGELOG)
        self.repo.archive(self.new)
        self.repo.commit("docs(changelog): start the archive")
        with self.assertRaisesRegex(release.ReleaseError, r"CHANGELOG-ARCHIVE\.md lacks 2\.1\.0, the last release"):
            self.state()

    def test_a_repair_keeps_the_target_of_each_reference_link_before_the_archive(self) -> None:
        guide = "[guide]: docs/releasing.md\n"
        self.edit("CHANGELOG.md", "to the command\n", f"to the command, see the [guide]\n\n{guide}")
        publish(self.repo, "2.1.0", self.repo.commit("docs: name the guide"))
        self.repo.write_stamps("2.0.0")
        self.base = self.repo.commit("chore: break the stamps")
        self.repo.write_stamps("2.1.0")
        self.edit("CHANGELOG.md", guide, guide.replace("releasing", "other"))
        self.refused("published changelog sections differ from their exact public source")
        self.edit("CHANGELOG.md", "docs/other.md", "docs/releasing.md")
        self.assertIn("disagree", str(self.verdict()["repair"]))

    def test_the_archive_equals_the_old_changelog_byte_for_byte(self) -> None:
        # Each change leaves every version's text as it was.
        for old, new in [("# Changelog\n", "# Archive\n"), ("- public\n", "- public\n\n"), ("\n", "\r\n")]:
            with self.subTest(new=new):
                self.repo.archive(self.new)
                self.edit(ARCHIVE, old, new)
                self.refused("must equal the target's CHANGELOG.md byte for byte", state=False)
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_a_version_in_the_archive_that_no_release_holds_is_protected(self) -> None:
        # 2.1.0 stands in the archive while 2.0.0 is the published version, so
        # no comparison with released text sees it.
        self.repo.archive(self.new)
        good = self.repo.commit("docs(changelog): start the archive")
        self.edit(ARCHIVE, "to the command", "to every command")
        fault = "CHANGELOG-ARCHIVE.md does not have the `archive_sha256`"
        self.refused_in_the_worktree(fault)
        self.base = self.repo.commit("docs: change the archive")
        with self.assertRaisesRegex(release.ReleaseError, fault):
            self.state()
        # Only the archive the configuration names repairs that base.
        self.edit(ARCHIVE, "to every command", "to some commands")
        with self.assertRaisesRegex(release.ReleaseError, "base release state is invalid.*stays byte for byte"):
            self.verdict()
        command(self.repo.root, "git", "checkout", "-q", good, "--", ARCHIVE)
        self.assertIn("`archive_sha256`", str(self.verdict()["repair"]))

    def test_no_link_compares_with_a_version_that_was_withdrawn(self) -> None:
        # 2.1.0 is withdrawn before its release and stands only in the archive.
        self.repo.archive(STANDARD_CHANGELOG)
        self.repo.fragment("TSK-001", [("minor", "Add an option")], "Added")
        self.repo.write_stamps("2.1.0")
        summary = self.repo.root / ".git" / "summary.txt"
        summary.write_text("What a user notices.\n")
        with contextlib.redirect_stdout(io.StringIO()):
            release.assemble(self.repo.args(cargo="missing-cargo", date="2026-02-02", summary_file=summary))
            # The next version is another one, and `sync` writes its link.
            self.edit("CHANGELOG.md", "impact minor", "impact major")
            self.repo.write_stamps("3.0.0")
            release.sync(self.repo.args(cargo="missing-cargo"))
        link = f"[3.0.0]: {PROJECT}/compare/v2.0.0...v3.0.0"
        self.assertIn(link, (self.repo.root / "CHANGELOG.md").read_text())
        source = self.repo.commit("feat!: another option")
        self.assertEqual((self.state()["version"], self.state()["pending"]), ("3.0.0", True))
        publish(self.repo, "3.0.0", source)
        self.repo.commit("chore: host")
        self.assertEqual((self.state()["version"], self.state()["pending"]), ("3.0.0", False))
        self.edit("CHANGELOG.md", link, link.replace("v2.0.0", "v2.1.0"))
        self.repo.commit("docs: compare with the withdrawn version")
        with self.assertRaisesRegex(release.ReleaseError, "3.0.0 in CHANGELOG.md needs exactly one link line"):
            self.state()

    def test_an_old_tag_without_a_release_is_no_published_version(self) -> None:
        # The tag of 2.1.0 stayed when its publication failed, and 3.0.0 followed.
        command(self.repo.root, "git", "tag", "v2.1.0", self.base)
        entry = "<!-- codeflow:release-impact major -->\n- **Remove a flag.**"
        self.repo.archive(STANDARD_PREAMBLE + standard_section("3.0.0", f"### Removed\n\n{entry}") + REWRITTEN)
        self.repo.write_stamps("3.0.0")
        publish(self.repo, "3.0.0", self.repo.commit("feat!: remove a flag"))
        host = json.loads(self.repo.host.read_text())
        self.repo.write_host(tags={**host["tags"], "v2.1.0": self.base}, releases=host["releases"])
        self.repo.commit("chore: host")
        self.assertEqual((self.state()["version"], self.state()["pending"]), ("3.0.0", False))
        # Without the host, every local stable tag counts as published.
        with self.assertRaisesRegex(release.ReleaseError, r"\[3.0.0\]: .*/compare/v2.1.0...v3.0.0"):
            check_state_json(self.repo)
        good = (self.repo.root / "CHANGELOG.md").read_text()
        self.edit("CHANGELOG.md", "compare/v2.0.0...v3.0.0", "compare/v2.1.0...v3.0.0")
        self.repo.commit("docs: compare with the failed version")
        with self.assertRaisesRegex(release.ReleaseError, "3.0.0 in CHANGELOG.md needs exactly one link line"):
            self.state()
        for version in ["2.0.0", "2.1.0"]:
            with self.subTest(erratum=version):
                note = f"## Errata\n\n- 2026-03-01, {version}: the note meant `run`.\n\n## [3.0.0]"
                self.write_changelog(good.replace("## [3.0.0]", note, 1))
                self.repo.commit("docs(changelog): add an erratum")
                if version == "2.0.0":
                    self.assertEqual(self.state()["version"], "3.0.0")
                    continue
                with self.assertRaisesRegex(release.ReleaseError, "erratum names 2.1.0, which is not a published"):
                    self.state()

    def test_assemble_moves_an_older_heading_to_the_version_of_the_fragments(self) -> None:
        # Without an archive: a stopped run wrote the entries, under 2.0.1.
        self.repo.fragment("TSK-001", [("minor", "Add a flag")], "Added")
        self.write_changelog(PUBLISHED_CHANGELOG)
        text = release.pending_text(self.repo.root, "2.0.0", cwd=self.repo.root).text
        self.write_changelog(text.replace("## [2.1.0]", "## [2.0.1]"))
        with contextlib.redirect_stdout(io.StringIO()):
            release.assemble(self.repo.args(cargo="missing-cargo"))
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), text)
        self.assertFalse((self.repo.root / "changelog.d").exists())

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
        good = {"archive": ARCHIVE, "archive_sha256": "0a" * 32, "repository": PROJECT}
        self.assertEqual(release.validate_config({**value, "changelog": good})["changelog"], good)
        for bad in [
            None, [], {}, {"archive": ARCHIVE}, {**good, "archive": "OLD.md"}, {**good, "more": 1},
            {"archive": ARCHIVE, "repository": PROJECT}, {**good, "archive_sha256": 1},
            {**good, "archive_sha256": "0A" * 32}, {**good, "archive_sha256": "0a" * 20},
            {**good, "repository": 1}, {**good, "repository": "https://github.com/owner"},
            {**good, "repository": "http://github.com/owner/project"},
        ]:
            with self.subTest(bad=bad), self.assertRaisesRegex(release.ReleaseError, "release config `changelog`"):
                release.validate_config({**value, "changelog": bad})

    def test_the_judged_tree_decides_and_its_setting_must_be_readable(self) -> None:
        # The job `trusted: release impact` runs with the default branch's
        # configuration, so a broken one in the pull request must not read as
        # "no archive".
        self.repo.write(".release/config.json", "{\n")
        broken = self.repo.commit("chore: break the configuration")
        with self.assertRaisesRegex(release.ReleaseError, r"cannot read \.release/config\.json at"):
            release.read_changelogs(broken, cwd=self.repo.root)
        with self.assertRaisesRegex(release.ReleaseError, "cannot list no-such-commit"):
            release.read_changelogs("no-such-commit", cwd=self.repo.root)

    def test_a_pull_request_that_adopts_the_first_format_keeps_the_archive_rules(self) -> None:
        # The oldest carrier: [Unreleased], replaced by the bounded legacy group.
        self.repo.write("CHANGELOG.md", "# Changelog\n\n## [Unreleased]\n\n- old\n\n## [2.0.0] - 2026-01-01\n\n- public\n")
        self.base = self.repo.commit("docs: the oldest form")
        self.repo.archive(STANDARD_CHANGELOG.replace("### Added", "legacy-group=\n\n### Added"))
        self.edit(ARCHIVE, "- old", "- new")
        self.refused("must equal the target's CHANGELOG.md byte for byte", state=False)

    def test_assemble_takes_no_date_or_summary_before_the_archive(self) -> None:
        for values in [{"date": "2026-02-02"}, {"summary_file": self.repo.config}]:
            with self.subTest(values=values), self.assertRaisesRegex(release.ReleaseError, "names no archive"):
                release.assemble(self.repo.args(cargo="missing-cargo", **values))
        self.assertEqual(command(self.repo.root, "git", "status", "--porcelain"), "")


class ArchiveFileTests(ArchiveCase):
    """Both files are plain text files in the top folder, in a commit and in
    the worktree `sync` and `assemble` read."""

    def damage(self, path: str, kind: str) -> None:
        if kind == "another spelling":
            # `git mv`: where file names ignore case, `git add` misses it.
            command(self.repo.root, "git", "mv", path, path.lower())
            return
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
                    self.repo.cleanup()
                    self.repo = Repository(archived=True)
                    self.damage(path, kind)
                    pattern = message.format(re.escape(path))
                    with self.assertRaisesRegex(release.ReleaseError, pattern):
                        self.worktree()
                    self.repo.commit("docs(changelog): damage a file")
                    with self.assertRaisesRegex(release.ReleaseError, pattern):
                        self.state()

    def worktree(self) -> None:
        """Read and check the worktree's files, as `sync` and `assemble` do."""
        root, config = self.repo.root, self.repo.load()
        logs = release.read_changelogs(root, cwd=root, config=config)
        baseline = release.Baseline("2.0.0", "v2.0.0", self.repo.baseline, self.repo.baseline)
        release.validate_changelogs(logs, baseline, config, cwd=root)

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

    def test_an_executable_file_is_refused_in_a_commit_and_in_the_worktree(self) -> None:
        root = self.repo.root
        for path in ["CHANGELOG.md", ARCHIVE]:
            with self.subTest(path=path):
                command(root, "git", "config", "core.fileMode", "true")
                (root / path).chmod(0o755)
                message = re.escape(f"{path} must be a plain file; it is an executable file")
                with self.assertRaisesRegex(release.ReleaseError, message):
                    self.worktree()
                # Where git ignores the bit in the folder, its index decides.
                command(root, "git", "config", "core.fileMode", "false")
                self.worktree()
                command(root, "git", "update-index", "--chmod=+x", path)
                with self.assertRaisesRegex(release.ReleaseError, message):
                    self.worktree()
                command(root, "git", "commit", "-q", "-m", "docs(changelog): set the bit")
                with self.assertRaisesRegex(release.ReleaseError, message):
                    self.state()
                command(root, "git", "reset", "-q", "--hard", self.base)
                (root / path).chmod(0o644)

    def test_a_refused_file_leaves_sync_and_assemble_without_a_write(self) -> None:
        self.repo.fragment("TSK-001", [("patch", "Fix the parser")], "Fixed")
        (self.repo.root / ARCHIVE).unlink()
        self.refused_in_the_worktree("is missing")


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

    def test_the_archive_and_its_digest_cannot_change_together(self) -> None:
        # No release holds this text, so the tree alone is accepted: only the
        # comparison with the target sees the change.
        self.edit(ARCHIVE, "# Changelog", "# Archive")
        self.repo.name_archive()
        self.refused("stays byte for byte as it is on the target", state=False)
        self.assertEqual(self.state()["version"], "2.0.0")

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

    GUIDE = "[guide]: docs/releasing.md\n"

    def test_a_repair_keeps_the_target_of_each_reference_link(self) -> None:
        # 2.0.0 is frozen as a rewrite no release holds yet, then as released text.
        for published, message in [
            (False, "a repair cannot change the rewritten 2.0.0"),
            (True, "2.0.0 in CHANGELOG.md differs from its exact public source"),
        ]:
            with self.subTest(published=published):
                self.repo.cleanup()
                self.repo = Repository(archived=True)
                self.repo.pending("2.0.1", [("patch", "Fix a crash")])
                self.edit("CHANGELOG.md", "You can use it.", "You can use it, as the [guide] says.")
                self.edit("CHANGELOG.md", "[2.0.0]: ", self.GUIDE + "[2.0.0]: ")
                source = self.repo.commit("fix: a crash")
                if published:
                    publish(self.repo, "2.0.1", source)
                self.repo.write_stamps("2.0.0")
                self.base = self.repo.commit("chore: break the stamps")
                self.repo.write_stamps("2.0.1")
                for change in [self.GUIDE.replace("releasing", "other"), ""]:
                    self.edit("CHANGELOG.md", self.GUIDE, change)
                    with self.assertRaisesRegex(release.ReleaseError, message):
                        self.verdict()
                    if published:
                        with self.assertRaisesRegex(release.ReleaseError, message):
                            self.state()
                    command(self.repo.root, "git", "checkout", "-q", self.base, "--", "CHANGELOG.md")
                self.assertIn("disagree", str(self.verdict()["repair"]))

    def test_a_link_defined_outside_the_frozen_version_keeps_its_target(self) -> None:
        # The definition stands before the first version or under the pending
        # one. 2.0.0 is a rewrite no release holds yet, then released text.
        for place in ["## [2.1.0]", "[2.1.0]: "]:
            for published in [False, True]:
                with self.subTest(place=place, published=published):
                    self.repo.cleanup()
                    self.repo = Repository(archived=True)
                    flag = "### Added\n\n<!-- codeflow:release-impact minor -->\n- **Add a flag.**"
                    self.repo.pending("2.0.1", [("patch", "Fix a crash")])
                    self.edit("CHANGELOG.md", "You can use it.", "You can use it, as the [guide] says.")
                    text = (self.repo.root / "CHANGELOG.md").read_text()
                    if published:
                        self.write_changelog(text.replace("## [2.0.1]", self.GUIDE + "\n## [2.0.1]"))
                        publish(self.repo, "2.0.1", self.repo.commit("fix: a crash"))
                        newer = standard_section("2.1.0", flag, previous="2.0.1")
                        self.write_changelog(text.replace("## [2.0.1]", newer + "## [2.0.1]"))
                    else:
                        end = text.index("## [2.0.0]")
                        self.write_changelog(STANDARD_PREAMBLE + standard_section("2.1.0", flag) + text[end:])
                    self.repo.write_stamps("2.1.0")
                    self.edit("CHANGELOG.md", place, f"{self.GUIDE}\n{place}")
                    self.base = self.repo.commit("feat: a flag")
                    self.assertEqual(self.state()["version"], "2.1.0")
                    message = r"2\.0\.0 in CHANGELOG.md is frozen and uses the link \[guide\]"
                    changes = [self.GUIDE.replace("releasing", "other"), "", "[Guide]:\n  <docs/other.md>\n",
                               f"> {self.GUIDE.replace('releasing', 'other')}"]
                    for change in changes:
                        self.edit("CHANGELOG.md", self.GUIDE, change)
                        self.refused(message, state=published)
                        command(self.repo.root, "git", "reset", "-q", "--hard", self.base)
                    # The same in a repair of a base whose stamps are wrong.
                    self.repo.write_stamps("2.0.0")
                    self.base = self.repo.commit("chore: break the stamps")
                    self.repo.write_stamps("2.1.0")
                    good = self.repo.commit("chore: repair the stamps")
                    for change in changes:
                        self.edit("CHANGELOG.md", self.GUIDE, change)
                        self.refused(message, state=published)
                        command(self.repo.root, "git", "reset", "-q", "--hard", good)
                    repaired = check_pr_json(self.repo, self.base, good, self.repo.body("none"))
                    self.assertIn("disagree", str(repaired["repair"]))

    def test_a_pending_entry_cannot_redirect_a_frozen_version(self) -> None:
        self.edit("CHANGELOG.md", "You can use it.", "You can use it, [as said][Guide], in [brackets].")
        self.edit("CHANGELOG.md", "[2.0.0]: ", self.GUIDE + "[2.0.0]: ")
        self.base = self.repo.commit("docs: a reference link")
        for link, name in [("[brackets]: docs/other.md", "brackets"), ("- [guide]: docs/other.md", "guide")]:
            with self.subTest(link=link):
                self.repo.write_stamps("2.0.1")
                self.repo.fragment("TSK-001", [("patch", "Fix a crash", f"in it\n\n  {link}")], "Fixed")
                self.refused(rf"uses the link \[{name}\]", state=False, impact="patch")
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)
        # Another name, or a link the frozen version does not use, is free.
        self.repo.write_stamps("2.0.1")
        self.repo.fragment("TSK-001", [("patch", "Fix a crash", "see the [page]\n\n  [page]: docs/other.md")], "Fixed")
        self.assertEqual(self.verdict("patch")["version"], "2.0.1")

    def test_a_repair_may_correct_the_comparison_link_beside_a_reference_link(self) -> None:
        good = STANDARD_CHANGELOG.replace("[2.0.0]: ", self.GUIDE + "[2.0.0]: ")
        broken = good.replace("releases/tag/v2.0.0", "releases/tag/v1.0.0")
        self.assertIn("needs exactly one link line", str(self.repair(broken, good)["repair"]))

    def test_each_link_name_is_defined_once(self) -> None:
        # The first definition wins, so one above would redirect released text.
        self.edit("CHANGELOG.md", "[2.0.0]: ", self.GUIDE + "[2.0.0]: ")
        self.base = self.repo.commit("docs: a reference link")
        self.assertEqual(self.state()["version"], "2.0.0")
        self.edit("CHANGELOG.md", "## [2.0.0]", "[Guide]: docs/other.md\n\n## [2.0.0]")
        self.refused(r"CHANGELOG.md defines the link \[guide\] more than once")

    # Each leads the heading 2.0.0, or could, when it stands above its comparison line.
    ELSEWHERE = "https://other.example/x"
    STRAY = {
        "a quote": f"> [2.0.0]: {ELSEWHERE}",
        "a list": f"- [2.0.0]: {ELSEWHERE}",
        "a numbered list": f"1. [2.0.0]: {ELSEWHERE}",
        "nested": f"> - > [2.0.0]: {ELSEWHERE}",
        "indented": f"    [2.0.0]: {ELSEWHERE}",
        "a footnote": f"[^1]: [2.0.0]: {ELSEWHERE}",
        "spaces in the name": f"> [ 2.0.0 ]: {ELSEWHERE}",
        "a name on two lines": f"> [2.0.0\n  > ]: {ELSEWHERE}",
        "no space after the colon": f"> [2.0.0]:{ELSEWHERE}",
        "a target on the next line": f"> [2.0.0]:\n  > {ELSEWHERE}",
        "the right target": f"> [2.0.0]: {PROJECT}/releases/tag/v2.0.0",
        "the pending version": f"> [2.0.1]: {ELSEWHERE}",
        "a version of the archive": f"> [1.0.0]: {ELSEWHERE}",
        "a version still to come": f"> [2.0.2]: {ELSEWHERE}",
    }
    ONLY = r"defines the link \[{0}\] in the line '.*'; only the comparison line at the end of its own section"

    def test_only_the_comparison_line_defines_the_name_of_a_version(self) -> None:
        for why, stray in self.STRAY.items():
            name = re.search(r"\d+\.\d+\.\d+", stray)[0]
            for carrier in ["section", "fragment"]:
                with self.subTest(why=why, carrier=carrier):
                    command(self.repo.root, "git", "reset", "-q", "--hard", self.base)
                    self.repo.write_stamps("2.0.1")
                    if carrier == "fragment":
                        self.repo.fragment("TSK-001", [("patch", "Fix a crash", f"in it\n\n  {stray}")], "Fixed")
                    else:
                        entry = f"<!-- codeflow:release-impact patch -->\n- **Fix a crash.** in it\n\n  {stray}"
                        section = standard_section("2.0.1", f"### Fixed\n\n{entry}")
                        self.write_changelog(STANDARD_PREAMBLE + section + REWRITTEN)
                    self.refused(self.ONLY.format(re.escape(name)), impact="patch")

    def test_a_version_name_is_defined_nowhere_else_in_the_file(self) -> None:
        only = self.ONLY.format(r"2\.0\.0")
        comparison = f"[2.0.0]: {PROJECT}/releases/tag/v2.0.0\n"
        for why, text in {
            "before the first version": STANDARD_PREAMBLE + self.STRAY["a quote"] + "\n\n" + REWRITTEN,
            "in its own section": STANDARD_CHANGELOG.replace("### Added", self.STRAY["a list"] + "\n\n### Added"),
            "after another line ending": STANDARD_PREAMBLE + f"Text.\r\r[2.0.0]: {self.ELSEWHERE}\n\n" + REWRITTEN,
            "the right line in the middle": STANDARD_CHANGELOG.replace(comparison, "").replace(
                "### Added", comparison + "\n### Added"),
            "the right line, indented": STANDARD_CHANGELOG.replace(comparison, "  " + comparison),
        }.items():
            with self.subTest(why=why):
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)
                (self.repo.root / "CHANGELOG.md").write_bytes(text.encode())
                self.refused(only)
                self.refused_in_the_worktree(only)
        # A fragment is refused before `assemble` or `sync` writes it.
        command(self.repo.root, "git", "reset", "-q", "--hard", self.base)
        self.repo.fragment("TSK-001", [("patch", "Fix a crash", f"in it\n\n  {self.STRAY['a quote']}")], "Fixed")
        self.refused_in_the_worktree(only)

    def test_the_comparison_lines_of_a_release_and_the_use_of_a_version_name_stay_free(self) -> None:
        # A new version, its release and the next one, whose entry names both.
        self.repo.pending("2.0.1", [("patch", "Fix a crash", "since [2.0.0], see [the first][2.0.0]")])
        source = self.repo.commit("fix: a crash")
        self.assertEqual(self.state()["version"], "2.0.1")
        publish(self.repo, "2.0.1", source)
        flag = (
            "### Added\n\n<!-- codeflow:release-impact minor -->\n- **Add a flag.** After [2.0.1] and [v2.0.0].\n\n"
            "  [v2.0.0]: docs/releasing.md"
        )
        text = (self.repo.root / "CHANGELOG.md").read_text()
        newer = standard_section("2.1.0", flag, previous="2.0.1")
        self.base = source
        self.write_changelog(text.replace("## [2.0.1]", newer + "## [2.0.1]", 1))
        self.repo.write_stamps("2.1.0")
        self.assertEqual(self.verdict("minor")["version"], "2.1.0")
        self.assertEqual(self.state()["version"], "2.1.0")

    def test_a_repair_removes_a_stray_definition_of_a_version_name(self) -> None:
        stray = STANDARD_PREAMBLE + self.STRAY["a quote"] + "\n\n" + REWRITTEN
        self.assertIn("defines the link [2.0.0]", str(self.repair(stray, STANDARD_CHANGELOG)["repair"]))
        with self.assertRaisesRegex(release.ReleaseError, self.ONLY.format(r"2\.0\.0")):
            self.repair(stray, stray.replace("other.example", "another.example"))

    def test_the_whole_setting_stays_once_the_archive_exists(self) -> None:
        # Only the pending version stands beside the archive, so no released
        # text holds the address.
        entry = "<!-- codeflow:release-impact patch -->\n- **Fix a crash.**"
        self.write_changelog(STANDARD_PREAMBLE + standard_section("2.0.1", f"### Fixed\n\n{entry}"))
        self.repo.write_stamps("2.0.1")
        self.base = self.repo.commit("fix: a crash")
        self.assertEqual(self.state()["version"], "2.0.1")
        for path in [".release/config.json", "CHANGELOG.md"]:
            self.edit(path, PROJECT, "https://github.com/other/project")
        self.refused("`changelog` in .release/config.json stays as it is on the target", state=False)

    def two_rewrites(self) -> tuple[str, str, str]:
        """A base with 2.0.0 and 1.1.0 rewritten, in its three parts."""
        self.older_versions()
        older = standard_section("1.1.0", "### Added\n\n- An older feature.", previous="1.0.0", date="2025-12-01")
        text = (self.repo.root / "CHANGELOG.md").read_text() + "\n"
        at = text.index("## [2.0.0]")
        self.write_changelog(text + older)
        self.base = self.repo.commit("docs(changelog): rewrite 1.1.0")
        return text[:at], text[at:], older

    def repair(self, broken: str, fixed: str) -> dict[str, object]:
        """The verdict on a pull request from the base `broken` to `fixed`."""
        self.write_changelog(broken)
        self.base = self.repo.commit("docs(changelog): break the changelog")
        with self.assertRaises(release.ReleaseError):
            self.state()
        self.write_changelog(fixed)
        return self.verdict()

    def test_a_repair_of_an_unreadable_changelog_keeps_the_released_words(self) -> None:
        top, newer, older = self.two_rewrites()
        fixed = top + newer + older
        heading = "## [1.1.0] - 2025-12-01"
        for why, broken in {
            "a version twice": top + newer + newer + older,
            "out of order": top + older + newer,
            "a heading in another form": top + newer + older.replace(heading, "## 1.1.0 (December)"),
            "a heading without a version": top + newer + older.replace(heading, "## The older one"),
            "a wrong number in a heading": top + newer + older.replace("## [1.1.0]", "## [1.1.1]"),
        }.items():
            with self.subTest(why=why):
                self.assertIn("repair", self.repair(broken, fixed))
                with self.assertRaisesRegex(release.ReleaseError, "base release state is invalid"):
                    self.repair(broken, fixed.replace("An older feature.", "An older feature and more."))
                with self.assertRaisesRegex(release.ReleaseError, "base release state is invalid"):
                    self.repair(broken, top + newer)

    def test_a_repair_that_cannot_show_the_released_words_is_refused(self) -> None:
        top, newer, older = self.two_rewrites()
        fixed = top + newer + older
        changed = newer.replace("You can use it.", "You can use it now.")
        lost = older.replace("## [1.1.0] - 2025-12-01\n\n", "")
        pending = standard_section("2.0.1", "<!-- codeflow:release-impact patch -->\n- **Fix a crash.**")
        headless = top + pending + newer.replace("## [2.0.0] - 2026-01-01\n\n", "- No comment above.\n\n") + older
        first, second = "The first public version.\n\n### Added\n\n- You can use it.", (
            "What a user notices.\n\n### Added\n\n- An older feature."
        )
        swapped = top + newer.replace(first, second) + older.replace(second, first)
        nameless = "## The older one\n\n" + second + "\n"
        for why, broken, repaired, message in [
            ("two versions with each other's text", top + newer + newer + older, swapped, "cannot change the rewritten 1.1.0"),
            ("a text that no heading or link names", top + newer + nameless, top + newer,
             "no released version of the repair holds the text that stood under '## The older one'"),
            ("two texts for one version", top + newer + changed + older, fixed, "cannot change the rewritten 2.0.0"),
            ("a lost heading", top + newer + older + newer + lost, fixed, "cannot change the rewritten 2.0.0"),
            ("a version the base does not hold", top + newer + newer, fixed, "no section of the base holds the rewritten 1.1.0"),
            ("a released text among the pending entries", headless, top + pending + older,
             "links to 2.0.0 under no heading of its own"),
        ]:
            with self.subTest(why=why):
                self.repo.write_stamps("2.0.1" if "## [2.0.1]" in repaired else "2.0.0")
                with self.assertRaisesRegex(release.ReleaseError, message):
                    self.repair(broken, repaired)

    def test_a_repair_may_remove_a_version_that_was_never_released(self) -> None:
        top, newer, older = self.two_rewrites()
        invented = standard_section("1.0.5", "### Added\n\n- Never released.", previous="1.0.0", date="2025-11-15")
        self.assertIn("rewrites 1.0.5", str(self.repair(top + newer + older + invented, top + newer + older)["repair"]))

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

    def test_the_headings_are_read_with_either_line_ending(self) -> None:
        for version in ["2.0.0", "9.9.9"]:
            with self.subTest(version=version):
                note = f"## Errata\n\n- 2026-03-01, {version}: the note meant `run`.\n\n## [2.0.0]"
                text = STANDARD_CHANGELOG.replace("## [2.0.0]", note, 1).replace("\n", "\r\n")
                (self.repo.root / "CHANGELOG.md").write_bytes(text.encode())
                self.repo.commit("docs(changelog): add an erratum")
                if version == "2.0.0":
                    self.assertEqual(self.state()["version"], "2.0.0")
                    continue
                with self.assertRaisesRegex(release.ReleaseError, "erratum names 9.9.9"):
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

    def linked_archive(self) -> None:
        """A fixture whose archive links to two pages of the repository."""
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

    def test_a_linked_page_is_no_symbolic_link(self) -> None:
        self.linked_archive()
        root = self.repo.root
        page = root / "docs/releasing.md"
        fault = "CHANGELOG-ARCHIVE.md links to docs/.*leads to no file"
        for target in ["nowhere.md", "guide one.md", "../CHANGELOG.md"]:
            with self.subTest(target=target):
                page.unlink()
                page.symlink_to(target)
                self.refused_in_the_worktree(fault)
                self.refused(fault)
                command(root, "git", "reset", "-q", "--hard", self.base)
        with self.subTest("the folder is a link"):
            (root / "docs").rename(root / "pages")
            (root / "docs").symlink_to("pages")
            self.refused_in_the_worktree(fault)
            self.refused(fault)
            command(root, "git", "reset", "-q", "--hard", self.base)
        page.chmod(0o755)
        self.repo.commit("docs: an executable page is still a file")
        self.assertEqual(self.state()["version"], "2.0.0")

    def test_a_relative_link_in_the_archive_leads_to_a_file(self) -> None:
        self.linked_archive()
        for path in ["docs/guide one.md", "docs/releasing.md"]:
            with self.subTest(path=path):
                (self.repo.root / path).unlink()
                self.repo.write(f"{path}/index.md", "now a folder\n")
                self.refused_in_the_worktree("CHANGELOG-ARCHIVE.md links to docs/.*leads to no file")
                self.refused("CHANGELOG-ARCHIVE.md links to docs/.*leads to no file")
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_a_link_with_a_query_leads_to_its_file(self) -> None:
        # The query and the fragment are no part of the file's name, in the
        # worktree and in a commit. A name with an encoded number sign is
        # still read whole.
        self.repo.write("docs/guide one.md", "guide\n")
        self.repo.write("docs/a#b.md", "a\n")
        head = self.repo.commit("docs: pages")
        links = (
            "[a](docs/guide%20one.md?plain=1#usage) [b](docs/releasing.md?plain=1)\n"
            "[c](docs/a%23b.md?plain=1)\n\n[d]: docs/releasing.md?raw=true#top\n"
        )
        for source in [self.repo.root, head]:
            with self.subTest(source=str(source)):
                release.validate_archive_links(source, links, cwd=self.repo.root)
        with self.assertRaisesRegex(release.ReleaseError, "leads to no file"):
            release.validate_archive_links(self.repo.root, "[x](docs/missing.md?plain=1)\n", cwd=self.repo.root)

    def test_a_link_out_of_the_repository_leads_to_no_file(self) -> None:
        for target in ["../outside.md", "/etc/hosts", ".."]:
            with self.subTest(target=target), self.assertRaisesRegex(release.ReleaseError, "leads to no file"):
                release.validate_archive_links(self.repo.root, f"[x]({target})\n", cwd=self.repo.root)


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
        self.assertEqual(list(self.repo.root.glob(".*.partial")), [])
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

    def test_a_version_too_large_to_publish_is_refused_before_the_first_write(self) -> None:
        with mock.patch.object(release, "GITHUB_JOB_OUTPUT_LIMIT", release.PLAN_RESERVE):
            with self.assertRaisesRegex(release.ReleaseError, "2.1.0 changelog section would make the release plan"):
                self.assemble()
        self.assertEqual(self.changed(), "")

    def test_a_written_version_too_large_to_publish_changes_no_metadata(self) -> None:
        self.assemble()
        self.edit("CHANGELOG.md", "- **Fix the parser.**", "- **Fix the parser.** " + "More words. " * 100_000)
        oversized = (self.repo.root / "CHANGELOG.md").read_text()
        cases = [("2.0.0", "minor", "2.1.0"), ("2.1.0", "major", "3.0.0"), ("2.1.0", "minor", "2.1.0")]
        for stamps, impact, version in cases:
            with self.subTest(stamps=stamps, version=version):
                self.write_changelog(oversized.replace("impact minor", f"impact {impact}", 1))
                self.repo.write_stamps(stamps)
                self.repo.commit("chore: an oversized version")
                self.refused_in_the_worktree(f"{version} changelog section would make the release plan")

    def test_every_check_refuses_a_version_too_large_to_publish(self) -> None:
        self.assemble()
        self.edit("CHANGELOG.md", "- **Fix the parser.**", "- **Fix the parser.** " + "More words. " * 100_000)
        source = self.repo.commit("fix: an oversized version")
        body = self.repo.root / ".git" / "body.md"
        body.write_text(self.repo.body("patch"))
        message = "2.1.0 changelog section would make the release plan"
        pull = {"base": self.base, "head": source, "target_ref": self.base, "body_file": body, "body_env": None}
        for name, run, values in [
            ("check-pr", release.check_pr, pull),
            ("check-state", release.check_state, {"ref": source, "structural": False}),
            ("check-state --structural", release.check_state, {"ref": source, "structural": True}),
            ("verify-publication", release.verify_publication, {"source": source, "main_source": source, "tag": "v2.1.0"}),
        ]:
            with self.subTest(name), self.assertRaisesRegex(release.ReleaseError, message):
                run(self.repo.args(**values))
        args = self.repo.args(head=source, base=self.base, body_file=None)
        output = io.StringIO()
        with contextlib.redirect_stdout(output), mock.patch.dict(release.os.environ, {"CODEFLOW_PR_DRAFT": ""}):
            release.preflight(args)
        result = json.loads(output.getvalue())
        self.assertEqual((result["status"], getattr(args, "exit_code", 0)), ("blocked", 1))
        self.assertIn(message, " ".join(result["notes"]))

    def test_assemble_without_fragments_moves_an_older_heading(self) -> None:
        self.assemble()
        self.edit("CHANGELOG.md", "impact minor", "impact major")
        self.repo.write_stamps("3.0.0")
        self.assertEqual(self.assemble()["status"], "assembled")
        self.assertIn("## [3.0.0] - 2026-02-02\n", (self.repo.root / "CHANGELOG.md").read_text())
        self.repo.commit("feat!: another version")
        self.assertEqual(self.state()["version"], "3.0.0")
        self.assertEqual(self.assemble()["status"], "nothing to assemble")

    MANIFEST = (
        '[workspace]\nmembers = []\n\n[workspace.package]\nedition = "2021"\nversion = "2.0.0"\n'
        '[workspace.dependencies]\nserde = "1"\n'
    )

    def test_only_the_version_changes_in_the_manifest(self) -> None:
        self.repo.write_stamps("2.0.0")
        cargo = fake_updater(self.repo, "2.0.0", "2.1.0")
        self.base = self.repo.commit("chore: old stamps")
        blank = self.MANIFEST.replace("\n[workspace.dep", "\n\n\n[workspace.dep")
        cases = {
            "another table follows": self.MANIFEST,
            "blank lines and a table follow": blank,
            "Windows line endings, a table follows": self.MANIFEST.replace("\n", "\r\n"),
            "Windows line endings, blank lines follow": blank.replace("\n", "\r\n"),
            "no line break at the end": self.MANIFEST.split("\n[workspace.dep")[0],
            "spaces after the version": self.MANIFEST.replace('"2.0.0"\n', '"2.0.0"  \n'),
        }
        for name, text in cases.items():
            for run in [release.sync, release.assemble]:
                with self.subTest(name, run=run.__name__):
                    (self.repo.root / "Cargo.toml").write_bytes(text.encode())
                    with contextlib.redirect_stdout(io.StringIO()):
                        run(self.repo.args(cargo=cargo, date="2026-02-02", summary_file=self.summary))
                    self.assertEqual(
                        (self.repo.root / "Cargo.toml").read_bytes(), text.replace("2.0.0", "2.1.0").encode()
                    )
                    self.repo.commit("chore: stamp")
                    self.assertEqual(self.state()["version"], "2.1.0")
                    command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_a_repair_sees_a_lost_line_break_beside_the_version(self) -> None:
        text = self.MANIFEST.replace("\n[workspace.dep", "\n\n[workspace.dep").encode()
        neutral = release.stamp_neutral("Cargo.toml", text)
        self.assertEqual(release.stamp_neutral("Cargo.toml", text.replace(b"2.0.0", b"2.1.0")), neutral)
        self.assertNotEqual(release.stamp_neutral("Cargo.toml", self.MANIFEST.encode()), neutral)

    def test_a_manifest_the_stamp_would_damage_is_refused_before_the_first_write(self) -> None:
        self.repo.write_stamps("2.0.0")
        # The only line in the form the tool replaces stands inside a text.
        text = "version = '2.0.0'\ndescription = '''\nversion = \"2.0.0\"\n'''\n"
        self.repo.write("Cargo.toml", self.MANIFEST.replace('version = "2.0.0"\n', text))
        self.repo.commit("chore: a version inside a text")
        self.refused_in_the_worktree("would not hold version 2.1.0 with everything else unchanged")
        self.repo.write("Cargo.toml", self.MANIFEST)
        self.repo.commit("chore: another table follows")
        # An expression that also takes the line break, as the tool's once did.
        eats = re.compile(r'(?m)^(version\s*=\s*)"[^"]+"\s*$')
        with mock.patch.object(release, "WORKSPACE_VERSION", eats):
            self.refused_in_the_worktree("Cargo.toml would not be valid TOML with version 2.1.0")

    def test_fragments_too_large_to_publish_change_no_metadata(self) -> None:
        self.repo.fragment("TSK-003", [("patch", "Fix the lexer", "More words. " * 100_000)], "Fixed")
        self.repo.write_stamps("2.0.0")
        self.repo.commit("fix: the lexer")
        self.refused_in_the_worktree("2.1.0 changelog section would make the release plan")

    def test_a_manifest_that_cannot_be_stamped_is_refused_before_the_first_write(self) -> None:
        self.repo.write_stamps("2.0.0")
        self.edit("Cargo.toml", 'version = "2.0.0"', "version = '2.0.0'")
        self.repo.commit("chore: another way to write the version")
        self.refused_in_the_worktree("workspace package must contain exactly one version")
        self.repo.write_stamps("2.1.0")
        self.assemble()
        self.edit("CHANGELOG.md", "impact minor", "impact major")
        self.edit("Cargo.toml", 'version = "2.1.0"', "version = '2.1.0'")
        self.repo.commit("feat!: another version")
        self.refused_in_the_worktree("workspace package must contain exactly one version")

    def test_a_run_stopped_before_the_changelog_is_replaced_changes_nothing(self) -> None:
        with mock.patch.object(release.os, "replace", side_effect=OSError("stopped")), self.assertRaises(OSError):
            self.assemble()
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), STANDARD_CHANGELOG)
        self.assertEqual(self.changed(), "")
        self.assertNotIn("left_in_place", self.assemble())
        self.finished()

    def test_a_file_named_like_a_temporary_one_is_named_and_kept(self) -> None:
        # A killed run may have left it, or a person made it.
        cargo = fake_updater(self.repo, "2.0.0", "2.1.0")
        self.base = self.repo.commit("chore: an updater")
        names = [".CHANGELOG.md.draft.partial", ".Cargo.toml.mine.partial"]
        for run in [release.assemble, release.sync]:
            with self.subTest(run=run.__name__):
                self.repo.write_stamps("2.0.0")  # So both files are written.
                for name in names:
                    self.repo.write(name, "my notes\n")
                output = io.StringIO()
                with contextlib.redirect_stdout(output):
                    run(self.repo.args(cargo=cargo, date="2026-02-02", summary_file=self.summary))
                self.assertEqual([path.name for path in sorted(self.repo.root.glob(".*.partial"))], names)
                self.assertEqual({(self.repo.root / name).read_text() for name in names}, {"my notes\n"})
                self.assertEqual(json.loads(output.getvalue())["left_in_place"], names)
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_a_second_run_in_the_same_work_folder_is_refused(self) -> None:
        real = release.shutil.copymode
        second_runs = {
            "assemble": self.assemble,
            "sync": lambda: release.sync(self.repo.args(cargo="missing-cargo")),
        }
        for name, second_run in second_runs.items():
            with self.subTest(name):

                def start_another(source: Path, partial: Path) -> None:
                    # The first run has written its temporary file and not yet
                    # put it in the place of CHANGELOG.md.
                    with mock.patch.object(release.shutil, "copymode", real):
                        with self.assertRaisesRegex(release.ReleaseError, "another `sync` or `assemble` is running"):
                            second_run()
                    real(source, partial)

                with mock.patch.object(release.shutil, "copymode", start_another):
                    self.assemble()
                self.finished()
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_the_lock_holds_between_processes_and_for_one_work_folder(self) -> None:
        def sync(root: Path) -> subprocess.CompletedProcess[str]:
            return subprocess.run(
                [sys.executable, "-B", str(SCRIPT), "--root", str(root), "--config", str(self.repo.config),
                 "sync", "--cargo", "missing-cargo", "--host-state", str(self.repo.host)],
                capture_output=True, text=True,
            )

        with tempfile.TemporaryDirectory(prefix="codeflow-release-") as folder:
            other = Path(folder) / "other"
            command(self.repo.root, "git", "worktree", "add", "-q", "--detach", str(other))
            with release.one_run(self.repo.root):
                refused = sync(self.repo.root)
                self.assertEqual(refused.returncode, 2, refused.stdout)
                self.assertIn("another `sync` or `assemble` is running", refused.stderr)
                self.assertEqual(sync(other).returncode, 0)
            done = sync(self.repo.root)
            self.assertEqual(done.returncode, 0, done.stderr)

    def test_a_folder_that_cannot_be_locked_is_refused(self) -> None:
        # Some network drives have no locks. Nothing may run unprotected there.
        with mock.patch("fcntl.flock", side_effect=OSError(errno.ENOTSUP, "no locks here")):
            self.refused_in_the_worktree("cannot lock .*codeflow-release.lock.*no locks here")

    def test_no_fragment_is_removed_unless_the_written_changelog_holds_it(self) -> None:
        real = release.os.replace
        fragment = self.repo.root / "changelog.d/TSK-002.md"

        def incomplete(source: Path, target: Path) -> None:
            data = Path(source).read_bytes()
            Path(source).write_bytes(data[: data.index(b"### Fixed")])
            real(source, target)

        def edited(source: Path, target: Path) -> None:
            real(source, target)
            fragment.write_text(fragment.read_text().replace("Fix the parser", "Fix both parsers"))

        for name, replace in [("incomplete changelog", incomplete), ("fragment edited meanwhile", edited)]:
            with self.subTest(name):
                with mock.patch.object(release.os, "replace", replace):
                    with self.assertRaisesRegex(release.ReleaseError, "does not hold the entries of changelog.d/TSK-002.md"):
                        self.assemble()
                left = sorted(path.name for path in (self.repo.root / "changelog.d").iterdir())
                self.assertEqual(left, ["TSK-001.md", "TSK-002.md"])
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_a_fragment_added_during_the_run_is_left_and_named(self) -> None:
        late = self.repo.root / "changelog.d/TSK-003.md"

        def add_after(real: Callable[..., object]) -> Callable[..., object]:
            def adding(*args: object, **values: object) -> object:
                result = real(*args, **values)
                if not late.exists():
                    self.repo.fragment("TSK-003", [("patch", "Fix the lexer")], "Fixed")
                return result
            return adding

        for name, owner, step in [
            ("after the fragments were read", release, "read_fragments"),
            ("after they were composed", release, "pending_text"),
            ("after the changelog was written", release, "replace_source"),
            ("after the others were removed", release, "remove_fragments"),
        ]:
            with self.subTest(name):
                with mock.patch.object(owner, step, add_after(getattr(owner, step))):
                    answer = self.assemble()
                self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), self.EXPECTED)
                self.assertEqual([path.name for path in late.parent.iterdir()], ["TSK-003.md"])
                self.assertIn("Fix the lexer", late.read_text())
                self.assertEqual((answer["status"], answer["version"]), ("assembled", "2.1.0"))
                self.assertEqual(answer["fragments"], ["changelog.d/TSK-001.md", "changelog.d/TSK-002.md"])
                self.assertEqual(answer["added_later"], ["changelog.d/TSK-003.md"])
                late.unlink()
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)
        self.assertNotIn("added_later", self.assemble())
        self.finished()

    def change_before_removal(self, change: Callable[[Path], None], *, after_move: bool = False) -> dict[str, object]:
        """Run `assemble` while `change` is made to TSK-002.md in the last
        moment: before the tool moves it away, or right after."""
        fragment, done = self.repo.root / "changelog.d/TSK-002.md", []
        replace, unlink = release.os.replace, Path.unlink

        def once() -> None:
            if not done:
                done.append(True)
                change(fragment)

        def moving(source: Path, target: Path) -> None:
            ours = Path(source).name == fragment.name
            if ours and not after_move:
                once()
            replace(source, target)
            if ours and after_move:
                once()

        def removing(path: Path, *args: object, **values: object) -> None:
            if path == fragment:  # A tool that removes it without a move.
                once()
            unlink(path, *args, **values)

        with mock.patch.object(release.os, "replace", moving), mock.patch.object(Path, "unlink", removing):
            return self.assemble()

    def test_a_fragment_changed_in_the_last_moment_is_kept(self) -> None:
        old = (self.repo.root / "changelog.d/TSK-002.md").read_text()
        second = "\n<!-- codeflow:release-impact patch -->\n- **Fix the lexer.**\n"
        for name, before, new in [
            ("other words", old, old.replace("Fix the parser", "Fix both parsers")),
            ("one more entry", old, old + second),
            ("one entry less", old + second, old),
            ("no fragment any more", old, "Notes for later\n"),
        ]:
            with self.subTest(name):
                fragment = self.repo.root / "changelog.d/TSK-002.md"
                fragment.write_text(before)
                with self.assertRaisesRegex(release.ReleaseError, "changelog.d/TSK-002.md changed while `assemble` ran"):
                    self.change_before_removal(lambda path, new=new: path.write_text(new))
                self.assertEqual([path.name for path in fragment.parent.iterdir()], ["TSK-002.md"])
                self.assertEqual(fragment.read_text(), new)
                command(self.repo.root, "git", "reset", "-q", "--hard", self.base)

    def test_the_text_of_a_changed_fragment_can_be_brought_over_by_hand(self) -> None:
        with self.assertRaisesRegex(release.ReleaseError, "Write the new text there too, remove the fragment"):
            self.change_before_removal(lambda path: path.write_text(path.read_text().replace("Fix the", "Fix each")))
        self.edit("CHANGELOG.md", "Fix the parser", "Fix each parser")
        (self.repo.root / "changelog.d/TSK-002.md").unlink()
        self.assertEqual(self.assemble()["status"], "nothing to assemble")
        self.verdict(impact="patch", withdrawal="clearer words")

    def test_a_fragment_saved_again_after_the_move_is_kept(self) -> None:
        # An editor writes a new file under the name that has just become free.
        new = "### Fixed\n\n<!-- codeflow:release-impact patch -->\n- **Fix both parsers.**\n"
        fragment = self.repo.root / "changelog.d/TSK-002.md"
        answer = self.change_before_removal(lambda path: path.write_text(new), after_move=True)
        self.assertEqual(answer["added_later"], ["changelog.d/TSK-002.md"])
        self.assertEqual([(path.name, path.read_text()) for path in fragment.parent.iterdir()], [("TSK-002.md", new)])

    def test_a_changed_fragment_never_replaces_a_newer_one(self) -> None:
        # Changed before the move and saved again after it: both texts stay.
        fragment, real = self.repo.root / "changelog.d/TSK-002.md", Path.read_bytes
        read = []

        def saved_again(path: Path) -> bytes:
            data = real(path)
            if path.name.endswith(".removing") and path.name.startswith(".TSK-002.md.") and not read:
                read.append(path)
                fragment.write_text("newer\n")
            return data

        with mock.patch.object(Path, "read_bytes", saved_again):
            with self.assertRaisesRegex(release.ReleaseError, r"now changelog.d/\.TSK-002\.md\..*\.removing"):
                self.change_before_removal(lambda path: path.write_text("changed\n"))
        self.assertEqual(sorted(path.read_text() for path in fragment.parent.iterdir()), ["changed\n", "newer\n"])

    def test_a_fragment_written_in_place_after_the_comparison_is_kept(self) -> None:
        # An editor that keeps the fragment open writes into the moved file
        # right after the run compared it.
        fragment, real = self.repo.root / "changelog.d/TSK-002.md", Path.read_bytes
        new = "### Fixed\n\n<!-- codeflow:release-impact patch -->\n- **Fix both parsers.**\n"
        written = []

        def compared(path: Path) -> bytes:
            data = real(path)
            if path.name.startswith(".TSK-002.md.") and path.name.endswith(".removing") and not written:
                written.append(True)
                with path.open("r+b") as handle:  # In place: the same file.
                    handle.write(new.encode())
                    handle.truncate()
            return data

        with mock.patch.object(Path, "read_bytes", compared):
            with self.assertRaisesRegex(release.ReleaseError, "changelog.d/TSK-002.md changed while `assemble` ran"):
                self.assemble()
        self.assertTrue(written)
        names = sorted(path.name for path in fragment.parent.iterdir())
        self.assertEqual(names, ["TSK-002.md"])
        self.assertEqual(fragment.read_text(), new)

    def test_a_changelog_saved_again_while_the_fragments_go_keeps_them(self) -> None:
        # An editor saves the changelog it opened before the run, after the
        # first check and while the fragments move away: no fragment is lost.
        changelog = self.repo.root / "CHANGELOG.md"
        older = changelog.read_text()
        fragments = {
            path.name: path.read_text() for path in (self.repo.root / "changelog.d").iterdir() if path.suffix == ".md"
        }
        replace, saved = release.os.replace, []

        def moving(source: Path, target: Path) -> None:
            replace(source, target)
            if Path(source).name == "TSK-001.md" and not saved:
                saved.append(True)
                changelog.write_text(older)

        with mock.patch.object(release.os, "replace", moving):
            with self.assertRaisesRegex(release.ReleaseError, "no longer holds all their entries"):
                self.assemble()
        self.assertEqual(changelog.read_text(), older)
        found = {path.name: path.read_text() for path in (self.repo.root / "changelog.d").iterdir()}
        self.assertEqual({name: found.get(name) for name in fragments}, fragments)
        self.assertFalse([name for name in found if name.endswith(".removing")], found)

    def test_a_run_stopped_while_it_writes_the_manifest_is_finished_by_the_next(self) -> None:
        self.repo.write_stamps("2.0.0")
        cargo = fake_updater(self.repo, "2.0.0", "2.1.0")
        self.base = self.repo.commit("chore: old stamps")
        write, replace = Path.write_bytes, release.os.replace

        def stopped_write(path: Path, data: bytes) -> int:
            if path.name != "Cargo.toml":
                return write(path, data)
            write(path, data[: len(data) // 2])
            raise OSError("stopped")

        def stopped_replace(source: Path, target: Path) -> None:
            if Path(target).name == "Cargo.toml":
                raise OSError("stopped")
            replace(source, target)

        with mock.patch.object(Path, "write_bytes", stopped_write), \
                mock.patch.object(release.os, "replace", stopped_replace), \
                self.assertRaisesRegex(OSError, "stopped"):
            self.assemble(cargo=cargo)
        self.assertFalse((self.repo.root / "changelog.d").exists())
        manifest = release.tomllib.loads((self.repo.root / "Cargo.toml").read_text())
        self.assertEqual(manifest["workspace"]["package"]["version"], "2.0.0")
        result = self.assemble(cargo=cargo)
        self.assertEqual((result["status"], result["version"]), ("assembled", "2.1.0"))
        stamps = {path: (self.repo.root / path).read_bytes() for path in release.VERSION_STAMP_PATHS}
        self.assertEqual(release.validate_version_stamps(stamps), "2.1.0")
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

    def test_a_stopped_run_with_only_none_entries_left_is_finished_by_the_next(self) -> None:
        self.repo.fragment("TSK-003", [("none", "Move a page")], "Changed")
        self.base = self.repo.commit("docs: move a page")
        self.stop_after_removing(2)
        written = (self.repo.root / "CHANGELOG.md").read_text()
        self.assertEqual([path.name for path in (self.repo.root / "changelog.d").iterdir()], ["TSK-003.md"])
        # A `none` entry the section does not hold is no part of that run.
        self.repo.fragment("TSK-004", [("none", "Move another page")], "Changed")
        with self.assertRaisesRegex(release.ReleaseError, "differs from the section the fragments compose"):
            self.assemble()
        (self.repo.root / "changelog.d/TSK-004.md").unlink()
        self.assertEqual(self.assemble()["fragments"], ["changelog.d/TSK-003.md"])
        self.assertEqual((self.repo.root / "CHANGELOG.md").read_text(), written)
        self.assertFalse((self.repo.root / "changelog.d").exists())
        self.verdict()
        self.assertEqual(self.state()["version"], "2.1.0")

    def test_breaking_entries_stand_first_in_their_group(self) -> None:
        self.repo.fragment("a", [("patch", "One"), ("patch", "Breaking: two")], "Changed")
        self.repo.fragment("m", [("patch", "Three")], "Changed")
        self.repo.fragment("z", [("minor", "Four"), ("major", "Five")], "Changed")
        self.repo.write_stamps("3.0.0")
        self.assemble()
        text = (self.repo.root / "CHANGELOG.md").read_text().split("## [2.0.0]")[0]
        self.assertEqual(
            re.findall(r"(?m)^### \w+|^- \*\*(?:.+?)\*\*", text),
            ["### Added", "- **Add a flag.**", "### Changed", "- **Breaking: two.**", "- **Five.**",
             "- **One.**", "- **Three.**", "- **Four.**", "### Fixed", "- **Fix the parser.**"],
        )

    def test_only_none_entries_make_no_new_version(self) -> None:
        for name in ["TSK-001", "TSK-002"]:
            (self.repo.root / f"changelog.d/{name}.md").unlink()
        self.repo.fragment("TSK-003", [("none", "Move a page")], "Changed")
        before = self.changed()
        with self.assertRaisesRegex(release.ReleaseError, "carry only `none` entries"):
            self.assemble()
        self.assertEqual(self.changed(), before)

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


GROUPS = ["Added", "Changed", "Deprecated", "Removed", "Fixed", "Security"]
# A record number, and a pull request named with its number, with or without
# `#`. A bare `#12` is not counted.
RECORD_NUMBER = re.compile(r"\b(?:TSK|EPC|SPC|ADR)-\d+|\b(?:PR|pull request) #?\d+")
# The newest version the archive holds: a rewrite up to it needs its original
# there, and a later version is new text.
REWRITE_LIMIT = "4.3.0"


def entry_problems(text: str) -> list[str]:
    """What docs/changelog-standard.md asks of each version of `text` that
    `validate_standard` does not read: a summary of 2 to 5 lines; the known
    groups, in order, each once and with an entry; and each entry a bullet
    with a bold first sentence, breaking entries first, and no record or pull
    request number. Sentences are not counted: `codeflow ci` only warns on
    that, and a sentence cannot be told from an abbreviation by a pattern. A
    bare `#123` is left to the reviewer: this test does not read Markdown
    links, so it cannot tell such a number from part of a link address."""
    problems = []
    for section in release.changelog_sections(text):
        where = section.version
        lines = release.section_summary(section.body).splitlines()
        if not 2 <= len(lines) <= 5:
            problems.append(f"{where}: the summary has {len(lines)} lines, not 2 to 5")
        parts = re.split(r"(?m)^### ([^\n]*)\n", section.body)
        names = parts[1::2]
        for name in names:
            if name not in GROUPS:
                problems.append(f"{where}: unknown group '{name}'")
        known = [name for name in names if name in GROUPS]
        if known != sorted(set(known), key=GROUPS.index):
            problems.append(f"{where}: the groups {names} are repeated or out of order")
        for name, body in zip(names, parts[2::2]):
            body = release.LINK_LINE.sub("", re.sub(r"(?s)<!--.*?-->", "", body))
            body = re.sub(r"(?m)^ {0,3}\[[^\]\n]+\]:.*$", "", body)
            lead, *entries = re.split(r"(?m)^- ", body)
            if lead.strip():
                problems.append(f"{where} {name}: text before the first entry: {lead.strip()[:60]}")
            if not entries:
                problems.append(f"{where} {name}: the group has no entry")
            plain_seen = False
            for entry in entries:
                flat = " ".join(entry.split())
                label = re.match(r"\*\*(\S.*?)\*\*", flat)
                if label is None:
                    problems.append(f"{where} {name}: an entry without a bold first sentence: {flat[:60]}")
                    continue
                # Code and a link address, such as docs/TSK-12.md, name no
                # record; the text of a link still counts.
                visible = re.sub(r"\]\(\S*", "]", re.sub(r"`[^`]*`", "", flat))
                if RECORD_NUMBER.search(visible):
                    problems.append(f"{where} {name}: an entry names a record or pull request: {flat[:60]}")
                breaking = label.group(1).startswith("Breaking:")
                if breaking and plain_seen:
                    problems.append(f"{where} {name}: a breaking entry after another entry: {flat[:60]}")
                plain_seen = plain_seen or not breaking
    return problems


class ThisRepositoryTests(unittest.TestCase):
    """CodeFlow's own CHANGELOG.md, as the tree this script stands in holds it
    (AC-1). A copy of the tree with a broken entry fails here."""

    def test_this_repository_follows_the_standard(self) -> None:
        root = release.ROOT
        config = release.load_config(root / release.CONFIG_PATH)
        try:
            logs = release.read_changelogs(root, cwd=root, config=config)
            self.assertIsNotNone(logs.archive, f"{release.CONFIG_PATH} names no archive")
            assert logs.archive is not None
            self.assertEqual(
                hashlib.sha256(logs.archive.encode("utf-8")).hexdigest(),
                logs.archive_sha256,
                f"{release.ARCHIVE_PATH} does not have the digest {release.CONFIG_PATH} names",
            )
            originals = {
                section.version
                for section in release.changelog_sections(logs.archive, name=release.ARCHIVE_PATH)
            }
            # The archive never changes, so only a version up to the limit is
            # a rewrite that needs its original there.
            self.assertIn(REWRITE_LIMIT, originals, f"{release.ARCHIVE_PATH} lacks {REWRITE_LIMIT}")
            written = {
                section.version
                for section in release.changelog_sections(logs.text)
                if release.semver(section.version) <= release.semver(REWRITE_LIMIT)
            }
            self.assertEqual(written - originals, set(), "a version without its original in the archive")
            release.validate_standard(logs, originals)
        except release.ReleaseError as error:
            self.fail(str(error))
        self.assertEqual(entry_problems(logs.text), [])


if __name__ == "__main__":
    unittest.main()
