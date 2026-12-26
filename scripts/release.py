#!/usr/bin/env python3
"""Repository-owned same-PR release-state sync and verification."""
from __future__ import annotations

import argparse
from collections import Counter
from collections.abc import Iterator
import contextlib
from dataclasses import dataclass, replace
import datetime
import errno
import fnmatch
import hashlib
import json
import os
from pathlib import Path
import posixpath
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from typing import Any, NoReturn
from urllib.parse import unquote
import zipfile

ROOT = Path(__file__).resolve().parent.parent
CONFIG_PATH = ".release/config.json"
DEFAULT_CONFIG = ROOT / CONFIG_PATH
CHANGELOG_PATH = "CHANGELOG.md"
# The old changelog, unchanged (TSK-1772). A tree has one exactly when its own
# release configuration names it under `changelog`.
ARCHIVE_PATH = "CHANGELOG-ARCHIVE.md"
# The one path-set table (SPC-013 R-114): the adopter-facing set, the
# direct-change floor and the behaviour paths of the local preflight (R-93).
PATH_SETS = "crates/codeflow-core/src/workgraph/path_sets.toml"
HOST_UNCHECKED = "not checked against the host"
IMPACT_ORDER = {"none": 0, "patch": 1, "minor": 2, "major": 3}
PLACEHOLDERS = {"", "n/a", "na", "none", "todo", "tbd", "-"}
CONTRACT_BREAKING = {"not-applicable": "no", "compatible": "no", "breaking": "yes"}
# The PR template's Migration choice text; Impact and Breaking alternatives
# already fail their value checks.
UNRESOLVED_ALTERNATIVES = {
    "none, steps, or see breaking change",
    "none | steps | see breaking change",
    "steps",
}
STABLE_TAG = re.compile(r"v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)")
IMPACT_MARKER = re.compile(
    r"<!--\s*codeflow:release-impact\s+(none|patch|minor|major)"
    r"(?:\s+legacy-group=([a-z0-9][a-z0-9.-]*)\s+sha256=([0-9a-f]{64}))?\s*-->"
)
LEGACY_END = "<!-- codeflow:legacy-group-end -->"
SOURCE_MARKER = "<!-- codeflow-release-source: {source} -->"
# GitHub refuses a release body above this many characters (HTTP 422).
GITHUB_RELEASE_BODY_LIMIT = 125_000
# The longest `owner/name` GitHub allows (39 + 1 + 100): notes that fit with
# it fit under any repository, so the tree check needs no host name.
LONGEST_REPOSITORY = "o" * 39 + "/" + "r" * 100
# GitHub caps one job's outputs at 1 MB, counted in UTF-16. cargo-dist's plan
# and host jobs each output the whole manifest, which carries the pending
# section twice as JSON strings (the changelog and the GitHub body); the
# reserve covers the rest of it, about 13,000 UTF-16 bytes for 3.0.0. These
# describe the plan of the cargo-dist named below; a test fails when the
# pinned cargo-dist changes, so the layout is measured again.
PLAN_MEASURED_DIST = "0.32.0"
GITHUB_JOB_OUTPUT_LIMIT = 1_000_000
PLAN_SECTION_COPIES = 2
PLAN_RESERVE = 100_000


class ReleaseError(RuntimeError):
    """A fail-closed release contract violation."""


def fail(message: str) -> NoReturn:
    raise ReleaseError(message)


def run(args: list[str], *, cwd: Path = ROOT, check: bool = True) -> subprocess.CompletedProcess[str]:
    # Git output can hold text that is not UTF-8, such as a commit message in
    # another encoding (issue 79). This reader is for text that is shown or
    # searched for markers, so it is decoded lossily. A path is never read
    # through it: see changed_paths.
    result = subprocess.run(
        args, cwd=cwd, text=True, errors="replace", stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )
    if check and result.returncode != 0:
        detail = result.stderr.strip() or result.stdout.strip() or "no output"
        fail(f"command failed ({' '.join(args)}): {detail}")
    return result


def git(*args: str, cwd: Path = ROOT, check: bool = True) -> str:
    return run(["git", *args], cwd=cwd, check=check).stdout.strip()


def read_source(path: Path) -> str:
    """A tracked text file's exact bytes as UTF-8. Text mode would turn CRLF
    into LF on every platform, so a rewrite would change bytes git compares."""
    return path.read_bytes().decode("utf-8")


def write_source(path: Path, text: str) -> None:
    """Write `text` byte for byte. Text mode on Windows writes every LF as
    CRLF, which would rewrite every line of CHANGELOG.md, published sections
    included."""
    path.write_bytes(text.encode("utf-8"))


def replace_source(path: Path, text: str) -> None:
    """Replace `path` in one step, so a run stopped at any moment leaves the
    old file or the new one, never a part of it. Each call writes a temporary
    file of its own and removes no other: see `partial_files`."""
    path = path.resolve(strict=True)
    handle, name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".partial", dir=path.parent)
    partial = Path(name)
    try:
        with os.fdopen(handle, "wb") as output:
            output.write(text.encode("utf-8"))
            output.flush()
            os.fsync(output.fileno())
        shutil.copymode(path, partial)
        os.replace(partial, path)
    except BaseException:
        partial.unlink(missing_ok=True)
        raise


def partial_files(root: Path) -> dict[str, list[str]]:
    """What `sync` and `assemble` add to their answer when files with the name
    of a temporary file lie in `root`. A killed run may have left them, or a
    person made them, so they are named and never removed."""
    names = [CHANGELOG_PATH, "Cargo.toml"]
    found = sorted(path.name for name in names for path in root.glob(f".{name}.*.partial"))
    return {"left_in_place": found} if found else {}


@contextlib.contextmanager
def one_run(root: Path) -> Iterator[None]:
    """Hold the one lock `sync` and `assemble` share in the work folder `root`,
    or refuse. It is a lock of the operating system on a file in the folder's
    own Git directory, so it ends with the process, also when that is killed,
    and another worktree has another one. The file stays and holds nothing."""
    path = Path(git("rev-parse", "--absolute-git-dir", cwd=root)) / "codeflow-release.lock"
    with path.open("ab") as lock:
        try:
            if os.name == "nt":
                import msvcrt

                lock.seek(0)
                msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl

                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as error:
            if error.errno in {errno.EACCES, errno.EAGAIN, errno.EWOULDBLOCK, errno.EDEADLK}:
                fail(f"another `sync` or `assemble` is running in {root}; run this one again when it has ended")
            fail(f"cannot lock {path}, so nothing keeps a second `sync` or `assemble` out: {error}")
        yield


def load_json(path: Path) -> Any:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        fail(f"cannot read {path}: {error}")


def load_config(path: Path) -> dict[str, Any]:
    return validate_config(load_json(path))


def config_at_ref(ref: str, *, cwd: Path) -> dict[str, Any]:
    """The release configuration a commit carries."""
    try:
        value = json.loads(file_at_ref(ref, CONFIG_PATH, cwd=cwd))
    except json.JSONDecodeError as error:
        fail(f"cannot read {CONFIG_PATH} at {ref}: {error}")
    return validate_config(value)


def validate_config(value: Any) -> dict[str, Any]:
    if (
        not isinstance(value, dict)
        or value.get("schema_version") != 2
        or value.get("release_unit") != "codeflow"
    ):
        fail("release config must be schema v2 for codeflow")
    for key in ["main_branch", "bootstrap", "watched_contract_paths"]:
        if key not in value:
            fail(f"release config is missing {key}")
    if not isinstance(value["bootstrap"], dict):
        fail("release bootstrap must be an object")
    archive_setting(value)
    return value


def archive_setting(config: dict[str, Any]) -> dict[str, str] | None:
    """What `config` says about the archive of the old changelog: its name,
    the SHA-256 of its bytes and the address the comparison links start with.
    None when it names no archive. The digest is the archive's identity for a
    check that has no target and no release to compare the archive with."""
    if "changelog" not in config:
        return None
    value = config["changelog"]
    if (
        not isinstance(value, dict)
        or set(value) != {"archive", "archive_sha256", "repository"}
        or value["archive"] != ARCHIVE_PATH
        or not isinstance(value["archive_sha256"], str)
        or not re.fullmatch(r"[0-9a-f]{64}", value["archive_sha256"])
        or not isinstance(value["repository"], str)
        or not re.fullmatch(r"https://[^\s/]+/[^\s/]+/[^\s/]+", value["repository"])
    ):
        fail(
            f"release config `changelog` must hold exactly `archive`, which is {ARCHIVE_PATH}, "
            "`archive_sha256`, the SHA-256 of its bytes in 64 lowercase hex characters, "
            "and `repository`, an address such as https://github.com/owner/project"
        )
    return value


def archive_setting_at(ref: str, *, cwd: Path) -> dict[str, str] | None:
    """`archive_setting` as the tree at `ref` states it. The tree decides,
    not the configuration this run was started with: the job `trusted: release
    impact` judges a pull request with the default branch's configuration, and
    one pull request may compare a tree from before the archive with one that
    has it."""
    data = file_at_optional(ref, CONFIG_PATH, cwd=cwd)
    if data is None:
        return None
    try:
        value = json.loads(data)
    except ValueError as error:
        fail(f"cannot read {CONFIG_PATH} at {ref}: {error}")
    return archive_setting(value) if isinstance(value, dict) else None


def is_placeholder(value: str) -> bool:
    return not substantive_text(value, [])


# ASCII-only lower case, as `codeflow ci` compares: a Unicode case fold
# would read `\u212a` (Kelvin) as `k`.
ASCII_LOWER = str.maketrans("ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz")


def guidance_text(value: str) -> str:
    """Text lower-cased in ASCII, with Markdown quoting and repeated
    whitespace removed, as `codeflow ci` compares guidance."""
    return " ".join(re.sub(r"[`\"']", "", value).split()).translate(ASCII_LOWER)


def substantive_text(value: str, rejected: list[str] | set[str]) -> bool:
    """Real text: not empty, not a whole `<placeholder>`, not a placeholder
    word, and not one of `rejected`. The Rust PR-body check applies the same
    rule (`crates/codeflow-cli/src/cmd/ci/pr_body.rs`)."""
    normalized = guidance_text(value)
    whole_placeholder = (
        normalized.startswith("<")
        and normalized.endswith(">")
        and not re.search(r"[<>]", normalized[1:-1])
    )
    return (
        not whole_placeholder
        and any(character.isalnum() for character in normalized)
        and normalized not in PLACEHOLDERS
        and normalized not in rejected
    )


def lacks_migration_guidance(value: str) -> bool:
    return not substantive_text(value, UNRESOLVED_ALTERNATIVES | {"see breaking change"})


# A PR body is read by the codeflow binary, the same reader `codeflow ci`
# uses (`codeflow ci --read-release-impact`), so the two can never read a
# body differently (TSK-147 F4). The caller names the binary, with
# --codeflow-bin or CODEFLOW_BIN: pre-push passes the codeflow running the
# hook, CI the one it built from this tree. release.py never searches PATH,
# where an older codeflow could read differently from the enforcer.
CODEFLOW_BIN = "CODEFLOW_BIN"
# The reader's JSON contract (`crates/codeflow-cli/src/cmd/ci.rs`,
# READ_PROTOCOL). A binary answering another version reads with other
# semantics, so it is refused rather than trusted by shape.
READER_PROTOCOL = 1


def codeflow_bin(args: argparse.Namespace | None = None) -> Path:
    named = getattr(args, "codeflow_bin", None) or os.environ.get(CODEFLOW_BIN)
    if not named:
        fail(
            "reading a PR body needs the codeflow binary: pass --codeflow-bin or set "
            f"{CODEFLOW_BIN} (release.py does not search PATH)"
        )
    path = Path(named)
    if not path.is_file() or not os.access(path, os.X_OK):
        fail(f"the codeflow binary {path} is not an executable file")
    # Absolute, so the file just checked is the one that runs: a relative
    # name such as `./codeflow` prints as `codeflow`, which a subprocess
    # would look up on PATH (TSK-147 round 5 F7).
    return path.resolve()


def read_pr_bodies(bodies: list[str], binary: Path | None = None) -> list[dict[str, Any]]:
    """The codeflow binary's reading of each body: `release_impact`, the one
    Release impact section's own (key, value) fields in order, or None
    without exactly one section; `breaking_change`, the visible text of each
    Breaking change section; `findings`, `codeflow ci`'s Release impact
    findings under the default policy."""
    binary = binary or codeflow_bin()
    try:
        done = subprocess.run(
            [str(binary), "ci", "--read-release-impact"],
            input=json.dumps(bodies), text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
    except OSError as error:
        fail(f"{binary} could not run: {error}")
    if done.returncode != 0:
        fail(
            f"{binary} ci --read-release-impact failed ({done.returncode}): "
            f"{done.stderr.strip() or done.stdout.strip()}; a codeflow built from this tree reads PR bodies"
        )
    try:
        answer = json.loads(done.stdout)
    except json.JSONDecodeError as error:
        fail(f"{binary} ci --read-release-impact printed no JSON: {error}")
    protocol = answer.get("protocol") if isinstance(answer, dict) else None
    if type(protocol) is not int or protocol != READER_PROTOCOL:
        fail(
            f"{binary} answers reader protocol {protocol!r}; this release.py reads protocol "
            f"{READER_PROTOCOL}: use a codeflow built from this tree"
        )
    readings = answer.get("readings")
    if not isinstance(readings, list) or len(readings) != len(bodies) or not all(
        isinstance(reading, dict)
        and (reading.get("release_impact") is None or isinstance(reading["release_impact"], list))
        and isinstance(reading.get("breaking_change"), list)
        and isinstance(reading.get("findings"), list)
        and all(isinstance(finding, str) for finding in reading["findings"])
        for reading in readings
    ):
        fail(f"{binary} ci --read-release-impact printed an unexpected reading")
    return readings


def release_impact_fields(reading: dict[str, Any]) -> list[tuple[str, str]] | None:
    pairs = reading["release_impact"]
    if pairs is None:
        return None
    # Keys as the reader gives them, lower-cased in ASCII only: a key that
    # `codeflow ci` does not read as a field is not one here either.
    return [(str(key), str(value)) for key, value in pairs]


def parse_release_impact(
    body: str, binary: Path | None = None, *, reading: dict[str, Any] | None = None
) -> dict[str, str]:
    """The Release impact fields as the one evaluator reads them (TSK-451).

    Every rule on the block itself is `codeflow ci`'s policy-controlled
    evaluator, which this reads through `codeflow ci --read-release-impact`:
    any finding it reports rejects the block, and this function judges
    nothing of its own. The rules that compare the declared impact with the
    tree and its history (marker floor, pending entries, withdrawal) stay in
    `pr_verdict`, since no PR-body reading can see them."""
    reading = reading or read_pr_bodies([body], binary)[0]
    # A body without exactly one section is named as such before the
    # evaluator's findings, which then say the same thing in other words.
    pairs = release_impact_fields(reading)
    if pairs is None:
        fail("PR body must contain exactly one '## Release impact' section")
    if reading["findings"]:
        fail("codeflow ci rejects the Release impact block: " + "; ".join(reading["findings"]))
    fields: dict[str, str] = {}
    for key, value in pairs:
        fields.setdefault(key, value)
    for key in ["impact", "breaking", "contract"]:
        if key in fields:
            fields[key] = fields[key].translate(ASCII_LOWER)
    # A legacy Contract-only block states its break through Contract.
    if "breaking" not in fields:
        fields["breaking"] = CONTRACT_BREAKING.get(fields.get("contract", ""), "no")
    fields[MIGRATION_GUIDANCE] = "yes" if migration_guidance(reading, fields.get("migration", "")) else "no"
    return fields


# Parsed, not declared: whether Migration gives real guidance, directly or by
# pointing at one populated Breaking change section.
MIGRATION_GUIDANCE = "_migration_guidance"


def migration_guidance(reading: dict[str, Any], migration: str) -> bool:
    if guidance_text(migration) == "see breaking change":
        sections = reading["breaking_change"]
        return len(sections) == 1 and not lacks_migration_guidance(sections[0])
    return not lacks_migration_guidance(migration)


def semver(value: str) -> tuple[int, int, int]:
    match = re.fullmatch(r"v?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", value)
    if not match:
        fail(f"unsupported stable release version: {value}")
    return tuple(int(part) for part in match.groups())  # type: ignore[return-value]


def bump(version: str, impact: str) -> str:
    major, minor, patch = semver(version)
    if impact == "major":
        return f"{major + 1}.0.0"
    if impact == "minor":
        return f"{major}.{minor + 1}.0"
    if impact == "patch":
        return f"{major}.{minor}.{patch + 1}"
    return version.removeprefix("v")


def commit_impact(base: str, head: str, *, cwd: Path = ROOT) -> str:
    """Return a conservative conventional-marker floor, never a version."""
    raw = git("log", "--no-merges", "--format=%s%x1f%b%x1e", f"{base}..{head}", cwd=cwd)
    impact = "none"
    for entry in raw.split("\x1e"):
        entry = entry.lstrip("\r\n")
        if not entry.strip():
            continue
        subject, _, body = entry.partition("\x1f")
        if re.match(r"^[a-z][a-z0-9-]*(?:\([^\n)]*\))?!:", subject) or re.search(
            r"(?m)^BREAKING[ -]CHANGE:\s*\S", body
        ):
            candidate = "major"
        elif re.match(r"^feat(?:\([^\n)]*\))?:", subject):
            candidate = "minor"
        elif re.match(r"^(?:fix|perf)(?:\([^\n)]*\))?:", subject):
            candidate = "patch"
        else:
            candidate = "none"
        if IMPACT_ORDER[candidate] > IMPACT_ORDER[impact]:
            impact = candidate
    return impact


def file_at_ref(ref: str, path: str, *, cwd: Path) -> bytes:
    result = subprocess.run(
        ["git", "show", f"{ref}:{path}"], cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )
    if result.returncode != 0:
        fail(f"{ref} is missing required release file {path}")
    return result.stdout


def changed_paths(base: str, head: str, *, cwd: Path) -> list[str]:
    """The changed paths, each an exact name (issue 79).

    A path is matched against the watched globs, so a lossy spelling could miss
    a pattern. The names are read as NUL-delimited bytes and decoded with the
    file system's surrogate escapes: one escape per invalid byte, so a `?`
    matches one byte as it does in the C locale, and no two names share a
    spelling."""
    result = subprocess.run(
        ["git", "diff", "--name-only", "-z", f"{base}...{head}", "--"],
        cwd=cwd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    if result.returncode != 0:
        detail = result.stderr.decode(errors="replace").strip() or "no output"
        fail(f"command failed (git diff --name-only {base}...{head}): {detail}")
    return [os.fsdecode(raw) for raw in result.stdout.split(b"\0") if raw]


def matches_any(path: str, patterns: list[str]) -> bool:
    return any(fnmatch.fnmatchcase(path, pattern) for pattern in patterns)


def github_json(endpoint: str, *, cwd: Path) -> Any:
    result = run(["gh", "api", endpoint], cwd=cwd)
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as error:
        fail(f"GitHub returned malformed state for {endpoint}: {error}")


def github_pages(endpoint: str, *, cwd: Path) -> list[Any]:
    result = run(["gh", "api", "--paginate", "--slurp", endpoint], cwd=cwd)
    try:
        pages = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        fail(f"GitHub returned malformed paginated state for {endpoint}: {error}")
    if not isinstance(pages, list) or any(not isinstance(page, list) for page in pages):
        fail(f"GitHub pagination shape is invalid for {endpoint}")
    return [item for page in pages for item in page]


def discover_host_state(
    repository: str, *, cwd: Path, drafts_visible: bool = False
) -> dict[str, Any]:
    if not repository:
        try:
            raw = run(["gh", "repo", "view", "--json", "nameWithOwner"], cwd=cwd).stdout
            repository = json.loads(raw)["nameWithOwner"]
        except (ReleaseError, json.JSONDecodeError, KeyError, TypeError) as error:
            fail(f"cannot determine GitHub repository: {error}")
    try:
        releases = github_pages(f"repos/{repository}/releases?per_page=100", cwd=cwd)
        refs = github_pages(f"repos/{repository}/git/matching-refs/tags/v", cwd=cwd)
    except ReleaseError as error:
        fail(f"published state unavailable; authenticate gh or pass --host-state: {error}")
    if not isinstance(releases, list) or not isinstance(refs, list):
        fail("GitHub release/tag inventory is malformed")
    tags: dict[str, str] = {}
    for item in refs:
        ref = item.get("ref") if isinstance(item, dict) else None
        tag = ref.removeprefix("refs/tags/") if isinstance(ref, str) else ""
        if STABLE_TAG.fullmatch(tag):
            obj = item.get("object") if isinstance(item, dict) else None
            for _ in range(5):
                if not isinstance(obj, dict):
                    break
                object_type, sha = obj.get("type"), obj.get("sha")
                if object_type == "commit":
                    break
                if object_type != "tag" or not isinstance(sha, str):
                    obj = None
                    break
                peeled = github_json(f"repos/{repository}/git/tags/{sha}", cwd=cwd)
                obj = peeled.get("object") if isinstance(peeled, dict) else None
            else:
                obj = None
            sha = obj.get("sha") if isinstance(obj, dict) and obj.get("type") == "commit" else None
            if not isinstance(sha, str) or not re.fullmatch(r"[0-9a-f]{40}", sha):
                fail(f"cannot resolve stable tag {tag}")
            tags[tag] = sha
    compact = []
    for item in releases:
        if not isinstance(item, dict) or not STABLE_TAG.fullmatch(str(item.get("tag_name", ""))):
            continue
        compact.append(
            {
                "tag": item["tag_name"],
                "draft": item.get("draft"),
                "prerelease": item.get("prerelease"),
                "name": item.get("name"),
                "target": item.get("target_commitish"),
                "body": item.get("body"),
                "assets": [
                    {
                        "name": asset.get("name"),
                        "size": asset.get("size"),
                        "state": asset.get("state"),
                        "digest": asset.get("digest"),
                    }
                    for asset in item.get("assets", [])
                    if isinstance(asset, dict)
                ],
            }
        )
    return {
        "schema_version": 1,
        "drafts_visible": drafts_visible,
        "tags": tags,
        "releases": compact,
    }


def get_host_state(args: argparse.Namespace) -> dict[str, Any]:
    if getattr(args, "host_state", None):
        value = load_json(args.host_state)
    else:
        repository = getattr(args, "repository", "") or os.getenv("GITHUB_REPOSITORY", "")
        value = discover_host_state(
            repository,
            cwd=args.root,
            drafts_visible=getattr(args, "drafts_visible", False),
        )
    if (
        not isinstance(value, dict)
        or value.get("schema_version") != 1
        or not isinstance(value.get("drafts_visible"), bool)
        or not isinstance(value.get("tags"), dict)
        or not isinstance(value.get("releases"), list)
    ):
        fail("host state must be schema v1 with tag and release inventories")
    return value


@dataclass(frozen=True)
class Baseline:
    version: str
    tag: str
    source: str
    comparison_commit: str
    public: frozenset[str] = frozenset()  # The bootstrap and every verified release above it.


def bootstrap_shape(config: dict[str, Any]) -> None:
    """Fail when the bootstrap record is not in the shape this checker reads,
    before anything is compared with the repository or the host."""
    published = config["bootstrap"].get("published")
    comparison = config["bootstrap"].get("comparison")
    if not isinstance(published, dict) or not isinstance(comparison, dict):
        fail("bootstrap must record published and distinct comparison provenance")
    version, tag = str(published.get("version", "")), comparison.get("tag")
    tree, source = comparison.get("tree"), published.get("source_commit")
    if (
        tag != f"v{version}"
        or not isinstance(tree, str)
        or not re.fullmatch(r"[0-9a-f]{40}", tree)
        or not isinstance(source, str)
    ):
        fail("bootstrap version, comparison tag, tree, and source are malformed")
    semver(version)
    if not re.fullmatch(r"[0-9a-f]{64}", str(published.get("source_archive_sha256", ""))):
        fail("bootstrap archive checksum must be 64 lowercase hex characters")


def validate_bootstrap(config: dict[str, Any], *, cwd: Path) -> Baseline:
    bootstrap_shape(config)
    published, comparison = config["bootstrap"]["published"], config["bootstrap"]["comparison"]
    version, tag = str(published["version"]), comparison["tag"]
    tree, source = comparison["tree"], published["source_commit"]
    # The tag is identified by its content. A history rewrite that keeps the
    # tagged tree (the public repository's path filter) changes the commit
    # id, never the content every later check compares against.
    actual = git("rev-parse", f"{tag}^{{commit}}", cwd=cwd)
    actual_tree = git("rev-parse", f"{actual}^{{tree}}", cwd=cwd)
    if actual_tree != tree:
        fail(f"bootstrap tag {tag} resolves to tree {actual_tree}, expected {tree}; never move it")
    return Baseline(version, tag, source, actual)


def resolve_baseline(
    config: dict[str, Any],
    state: dict[str, Any],
    *,
    cwd: Path,
    allow_attempt: tuple[str, str] | None = None,
) -> Baseline:
    bootstrap = validate_bootstrap(config, cwd=cwd)
    tags, releases = state["tags"], state["releases"]
    bootstrap_release = next(
        (
            item
            for item in releases
            if isinstance(item, dict)
            and item.get("tag") == bootstrap.tag
            and item.get("draft") is False
            and item.get("prerelease") is False
        ),
        None,
    )
    # The published source archive digest, not the mutable release target
    # string, identifies the bootstrap release on every host that carries it.
    archive_digest = f"sha256:{config['bootstrap']['published']['source_archive_sha256']}"
    if (
        bootstrap_release is None
        or tags.get(bootstrap.tag) != bootstrap.comparison_commit
        or not any(
            isinstance(asset, dict)
            and asset.get("name") == "source.tar.gz"
            and asset.get("digest") == archive_digest
            for asset in bootstrap_release.get("assets") or []
        )
    ):
        fail("live host state does not prove the recorded public bootstrap release")
    public = [bootstrap]
    for item in releases:
        if not isinstance(item, dict):
            fail("host release inventory has a malformed entry")
        tag = item.get("tag")
        if (
            not isinstance(tag, str)
            or not STABLE_TAG.fullmatch(tag)
            or item.get("draft") is not False
            or item.get("prerelease") is not False
        ):
            continue
        version = tag.removeprefix("v")
        if semver(version) <= semver(bootstrap.version):
            continue
        source = tags.get(tag)
        if not isinstance(source, str) or not re.fullmatch(r"[0-9a-f]{40}", source):
            fail(f"public {tag} lacks immutable peeled-tag source identity")
        if SOURCE_MARKER.format(source=source) not in str(item.get("body") or ""):
            fail(f"public {tag} lacks the exact-source marker")
        assets = item.get("assets")
        if not isinstance(assets, list) or not assets:
            fail(f"public {tag} lacks verified assets")
        if any(
            not isinstance(asset, dict)
            or not re.fullmatch(r"sha256:[0-9a-f]{64}", str(asset.get("digest", "")))
            for asset in assets
        ):
            fail(f"public {tag} has an asset without SHA-256 identity")
        public.append(Baseline(version, tag, source, source))
    baseline = replace(
        max(public, key=lambda item: semver(item.version)),
        public=frozenset(item.version for item in public),
    )
    allowed_tag, allowed_source = allow_attempt or ("", "")
    for tag, target in tags.items():
        if (
            STABLE_TAG.fullmatch(tag)
            and semver(tag) > semver(baseline.version)
            and (tag, target) != (allowed_tag, allowed_source)
        ):
            fail(f"{tag} exists without a verified public release; resolve that attempt first")
    if state["drafts_visible"]:
        drafts = [
            item
            for item in releases
            if isinstance(item, dict)
            and item.get("draft") is True
            and STABLE_TAG.fullmatch(str(item.get("tag", "")))
        ]
        draft_counts = Counter(str(item["tag"]) for item in drafts)
        duplicates = sorted(tag for tag, count in draft_counts.items() if count > 1)
        if duplicates:
            fail(f"duplicate draft releases are ambiguous: {', '.join(duplicates)}")
        for item in drafts:
            tag = str(item.get("tag", ""))
            if semver(tag) > semver(baseline.version):
                if (tag, item.get("target")) != (allowed_tag, allowed_source):
                    fail(f"draft {tag} is an unresolved publication attempt")
                if item.get("assets"):
                    fail(f"draft {tag} already has assets; refuse a concurrent or rebuilt upload")
    return baseline


@dataclass(frozen=True)
class ChangelogSection:
    version: str
    date: str | None
    start: int
    body_start: int
    end: int
    body: str


def changelog_sections(
    text: str, *, allow_legacy_unreleased: bool = False, name: str = CHANGELOG_PATH
) -> list[ChangelogSection]:
    if not allow_legacy_unreleased and re.search(r"(?m)^## \[Unreleased\]\s*$", text):
        fail(f"{name} uses [Unreleased]; use one undated pending version")
    headings = list(
        re.finditer(r"(?m)^## \[(\d+\.\d+\.\d+)\](?: - (\d{4}-\d{2}-\d{2}))?\s*$", text)
    )
    if not headings:
        fail(f"{name} has no stable version sections")
    sections = []
    for index, heading in enumerate(headings):
        end = headings[index + 1].start() if index + 1 < len(headings) else len(text)
        sections.append(
            ChangelogSection(
                heading.group(1),
                heading.group(2),
                heading.start(),
                heading.end(),
                end,
                text[heading.end() : end].strip(),
            )
        )
    versions = [semver(section.version) for section in sections]
    if versions != sorted(versions, reverse=True) or len(set(versions)) != len(versions):
        fail(f"{name} sections must be unique and newest-first")
    return sections


def section_markers(section: ChangelogSection, config: dict[str, Any]) -> list[str]:
    matches = list(IMPACT_MARKER.finditer(section.body))
    legacy = [match for match in matches if match.group(2)]
    if legacy:
        policy = config.get("legacy_pending_group")
        end = section.body.find(LEGACY_END, legacy[0].end())
        legacy_bytes = section.body[legacy[0].end() : end].strip().encode()
        actual_digest = hashlib.sha256(legacy_bytes).hexdigest()
        if (
            len(legacy) != 1
            or not isinstance(policy, dict)
            or end < 0
            or section.version != policy.get("version")
            or legacy[0].group(1) != policy.get("impact")
            or legacy[0].group(2) != policy.get("id")
            or legacy[0].group(3) != policy.get("sha256")
            or actual_digest != policy.get("sha256")
        ):
            fail("legacy marker is not the bounded bootstrap group")
        ordinary_body = section.body[: legacy[0].start()] + section.body[end + len(LEGACY_END) :]
        ordinary = list(IMPACT_MARKER.finditer(ordinary_body))
    else:
        ordinary_body = section.body
        ordinary = matches
    bullets = list(re.finditer(r"(?m)^- \S", ordinary_body))
    if len(ordinary) != len(bullets):
        fail("each pending changelog entry needs one adjacent impact marker")
    for marker, bullet in zip(ordinary, bullets, strict=True):
        if not re.fullmatch(r"\s*", ordinary_body[marker.end() : bullet.start()]):
            fail("impact marker must be directly adjacent to its changelog entry")
    return [match.group(1) for match in matches]


def annotated_entries(section: ChangelogSection, config: dict[str, Any]) -> list[tuple[str, str]]:
    section_markers(section, config)
    body = section.body
    legacy = next((match for match in IMPACT_MARKER.finditer(body) if match.group(2)), None)
    entries: list[tuple[str, str]] = []
    if legacy is not None:
        end = body.index(LEGACY_END, legacy.end())
        entries.append((legacy.group(1), f"legacy:{legacy.group(2)}:{legacy.group(3)}"))
        body = body[: legacy.start()] + body[end + len(LEGACY_END) :]
    markers = list(IMPACT_MARKER.finditer(body))
    for index, marker in enumerate(markers):
        end = markers[index + 1].start() if index + 1 < len(markers) else len(body)
        entry = body[marker.end() : end].strip()
        if not entry.startswith("- "):
            fail("impact marker is not followed by a changelog entry")
        entries.append((marker.group(1), entry))
    return entries


@dataclass(frozen=True)
class PendingItem:
    """One pending changelog item and its identity (R-92): the bold label of
    an ordinary entry, or the legacy group's explicit id."""

    key: str
    label: str
    impact: str
    text: str


ENTRY_LABEL = re.compile(r"- \*\*(.+?)\*\*", re.S)


def entry_label(entry: str) -> str:
    match = ENTRY_LABEL.match(entry)
    label = " ".join(match.group(1).split()) if match else ""
    if not label:
        first = entry.splitlines()[0] if entry else ""
        fail(f"a pending changelog entry needs a bold label (- **Label.** ...): {first[:72]}")
    return label


def label_key(label: str) -> str:
    return label.rstrip(".").casefold()


# A line that starts a new Markdown block, so it can never be a lazy
# continuation of the entry's paragraph (CommonMark 0.31.2, 5.2).
BLOCK_START = re.compile(
    r"#{1,6}(?:\s|$)|[-*+](?:\s|$)|\d{1,9}[.)](?:\s|$)|>|<!--|```|~~~"
    r"|(?:-[ \t]*){3,}$|(?:\*[ \t]*){3,}$|(?:_[ \t]*){3,}$"
)


def entry_extent(text: str) -> str:
    """One bullet, as Markdown renders it: its first line, the indented or
    blank lines after it, and lazy continuation lines of its paragraph. It
    ends at a blank line followed by an unindented line, or at an unindented
    line that starts a new block (a heading, list item, quote, fence, rule
    or marker)."""
    lines = text.splitlines()
    kept = lines[:1]
    for line in lines[1:]:
        unindented = bool(line.strip()) and not line[0].isspace()
        if unindented and (not kept[-1].strip() or BLOCK_START.match(line)):
            break
        kept.append(line)
    return "\n".join(kept).strip()


def pending_items(section: ChangelogSection, config: dict[str, Any]) -> dict[str, PendingItem]:
    items: dict[str, PendingItem] = {}
    for impact, text in annotated_entries(section, config):
        if text.startswith("legacy:"):
            # The group's bytes are pinned by its digest in the configuration.
            key = label = body = "legacy:" + text.split(":")[1]
        else:
            label, body = entry_label(text), entry_extent(text)
            key = label_key(label)
        if key in items:
            fail(f"pending entry label '{label}' is not unique; each pending entry needs its own label")
        items[key] = PendingItem(key, label, impact, body)
    return items


def lenient_items(section: ChangelogSection) -> dict[str, PendingItem]:
    """The labelled items of a pending section that fails validation, read
    marker by marker, for assessing a typed repair against its broken base."""
    items: dict[str, PendingItem] = {}
    for marker in IMPACT_MARKER.finditer(section.body):
        if marker.group(2):
            key = "legacy:" + marker.group(2)
            items.setdefault(key, PendingItem(key, key, marker.group(1), key))
            continue
        text = section.body[marker.end() :].lstrip()
        match = ENTRY_LABEL.match(text)
        if match:
            label = " ".join(match.group(1).split())
            body = entry_extent(text)
            items.setdefault(label_key(label), PendingItem(label_key(label), label, marker.group(1), body))
    return items


def lenient_target(section: ChangelogSection, baseline: Baseline) -> str | None:
    impacts = [match.group(1) for match in IMPACT_MARKER.finditer(section.body)]
    if not impacts:
        return None
    return bump(baseline.version, max(impacts, key=lambda item: IMPACT_ORDER[item]))


def expected_pending(
    text: str,
    baseline: Baseline,
    config: dict[str, Any],
    *,
    strict: bool = True,
    archive: str | None = None,
) -> tuple[str, ChangelogSection | None, list[str]]:
    """The version `text` leads to, its pending section and the impacts.
    Without an `archive` a written pending section has no date. With one it
    has its date, which `validate_changelogs` checks, and only a section
    composed from fragments has none yet."""
    sections = changelog_sections(text)
    released = {section.version for section in sections}
    if archive is not None:
        released |= {section.version for section in changelog_sections(archive, name=ARCHIVE_PATH)}
        refuse_version_links(text)  # Here also for the entries of fragments.
    if baseline.version not in released:
        fail(f"CHANGELOG.md lacks published baseline {baseline.version}")
    pending = [
        section for section in sections if semver(section.version) > semver(baseline.version)
    ]
    if len(pending) > 1:
        fail("CHANGELOG.md has more than one section above the published baseline")
    if not pending:
        return baseline.version, None, []
    section = pending[0]
    if archive is None and section.date is not None:
        fail("pending version heading must be undated")
    impacts = section_markers(section, config)
    pending_items(section, config)
    highest = max(impacts, key=lambda item: IMPACT_ORDER[item], default="none")
    expected = bump(baseline.version, highest)
    if expected == baseline.version:
        fail("none-only work must not create a pending section")
    if strict and section.version != expected:
        fail(f"pending heading {section.version} disagrees with cumulative target {expected}")
    return expected, section, impacts


# Pending entries live in one fragment file per pull request (ADR-0082), so
# two pull requests that each add an entry never touch the same lines. A
# reviewed `assemble` writes them into CHANGELOG.md before publication.
FRAGMENT_DIR = "changelog.d"
FRAGMENT_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]*\.md")
# Git keeps no empty folder, so `codeflow init` holds this one with an empty file.
FRAGMENT_KEEP = f"{FRAGMENT_DIR}/.gitkeep"
CHANGE_KINDS = ["Added", "Changed", "Deprecated", "Removed", "Fixed", "Security"]
KIND_HEADING = re.compile(r"### (\S.*?)[ \t]*")
LEGACY_MARKER = re.compile(r"<!--\s*codeflow:release-impact\b[^>]*legacy-group=")


def is_fragment_path(path: str) -> bool:
    directory, _, name = path.partition("/")
    return directory == FRAGMENT_DIR and FRAGMENT_NAME.fullmatch(name) is not None


def read_fragments(source: str | Path, *, cwd: Path) -> list[tuple[str, str]]:
    """Every file under `changelog.d/` as (path, text), in byte order of the
    path. `source` is a commit or tree for committed readers, or a worktree
    path for `sync` and `assemble`. A path that is not a regular
    `changelog.d/<name>.md` file is refused by name; only `FRAGMENT_KEEP` is
    passed over, and only as a regular file with nothing in it."""
    found: list[tuple[str, bytes]] = []
    if isinstance(source, Path):
        directory = source / FRAGMENT_DIR
        # Read only the directory git would: on a case-insensitive file
        # system `changelog.D` also answers to `changelog.d`, and the git
        # reader would never see it.
        variants = [
            name for name in os.listdir(source) if name.casefold() == FRAGMENT_DIR and name != FRAGMENT_DIR
        ]
        if variants:
            fail(f"{variants[0]} must be named {FRAGMENT_DIR} exactly, as git reads it")
        if directory.is_symlink() or (directory.exists() and not directory.is_dir()):
            fail(f"{FRAGMENT_DIR} must be a directory of changelog fragments")
        if directory.is_dir():
            for path in sorted(directory.rglob("*")):
                relative = path.relative_to(source).as_posix()
                if path.is_dir() and not path.is_symlink():
                    continue
                if path.is_symlink() or not path.is_file():
                    fail(f"changelog fragment {relative} is not a regular file")
                found.append((relative, path.read_bytes()))
    else:
        # A path is read as exact bytes, never through the lossy `run`
        # (issue 79): each invalid byte keeps its own surrogate escape, so a
        # name that is not UTF-8 is refused by name below as misnamed.
        args = ["git", "ls-tree", "-r", "-z", "--full-tree", source, "--", FRAGMENT_DIR]
        result = subprocess.run(args, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if result.returncode != 0:
            detail = result.stderr.decode(errors="replace").strip() or "no output"
            fail(f"command failed ({' '.join(args)}): {detail}")
        for record in filter(None, result.stdout.split(b"\0")):
            meta, _, name = record.partition(b"\t")
            relative = os.fsdecode(name)
            mode = meta.split()[0].decode("ascii")
            if relative == FRAGMENT_DIR:
                fail(f"{FRAGMENT_DIR} must be a directory of changelog fragments")
            if mode not in {"100644", "100755"}:
                fail(f"changelog fragment {relative} is not a regular file")
            found.append((relative, file_at_ref(source, relative, cwd=cwd)))
    fragments = []
    for relative, data in sorted(found, key=lambda item: os.fsencode(item[0])):
        if relative == FRAGMENT_KEEP and not data:
            continue
        if not is_fragment_path(relative):
            fail(
                f"changelog fragment {relative} is misnamed; a fragment is "
                f"{FRAGMENT_DIR}/<name>.md, the name of letters, digits, '.', '_' and '-'"
            )
        try:
            fragments.append((relative, data.decode("utf-8")))
        except UnicodeDecodeError:
            fail(f"changelog fragment {relative} is not UTF-8 text")
    return fragments


@dataclass(frozen=True)
class FragmentEntry:
    path: str
    kind: str
    marker: str
    impact: str
    text: str
    label: str


def fragment_entries(path: str, text: str) -> list[FragmentEntry]:
    """The entries of one fragment, in file order, or a refusal naming it.
    A fragment holds only kind headings, each at most once, and under each
    one or more labelled entries, each directly after its impact marker."""

    def refuse(why: str) -> NoReturn:
        fail(f"changelog fragment {path} {why}")

    if LEGACY_MARKER.search(text) or LEGACY_END in text:
        refuse("carries a legacy-group marker; only the bounded bootstrap group carries one")
    blocks: list[tuple[str, list[str]]] = []
    for line in text.split("\n"):
        if line.startswith("#"):
            heading = KIND_HEADING.fullmatch(line)
            if not line.startswith("### ") or heading is None:
                refuse(
                    f"has the heading '{line[:60]}'; a fragment holds only the kind headings "
                    + ", ".join(f"### {kind}" for kind in CHANGE_KINDS)
                )
            kind = heading.group(1)
            if kind not in CHANGE_KINDS:
                refuse(f"has the unknown kind '### {kind}'; use one of {', '.join(CHANGE_KINDS)}")
            if any(seen == kind for seen, _ in blocks):
                refuse(f"repeats '### {kind}'; give each kind one heading")
            blocks.append((kind, []))
        elif blocks:
            blocks[-1][1].append(line)
        elif line.strip():
            refuse("has text before its first kind heading; every entry sits under a heading")
    if not blocks:
        refuse("holds no entry; a fragment holds at least one labelled entry under a kind heading")
    entries: list[FragmentEntry] = []
    for kind, lines in blocks:
        body = "\n".join(lines)
        markers = list(IMPACT_MARKER.finditer(body))
        if not markers:
            refuse(f"has '### {kind}' with no entry and impact marker under it")
        if body[: markers[0].start()].strip():
            refuse(f"has text under '### {kind}' outside an entry; each entry follows its impact marker")
        if len(markers) != len(re.findall(r"(?m)^- \S", body)):
            refuse("needs one adjacent impact marker per entry")
        for index, marker in enumerate(markers):
            end = markers[index + 1].start() if index + 1 < len(markers) else len(body)
            entry = body[marker.end() : end].strip()
            if not entry.startswith("- "):
                refuse("has an impact marker that is not directly followed by its entry")
            try:
                label = entry_label(entry)
            except ReleaseError as error:
                refuse(str(error))
            entries.append(FragmentEntry(path, kind, marker.group(0), marker.group(1), entry, label))
    return entries


def compose_fragments(fragments: list[tuple[str, str]]) -> tuple[str, list[str]]:
    """The pending section's body composed from `fragments`: the kinds in
    their fixed order, empty kinds left out, and under each the breaking
    entries first, by a `major` impact or a label that starts with
    `Breaking:`, then the others, both by fragment name and then in file
    order. Returns the body and the impacts."""
    entries = [entry for path, text in fragments for entry in fragment_entries(path, text)]
    seen: dict[str, FragmentEntry] = {}
    for entry in entries:
        other = seen.setdefault(label_key(entry.label), entry)
        if other is not entry:
            fail(
                f"pending entry label '{entry.label}' is not unique: {other.path} and {entry.path} "
                "both carry it; each pending entry needs its own label"
            )
    # The sort is stable, so the order stays the same otherwise.
    entries.sort(key=lambda entry: entry.impact != "major" and not label_key(entry.label).startswith("breaking:"))
    blocks = []
    for kind in CHANGE_KINDS:
        items = [f"{entry.marker}\n{entry.text}" for entry in entries if entry.kind == kind]
        if items:
            blocks.append(f"### {kind}\n\n" + "\n\n".join(items))
    impacts = [entry.impact for kind in CHANGE_KINDS for entry in entries if entry.kind == kind]
    return "\n\n".join(blocks), impacts


def holds_entries(section: ChangelogSection, fragments: list[tuple[str, str]]) -> bool:
    """Whether `section` holds every entry of `fragments` under the same kind
    heading, with the same impact marker and the same bytes."""
    _, *parts = re.split(r"(?m)^### (\S.*?)[ \t]*$", section.body)
    kinds = {kind: f"\n\n{text.strip()}\n\n" for kind, text in zip(parts[::2], parts[1::2], strict=True)}
    return all(
        f"\n\n{entry.marker}\n{entry.text}\n\n" in kinds.get(entry.kind, "")
        for path, text in fragments
        for entry in fragment_entries(path, text)
    )


@dataclass(frozen=True)
class VersionHead:
    """What `assemble` writes around the entries of a new version."""

    date: str
    summary: str
    repository: str


@dataclass(frozen=True)
class Pending:
    """What `pending_text` reads: CHANGELOG.md as every check reads it, with
    the fragments composed into its pending section, and the parts."""

    text: str
    section: str | None
    version: str | None
    impacts: list[str]
    fragments: dict[str, list[str]]


def pending_text(
    source: str | Path,
    baseline: str,
    *,
    cwd: Path,
    lenient: bool = False,
    assembling: bool = False,
    archived: bool = False,
    head: VersionHead | None = None,
    fragments: list[tuple[str, str]] | None = None,
) -> Pending:
    """The one reader of pending entries (ADR-0082). `source` is a commit or
    tree, or a worktree path for `sync` and `assemble`. Without fragments it
    returns CHANGELOG.md unchanged. With them it composes the pending section
    under the baseline bumped once by the highest impact and inserts it
    where `assemble` writes it, above the newest published section. `head`,
    which `assemble` gives, adds the date, the summary and the link. It also
    gives the `fragments` it has read, so they are not read a second time.

    A tree holds pending entries in one carrier. Fragments beside a written
    pending section are refused, except while `assembling`, where the
    section must equal the composed one or, once the changelog is `archived`,
    hold every fragment's entries unchanged. `lenient` reads a broken tree as
    far as it can, for judging a typed repair or a warning."""
    if isinstance(source, Path):
        written = read_source(source / "CHANGELOG.md")
    else:
        written = file_at_ref(source, "CHANGELOG.md", cwd=cwd).decode()
    try:
        if fragments is None:
            fragments = read_fragments(source, cwd=cwd)
    except ReleaseError:
        if not lenient:
            raise
        return Pending(written, None, None, [], {})
    if not fragments:
        return Pending(written, None, None, [], {})
    names = ", ".join(path for path, _ in fragments)
    try:
        body, impacts = compose_fragments(fragments)
        labels = {
            path: [entry.label for entry in fragment_entries(path, text)] for path, text in fragments
        }
        sections = changelog_sections(written)
        current = next(
            (item for item in sections if semver(item.version) > semver(baseline)), None
        )
        differs = "" if current is None else (
            f"CHANGELOG.md holds the pending section {current.version}, which differs from "
            f"the section the fragments compose ({names}); finish `release.py assemble`, "
            f"or move the section's entries into fragments, before `sync`"
        )
        if assembling and archived and current is not None:
            # A stopped `assemble` left the written section and some of its
            # fragments. The section is the truth when it holds each of them
            # unchanged, so the next run only has to remove them. This comes
            # before the rules for a new section: what is left may be only
            # `none` entries, which could not make one.
            if not holds_entries(current, fragments):
                fail(differs)
            if head is not None and (head.date, head.summary) != (
                current.date, section_summary(current.body)
            ):
                fail(
                    f"CHANGELOG.md already holds {current.version} from a stopped `assemble` with "
                    "another date or summary; finish with the same --date and --summary-file, "
                    "then edit the section in its reviewed pull request"
                )
            return Pending(written, None, current.version, impacts, labels)
        highest = max(impacts, key=lambda item: IMPACT_ORDER[item])
        if highest == "none":
            fail(
                f"changelog fragments ({names}) carry only `none` entries; none-only work "
                "must not create a pending section"
            )
        version = bump(baseline, highest)
        section = f"## [{version}]\n\n{body}"
        if head is not None:
            section = (
                f"## [{version}] - {head.date}\n\n{head.summary}\n\n{body}\n\n"
                f"[{version}]: {comparison_link(head.repository, version, baseline)}"
            )
        if current is not None:
            if not assembling:
                fail(
                    f"CHANGELOG.md holds the pending section {current.version} and {FRAGMENT_DIR} "
                    f"holds fragments ({names}); a tree holds pending entries in one carrier: "
                    f"run `release.py assemble` to write the fragments into the section, or move "
                    f"the section's entries into fragments"
                )
            if current.body != body:
                fail(differs)
            return Pending(written, section, version, impacts, labels)
        first = re.search(r"(?m)^## \[", written)
        at = first.start() if first else len(written)
        return Pending(written[:at] + section + "\n\n" + written[at:], section, version, impacts, labels)
    except ReleaseError:
        if not lenient:
            raise
    # A broken tree, read as far as it goes: the raw fragments in the pending
    # section, so their labels and markers can still be compared.
    raw = "\n\n".join(text.strip() for _, text in fragments)
    impacts = [match.group(1) for match in IMPACT_MARKER.finditer(raw)]
    try:
        sections = changelog_sections(written)
    except ReleaseError:
        return Pending(written + "\n\n" + raw + "\n", None, None, impacts, {})
    current = next((item for item in sections if semver(item.version) > semver(baseline)), None)
    if current is not None:
        at = current.end
        text = written[:at].rstrip() + "\n\n" + raw + "\n\n" + written[at:]
        return Pending(text, None, None, impacts, {})
    highest = max(impacts, key=lambda item: IMPACT_ORDER[item], default="patch")
    version = bump(baseline, "patch" if highest == "none" else highest)
    first = re.search(r"(?m)^## \[", written)
    at = first.start() if first else len(written)
    text = written[:at] + f"## [{version}]\n\n{raw}\n\n" + written[at:]
    return Pending(text, None, None, impacts, {})


VERSION_STAMP_PATHS = [
    "Cargo.toml",
    "Cargo.lock",
    ".codeflow/project.toml",
    ".codeflow/manifest.json",
    "AGENTS.md",
    "CLAUDE.md",
]


def version_stamp_values(files: dict[str, bytes]) -> dict[str, str]:
    try:
        cargo = tomllib.loads(files["Cargo.toml"].decode())["workspace"]["package"]["version"]
        lock = tomllib.loads(files["Cargo.lock"].decode())
        project = tomllib.loads(files[".codeflow/project.toml"].decode())
        manifest = json.loads(files[".codeflow/manifest.json"])
    except (KeyError, UnicodeDecodeError, json.JSONDecodeError, tomllib.TOMLDecodeError) as error:
        fail(f"cannot parse coupled stamps: {error}")
    if not isinstance(cargo, str):
        fail("workspace package version is not a string")
    own = {
        package["name"]: package["version"]
        for package in lock.get("package", [])
        if package.get("name") in {"codeflow-cli", "codeflow-core", "codeflow-present"}
    }
    if len(own) != 3:
        fail(f"workspace lock is missing package stamps: {own}")
    values = {"Cargo.toml": cargo, **{f"Cargo.lock:{name}": value for name, value in own.items()}}
    for name, value in [
        (".codeflow/project.toml", project.get("scaffold_version")),
        (".codeflow/manifest.json", manifest.get("scaffold_version")),
    ]:
        if not isinstance(value, str):
            fail(f"{name} scaffold stamp is not a string")
        values[name] = value
    for name in ["AGENTS.md", "CLAUDE.md"]:
        markers = re.findall(rb"<!-- codeflow:managed:begin scaffold=(\d+\.\d+\.\d+) -->", files[name])
        if len(markers) != 1:
            fail(f"{name} must contain exactly one managed scaffold stamp")
        values[name] = markers[0].decode()
    for value in values.values():
        semver(value)
    return values


def validate_version_stamps(files: dict[str, bytes]) -> str:
    values = version_stamp_values(files)
    versions = set(values.values())
    if len(versions) != 1:
        fail(f"coupled version stamps disagree: {values}")
    cargo = values["Cargo.toml"]
    return cargo


def validate_release_tree(
    ref: str,
    config: dict[str, Any],
    state: dict[str, Any],
    *,
    cwd: Path,
    allow_attempt: tuple[str, str] | None = None,
) -> dict[str, Any]:
    baseline = resolve_baseline(config, state, cwd=cwd, allow_attempt=allow_attempt)
    # Published sections and errata are read from the file; the pending
    # target from the one reader of pending entries (ADR-0082).
    logs = read_changelogs(ref, cwd=cwd)
    validate_changelogs(logs, baseline, config, cwd=cwd)
    if logs.archive is not None:
        validate_archive_links(ref, logs.archive, cwd=cwd)
    composed = pending_text(ref, baseline.version, cwd=cwd)
    version, pending, impacts = expected_pending(
        composed.text, baseline, config, archive=logs.archive
    )
    stamped = validate_version_stamps(
        {path: file_at_ref(ref, path, cwd=cwd) for path in VERSION_STAMP_PATHS}
    )
    if stamped != version:
        fail(f"coupled stamps {stamped} disagree with pending target {version}")
    return {
        "baseline": baseline.version,
        "version": version,
        "tag": f"v{version}",
        "pending": pending is not None,
        "impacts": impacts,
        "fragments": composed.fragments,
    }


def merge_tree(base: str, head: str, *, cwd: Path) -> str:
    result = run(["git", "merge-tree", "--write-tree", base, head], cwd=cwd, check=False)
    if result.returncode != 0:
        fail(f"proposed merge is not clean: {result.stderr.strip() or result.stdout.strip()}")
    tree = result.stdout.splitlines()[0] if result.stdout else ""
    if not re.fullmatch(r"[0-9a-f]{40}", tree):
        fail("git did not produce a proposed merge tree")
    return tree


def section_bytes(text: str, version: str) -> str:
    section = next(
        (item for item in changelog_sections(text) if item.version == version), None
    )
    if section is None:
        fail(f"CHANGELOG.md lacks section {version}")
    return text[section.start : section.end].rstrip()


def published_texts(
    text: str,
    through: str,
    *,
    allow_legacy_unreleased: bool = False,
    name: str = CHANGELOG_PATH,
    own_links: bool = False,
) -> dict[str, str]:
    """The text of each version up to `through`, without the comparison links
    at its end. The old changelog keeps those of every version together, under
    the oldest one. With `own_links`, as the standard has it, only the link of
    the version itself is left out."""
    texts = {}
    for section in changelog_sections(
        text, allow_legacy_unreleased=allow_legacy_unreleased, name=name
    ):
        if semver(section.version) <= semver(through):
            names = re.escape(section.version) if own_links else ANY_VERSION
            texts[section.version] = without_links(text[section.start : section.end], names)
    return texts


ANY_VERSION = r"\d+\.\d+\.\d+|Unreleased"
LABEL = r"\[((?:\\.|[^\[\]\\])+)\]"
# A definition may stand in a quote or a list, and its target on the next line.
DEFINITION = re.compile(rf"(?m)^(?:[ \t>]|[-+*][ \t]|\d+[.)][ \t])*{LABEL}:[\s>]*(<(?:\\.|[^>\n\\])*>|\S+)")


def link_key(label: str) -> str:
    """How Markdown compares the names of links: without case and line form."""
    return " ".join(re.split(r"[\s>]+", label.strip())).casefold()


def redirected(before: str, after: str, frozen: set[str]) -> str | None:
    """Why a reference in a `frozen` version of the changelog `after` leads
    elsewhere than in `before`, or None. The definition may stand anywhere in
    the file. The comparison links are left out: the standard fixes them."""
    targets: list[dict[str, set[str]]] = [{}, {}]
    for text, found in zip([before, after], targets, strict=True):
        for label, target in DEFINITION.findall(text):
            found.setdefault(link_key(label), set()).add(target)
    old, new = targets
    sections = changelog_sections(after)
    changed = {key for key in old.keys() | new.keys() if old.get(key) != new.get(key)}
    changed -= {section.version for section in sections}
    for section in sections:
        used = {link_key(label) for label in re.findall(LABEL, after[section.start : section.end])}
        if section.version in frozen and used & changed:
            return (
                f"{section.version} in {CHANGELOG_PATH} is frozen and uses the link [{min(used & changed)}], "
                "which would lead elsewhere; keep its definition, and give a new link another name"
            )
    return None


def without_links(section: str, names: str) -> str:
    """`section` without the link lines at its end whose name matches `names`.
    Every other link line belongs to the text: it says where a link leads."""
    lines = section.rstrip().split("\n")
    end = len(lines)
    while end > 1 and re.match(r"\[[^\]]+\]: .", lines[end - 1]):
        end -= 1
    kept = [line for line in lines[end:] if not re.match(rf"\[(?:{names})\]: ", line)]
    return "\n".join(lines[:end] + kept).rstrip()


# The name of a version, as Markdown compares names, with a colon behind it. What
# stands before it does not matter: quotes, lists, footnotes and line endings
# give a definition more places than a list of them would name.
VERSION_DEFINED = re.compile(r"\[[\s>]*(\d+\.\d+\.\d+)[\s>]*\]:")


def refuse_version_links(text: str) -> None:
    """The heading of a version is a link by its name, and a reader follows the
    first definition of it. So in a changelog with an archive the comparison
    line at the end of the version's own section is the only one, for every
    version: a name no section has yet could be the next release."""
    sections = changelog_sections(text)
    parts = [text[: sections[0].start] if sections else text]
    parts += [without_links(text[item.start : item.end], re.escape(item.version)) for item in sections]
    for part in parts:
        if match := VERSION_DEFINED.search(part):
            start = part.rfind("\n", 0, match.start()) + 1
            start = start if match.start() - start <= 60 else match.start()  # Show the name in a long line too.
            line = part[start : match.end()] + part[match.end() :].partition("\n")[0]
            fail(
                f"the changelog defines the link [{match[1]}] in the line '{' '.join(line.split())[:120]}'; only "
                "the comparison line at the end of its own section may do that, because the heading of the version "
                f"follows it. Remove the line or give its link another name, such as [version {match[1]}]; "
                "in a sentence, leave out the colon after the bracket"
            )


def published_snapshot(
    text: str, through: str, *, allow_legacy_unreleased: bool = False, name: str = CHANGELOG_PATH
) -> str:
    return "\n\n".join(
        published_texts(text, through, allow_legacy_unreleased=allow_legacy_unreleased, name=name).values()
    )


# A link line at the end of a section, as releases before 4.3.0 read it.
LEGACY_END_LINKS = re.compile(r"\n(?:\[[^\]]+\]: [^\n]+\n?)+\Z")


def legacy_texts(
    text: str, through: str, *, allow_legacy_unreleased: bool = False, name: str = CHANGELOG_PATH
) -> dict[str, str]:
    """The text of each version up to `through` without every link line at its
    end. Releases before 4.3.0 recorded the digest of the bootstrap from this
    text, so it is read the same way here."""
    texts = {}
    for section in changelog_sections(text, allow_legacy_unreleased=allow_legacy_unreleased, name=name):
        if semver(section.version) <= semver(through):
            raw = text[section.start : section.end].rstrip()
            texts[section.version] = LEGACY_END_LINKS.sub("", raw).rstrip()
    return texts


def end_links(
    text: str, through: str, *, allow_legacy_unreleased: bool = False, name: str = CHANGELOG_PATH
) -> dict[str, str]:
    """The link lines at the end of each version up to `through` that name no
    version: the text that `published_texts` holds and `legacy_texts` leaves
    out."""
    present = published_texts(text, through, allow_legacy_unreleased=allow_legacy_unreleased, name=name)
    legacy = legacy_texts(text, through, allow_legacy_unreleased=allow_legacy_unreleased, name=name)
    return {version: body[len(legacy[version]) :] for version, body in present.items()}


ERRATA_HEADING = re.compile(r"(?m)^## Errata[ \t\r]*$")  # `\r` in a checkout with CRLF.
ERRATUM = re.compile(r"- (\d{4}-\d{2}-\d{2}), (\d+\.\d+\.\d+): \S")


def validate_errata(text: str, published: set[str]) -> None:
    """R-96: an erratum is a dated note in the `## Errata` block before the
    first version section, outside every frozen byte. It names the version it
    corrects, one of `published`."""
    headings = list(ERRATA_HEADING.finditer(text))
    if not headings:
        return
    first = re.search(r"(?m)^## \[", text)
    if len(headings) > 1 or first is None or headings[0].start() > first.start():
        fail("CHANGELOG.md errata live in one `## Errata` block before the first version section")
    block = text[headings[0].end() : first.start()]
    for line in block.splitlines():
        if not line.startswith("- "):
            continue
        match = ERRATUM.match(line)
        if not match:
            fail(f"an erratum reads `- YYYY-MM-DD, X.Y.Z: note`: {line[:72]}")
        if match.group(2) not in published:
            fail(f"erratum names {match.group(2)}, which is not a published section")


def validate_published_sections(
    text: str, baseline: Baseline, config: dict[str, Any], *, cwd: Path, name: str = CHANGELOG_PATH
) -> None:
    bootstrap_version = str(config["bootstrap"]["published"].get("version", ""))
    current = published_snapshot(text, baseline.version, name=name)
    if baseline.version == bootstrap_version:
        # The recorded digest leaves out every link line at the end of a
        # section. The lines that name no version are text, and are compared
        # with the recorded source commit.
        expected = config["bootstrap"]["published"].get("changelog_sha256")
        recorded = "\n\n".join(legacy_texts(text, baseline.version, name=name).values())
        if not isinstance(expected, str) or hashlib.sha256(recorded.encode()).hexdigest() != expected:
            fail(f"published changelog sections differ from the bounded historical bootstrap ({name})")
        links = end_links(text, baseline.version, name=name)
        if not any(links.values()):
            return
        source_text = file_at_ref(baseline.source, CHANGELOG_PATH, cwd=cwd).decode()
        source_links = end_links(source_text, baseline.version, allow_legacy_unreleased=True)
        for version, own in links.items():
            if source_links.get(version, "") != own:
                fail(
                    f"the link lines at the end of {version} in {name} differ from the recorded "
                    f"source commit {baseline.source} of the bootstrap"
                )
        return
    source_text = file_at_ref(baseline.source, "CHANGELOG.md", cwd=cwd).decode()
    source = published_snapshot(
        source_text, baseline.version, allow_legacy_unreleased=True
    )
    if not source or current != source:
        fail(f"published changelog sections differ from their exact public source ({name})")


@dataclass(frozen=True)
class Changelogs:
    """The changelog of one tree. Before the move to an archive there is one
    file, and the other fields are None. `archive_sha256` is the digest the
    configuration names, which the file must have."""

    text: str
    archive: str | None = None
    repository: str | None = None
    archive_sha256: str | None = None


PLAIN = "a plain file"
GIT_KINDS = {
    "100644": PLAIN,
    "100755": "an executable file",
    "120000": "a link",
    "160000": "a submodule",
    "040000": "a folder",
}


def top_level(source: str | Path, *, cwd: Path) -> dict[str, str]:
    """What each name in the top folder is. `source` is a commit or tree, or
    a worktree path, where a file is what git would commit it as."""
    if isinstance(source, Path):
        # Without `core.fileMode`, as on Windows, git ignores the executable
        # bit in the folder and keeps the one in its index.
        setting = run(["git", "config", "--type=bool", "core.fileMode"], cwd=source, check=False).stdout.strip()
        indexed = set()
        if setting == "false":
            listed = git("ls-files", "-s", "--", CHANGELOG_PATH, ARCHIVE_PATH, cwd=source).splitlines()
            indexed = {line.partition("\t")[2] for line in listed if line.startswith("100755 ")}
        kinds = {}
        for name in os.listdir(source):
            mode = (source / name).lstat().st_mode
            if stat.S_ISREG(mode):
                executable = name in indexed if setting == "false" else mode & stat.S_IXUSR
                kinds[name] = GIT_KINDS["100755"] if executable else PLAIN
            elif stat.S_ISLNK(mode):
                kinds[name] = "a link"
            else:
                kinds[name] = "a folder" if stat.S_ISDIR(mode) else "a special file"
        return kinds
    return tree_kinds(source, cwd=cwd)


def tree_kinds(source: str, *options: str, cwd: Path) -> dict[str, str]:
    """What git holds under each path of a commit or tree: of its top folder,
    or with `-r` of every folder."""
    result = subprocess.run(
        ["git", "ls-tree", *options, "-z", "--full-tree", source],
        cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    if result.returncode != 0:
        fail(f"cannot list {source}: {result.stderr.decode(errors='replace').strip() or 'no output'}")
    kinds = {}
    for record in filter(None, result.stdout.split(b"\0")):
        meta, _, name = record.partition(b"\t")
        kinds[os.fsdecode(name)] = GIT_KINDS.get(meta.split()[0].decode("ascii"), "an unknown entry")
    return kinds


def plain_text(source: str | Path, name: str, kinds: dict[str, str], *, cwd: Path) -> str:
    """The text of the ordinary file `name` in the top folder, or a refusal."""
    for other in kinds:
        if other != name and other.casefold() == name.casefold():
            fail(f"{other} must be named {name} exactly, as git reads it")
    if name not in kinds:
        fail(
            f"{name} is missing; {CONFIG_PATH} names an archive, so a tree holds both "
            f"{CHANGELOG_PATH} and {ARCHIVE_PATH}"
        )
    if kinds[name] != PLAIN:
        fail(f"{name} must be a plain file; it is {kinds[name]}")
    data = (source / name).read_bytes() if isinstance(source, Path) else file_at_ref(source, name, cwd=cwd)
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        fail(f"{name} is not UTF-8 text")
    if "\0" in text:
        fail(f"{name} is not a text file: it holds a NUL byte")
    if not text.strip():
        fail(f"{name} is empty")
    return text


def read_changelogs(
    source: str | Path, *, cwd: Path, config: dict[str, Any] | None = None
) -> Changelogs:
    """Both changelog files of a commit or tree, whose own configuration says
    whether it has an archive, or of a worktree path with its `config`."""
    if isinstance(source, Path):
        setting = archive_setting(config or {})
    else:
        setting = archive_setting_at(source, cwd=cwd)
    kinds = top_level(source, cwd=cwd)
    if setting is None:
        stray = next((name for name in kinds if name.casefold() == ARCHIVE_PATH.casefold()), None)
        if stray is not None:
            fail(f"{stray} exists, but {CONFIG_PATH} names no archive under `changelog`")
        if isinstance(source, Path):
            return Changelogs(read_source(source / CHANGELOG_PATH))
        return Changelogs(file_at_ref(source, CHANGELOG_PATH, cwd=cwd).decode())
    return Changelogs(
        plain_text(source, CHANGELOG_PATH, kinds, cwd=cwd),
        plain_text(source, ARCHIVE_PATH, kinds, cwd=cwd),
        setting["repository"],
        setting["archive_sha256"],
    )


def released_archive(baseline: Baseline, config: dict[str, Any], *, cwd: Path) -> bytes | None:
    """The archive the last release holds; None when the release is older."""
    if baseline.version == str(config["bootstrap"]["published"].get("version", "")):
        return None
    if archive_setting_at(baseline.source, cwd=cwd) is None:
        return None
    return file_at_ref(baseline.source, ARCHIVE_PATH, cwd=cwd)


def without_release(versions: set[str], baseline: Baseline, config: dict[str, Any]) -> set[str]:
    """The `versions` without a verified public release: the pending one, and
    each withdrawn one, also when its tag is still there. The versions up to
    the bootstrap are all public."""
    first = semver(str(config["bootstrap"]["published"]["version"]))
    return {
        version for version in versions
        if semver(version) > first and version != baseline.version and version not in baseline.public
    }


def validate_changelogs(
    logs: Changelogs, baseline: Baseline, config: dict[str, Any], *, cwd: Path
) -> None:
    """Released text is what the last release published.

    Before the archive, that is the text of CHANGELOG.md. A release older than
    the archive has its text in the archive. A release that has an archive
    fixes both files: the archive byte for byte, and each released version
    CHANGELOG.md held. A released version CHANGELOG.md holds besides those is
    a rewrite, and needs its original in the archive. The digest in the
    configuration shows a change of the archive alone, also in what no release
    holds yet. When both are changed together there, only `check-pr` sees it,
    in `archive_change`."""
    released = released_archive(baseline, config, cwd=cwd)
    if logs.archive is None:
        if released is not None:
            fail(f"release {baseline.version} has {ARCHIVE_PATH}, and this tree has none")
        validate_published_sections(logs.text, baseline, config, cwd=cwd)
        versions = {section.version for section in changelog_sections(logs.text)}
        validate_errata(logs.text, versions - without_release(versions, baseline, config))
        return
    written = {section.version for section in changelog_sections(logs.text)}
    originals = {section.version for section in changelog_sections(logs.archive, name=ARCHIVE_PATH)}
    kept: set[str] = set()
    if released is None:
        if baseline.version not in originals:
            fail(f"{ARCHIVE_PATH} lacks {baseline.version}, the last release before the archive")
        validate_published_sections(logs.archive, baseline, config, cwd=cwd, name=ARCHIVE_PATH)
    else:
        if logs.archive.encode("utf-8") != released:
            fail(f"{ARCHIVE_PATH} differs from the archive of release {baseline.version}")
        source = file_at_ref(baseline.source, CHANGELOG_PATH, cwd=cwd).decode()
        published = published_texts(source, baseline.version, own_links=True)
        present = published_texts(logs.text, baseline.version, own_links=True)
        for version, text in published.items():
            if present.get(version) != text:
                fail(
                    f"{version} in {CHANGELOG_PATH} differs from its exact public source, "
                    f"release {baseline.version}, or is missing"
                )
        kept = set(published)
        if why := redirected(source, logs.text, kept):
            fail(why)
    if hashlib.sha256(logs.archive.encode("utf-8")).hexdigest() != logs.archive_sha256:
        fail(f"{ARCHIVE_PATH} does not have the `archive_sha256` {CONFIG_PATH} names; the archive never changes")
    released_versions = {
        version for version in written | originals if semver(version) <= semver(baseline.version)
    }
    for version in sorted((written & released_versions) - kept - originals, key=semver, reverse=True):
        fail(f"{CHANGELOG_PATH} rewrites {version}, but {ARCHIVE_PATH} does not hold its original")
    # No erratum names a withdrawn version, and no link compares with it.
    unpublished = without_release(written | originals, baseline, config)
    validate_errata(logs.text, released_versions - unpublished)
    validate_standard(logs, originals, unpublished)


VERSION_LINE = re.compile(r"## \[\d+\.\d+\.\d+\] - \d{4}-\d{2}-\d{2}\s*")
LINK_LINE = re.compile(r"(?m)^ {0,3}\[(\d+\.\d+\.\d+)\]:[ \t]*(.*?)\s*$")


def comparison_link(repository: str, version: str, previous: str | None) -> str:
    """Where a reader sees all changes of `version`: the comparison with the
    published version before it, or the tag of the first version. For the
    pending version that is the published baseline, which `assemble` and
    `sync` write; `validate_standard` finds it for every version."""
    if previous is None:
        return f"{repository}/releases/tag/v{version}"
    return f"{repository}/compare/v{previous}...v{version}"


def section_summary(body: str) -> str:
    """The text between a version heading and its first group."""
    head = re.split(r"(?m)^###", body, maxsplit=1)[0]
    return LINK_LINE.sub("", re.sub(r"(?s)<!--.*?-->", "", head)).strip()


def is_summary(text: str) -> bool:
    return bool(text) and BLOCK_START.match(text) is None


def real_date(value: str) -> bool:
    try:
        return datetime.date.fromisoformat(value).isoformat() == value
    except ValueError:
        return False


def heading_anchors(text: str) -> set[str]:
    """The anchors GitHub gives the headings of `text`: lower case, without
    punctuation, spaces as hyphens, and a number after a repeated one."""
    anchors: set[str] = set()
    for title in re.findall(r"(?m)^#{1,6}[ \t]+(.*?)[ \t]*$", text):
        anchor = re.sub(r"[^\w\- ]", "", title.lower()).replace(" ", "-")
        name, count = anchor, 0
        while name in anchors:
            count += 1
            name = f"{anchor}-{count}"
        anchors.add(name)
    return anchors


def validate_standard(
    logs: Changelogs, originals: set[str], unpublished: set[str] | frozenset[str] = frozenset()
) -> None:
    """What docs/changelog-standard.md asks of CHANGELOG.md and the files
    themselves can show: the link to the archive, and for each version its
    date, its summary and its one comparison link, never with a version that
    is `unpublished`."""
    assert logs.repository is not None and logs.archive is not None
    text = logs.text
    anchors = heading_anchors(logs.archive)
    for anchor in re.findall(rf"\]\({re.escape(ARCHIVE_PATH)}#([^)\s]*)\)", text):
        if anchor not in anchors:
            fail(f"{CHANGELOG_PATH} links to {ARCHIVE_PATH}#{anchor}, and no heading there has that anchor")
    for line in text.split("\n"):
        if re.match(r"##(?!#)", line) and not VERSION_LINE.fullmatch(line) and not ERRATA_HEADING.fullmatch(line):
            fail(f"{CHANGELOG_PATH} has the heading '{line[:60].strip()}'; a version reads `## [X.Y.Z] - YYYY-MM-DD`")
    sections = changelog_sections(text)
    if f"]({ARCHIVE_PATH})" not in text[: sections[0].start]:
        fail(f"{CHANGELOG_PATH} must link to {ARCHIVE_PATH} before its first version")
    refuse_version_links(text)
    published = sorted(({section.version for section in sections} | originals) - unpublished, key=semver)
    links: dict[str, list[str]] = {}
    for version, target in LINK_LINE.findall(text):
        links.setdefault(version, []).append(target)
    for section in sections:
        if section.date is None or not real_date(section.date):
            fail(f"{section.version} in {CHANGELOG_PATH} has no real date: {section.date}")
        if not is_summary(section_summary(section.body)):
            fail(f"{section.version} in {CHANGELOG_PATH} needs a summary before its first group")
        before = [version for version in published if semver(version) < semver(section.version)]
        link = comparison_link(logs.repository, section.version, before[-1] if before else None)
        if links.get(section.version) != [link]:
            fail(f"{section.version} in {CHANGELOG_PATH} needs exactly one link line: [{section.version}]: {link}")
    # Markdown follows the first definition of a name and ignores its case, so
    # a second one could redirect a link in released text.
    names = Counter(" ".join(name.split()).casefold() for name in LINK_NAME.findall(text))
    for name, count in names.items():
        if count > 1:
            fail(f"{CHANGELOG_PATH} defines the link [{name}] more than once; a reader follows only the first")


LINK_NAME = re.compile(r"(?m)^ {0,3}\[([^\]\n]+)\]:")
ARCHIVE_LINK = re.compile(r"\]\(<?([^)>\s]+)|(?m:^ {0,3}\[[^\]]+\]:[ \t]*<?([^>\s]+))")


def validate_archive_links(source: str | Path, archive: str, *, cwd: Path) -> None:
    """Every relative link in the archive leads to a file, since the archive
    itself can no longer be corrected. A symbolic link is no file here, nor is
    a page behind one, because it can lead to nothing."""
    committed = {} if isinstance(source, Path) else tree_kinds(source, "-r", cwd=cwd)
    for inline, defined in ARCHIVE_LINK.findall(archive):
        target = inline or defined
        # The query and the fragment are no part of the file's name.
        path = unquote(re.split(r"[?#]", target, maxsplit=1)[0])
        if not path or re.match(r"[A-Za-z][A-Za-z0-9+.-]*:|//", target):
            continue
        path = posixpath.normpath(path)
        if path.startswith(("/", "../")) or path == "..":
            found = False
        elif isinstance(source, Path):
            parts = path.split("/")
            steps = [source.joinpath(*parts[:count]) for count in range(1, len(parts) + 1)]
            found = steps[-1].is_file() and not any(step.is_symlink() for step in steps)
        else:
            found = committed.get(path) in {GIT_KINDS["100644"], GIT_KINDS["100755"]}
        if not found:
            fail(
                f"{ARCHIVE_PATH} links to {target}, which leads to no file or to a symbolic link; the "
                "archive stays as it is, so keep that file or leave a page there that says where it went"
            )


def archive_change(base: str, proposed: str, *, cwd: Path) -> str | None:
    """Why the archive in `proposed` is not the one `base` leads to, or None.
    A new archive is the base's CHANGELOG.md byte for byte. An existing one
    never changes, and neither does any part of its setting."""
    after = file_at_optional(proposed, ARCHIVE_PATH, cwd=cwd)
    kept, setting = archive_setting_at(base, cwd=cwd), archive_setting_at(proposed, cwd=cwd)
    if kept is None:
        if setting is None or after is None:
            return None  # No archive, or a missing file the tree check names.
        if after == file_at_optional(base, CHANGELOG_PATH, cwd=cwd):
            return None
        return f"a new {ARCHIVE_PATH} must equal the target's {CHANGELOG_PATH} byte for byte"
    if setting is None:
        return f"{CONFIG_PATH} must keep naming the archive under `changelog`"
    if after is None:
        return f"{ARCHIVE_PATH} cannot be removed"
    if after != file_at_optional(base, ARCHIVE_PATH, cwd=cwd):
        return f"{ARCHIVE_PATH} stays byte for byte as it is on the target; it is never replaced"
    if setting != kept:
        return f"`changelog` in {CONFIG_PATH} stays as it is on the target, with its digest and its address"
    return None


STALE = "PR base is stale relative to current target; refresh and recompute"


def current_base(event_base: str, target: str, head: str, *, cwd: Path) -> str:
    """The base a pull request is judged against: always the current target.

    A head that does not contain the target tip is judged against that tip
    and the exact merge it would produce, so pull requests landed together on
    a line need no refresh after each other's landing. `commit_impact` and
    `changed_paths` read only the head's own commits and paths against it.
    It refuses, as stale, a base the target no longer contains (rewritten
    history or a retarget) and a target whose release record moved since the
    head's fork point: a changelog file or the release configuration.
    An unclean merge is refused where the merge tree is built."""
    contained = run(["git", "merge-base", "--is-ancestor", event_base, target], cwd=cwd, check=False)
    if contained.returncode != 0:
        fail(f"{STALE}: the target no longer contains the base")
    fork = git("merge-base", target, head, cwd=cwd)
    if fork != target:
        moved = [
            path
            for path in [CHANGELOG_PATH, ARCHIVE_PATH, CONFIG_PATH]
            if file_at_optional(fork, path, cwd=cwd) != file_at_optional(target, path, cwd=cwd)
        ]
        if moved:
            fail(f"{STALE}: the target changed {', '.join(moved)} since the head's fork point")
    return target


def check_pr(args: argparse.Namespace) -> None:
    print(json.dumps(pr_verdict(args), sort_keys=True))


def pr_verdict(
    args: argparse.Namespace, *, state: dict[str, Any] | None = None
) -> dict[str, Any]:
    """One verdict for hosted and local checks; preflight supplies local state."""
    config = load_config(args.config)
    if state is None:
        state = get_host_state(args)
    target = git("rev-parse", f"{args.target_ref or args.base}^{{commit}}", cwd=args.root)
    event_base = git("rev-parse", f"{args.base}^{{commit}}", cwd=args.root)
    head = git("rev-parse", f"{args.head}^{{commit}}", cwd=args.root)
    base = current_base(event_base, target, head, cwd=args.root)
    body = (
        read_source(args.body_file)
        if args.body_file
        else os.getenv(args.body_env, "")
    )
    fields = parse_release_impact(body, codeflow_bin(args))
    floor = commit_impact(base, head, cwd=args.root)
    if IMPACT_ORDER[fields["impact"]] < IMPACT_ORDER[floor]:
        changed = set(changed_paths(base, head, cwd=args.root))
        metadata = set(VERSION_STAMP_PATHS) | {CHANGELOG_PATH, CONFIG_PATH}
        other = {path for path in changed - metadata if not matches_any(path, [f"{FRAGMENT_DIR}/**"])}
        if fields["impact"] != "none" or other:
            fail(f"declared impact {fields['impact']} is below marker floor {floor}")
    paths = changed_paths(base, head, cwd=args.root)
    watched = sorted(
        path for path in paths if matches_any(path, config["watched_contract_paths"])
    )
    if watched and fields.get("contract") == "not-applicable":
        fail("watched contract changes require compatible or breaking assessment")
    proposed = merge_tree(base, head, cwd=args.root)
    base_config, base_configuration = carried_config(base, config, cwd=args.root)
    written_before = file_at_ref(base, "CHANGELOG.md", cwd=args.root).decode()
    written_after = file_at_ref(proposed, "CHANGELOG.md", cwd=args.root).decode()
    adopting = bool(re.search(r"(?m)^## \[Unreleased\]\s*$", written_before)) and "legacy-group=" in written_after
    repair: str | None = None
    before_version: str | None = None
    if not adopting:
        try:
            before_version = validate_release_tree(base, base_config, state, cwd=args.root)["version"]
        except ReleaseError as error:
            # R-95: a base that fails its own release state is repaired only
            # by a typed repair, judged with the base's configuration.
            config = base_config
            repair = typed_repair(base, head, proposed, paths, config, str(error), cwd=args.root)
    moved = archive_change(base, proposed, cwd=args.root)
    if moved is not None and repair is None:
        fail(moved)
    if moved is not None:
        # The one archive a repair may put back is the one the base's
        # configuration names, and a repair cannot change that configuration.
        setting = archive_setting(config)
        restored = file_at_optional(proposed, ARCHIVE_PATH, cwd=args.root)
        if setting is None or hashlib.sha256(restored or b"").hexdigest() != setting["archive_sha256"]:
            fail(f"base release state is invalid ({repair}); {moved}")
    after = validate_release_tree(proposed, config, state, cwd=args.root)
    if adopting:
        before_version = after["version"]
        comparable_before = re.sub(r"(?m)^## \[Unreleased\]\s*$", "", written_before)
        pending_before, pending_after = comparable_before, written_after
    else:
        if repair is not None:
            repair_baselines(base, proposed, paths, after["version"], repair, cwd=args.root)
        comparable_before = written_before
        # The pending items of both trees come through the one reader, so an
        # entry moved between carriers with its bytes unchanged is not an
        # edit; a broken base is read as far as it goes. Published sections
        # and the adoption scan stay on the written file.
        pending_before = pending_text(
            base, after["baseline"], cwd=args.root, lenient=repair is not None
        ).text
        pending_after = pending_text(proposed, after["baseline"], cwd=args.root).text
    check_publishable(args.root, proposed, after)
    baseline = resolve_baseline(config, state, cwd=args.root)
    after_text = written_after
    if archive_setting_at(base, cwd=args.root) is None and archive_setting_at(proposed, cwd=args.root):
        # The pull request that starts the archive: the released text moved there.
        after_text = file_at_ref(proposed, ARCHIVE_PATH, cwd=args.root).decode()
    if repair is not None:
        rewrites_unchanged(base, proposed, baseline, config, repair, cwd=args.root)
    else:
        for section in changelog_sections(comparable_before):
            if (
                semver(section.version) <= semver(baseline.version)
                and section_bytes(comparable_before, section.version)
                != section_bytes(after_text, section.version)
            ):
                fail("published changelog sections are frozen; label a true erratum outside them")
        if archive_setting_at(base, cwd=args.root) is not None:
            if why := redirected(pending_before, pending_after, set(published_texts(pending_before, baseline.version))):
                fail(why)
    # A repair's published sections are held to their exact public source by
    # the proposed tree's own validation above, which lets a repair restore
    # frozen bytes and never change them.
    before_section = pending_section(pending_before, baseline, repair=repair is not None)
    after_section = pending_section(pending_after, baseline, repair=False)
    if before_section is None or adopting:
        before_items: dict[str, PendingItem] = {}
    elif repair is not None:
        before_items = lenient_items(before_section)
        if before_version is None:
            before_version = lenient_target(before_section, baseline)
    else:
        before_items = pending_items(before_section, config)
    after_items = pending_items(after_section, config) if after_section else {}
    change = entry_change(before_items, after_items, adopting=adopting)
    assessed_impact = max(
        (item.impact for item in change.added + [after for _, after in change.edited]),
        key=lambda item: IMPACT_ORDER[item],
        default="none",
    )
    if repair is not None and change.edited:
        # A repair restores the release state; it never rewrites what an
        # existing entry says (R-95). Edits wait for their own pull request.
        fail(
            f"base release state is invalid ({repair}); a repair keeps every existing pending "
            f"entry's text and impact, and this PR edits: "
            f"{', '.join(after.label for _, after in change.edited)}"
        )
    if fields["impact"] != assessed_impact:
        fail(
            f"declared impact {fields['impact']} must equal the impact of the pending entries "
            f"this PR adds or edits ({assessed_impact}); an edit under an existing label is "
            "assessed at its impact, and any change to its text is an edit"
        )
    if assessed_impact == "major" and fields[MIGRATION_GUIDANCE] != "yes":
        fail("an added or edited major entry requires migration guidance")
    if assessed_impact == "major" and fields["breaking"] != "yes":
        fail("an added or edited major entry requires Breaking: yes")
    if fields["impact"] != "none":
        curated = "CHANGELOG.md" in paths or any(is_fragment_path(path) for path in paths)
        if not curated:
            fail("non-none impact requires a curated changelog change")
    lowered = [
        after.label
        for before, after in change.edited
        if IMPACT_ORDER[after.impact] < IMPACT_ORDER[before.impact]
    ]
    target_lowered = before_version is not None and semver(after["version"]) < semver(before_version)
    if (change.removed or lowered or target_lowered) and is_placeholder(fields.get("withdrawal", "")):
        fail("removing pending content or lowering target requires withdrawal rationale")
    result = {
        "status": "ok",
        "declared": fields["impact"],
        "version": after["version"],
        "watched": watched,
        "added": [item.label for item in change.added],
        "edited": [after.label for _, after in change.edited],
        "withdrawn": [item.label for item in change.removed],
    }
    if repair is not None:
        result["repair"] = repair
    if base_configuration is not None:
        result["base_configuration"] = base_configuration
    return result


def carried_config(
    base: str, config: dict[str, Any], *, cwd: Path
) -> tuple[dict[str, Any], str | None]:
    """The configuration the base is judged by (R-95): always the one it
    carries, so a pull request never supplies the authority for the history
    it is judged against. One older shape is read: a bootstrap record
    without its comparison tree, whose tree is derived from the recorded
    comparison commit once the tag corroborates it. Any other configuration
    this checker cannot read refuses the pull request. A base with no
    configuration has no authority to replace; the pull request adopts one."""
    if file_at_optional(base, CONFIG_PATH, cwd=cwd) is None:
        return config, "the pull request's; the base carries none, so this pull request adopts it"
    try:
        carried = config_at_ref(base, cwd=cwd)
        note = None
        comparison = carried["bootstrap"].get("comparison")
        if isinstance(comparison, dict) and "tree" not in comparison:
            carried = with_comparison_tree(carried, cwd=cwd)
            note = "the base's, its comparison tree derived from the recorded comparison commit"
        bootstrap_shape(carried)
    except ReleaseError as error:
        fail(f"the base's release configuration cannot be read, and a pull request never replaces it: {error}")
    return carried, note


def with_comparison_tree(config: dict[str, Any], *, cwd: Path) -> dict[str, Any]:
    """`config` with the tree of its recorded comparison commit, when that
    commit exists and the recorded tag carries the same tree."""
    comparison = config["bootstrap"]["comparison"]
    commit, tag = comparison.get("commit"), comparison.get("tag")
    if not isinstance(commit, str) or not re.fullmatch(r"[0-9a-f]{40}", commit) or not isinstance(tag, str):
        fail("bootstrap records neither a comparison tree nor a comparison commit and tag")
    found = run(["git", "rev-parse", "--verify", "--quiet", f"{commit}^{{tree}}"], cwd=cwd, check=False)
    tagged = run(["git", "rev-parse", "--verify", "--quiet", f"{tag}^{{tree}}"], cwd=cwd, check=False)
    tree = found.stdout.strip()
    if found.returncode != 0 or tagged.returncode != 0 or tagged.stdout.strip() != tree:
        fail(f"bootstrap comparison commit {commit[:12]} does not corroborate tag {tag}")
    migrated = json.loads(json.dumps(config))
    migrated["bootstrap"]["comparison"]["tree"] = tree
    return migrated


def pending_section(text: str, baseline: Baseline, *, repair: bool) -> ChangelogSection | None:
    """The section above the published baseline. A repaired base may hold a
    malformed changelog; its first pending section is read as far as it can be."""
    try:
        sections = changelog_sections(text)
    except ReleaseError:
        if not repair:
            raise
        return None
    return next(
        (item for item in sections if semver(item.version) > semver(baseline.version)),
        None,
    )


@dataclass(frozen=True)
class EntryChange:
    added: list[PendingItem]
    removed: list[PendingItem]
    edited: list[tuple[PendingItem, PendingItem]]


def entry_change(
    before: dict[str, PendingItem], after: dict[str, PendingItem], *, adopting: bool
) -> EntryChange:
    """Pending entries matched by identity (R-92): a label new to the section
    is an addition, a label gone is a withdrawal, and a changed body or impact
    under a kept label is an edit of that item. Entries compare byte for byte:
    no whitespace change is treated as neutral, since in code and nested
    Markdown it carries meaning."""
    added = [
        item
        for key, item in after.items()
        if key not in before and not (adopting and item.key.startswith("legacy:"))
    ]
    removed = [item for key, item in before.items() if key not in after]
    edited = [
        (before[key], item)
        for key, item in after.items()
        if key in before
        and (before[key].impact, before[key].text) != (item.impact, item.text)
    ]
    return EntryChange(added, removed, edited)


# The coupled files a typed repair may change, and only in their parsed stamp
# fields. The managed baselines of AGENTS.md and CLAUDE.md, and their hashes in
# the manifest, carry the same stamp: `codeflow update`, which `sync` runs,
# writes them together.
REPAIR_BASELINES = [".codeflow/.baseline/AGENTS.md", ".codeflow/.baseline/CLAUDE.md"]


def typed_repair(
    base: str,
    head: str,
    proposed: str,
    paths: list[str],
    config: dict[str, Any],
    invariant: str,
    *,
    cwd: Path,
) -> str:
    """Accept a PR that repairs a base failing `validate_release_tree` (R-95),
    or fail naming why it is not a repair. The caller then validates the
    proposed tree with the base's configuration."""
    if CONFIG_PATH in paths:
        fail(
            f"base release state is invalid ({invariant}); a repair cannot change "
            f"{CONFIG_PATH}: the configuration is read from the base"
        )
    if config != config_at_ref(head, cwd=cwd):
        fail(f"base release state is invalid ({invariant}); the head's release configuration differs")
    # Path rules (ADR-0082): the changelog, its fragments, the coupled stamps
    # and the repair baselines. Entry text is held by `entry_change` instead.
    allowed = {CHANGELOG_PATH, *VERSION_STAMP_PATHS, *REPAIR_BASELINES}
    if archive_setting(config) is not None:
        allowed.add(ARCHIVE_PATH)  # Held to the configuration's digest by `pr_verdict`.
    other = sorted(path for path in paths if path not in allowed and not is_fragment_path(path))
    if other:
        fail(
            f"base release state is invalid ({invariant}); a repair changes only CHANGELOG.md, "
            f"{FRAGMENT_DIR} fragments and coupled version stamps, and this PR also changes: "
            f"{', '.join(other[:5])}"
        )
    changelogs = {CHANGELOG_PATH, ARCHIVE_PATH}
    for path in sorted(path for path in set(paths) - changelogs if not is_fragment_path(path)):
        before = stamp_neutral(path, file_at_optional(base, path, cwd=cwd))
        after = stamp_neutral(path, file_at_optional(proposed, path, cwd=cwd))
        if before != after:
            fail(
                f"base release state is invalid ({invariant}); a repair changes only the "
                f"version stamp of {path}"
            )
    return invariant


def rewrites_unchanged(
    base: str, proposed: str, baseline: Baseline, config: dict[str, Any], invariant: str, *, cwd: Path
) -> None:
    """A repair keeps the words of each rewritten version and where its links
    lead. The tree check compares released text with the last release, and a
    rewrite added after that release is not in it. Only its heading and its own
    comparison link may be repaired.

    The base may be too broken to parse, so it is read heading by heading, and
    what cannot be shown to stay the same is refused: each text that stood
    under a rewritten version, or under a heading that names no version, still
    stands in a released version, and each rewritten version has a text that
    stood under its own heading or, when no heading named it, under another."""
    if archive_setting_at(base, cwd=cwd) is None:
        return

    def refuse(why: str) -> NoReturn:
        fail(f"base release state is invalid ({invariant}); {why}")

    kept: set[str] = set()
    if released_archive(baseline, config, cwd=cwd) is not None:
        source = file_at_ref(baseline.source, CHANGELOG_PATH, cwd=cwd).decode()
        kept = set(published_texts(source, baseline.version))
    archive = file_at_ref(proposed, ARCHIVE_PATH, cwd=cwd).decode()
    originals = {section.version for section in changelog_sections(archive, name=ARCHIVE_PATH)}
    rewritten = {version for version in originals - kept if semver(version) <= semver(baseline.version)}
    # The tree check has read the proposed file; it may not read the base's.
    broken = (file_at_optional(base, CHANGELOG_PATH, cwd=cwd) or b"").decode(errors="replace")
    repaired = file_at_ref(proposed, CHANGELOG_PATH, cwd=cwd).decode()
    after = {
        version: text.partition("\n")[2].strip()
        for version, text in published_texts(repaired, baseline.version, own_links=True).items()
    }

    def words(section: str, version: str) -> str:
        """What `section` says as `version`: without its heading and the
        comparison link of that version."""
        return without_links(section, re.escape(version)).partition("\n")[2].strip()

    def stands(section: str) -> bool:
        return any(words(section, version) == text for version, text in after.items())

    before: dict[str, list[str]] = {}
    unnamed: list[tuple[str, str]] = []
    others: list[str] = []
    for heading, section in heading_sections(broken):
        version = named_version(heading)
        if version in rewritten:
            before.setdefault(version, []).append(section)
            continue
        others.append(section)
        said = without_links(section, ANY_VERSION).partition("\n")[2].strip()
        if version is None and said and not re.fullmatch(r"##[ \t]*\[?Unreleased\]?\s*", heading):
            unnamed.append((heading, section))
    for version in sorted(before, key=semver):
        same = after.get(version) in [words(section, version) for section in before[version]]
        if not same or not all(stands(section) for section in before[version]):
            refuse(f"a repair cannot change the rewritten {version}")
    for heading, section in unnamed:
        if not stands(section):
            refuse(f"no released version of the repair holds the text that stood under '{heading.strip()[:60]}'")
    for version in sorted((set(after) & rewritten) - set(before), key=semver):
        if after[version] not in [words(section, version) for section in others]:
            refuse(f"no section of the base holds the rewritten {version} with this text")
    linked = [{version for version, _ in LINK_LINE.findall(text)} for text in [broken, repaired]]
    for version in sorted((linked[0] - linked[1]) & rewritten - set(before), key=semver):
        refuse(f"the base links to {version} under no heading of its own, and the repair drops it")
    if why := redirected(broken, repaired, rewritten):
        refuse(why)


def heading_sections(text: str) -> list[tuple[str, str]]:
    """Each second-level heading of a changelog, valid or not, with the section
    it starts, the heading included. The errata are not a section."""
    headings = list(re.finditer(r"(?m)^##(?!#).*$", text))
    ends = [match.start() for match in headings[1:]] + [len(text)]
    return [
        (heading.group(0), text[heading.start() : end])
        for heading, end in zip(headings, ends, strict=True)
        if not ERRATA_HEADING.fullmatch(heading.group(0).rstrip())
    ]


def named_version(heading: str) -> str | None:
    """The one version a heading names in any form, or None."""
    number = r"(?:0|[1-9]\d*)"
    found = set(re.findall(rf"(?<![\w.])v?({number}\.{number}\.{number})(?![\w.+-])", heading))
    return found.pop() if len(found) == 1 else None


MANAGED_STAMP = re.compile(rb"<!-- codeflow:managed:begin scaffold=(\d+\.\d+\.\d+) -->")


def repair_baselines(
    base: str, proposed: str, paths: list[str], version: str, invariant: str, *, cwd: Path
) -> None:
    """A repair that touches a managed baseline or the manifest leaves the
    three consistent, as `sync` writes them: each baseline carries the one
    managed stamp of the release version, and the manifest records its exact
    hash. Neither may drift from the other or from the live stamps."""
    if not any(path in paths for path in [*REPAIR_BASELINES, ".codeflow/manifest.json"]):
        return
    manifest = json.loads(file_at_ref(proposed, ".codeflow/manifest.json", cwd=cwd))
    files = manifest.get("files") if isinstance(manifest, dict) else None
    for baseline in REPAIR_BASELINES:
        name = baseline.removeprefix(".codeflow/.baseline/")
        actual = file_at_optional(proposed, baseline, cwd=cwd)
        if actual is None:
            if file_at_optional(base, baseline, cwd=cwd) is not None:
                fail(f"base release state is invalid ({invariant}); a repair cannot remove {baseline}")
            continue
        stamps = [stamp.decode() for stamp in MANAGED_STAMP.findall(actual)]
        if stamps != [version]:
            fail(
                f"base release state is invalid ({invariant}); {baseline} must carry one "
                f"managed stamp of the release version {version}, not {stamps}"
            )
        entry = files.get(name) if isinstance(files, dict) else None
        recorded = entry.get("sha256") if isinstance(entry, dict) else None
        if recorded != hashlib.sha256(actual).hexdigest():
            fail(
                f"base release state is invalid ({invariant}); the manifest hash of "
                f"{name} must be its managed baseline's"
            )


def file_at_optional(ref: str, path: str, *, cwd: Path) -> bytes | None:
    result = subprocess.run(
        ["git", "show", f"{ref}:{path}"], cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )
    return result.stdout if result.returncode == 0 else None


STAMP = "<stamp>"
# The version line of `[workspace.package]`: the key as written, then the value.
# What follows the value stays, a line ending of either kind included.
WORKSPACE_VERSION = re.compile(r'(?m)^(version[ \t]*=[ \t]*)"[^"\n]*"(?=[ \t]*\r?$)')


def stamp_neutral(path: str, data: bytes | None) -> Any:
    """`data` with its version stamp fields replaced, so two versions of a
    coupled file compare equal exactly when only their stamps differ."""
    if data is None:
        return None
    try:
        text = data.decode()
    except UnicodeDecodeError:
        return data
    if path == "Cargo.toml":
        section = re.search(r"(?ms)^\[workspace\.package\]\s*$.*?(?=^\[|\Z)", text)
        if section:
            neutral = WORKSPACE_VERSION.sub(rf'\g<1>"{STAMP}"', section.group(0))
            text = text[: section.start()] + neutral + text[section.end() :]
        return text
    if path == "Cargo.lock":
        return re.sub(
            r'(?m)^(name = "codeflow-(?:cli|core|present)"\nversion = )"[^"]*"$',
            rf'\1"{STAMP}"',
            text,
        )
    if path == ".codeflow/project.toml":
        return re.sub(r'(?m)^(scaffold_version\s*=\s*)"[^"]*"', rf'\1"{STAMP}"', text)
    if path == ".codeflow/manifest.json":
        try:
            value = json.loads(text)
        except json.JSONDecodeError:
            return text
        if not isinstance(value, dict):
            return text
        value["scaffold_version"] = STAMP
        files = value.get("files")
        for name in ["AGENTS.md", "CLAUDE.md"]:
            entry = files.get(name) if isinstance(files, dict) else None
            if isinstance(entry, dict) and "sha256" in entry:
                # Derived from the managed baseline, compared stamp-free there.
                entry["sha256"] = STAMP
        return value
    return re.sub(
        r"<!-- codeflow:managed:begin scaffold=\d+\.\d+\.\d+ -->",
        f"<!-- codeflow:managed:begin scaffold={STAMP} -->",
        text,
    )


def workspace_manifest(path: Path, version: str) -> str:
    """The text of the workspace's Cargo.toml with `version` as its version, or
    a refusal: the new text is read again, and nothing else may differ in it."""
    text = read_source(path)
    section = re.search(r"(?ms)^\[workspace\.package\]\s*$.*?(?=^\[|\Z)", text)
    if not section:
        fail("Cargo.toml lacks [workspace.package]")
    replacement, count = WORKSPACE_VERSION.subn(rf'\g<1>"{version}"', section.group(0))
    if count != 1:
        fail("workspace package must contain exactly one version")
    stamped = text[: section.start()] + replacement + text[section.end() :]
    try:
        expected, found = tomllib.loads(text), tomllib.loads(stamped)
    except tomllib.TOMLDecodeError as error:
        fail(f"Cargo.toml would not be valid TOML with version {version}: {error}")
    expected["workspace"]["package"]["version"] = version
    if found != expected:
        fail(f"Cargo.toml would not hold version {version} with everything else unchanged")
    return stamped


def validate_metadata_paths(root: Path) -> None:
    """Keep the fixed sync destinations inside the selected repository."""
    repository = root.resolve()
    for relative in ["CHANGELOG.md", *VERSION_STAMP_PATHS]:
        destination = root / relative
        try:
            resolved_parent = destination.parent.resolve(strict=True)
            resolved = destination.resolve(strict=True)
        except OSError as error:
            fail(f"cannot resolve release metadata path {relative}: {error}")
        if not resolved_parent.is_relative_to(repository) or not resolved.is_relative_to(repository):
            fail(f"release metadata path escapes repository: {relative}")


def updater_reports_version(output: str, version: str) -> bool:
    """The first line of `codeflow --version` names the program and its
    version, then optional provenance (`source=`, `dirty=`, `inputs=`).
    Only the program and version are compared; a missing line, another
    program or another version fails."""
    lines = output.splitlines()
    tokens = lines[0].split() if lines else []
    return tokens[:2] == ["codeflow", version]


def sync(args: argparse.Namespace) -> None:
    with one_run(args.root):
        print(json.dumps({**synchronize(args), **partial_files(args.root)}, sort_keys=True))


def synced_changelog(
    logs: Changelogs, version: str, baseline: Baseline, config: dict[str, Any], *, cwd: Path
) -> str:
    """CHANGELOG.md as `sync` leaves it: the heading and the link of its
    pending section name `version`. Refused when the result breaks a rule or
    its release could not carry the section, so callers ask before they write."""
    text = logs.text
    pending = pending_section(text, baseline, repair=False)
    if pending is None:
        return text
    if pending.version != version:
        heading = text[pending.start : pending.body_start]
        text = (
            text[: pending.start]
            + heading.replace(f"[{pending.version}]", f"[{version}]", 1)
            + text[pending.body_start :]
        )
        if logs.repository is not None:
            # The link names the version too, so it moves with the heading.
            links = [
                f"[{name}]: {comparison_link(logs.repository, name, baseline.version)}"
                for name in [pending.version, version]
            ]
            text = text.replace(links[0], links[1], 1)
            validate_changelogs(replace(logs, text=text), baseline, config, cwd=cwd)
    refuse_unpublishable(text, version)
    return text


def synchronize(args: argparse.Namespace, fragments: list[tuple[str, str]] | None = None) -> dict[str, str]:
    """What `sync` does, and `assemble` as its last step, when none of the
    `fragments` it read is left. The caller holds the lock of `one_run`."""
    # Resolve and validate every metadata input before the first write.
    config, state = load_config(args.config), get_host_state(args)
    baseline = resolve_baseline(config, state, cwd=args.root)
    validate_metadata_paths(args.root)
    changelog = args.root / CHANGELOG_PATH
    logs = read_changelogs(args.root, cwd=args.root, config=config)
    text = logs.text
    archived = logs.archive is not None
    validate_changelogs(logs, baseline, config, cwd=args.root)
    if logs.archive is not None:
        validate_archive_links(args.root, logs.archive, cwd=args.root)
    # The target comes from the worktree's fragments and any written section
    # through the one reader; a section is never written here (ADR-0082).
    composed = pending_text(
        args.root, baseline.version, cwd=args.root, assembling=True, archived=archived, fragments=fragments
    )
    version, _, _ = expected_pending(
        composed.text, baseline, config, strict=False, archive=logs.archive
    )
    files = {path: (args.root / path).read_bytes() for path in VERSION_STAMP_PATHS}
    values = version_stamp_values(files)
    current = version if set(values.values()) == {version} else None
    # Fragments are checked as the section they compose, which is not written.
    synced_text = synced_changelog(
        replace(logs, text=composed.text), version, baseline, config, cwd=args.root
    )
    if pending_section(text, baseline, repair=False) is None:
        synced_text = text
    manifest = args.root / "Cargo.toml"
    stamped_manifest = None if current == version else workspace_manifest(manifest, version)
    if synced_text != text:
        replace_source(changelog, synced_text)
    if stamped_manifest is not None:
        replace_source(manifest, stamped_manifest)
        run([args.cargo, "check", "--workspace"], cwd=args.root)
        run([args.cargo, "build", "--locked", "-p", "codeflow-cli"], cwd=args.root)
        binary = args.root / "target/debug" / ("codeflow.exe" if os.name == "nt" else "codeflow")
        if not updater_reports_version(run([str(binary), "--version"], cwd=args.root).stdout, version):
            fail("rebuilt updater version disagrees with pending target")
        run([str(binary), "update"], cwd=args.root)
        stamped = validate_version_stamps(
            {path: (args.root / path).read_bytes() for path in VERSION_STAMP_PATHS}
        )
        if stamped != version:
            fail(f"sync left stamps at {stamped}, expected {version}")
    return {"status": "synchronized", "baseline": baseline.version, "version": version}


def version_head(args: argparse.Namespace, repository: str | None) -> VersionHead | None:
    """The date and the summary `assemble` was given, or a refusal. The date
    is the day the release was prepared; nothing compares it with the clock.
    Before the archive a version is written without either."""
    date, path = getattr(args, "date", None), getattr(args, "summary_file", None)
    if repository is None:
        if date or path:
            fail(f"{CONFIG_PATH} names no archive under `changelog`, so assemble takes no --date or --summary-file")
        return None
    if not date or not path:
        fail("assemble needs --date YYYY-MM-DD, the day the release is prepared, and --summary-file")
    if not real_date(date):
        fail(f"--date must be a real date written YYYY-MM-DD, not {date}")
    summary = read_source(path).replace("\r\n", "\n").strip()
    lines = summary.split("\n")
    if not summary:
        fail(f"the summary file {path} is empty")
    if any(not line.strip() or BLOCK_START.match(line) or LINK_LINE.match(line) or "<!--" in line for line in lines):
        fail(f"the summary in {path} must be one paragraph of plain sentences, without a heading, list or comment")
    return VersionHead(date, "\n".join(line.rstrip() for line in lines), repository)


def assemble(args: argparse.Namespace) -> None:
    """The one writer of the pending section (ADR-0082): compose the
    worktree's fragments, write the section above the newest published one,
    delete the fragments and run `sync`. Its pull request declares `Impact:
    none`, since every entry keeps its label, impact and bytes. Once the
    changelog has an archive, it also writes the date, the summary and the
    comparison link. Without fragments it writes no section, and runs `sync`
    only when the version stamps or the heading are not those of its entries.

    Everything is checked before the first write. A run stopped between two
    writes is finished by running the same command again. It reads the fragments
    once; what lies there at the end came later, and the answer names it."""
    with one_run(args.root):
        result = {**assemble_version(args), **partial_files(args.root)}
        keep = args.root / FRAGMENT_KEEP
        files = [
            path
            for path in (args.root / FRAGMENT_DIR).rglob("*")
            if not path.is_dir()
            and not (path == keep and not path.is_symlink() and path.is_file() and path.stat().st_size == 0)
        ]
        if files:
            result["added_later"] = sorted(path.relative_to(args.root).as_posix() for path in files)
        print(json.dumps(result, sort_keys=True))


def take_fragment(path: Path, text: str) -> Path:
    """Move the fragment `path` to a name only this run knows, if it still
    holds `text`, the one that went into CHANGELOG.md, and return that name.
    Nothing saved under its own name later is removed. A changed fragment goes
    back."""
    handle, name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".removing", dir=path.parent)
    os.close(handle)
    private = Path(name)
    try:
        os.replace(path, private)
    except BaseException:
        private.unlink()  # Still the empty file made above.
        raise
    # The caller learns of the move only from the return value, so a failed
    # read gives the fragment its own name back before the error goes on.
    try:
        moved = private.read_bytes()
    except BaseException as error:
        kept = put_back({path: private})
        if kept:
            fail(" ".join([f"{FRAGMENT_DIR}/{path.name} could not be read after it was moved: {error}.", *kept]))
        raise
    if moved != text.encode("utf-8"):
        error = (
            f"{FRAGMENT_DIR}/{path.name} changed while `assemble` ran, so it stays; {CHANGELOG_PATH} holds "
            "its earlier text. Write the new text there too, remove the fragment and run `assemble` again"
        )
        fail(" ".join([error, *put_back({path: private})]))
    return private


def put_back(taken: dict[Path, Path]) -> list[str]:
    """Give each fragment in `taken` its own name again. Returns a sentence for
    each one whose name is no longer free: it stays under the name it was
    moved to."""
    kept = []
    for path, private in taken.items():
        try:
            os.link(private, path)  # Unlike a rename, it never replaces a newer file.
        except OSError as blocked:
            kept.append(
                f"The fragment {FRAGMENT_DIR}/{path.name} is now {FRAGMENT_DIR}/{private.name}, "
                f"since its own name is not free: {blocked}."
            )
            continue
        os.unlink(private)
    return kept


def remove_fragments(root: Path, read: dict[str, str], baseline: Baseline) -> None:
    """Remove the fragments in `read`, each with the text the run read, once
    CHANGELOG.md and each of them, read again from the disk, show that the
    file holds their exact entries. Each fragment first moves to a name only
    this run knows. They are removed only after a last reading of CHANGELOG.md
    shows that it still holds all their entries, so a change saved in an
    editor meanwhile loses no fragment."""
    section = pending_section(read_source(root / CHANGELOG_PATH), baseline, repair=False)
    for path in read:
        if section is None or not holds_entries(section, [(path, read_source(root / path))]):
            fail(
                f"{CHANGELOG_PATH} as written does not hold the entries of {path}, so no fragment was "
                "removed; one of the two changed while `assemble` ran"
            )
    # A fragment that changed stops the moves; the ones moved before it go
    # once the last reading holds their entries.
    taken: dict[Path, Path] = {}
    changed: ReleaseError | None = None
    try:
        for path, text in read.items():
            try:
                taken[root / path] = take_fragment(root / path, text)
            except ReleaseError as error:
                changed = error
                break
        section = pending_section(read_source(root / CHANGELOG_PATH), baseline, repair=False)
        moved = [(path, text) for path, text in read.items() if root / path in taken]
        if section is None or not holds_entries(section, moved):
            fail(
                f"{CHANGELOG_PATH} changed while `assemble` removed the fragments and no longer holds all "
                "their entries, so every fragment stays. Run `assemble` again"
            )
        # An editor that keeps a fragment open writes into the moved file.
        for path, private in list(taken.items()):
            if private.read_bytes() == read[path.relative_to(root).as_posix()].encode("utf-8"):
                private.unlink()
                del taken[path]
        if taken:
            fail(
                f"{', '.join(f'{FRAGMENT_DIR}/{path.name}' for path in taken)} changed while `assemble` ran, "
                f"so it stays; {CHANGELOG_PATH} holds its earlier text. Write the new text there too, remove "
                "the fragment and run `assemble` again"
            )
    except BaseException as error:
        kept = put_back(taken)
        if kept or changed is not None:
            fail(" ".join([str(error), *([str(changed)] if changed else []), *kept]))
        raise
    if changed is not None:
        raise changed


def assemble_version(args: argparse.Namespace) -> dict[str, Any]:
    """What `assemble` does while it holds the lock of `one_run`."""
    config, state = load_config(args.config), get_host_state(args)
    baseline = resolve_baseline(config, state, cwd=args.root)
    validate_metadata_paths(args.root)
    logs = read_changelogs(args.root, cwd=args.root, config=config)
    archived = logs.archive is not None
    head = version_head(args, logs.repository)
    # Read once, for the text and for the removal. A later change is seen when
    # they go, and a fragment added later is left alone.
    read = read_fragments(args.root, cwd=args.root)
    composed = pending_text(
        args.root, baseline.version, cwd=args.root, assembling=True, archived=archived, head=head, fragments=read
    )
    validate_changelogs(replace(logs, text=composed.text), baseline, config, cwd=args.root)
    if logs.archive is not None:
        validate_archive_links(args.root, logs.archive, cwd=args.root)
    version, _, _ = expected_pending(
        composed.text, baseline, config, strict=False, archive=logs.archive
    )
    stamps = version_stamp_values({path: (args.root / path).read_bytes() for path in VERSION_STAMP_PATHS})
    # What `sync` would refuse is refused here, before the fragments go and
    # before any answer that reports success.
    synced_text = synced_changelog(
        replace(logs, text=composed.text), version, baseline, config, cwd=args.root
    )
    if not composed.fragments:
        if set(stamps.values()) == {version} and synced_text == composed.text:
            return {"status": "nothing to assemble", "fragments": []}
        # Stopped after the last fragment was removed: only `sync` is left.
        return {**synchronize(args, []), "status": "assembled", "fragments": []}
    if set(stamps.values()) != {version}:
        workspace_manifest(args.root / "Cargo.toml", version)
    replace_source(args.root / CHANGELOG_PATH, composed.text)
    remove_fragments(args.root, dict(read), baseline)
    with contextlib.suppress(OSError):
        (args.root / FRAGMENT_DIR).rmdir()  # Refused by the system unless it is empty.
    return {**synchronize(args, []), "status": "assembled", "fragments": sorted(composed.fragments)}


def check_state(args: argparse.Namespace) -> None:
    config = load_config(args.config)
    if args.structural:
        # R-94: `codeflow integrate` and the local preflight judge the tree
        # against the recorded baseline and local tags only.
        result = validate_release_tree(args.ref, config, structural_state(config, cwd=args.root), cwd=args.root)
        result["host"] = HOST_UNCHECKED
    else:
        result = validate_release_tree(args.ref, config, get_host_state(args), cwd=args.root)
    check_publishable(args.root, args.ref, result)
    print(json.dumps({"status": "ok", **result}, sort_keys=True))


def check_publishable(root: Path, ref: str, release: dict[str, Any]) -> None:
    """Refuse a pending section the publication could not carry, in the checks
    that run on its pull request and push rather than at dispatch."""
    if not release["pending"]:
        return
    version = release["version"]
    # The section the release will carry: written, or composed from fragments.
    refuse_unpublishable(pending_text(ref, release["baseline"], cwd=root).text, version)


def refuse_unpublishable(text: str, version: str) -> None:
    """Refuse the section `version` of `text` when its release could not carry it."""
    size = plan_output_size(section_bytes(text, version))
    if size > GITHUB_JOB_OUTPUT_LIMIT:
        fail(
            f"the {version} changelog section would make the release plan's job output about "
            f"{size:,} UTF-16 bytes; GitHub accepts {GITHUB_JOB_OUTPUT_LIMIT:,}"
        )
    # Rendered as the release authority will, under any repository name.
    section = next(item for item in changelog_sections(text) if item.version == version)
    render_notes(section.body, f"v{version}", "0" * 40, LONGEST_REPOSITORY)


def structural_state(config: dict[str, Any], *, cwd: Path) -> dict[str, Any]:
    """A host state built from the recorded bootstrap and the local stable
    tags: enough to check the tree's structure, never publication. Every
    local stable tag above the bootstrap counts as published, so a pending
    version can never reuse one."""
    bootstrap = validate_bootstrap(config, cwd=cwd)
    tags: dict[str, str] = {}
    for tag in git("tag", "--list", "v*", cwd=cwd).splitlines():
        if STABLE_TAG.fullmatch(tag):
            tags[tag] = git("rev-parse", f"{tag}^{{commit}}", cwd=cwd)
    archive = config["bootstrap"]["published"].get("source_archive_sha256", "")
    releases: list[dict[str, Any]] = [
        {
            "tag": bootstrap.tag,
            "draft": False,
            "prerelease": False,
            "body": "",
            "assets": [{"name": "source.tar.gz", "digest": f"sha256:{archive}"}],
        }
    ]
    for tag, source in tags.items():
        if semver(tag) > semver(bootstrap.version):
            releases.append(
                {
                    "tag": tag,
                    "draft": False,
                    "prerelease": False,
                    "body": SOURCE_MARKER.format(source=source),
                    "assets": [{"name": "local-tag", "digest": "sha256:" + "0" * 64}],
                }
            )
    return {"schema_version": 1, "drafts_visible": False, "tags": tags, "releases": releases}


def load_path_sets(ref: str, *, cwd: Path) -> dict[str, Any]:
    """The path-set table `ref` carries, else the one beside this script."""
    data = file_at_optional(ref, PATH_SETS, cwd=cwd)
    try:
        return tomllib.loads((data or (ROOT / PATH_SETS).read_bytes()).decode())
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        fail(f"cannot read the path sets {PATH_SETS}: {error}")


def is_behaviour_path(path: str, sets: dict[str, Any]) -> bool:
    """R-93, R-114: every path outside the documentation, the records and the
    record templates is behaviour; the skill trees always are."""
    def member_matches(section: str) -> bool:
        return any(
            matches_any(path, list(member.get("patterns", [])))
            for member in sets.get(section, [])
        )

    return member_matches("behaviour_always") or not member_matches("not_behaviour")


def target_for_branch(branch: str, head: str, config: dict[str, Any], *, cwd: Path) -> str:
    """The branch a pull request from `branch` targets: a task branch's
    recorded integration target, else the configured main branch."""
    task = re.match(r"task/(TSK-\d+)-", branch or "")
    if task:
        record = file_at_optional(head, f"project-management/tasks/{task.group(1)}.md", cwd=cwd)
        found = re.search(
            r"(?m)^integration_target:\s*[\"']?([^\"'#\s]+)", (record or b"").decode(errors="replace")
        )
        if found:
            return found.group(1)
    return str(config["main_branch"])


def resolve_pr_base(args: argparse.Namespace, head: str, config: dict[str, Any]) -> tuple[str | None, str]:
    if args.base:
        return git("rev-parse", f"{args.base}^{{commit}}", cwd=args.root), args.base
    target = args.target or target_for_branch(args.branch, head, config, cwd=args.root)
    for ref in [f"refs/remotes/{args.remote}/{target}", f"refs/heads/{target}"]:
        if run(["git", "rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}"], cwd=args.root, check=False).returncode == 0:
            base = run(["git", "merge-base", ref, head], cwd=args.root, check=False).stdout.strip()
            if base:
                return base, ref
    return None, target


def tree_error(ref: str, config: dict[str, Any], state: dict[str, Any], *, cwd: Path) -> str | None:
    """Why `check-state` would refuse the tree at `ref`, or None."""
    try:
        check_publishable(cwd, ref, validate_release_tree(ref, config, state, cwd=cwd))
    except ReleaseError as error:
        return str(error)
    return None


def draft_path(args: argparse.Namespace) -> Path | None:
    """The explicit PR body, else the draft named by the author."""
    return args.body_file or (Path(os.environ["CODEFLOW_PR_DRAFT"]) if os.getenv("CODEFLOW_PR_DRAFT") else None)


def preflight(args: argparse.Namespace) -> None:
    """R-93: the cheap local release checks pre-push runs. It blocks only a
    push that breaks a release tree its base kept valid. Declaration errors
    and missing entries warn; the hosted `check-pr` stays the gate."""
    config = load_config(args.config)
    head = git("rev-parse", f"{args.head}^{{commit}}", cwd=args.root)
    notes: list[str] = []
    status = "ok"
    try:
        state = structural_state(config, cwd=args.root)
    except ReleaseError as error:
        print(json.dumps({"status": "warn", "notes": [
            f"release preflight could not read the recorded baseline ({error}); "
            "marker floor and entry equality not checked; CI checks it"
        ]}, sort_keys=True))
        return
    base, target = resolve_pr_base(args, head, config)
    if base is None:
        notes.append(f"release range unresolved: no local or {args.remote} ref for {target}; marker floor and entry equality not checked; CI checks it")
    head_error = tree_error(head, config, state, cwd=args.root)
    if head_error is None:
        notes.append(f"release tree valid at {head[:12]} against the recorded baseline ({HOST_UNCHECKED})")
    elif base is not None and tree_error(base, config, state, cwd=args.root) is None:
        status = "blocked"
        notes.append(f"this push breaks the release tree its base kept valid ({HOST_UNCHECKED}): {head_error}")
    else:
        status = "warn"
        notes.append(
            f"release tree invalid at {head[:12]} and at its base ({HOST_UNCHECKED}): {head_error}; "
            "repair it with a typed repair (docs/releasing.md)"
        )
    if base is not None:
        sets = load_path_sets(head, cwd=args.root)
        behaviour = [path for path in changed_paths(base, head, cwd=args.root) if is_behaviour_path(path, sets)]
        intent = None
        draft = draft_path(args)
        if draft is None:
            notes.append("marker floor and entry equality not checked: no PR body; set CODEFLOW_PR_DRAFT")
        else:
            try:
                intent = parse_release_impact(read_source(draft), codeflow_bin(args))["impact"]
                verdict_args = argparse.Namespace(**{
                    **vars(args), "base": base, "target_ref": base, "body_file": draft,
                })
                pr_verdict(verdict_args, state=state)
            except (OSError, UnicodeError, ReleaseError) as error:
                status = "blocked" if status == "blocked" else "warn"
                notes.append(f"PR release-impact warning ({HOST_UNCHECKED}): {error}; this warning never blocks")
        if behaviour and intent != "none" and not entry_changed(base, head, config, state, cwd=args.root):
            status = "blocked" if status == "blocked" else "warn"
            shown = ", ".join(behaviour[:3]) + (f" and {len(behaviour) - 3} more" if len(behaviour) > 3 else "")
            notes.append(
                f"behaviour paths changed ({shown}) with no pending changelog entry added or edited "
                "and no `Impact: none` in the PR draft (CODEFLOW_PR_DRAFT); add a labelled entry "
                f"in a {FRAGMENT_DIR}/<name>.md fragment or declare the intent. This warning never "
                "blocks; the PR job does"
            )
    print(json.dumps({"status": status, "notes": notes, "host": HOST_UNCHECKED}, sort_keys=True))
    if status == "blocked":
        args.exit_code = 1


def entry_changed(base: str, head: str, config: dict[str, Any], state: dict[str, Any], *, cwd: Path) -> bool:
    """Whether `head` adds or edits a pending entry relative to `base`."""
    baseline = resolve_baseline(config, state, cwd=cwd)
    items = []
    for ref in [base, head]:
        text = pending_text(ref, baseline.version, cwd=cwd, lenient=True).text
        section = pending_section(text, baseline, repair=True)
        items.append(lenient_items(section) if section else {})
    change = entry_change(items[0], items[1], adopting=False)
    return bool(change.added or change.edited)


def show_host_state(args: argparse.Namespace) -> None:
    print(json.dumps(get_host_state(args), sort_keys=True))


def release_notes(root: Path, ref: str, tag: str, source: str, repository: str) -> str:
    """The release body read from CHANGELOG.md at `ref`. A source that still
    holds a changelog fragment is refused: the reviewed `assemble` writes
    the section before publication (ADR-0082)."""
    fragments = read_fragments(ref, cwd=root)
    if fragments:
        fail(
            f"{ref} still holds changelog fragments ({', '.join(path for path, _ in fragments)}); "
            f"publish only a source whose pending entries a reviewed `release.py assemble` "
            f"wrote into CHANGELOG.md"
        )
    text = read_changelogs(ref, cwd=root).text
    section = next(
        (item for item in changelog_sections(text) if item.version == tag.removeprefix("v")),
        None,
    )
    if section is None or not section.body:
        fail(f"CHANGELOG.md lacks curated notes for {tag}")
    return render_notes(section.body, tag, source, repository)


def render_notes(section: str, tag: str, source: str, repository: str) -> str:
    """The release body for a section's text: the curated section when it
    fits GitHub's limit, else the same section with each entry cut to its
    label and a link to the full entries at the source commit. Fails closed
    when neither fits."""
    body = IMPACT_MARKER.sub("", section)
    body = body.replace(LEGACY_END, "")
    # The staging note is one paragraph however it wraps: drop it to the blank line.
    body = re.sub(r"(?m)^_Staging evidence:.*(?:\n(?![ \t]*$).*)*", "", body)
    body = merge_subsections(body)
    if re.search(r"<!--\s*codeflow:", body) or "staging evidence" in body.lower():
        fail(f"{tag} release notes would publish an internal marker or staging note")
    marker = SOURCE_MARKER.format(source=source)
    notes = f"{body}\n\n{marker}\n"
    if body_size(notes) <= GITHUB_RELEASE_BODY_LIMIT:
        return notes
    link = f"https://github.com/{repository}/blob/{source}/CHANGELOG.md"
    notes = (
        f"The full entries are in [CHANGELOG.md]({link}) at this release's source "
        f"commit. GitHub limits a release description to "
        f"{GITHUB_RELEASE_BODY_LIMIT:,} characters, so this one lists each entry "
        f"by its label.\n\n{entry_labels(body)}\n\n{marker}\n"
    )
    if body_size(notes) > GITHUB_RELEASE_BODY_LIMIT:
        fail(
            f"{tag} release notes need {body_size(notes):,} bytes even with each "
            f"entry cut to its label; GitHub accepts {GITHUB_RELEASE_BODY_LIMIT:,} characters"
        )
    return notes


def plan_output_size(section: str) -> int:
    """An upper bound on the UTF-16 bytes of the plan job output carrying
    `section`: ASCII-escaped JSON never has fewer UTF-16 units than GitHub
    counts."""
    return 2 * PLAN_SECTION_COPIES * len(json.dumps(section)) + PLAN_RESERVE


def body_size(text: str) -> int:
    """UTF-8 bytes: never fewer than the characters or UTF-16 units GitHub may count."""
    return len(text.encode("utf-8"))


def entry_labels(body: str) -> str:
    """`body` with each labelled top-level entry cut to its bold label. An
    entry ends where `entry_extent` ends it; headings, prose, quoted notes and
    unlabelled bullets stay as they are."""
    chunks: list[tuple[bool, str]] = []  # (a cut entry, its text)
    entry: list[str] = []
    other: list[str] = []

    def flush() -> None:
        if entry:
            text = "\n".join(entry).strip()
            match = ENTRY_LABEL.match(text)
            label = f"- **{' '.join(match.group(1).split())}**" if match else text
            chunks.append((match is not None, label))
            entry.clear()
        if "\n".join(other).strip():
            chunks.append((False, "\n".join(other).strip()))
        other.clear()

    for line in body.splitlines():
        if entry:
            unindented = bool(line.strip()) and not line[0].isspace()
            if not unindented or (entry[-1].strip() and not BLOCK_START.match(line)):
                entry.append(line)
                continue
        if line.startswith("- "):
            flush()
            entry.append(line)
        else:
            if entry:
                flush()
            other.append(line)
    flush()
    # Consecutive cut entries form one tight list; every other block keeps a
    # blank line before it.
    out = ""
    for index, (cut, text) in enumerate(chunks):
        if index:
            out += "\n" if cut and chunks[index - 1][0] else "\n\n"
        out += text
    return out


def merge_subsections(body: str) -> str:
    """Render each `### ` kind once, in first-appearance order, bodies in source order."""
    preamble, *parts = re.split(r"(?m)^(### .*?)[ \t]*$", body)
    kinds: dict[str, list[str]] = {}
    for heading, text in zip(parts[::2], parts[1::2], strict=True):
        kinds.setdefault(heading, []).append(text.strip())
    blocks = [preamble.strip()] + [
        "\n\n".join([heading, *filter(None, texts)]) for heading, texts in kinds.items()
    ]
    return re.sub(r"\n{3,}", "\n\n", "\n\n".join(filter(None, blocks))).strip()


def write_release_notes(args: argparse.Namespace) -> None:
    args.output.write_text(
        release_notes(args.root, args.ref, args.tag, args.source, args.repository),
        encoding="utf-8",
    )
    print(json.dumps({"status": "prepared", "output": str(args.output)}))


MAIN_CI_WORKFLOW = ".github/workflows/codeflow-ci.yml"
RELEASE_WORKFLOW = ".github/workflows/codeflow-release.yml"
DEFAULT_PUBLICATION_WORKFLOWS = [MAIN_CI_WORKFLOW, RELEASE_WORKFLOW]
MAIN_CI_ALLOWED_EVENTS = frozenset({"push", "workflow_dispatch", "schedule"})
DEFAULT_PUBLICATION_WORKFLOW_EVENTS = frozenset({"push"})
CHECK_OWNING_WORKFLOWS = {
    "release state": RELEASE_WORKFLOW,
    "codeflow gates": MAIN_CI_WORKFLOW,
    "windows": MAIN_CI_WORKFLOW,
    "secret scan": MAIN_CI_WORKFLOW,
    "security review": MAIN_CI_WORKFLOW,
}
# The two verdicts of a full run. A release takes both from one run, never one
# from the night run and the other from a manual run.
FULL_RUN_CHECKS = ("codeflow gates", "windows")
ACTION_RUN_URL_RE = re.compile(r"/actions/runs/([0-9]+)(?:/|$)")


def _is_pos_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool) and value > 0


def _check_run_workflow_id(run: dict[str, Any], name: str) -> int | None:
    found: set[int] = set()
    for field in ("details_url", "html_url"):
        value = run.get(field)
        if value is None:
            continue
        if not isinstance(value, str):
            fail(f"publication check run for {name!r} has malformed {field}")
        match = ACTION_RUN_URL_RE.search(value)
        if not match:
            continue
        run_id = int(match.group(1))
        if run_id <= 0:
            fail(f"publication check run for {name!r} has malformed {field}")
        found.add(run_id)
    if len(found) > 1:
        fail(f"publication check run for {name!r} carries conflicting workflow run URLs")
    return next(iter(found), None)


def _required_check_owners(required: list[str], workflows: list[str]) -> dict[str, str]:
    workflow_set = set(workflows)
    owners: dict[str, str] = {}
    for name in required:
        owner = CHECK_OWNING_WORKFLOWS.get(name)
        if owner is None:
            fail(f"required publication check lacks owning workflow mapping: {name}")
        if owner not in workflow_set:
            fail(
                f"required publication check {name!r} owning workflow {owner} "
                f"is not configured in publication_workflows"
            )
        owners[name] = owner
    return owners


def verify_checks(args: argparse.Namespace) -> None:
    pages = load_json(args.state)
    run_files = args.runs_state if isinstance(args.runs_state, list) else [args.runs_state]
    config = load_config(args.config)
    required = config.get("required_publication_checks")
    workflows = config.get("publication_workflows", DEFAULT_PUBLICATION_WORKFLOWS)
    if (
        not isinstance(pages, list)
        or not isinstance(required, list)
        or not required
        or len(set(required)) != len(required)
        or any(not isinstance(name, str) or not name for name in required)
        or not isinstance(workflows, list)
        or not workflows
        or len(set(workflows)) != len(workflows)
        or any(not isinstance(path, str) or not path for path in workflows)
    ):
        fail("publication check inventory or configured requirements are malformed")
    owners = _required_check_owners(required, workflows)
    runs: list[dict[str, Any]] = []
    for page in pages:
        if not isinstance(page, dict) or not isinstance(page.get("check_runs"), list):
            fail("publication check page is malformed")
        for entry in page["check_runs"]:
            if not isinstance(entry, dict):
                fail("publication check-run entry is malformed")
            runs.append(entry)
    workflow_runs: list[dict[str, Any]] = []
    seen_workflow_runs: dict[int, tuple[Any, ...]] = {}
    for run_file in run_files:
        run_pages = load_json(run_file)
        if not isinstance(run_pages, list):
            fail("publication workflow-run inventory is malformed")
        for page in run_pages:
            if not isinstance(page, dict) or not isinstance(page.get("workflow_runs"), list):
                fail("publication workflow-run page is malformed")
            for entry in page["workflow_runs"]:
                if not isinstance(entry, dict):
                    fail("publication workflow-run entry is malformed")
                run_id = entry.get("id")
                if _is_pos_int(run_id):
                    fingerprint = (
                        entry.get("status"),
                        entry.get("conclusion"),
                        entry.get("check_suite_id"),
                        entry.get("event"),
                        entry.get("head_sha"),
                        entry.get("head_branch"),
                        entry.get("path"),
                        entry.get("run_number"),
                        entry.get("run_attempt"),
                    )
                    prev = seen_workflow_runs.get(run_id)
                    if prev is not None and prev != fingerprint:
                        fail(
                            f"conflicting duplicate workflow run id {run_id} "
                            f"in publication inventory"
                        )
                    seen_workflow_runs[run_id] = fingerprint
                workflow_runs.append(entry)
    # Each configured workflow must have at least one exact-SHA run on `main`.
    # codeflow-ci.yml accepts push, workflow_dispatch, or schedule so full Linux
    # and Windows gates satisfy publication while push skips them under the
    # 2026-11-11 main relaxation; every other workflow (including
    # codeflow-release.yml) accepts push only. Any active (status != completed)
    # qualifying workflow run fails closed regardless of run_number so an
    # in-progress rerun of an older run_number cannot escape verification.
    # Malformed or non-positive integer metadata and conflicting duplicate
    # workflow run IDs fail closed instead of dropping out. Each required check
    # must have an explicit owning workflow in publication_workflows and is
    # bound strictly to that owner's suites (and, when details_url or html_url
    # carries /actions/runs/<run_id>/, to that owner's workflow run IDs).
    # Passing checks count only from the owner's selected latest suites/runs, and
    # only when the check's suite and its URL name the same run,
    # while any newer non-passing check run across all qualifying main suites
    # of that owner at this SHA overrides an earlier pass. Only `skipped`
    # conclusions from a codeflow-ci.yml push-only suite are ignored when a
    # check passed via workflow_dispatch or schedule; skipped-only checks and
    # non-push skipped checks always fail closed. The FULL_RUN_CHECKS must also
    # have passed together in one selected codeflow-ci.yml run.
    qualifying_by_workflow: dict[str, set[int]] = {workflow: set() for workflow in workflows}
    qualifying_run_ids_by_workflow: dict[str, set[int]] = {
        workflow: set() for workflow in workflows
    }
    qualifying_events: dict[tuple[str, int], set[str]] = {}
    selected_run_by_suite: dict[tuple[str, int], int] = {}
    for workflow in workflows:
        allowed_events = (
            MAIN_CI_ALLOWED_EVENTS
            if workflow == MAIN_CI_WORKFLOW
            else DEFAULT_PUBLICATION_WORKFLOW_EVENTS
        )
        name = Path(workflow).stem
        candidates: list[dict[str, Any]] = []
        for run in workflow_runs:
            if (
                run.get("path") != workflow
                or run.get("head_branch") != "main"
                or run.get("head_sha") != args.source
            ):
                continue
            event = run.get("event")
            if not isinstance(event, str):
                fail(f"qualifying {name} workflow run is malformed")
            if event not in allowed_events:
                continue
            if not (
                _is_pos_int(run.get("id"))
                and _is_pos_int(run.get("run_number"))
                and _is_pos_int(run.get("run_attempt"))
                and _is_pos_int(run.get("check_suite_id"))
            ):
                fail(f"qualifying {name} workflow run is malformed")
            candidates.append(run)
        if not candidates:
            if allowed_events == DEFAULT_PUBLICATION_WORKFLOW_EVENTS:
                fail(f"selected source lacks its {name} main-push workflow run")
            fail(f"selected source lacks its {name} main workflow run")
        by_event: dict[str, list[dict[str, Any]]] = {}
        for run in candidates:
            event = str(run["event"])
            if run.get("status") != "completed":
                if allowed_events == DEFAULT_PUBLICATION_WORKFLOW_EVENTS:
                    fail(f"{name} main-push workflow run is still active and not successful")
                fail(f"{name} main {event} workflow run is still active and not successful")
            suite_id = int(run["check_suite_id"])
            qualifying_by_workflow[workflow].add(suite_id)
            qualifying_run_ids_by_workflow[workflow].add(int(run["id"]))
            qualifying_events.setdefault((workflow, suite_id), set()).add(event)
            by_event.setdefault(event, []).append(run)
        for event, event_runs in by_event.items():
            selected = max(
                event_runs,
                key=lambda run: (run["run_number"], run["run_attempt"], run["id"]),
            )
            if selected.get("status") != "completed" or selected.get("conclusion") != "success":
                if allowed_events == DEFAULT_PUBLICATION_WORKFLOW_EVENTS:
                    fail(f"latest {name} main-push workflow run is not successful")
                fail(f"latest {name} main {event} workflow run is not successful")
            selected_run_by_suite[(workflow, int(selected["check_suite_id"]))] = int(selected["id"])
    all_qualifying_suites: set[int] = set().union(*qualifying_by_workflow.values())
    latest: dict[str, tuple[dict[str, Any], int, bool]] = {}
    latest_any: dict[str, dict[str, Any]] = {}
    # For each selected run, the latest check run of each full verdict.
    full_runs: dict[int, dict[str, tuple[int, bool]]] = {}
    for run in runs:
        if run.get("name") not in required:
            continue
        name = str(run["name"])
        app = run.get("app")
        suite = run.get("check_suite")
        if (app is not None and not isinstance(app, dict)) or (
            suite is not None and not isinstance(suite, dict)
        ):
            fail(f"publication check run for {name!r} is malformed")
        suite_id = suite.get("id") if isinstance(suite, dict) else None
        slug = app.get("slug") if isinstance(app, dict) else None
        in_any_qualifying = _is_pos_int(suite_id) and suite_id in all_qualifying_suites
        if run.get("head_sha") == args.source:
            if (
                not isinstance(app, dict)
                or not isinstance(slug, str)
                or not slug
                or not isinstance(suite, dict)
                or not _is_pos_int(suite_id)
                or not _is_pos_int(run.get("id"))
            ):
                fail(f"publication check run for {name!r} is malformed")
        elif in_any_qualifying:
            if (
                not isinstance(app, dict)
                or not isinstance(slug, str)
                or not slug
                or not _is_pos_int(run.get("id"))
                or not isinstance(run.get("head_sha"), str)
            ):
                fail(f"publication check run for {name!r} is malformed")
        if slug != "github-actions" or run.get("head_sha") != args.source:
            continue
        owner = owners[name]
        if suite_id not in qualifying_by_workflow[owner]:
            continue
        url_run_id = _check_run_workflow_id(run, name)
        if url_run_id is not None:
            if url_run_id not in qualifying_run_ids_by_workflow[owner]:
                fail(
                    f"publication check run for {name!r} references workflow run {url_run_id} "
                    f"outside owning workflow {owner}"
                )
        # The run its suite belongs to. A URL that names another run makes the
        # record count for neither of the two.
        selected_run = selected_run_by_suite.get((owner, suite_id))
        from_selected = selected_run is not None and url_run_id in (None, selected_run)
        is_passing = (
            from_selected
            and run.get("status") == "completed"
            and run.get("conclusion") == "success"
        )
        if selected_run is not None and from_selected and name in FULL_RUN_CHECKS:
            verdicts = full_runs.setdefault(selected_run, {})
            before = verdicts.get(name)
            if before is None or run["id"] > before[0] or (run["id"] == before[0] and not is_passing):
                verdicts[name] = (run["id"], is_passing)
        if name not in latest_any:
            latest_any[name] = run
        else:
            prev_any = latest_any[name]
            if run["id"] > prev_any["id"] or (run["id"] == prev_any["id"] and not is_passing):
                latest_any[name] = run
        owner_events = qualifying_events[(owner, suite_id)]
        if (
            owner == MAIN_CI_WORKFLOW
            and run.get("status") == "completed"
            and run.get("conclusion") == "skipped"
            and owner_events == {"push"}
        ):
            continue
        if name not in latest:
            latest[name] = (run, suite_id, from_selected)
        else:
            prev_run, _, _ = latest[name]
            if run["id"] > prev_run["id"] or (run["id"] == prev_run["id"] and not is_passing):
                latest[name] = (run, suite_id, from_selected)
    blocked: list[str] = []
    for name in required:
        if name not in latest:
            blocked.append(name)
            continue
        win_run, win_suite_id, from_selected = latest[name]
        if (
            not from_selected
            or win_run.get("status") != "completed"
            or win_run.get("conclusion") != "success"
        ):
            blocked.append(name)
            continue
        # If the winning pass came solely from a push suite, a newer skipped
        # run in that push suite still invalidates it.
        if qualifying_events[(owners[name], win_suite_id)] == {"push"}:
            any_run = latest_any[name]
            if any_run.get("status") != "completed" or any_run.get("conclusion") != "success":
                blocked.append(name)
    if blocked:
        fail(f"selected source lacks latest trusted successful checks: {', '.join(blocked)}")
    full = [name for name in FULL_RUN_CHECKS if name in required]
    if full and not any(
        all(verdicts.get(name, (0, False))[1] for name in full) for verdicts in full_runs.values()
    ):
        fail(
            f"no single full run on the selected source passed all of: {', '.join(full)}; "
            f"passes from different runs do not count together"
        )
    print(json.dumps({"status": "verified", "checks": required}, sort_keys=True))


def verify_publication(args: argparse.Namespace) -> None:
    config, state = load_config(args.config), get_host_state(args)
    if not state["drafts_visible"]:
        fail("publication verification requires write-visible draft inventory")
    source = git("rev-parse", f"{args.source}^{{commit}}", cwd=args.root)
    main = (
        args.main_source
        if args.main_source
        else git("rev-parse", f"{args.main_ref}^{{commit}}", cwd=args.root)
    )
    if not re.fullmatch(r"[0-9a-f]{40}", main):
        fail("current main source is malformed")
    if source != main:
        fail("selected snapshot is no longer current main; redispatch")
    result = validate_release_tree(
        source, config, state, cwd=args.root, allow_attempt=(args.tag, source)
    )
    if not result["pending"] or args.tag != result["tag"]:
        fail("requested tag does not match selected main pending state")
    check_publishable(args.root, source, result)
    print(json.dumps({"status": "authorized", "source": source, "tag": args.tag}, sort_keys=True))


def verify_authority(args: argparse.Namespace) -> None:
    event = load_json(args.event)
    users = load_json(args.users)
    permissions = load_json(args.permissions)
    pulls = load_json(args.pulls)
    if not all(isinstance(value, dict) for value in [event, users, permissions]) or not isinstance(pulls, list):
        fail("authority fixtures are malformed")
    if event.get("event_name") != "workflow_dispatch" or event.get("ref") != "refs/heads/main":
        fail("publication requires explicit workflow_dispatch on main")
    for role in ["actor", "triggering_actor"]:
        login = event.get(role)
        if (
            not isinstance(login, str)
            or users.get(login) != "User"
            or permissions.get(login) not in {"write", "maintain", "admin"}
        ):
            fail(f"{role} must be a GitHub User with current write, maintain, or admin permission")
    matches = [
        pull
        for pull in pulls
        if isinstance(pull, dict)
        and pull.get("merged_at")
        and pull.get("state") == "closed"
        and (pull.get("base") or {}).get("ref") == "main"
        and ((pull.get("base") or {}).get("repo") or {}).get("full_name") == args.repository
        and pull.get("merge_commit_sha") == args.source
        and (pull.get("merged_by") or {}).get("type") == "User"
    ]
    if not matches:
        fail("selected main source lacks an ordinary human-merged PR into this repository")
    print(json.dumps({"status": "authorized", "source": args.source}, sort_keys=True))


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def verify_host_state(args: argparse.Namespace) -> None:
    state = load_json(args.state)
    if not isinstance(state, dict):
        fail("publication state must be an object")
    expected_notes = args.notes.read_text(encoding="utf-8").strip()
    if state.get("schema_version") == 1:
        if state.get("drafts_visible") is not True:
            fail("publication attempt requires write-visible draft inventory")
        matches = [
            item
            for item in state.get("releases", [])
            if isinstance(item, dict) and item.get("tag") == args.tag
        ]
        if len(matches) > 1:
            fail(f"duplicate releases for {args.tag} are ambiguous")
        item = matches[0] if matches else None
        tag_target = state.get("tags", {}).get(args.tag)
        release = (
            {
                "draft": item.get("draft"),
                "tag_name": item.get("tag"),
                "name": item.get("name"),
                "target_commitish": item.get("target"),
                "body": item.get("body"),
                "assets": item.get("assets"),
            }
            if item
            else None
        )
    else:
        tag_target, release = state.get("tag_target"), state.get("release")
    if tag_target is not None and tag_target != args.source:
        fail("existing tag does not target selected source")
    if release is None:
        print(json.dumps({"status": "fresh" if tag_target is None else "resume-tag"}))
        return
    if not isinstance(release, dict) or release.get("draft") is not True:
        fail("release is public; verify it separately and never overwrite")
    if not isinstance(release.get("assets", []), list) or release.get("assets"):
        fail("partial draft assets cannot be proven byte-identical; refuse overwrite")
    if (
        release.get("tag_name") != args.tag
        or release.get("name") != args.tag
        or release.get("target_commitish") != args.source
    ):
        fail("empty draft identity disagrees with selected release")
    if not isinstance(release.get("body"), str) or release["body"].strip() != expected_notes:
        fail("empty draft notes disagree with reviewed notes")
    print(json.dumps({"status": "resume-draft"}))


def verify_published_assets(args: argparse.Namespace) -> None:
    state = load_json(args.state)
    release = state.get("release")
    if state.get("tag_target") != args.source:
        fail("published tag does not resolve to selected source")
    if (
        not isinstance(release, dict)
        or release.get("draft") is not False
        or release.get("tag_name") != args.tag
        or release.get("target_commitish") != args.source
    ):
        fail("published release identity disagrees with selected source")
    expected: dict[str, dict[str, Any]] = {}
    for path in sorted(args.artifacts_dir.iterdir()):
        if path.name.endswith("-dist-manifest.json"):
            continue
        if path.is_symlink() or not path.is_file():
            fail(f"artifact is not a regular file: {path.name}")
        expected[path.name] = {"size": path.stat().st_size, "digest": f"sha256:{sha256(path)}"}
    if not expected:
        fail("artifact set is empty")
    actual: dict[str, dict[str, Any]] = {}
    if not isinstance(release.get("assets"), list):
        fail("published assets are missing")
    for asset in release["assets"]:
        if (
            not isinstance(asset, dict)
            or not isinstance(asset.get("name"), str)
            or asset["name"] in actual
            or asset.get("state") != "uploaded"
        ):
            fail("published asset metadata is malformed, duplicate, or incomplete")
        actual[asset["name"]] = {"size": asset.get("size"), "digest": asset.get("digest")}
    if actual != expected:
        fail(f"published assets disagree with same-run files: expected={expected}, actual={actual}")
    print(json.dumps({"status": "verified", "tag": args.tag, "assets": len(actual)}))


RELEASE_ARCHIVE_SUFFIXES = (".tar.xz", ".tar.gz", ".zip")
RELEASE_BINARY_NAMES = {"codeflow", "codeflow.exe"}


def archive_binaries(path: Path) -> list[tuple[str, bytes]]:
    """The `codeflow` binaries inside one release archive, by member name."""
    found: list[tuple[str, bytes]] = []
    if path.name.endswith(".zip"):
        with zipfile.ZipFile(path) as archive:
            for info in archive.infolist():
                if not info.is_dir() and Path(info.filename).name in RELEASE_BINARY_NAMES:
                    found.append((info.filename, archive.read(info)))
    else:
        with tarfile.open(path) as archive:
            for member in archive.getmembers():
                if member.isfile() and Path(member.name).name in RELEASE_BINARY_NAMES:
                    extracted = archive.extractfile(member)
                    if extracted is not None:
                        found.append((member.name, extracted.read()))
    return found


RELEASE_IDENTITY = re.compile(rb" source=([0-9A-Za-z]+) dirty=([a-z]+) inputs=[0-9a-f]{64}")


def binary_identity_problem(data: bytes, version: str, source: str) -> str | None:
    """Why `data` is not a clean build of `version` at `source`, or None.

    The binary holds its `codeflow --version` line as a literal, packed
    against neighbouring strings, so the bytes before the version are
    arbitrary. Every identity-shaped string must name the release commit
    and `dirty=false`, and the version must end right before it with no
    digit or dot in front, so `13.1.0` never reads as `3.1.0`."""
    found = list(RELEASE_IDENTITY.finditer(data))
    if not found:
        return "has no version identity"
    expected = version.encode()
    for match in found:
        rev, dirty = match.group(1).decode(), match.group(2).decode()
        head = data[max(0, match.start() - len(expected) - 1):match.start()]
        if not head.endswith(expected) or (len(head) > len(expected) and head[:1] in b"0123456789."):
            return f"carries an identity for a version other than {version}"
        if rev != source:
            return f"carries an identity from source {rev}"
        if dirty != "false":
            return f"reports dirty={dirty}"
    return None


def verify_clean_builds(args: argparse.Namespace) -> None:
    """Refuse release archives whose binary is not a clean build of the
    release commit (sathyassn/codeflow#14). Each binary embeds its
    `codeflow --version` line as a literal, so the bytes are read and no
    platform runner is needed."""
    version = args.version or tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    archives = sorted(
        path for path in args.artifacts_dir.iterdir()
        if path.name.endswith(RELEASE_ARCHIVE_SUFFIXES)
    )
    if not archives:
        fail(f"no release archive in {args.artifacts_dir}")
    for path in archives:
        if path.is_symlink() or not path.is_file():
            fail(f"release archive is not a regular file: {path.name}")
        binaries = archive_binaries(path)
        if not binaries:
            fail(f"{path.name} holds no codeflow binary")
        for member, data in binaries:
            problem = binary_identity_problem(data, version, args.source)
            if problem:
                fail(f"{path.name}: {member} is not a clean build of {version} at {args.source}: it {problem}")
    print(json.dumps({"status": "verified", "version": version, "archives": len(archives)}))


def add_host_args(value: argparse.ArgumentParser) -> None:
    value.add_argument("--host-state", type=Path)
    value.add_argument("--repository", default="")
    value.add_argument("--drafts-visible", action="store_true")


def parser() -> argparse.ArgumentParser:
    value = argparse.ArgumentParser(description=__doc__)
    value.add_argument("--root", type=Path, default=ROOT)
    value.add_argument("--config", type=Path, default=DEFAULT_CONFIG)
    sub = value.add_subparsers(dest="command", required=True)

    for name in ["check-pr", "check-local"]:
        check = sub.add_parser(
            name, help="the hosted release-impact verdict" if name == "check-local" else None
        )
        check.add_argument("--base", required=True)
        check.add_argument("--head", required=True)
        check.add_argument("--target-ref", required=name == "check-pr",
                           help="current target ref (check-local defaults to --base)")
        source = check.add_mutually_exclusive_group(required=True)
        source.add_argument("--body-file", type=Path)
        source.add_argument("--body-env")
        check.add_argument("--codeflow-bin", help=f"the codeflow that reads the body (else ${CODEFLOW_BIN})")
        add_host_args(check)
        check.set_defaults(func=check_pr)

    prepare = sub.add_parser("sync")
    prepare.add_argument("--cargo", default="cargo")
    add_host_args(prepare)
    prepare.set_defaults(func=sync)

    gather = sub.add_parser(
        "assemble", help=f"write the {FRAGMENT_DIR} fragments into CHANGELOG.md, then sync"
    )
    gather.add_argument("--cargo", default="cargo")
    gather.add_argument("--date", help="the day the release is prepared, YYYY-MM-DD")
    gather.add_argument("--summary-file", type=Path, help="what a user notices, in 2 to 5 lines")
    add_host_args(gather)
    gather.set_defaults(func=assemble)

    state = sub.add_parser("check-state")
    state.add_argument("--ref", default="HEAD")
    state.add_argument(
        "--structural",
        action="store_true",
        help=f"check against the recorded baseline and local tags ({HOST_UNCHECKED})",
    )
    add_host_args(state)
    state.set_defaults(func=check_state)

    local = sub.add_parser("preflight", help="the local release checks pre-push runs")
    local.add_argument("--head", default="HEAD")
    local.add_argument("--branch", default="")
    local.add_argument("--remote", default="origin")
    local.add_argument("--target", default="")
    local.add_argument("--base", default="")
    local.add_argument("--body-file", type=Path)
    local.add_argument("--codeflow-bin", help=f"the codeflow that reads the draft (else ${CODEFLOW_BIN})")
    local.set_defaults(func=preflight)

    inventory = sub.add_parser("host-state")
    add_host_args(inventory)
    inventory.set_defaults(func=show_host_state)

    publication = sub.add_parser("verify-publication")
    publication.add_argument("--source", required=True)
    current_main = publication.add_mutually_exclusive_group(required=True)
    current_main.add_argument("--main-ref")
    current_main.add_argument("--main-source")
    publication.add_argument("--tag", required=True)
    add_host_args(publication)
    publication.set_defaults(func=verify_publication)

    checks = sub.add_parser("verify-checks")
    checks.add_argument("--state", type=Path, required=True)
    checks.add_argument("--runs-state", type=Path, action="append", required=True)
    checks.add_argument("--source", required=True)
    checks.set_defaults(func=verify_checks)

    authority = sub.add_parser("verify-authority")
    authority.add_argument("--event", type=Path, required=True)
    authority.add_argument("--users", type=Path, required=True)
    authority.add_argument("--permissions", type=Path, required=True)
    authority.add_argument("--pulls", type=Path, required=True)
    authority.add_argument("--repository", required=True)
    authority.add_argument("--source", required=True)
    authority.set_defaults(func=verify_authority)

    notes = sub.add_parser("release-notes")
    notes.add_argument("--ref", default="HEAD")
    notes.add_argument("--source", required=True)
    notes.add_argument("--tag", required=True)
    notes.add_argument("--repository", required=True)
    notes.add_argument("--output", type=Path, required=True)
    notes.set_defaults(func=write_release_notes)

    host = sub.add_parser("verify-host-state")
    host.add_argument("--state", type=Path, required=True)
    host.add_argument("--source", required=True)
    host.add_argument("--tag", required=True)
    host.add_argument("--notes", type=Path, required=True)
    host.set_defaults(func=verify_host_state)

    published = sub.add_parser("verify-published-assets")
    published.add_argument("--state", type=Path, required=True)
    published.add_argument("--artifacts-dir", type=Path, required=True)
    published.add_argument("--source", required=True)
    published.add_argument("--tag", required=True)
    published.set_defaults(func=verify_published_assets)

    clean = sub.add_parser("verify-clean-builds")
    clean.add_argument("--artifacts-dir", type=Path, required=True)
    clean.add_argument("--source", required=True)
    clean.add_argument("--version", help="the release version; default: Cargo.toml's")
    clean.set_defaults(func=verify_clean_builds)
    return value


def main() -> int:
    args = parser().parse_args()
    args.root = args.root.resolve()
    if not args.config.is_absolute():
        args.config = args.root / args.config
    try:
        args.func(args)
    except (ReleaseError, OSError, ValueError, KeyError, TypeError) as error:
        print(f"release error: {error}", file=sys.stderr)
        return 2
    return int(getattr(args, "exit_code", 0))


if __name__ == "__main__":
    raise SystemExit(main())
