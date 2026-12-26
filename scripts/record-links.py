#!/usr/bin/env python3
"""Name sentences in open work that point to cancelled or replaced work.

Reads the task, epic, spec and decision records. For each open task it prints
the sentences that give live work to a cancelled record, or to a decision that
another one replaced or narrowed ("TSK-1 owns ...", "moved to TSK-1", "until
TSK-1 lands"). It names a successor only when the closed record says that the
work went there; any other id in that text is "named there, please check". It
writes no file, and no gate runs it. It exits 0 whatever it finds, and 2 when
it finds no records to read.

A record it cannot read is left out and named at the top of the report, which
then says that it is incomplete.

A sentence is left out when it says itself that something ended (a word such as
"cancelled" or "merged"), when it only gives the origin of text ("was TSK-1",
"from TSK-1"), or when it belongs to a non-goal. Those rules read words, not
meaning, so the report errs both ways. docs/verification/record-links.md gives
the measured rates. A person decides each line.

Usage: record-links.py [--root <dir>]
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path
from typing import NamedTuple

ID = r"(?:TSK|EPC|SPC|ADR)-\d+(?:-\d+)?"
IDS = re.compile(rf"\b{ID}\b")
FOLDERS = (
    "project-management/tasks",
    "project-management/epics",
    "project-management/specs",
    "docs/decisions",
)
OPEN = {"todo", "blocked", "in_progress", "planning"}
STATUSES = OPEN | {
    "accepted", "approved", "archived", "cancelled", "complete", "draft", "implemented",
    "proposed", "superseded",
}
RECORD_NAME = re.compile(r"(?:TSK|EPC|SPC|ADR)-\d+")
# A line that belongs to a record's text, not to its head block.
NOT_HEAD = re.compile(rf"^(?:##|# {ID}\b|(?![a-z_]+:(?:\s|$)|\s|- |#).)")
# A list of records, each with its criteria or a remark in parentheses.
REF = rf"{ID}\b(?:\s+AC-\d+(?:(?:,\s+and|,|\s+and|\s+to)\s+AC-\d+)*|\s+\([^()]*\))*"
REFS = rf"{REF}(?:(?:,\s+and|,|\s+and)\s+{REF})*"
# "- scope:" says where the work went. A list of records there is that place ...
WENT_FIRST = re.compile(
    rf"\s*({REFS})\s*(?:$|[;:.]|,\s+(?:criteria marked|which)\b|(?:takes?|owes?|owns?)\b)"
)
# ... and so is one that follows "merged into" or "moves to", unless negated.
WENT = re.compile(
    rf"\b(?:(?:merged|folded|absorbed)\s+into|(?:moves?|moved|goes|went)\s+to)\s+({REFS})",
    re.IGNORECASE,
)
NEGATED = re.compile(r"\b(?:no|not|none|nothing|never)\b", re.IGNORECASE)
# The sentence says itself that something ended.
CLOSED = re.compile(
    r"\b(?:cancell?ed|merged|merges? into|absorbed|superseded|supersedes|replaced|replaces|"
    r"retired|folded|no successor|carried|consolidat\w+|took over|taken over|"
    # It quotes older text, or explains whose criterion numbers it uses.
    r"earlier text|as written before|now (?:points?|reads?|means?)|bare \W?AC)\b",
    re.IGNORECASE,
)
# What a live record does: "TSK-1 AC-2 (the parser) and TSK-3 own ...".
TAIL = (
    r"(?:'s)?(?:\s+AC-\d+(?:(?:,|\s+and|\s+to|,\s+and)\s+AC-\d+)*)?(?:\s+\([^()]*\))?"
    rf"(?:(?:,|\s+and|,\s+and)\s+{ID}(?:\s+\([^()]*\))?)*,?\s+"
)
DOES = (
    r"(?:(?:then|also|now|still|each|will|shall|must|is to)\s+)*"
    r"(?:owns?|takes?|adds?|depends?|lands?|keeps?|holds?|reads?|refuses?|gives?|defines?|"
    r"delivers?|builds?|covers?|writes?|suppl(?:y|ies)|ships?|brings?|makes?|proves?|states?|"
    r"changes?|starts?|stays?|tracks?|open|will|shall)\b"
)
# What gives work to a record or waits for it: "moved to TSK-1", "until TSK-1".
GIVEN = (
    r"\b(?:moves?\s+to|moved\s+to|goes\s+to|belongs?\s+to|left\s+to|handed\s+to|"
    r"stays?\s+(?:with|in)|tracked\s+in|owned\s+by|done\s+by|depends?\s+on|waits?\s+(?:on|for)|"
    r"blocked\s+by|needs?|until|once|when|before|after|is|are)\s+"
)
LIST = rf"(?:{ID}(?:\s+AC-\d+)?(?:\s+\([^()]*\)|\s+\()?(?:,\s+and|,|\s+and)?\s*)*"
# The sentence only says where text came from.
ORIGIN = r"\b(?:was|were|from|earlier|formerly|originally)\s+(?:the\s+)?"
NON_GOAL = re.compile(r"^\W*(?:non-goals?|not in scope|out of scope)\b", re.IGNORECASE)
ITEM = re.compile(r"^\s*(?:[-*+]|\d+\.)\s+")
SENTENCE_END = re.compile(r"(?<=[.!?])\s+(?=[A-Z`*(\[\"'])")


class Record(NamedTuple):
    id: str
    status: str
    path: str
    text: str
    successors: tuple[str, ...]
    mentioned: tuple[str, ...] = ()


class Unreadable(ValueError):
    """Why a record file is left out of the report."""


class Finding(NamedTuple):
    path: str
    line: int
    targets: tuple[str, ...]
    sentence: str


def header(text: str) -> dict[str, str]:
    """The frontmatter's one-line fields, without comments."""
    fields: dict[str, str] = {}
    lines = text.splitlines()
    if not lines or lines[0].strip() != "---":
        return fields
    for number, line in enumerate(lines[1:], 2):
        if line.strip() == "---":
            return fields
        if NOT_HEAD.match(line):
            raise Unreadable(f"its head block has no closing --- before line {number}")
        match = re.match(r"^([a-z_]+):\s*(.*)$", line)
        if match:
            fields[match.group(1)] = re.sub(r"\s+#.*$", "", match.group(2)).strip()
    raise Unreadable("its head block has no closing ---")


def went_to(scope: str) -> list[str]:
    """The records that a "- scope:" text says the work went to."""
    first = WENT_FIRST.match(scope)
    lists = [first.group(1)] if first else []
    for clause in scope.split(";"):
        for match in WENT.finditer(clause):
            if not NEGATED.search(clause[: match.start()]):
                lists.append(match.group(1))
    # A remark in parentheses explains a record; it is not a place.
    return [name for text in lists for name in IDS.findall(re.sub(r"\([^()]*\)", "", text))]


def parse(path: str, text: str) -> Record | None:
    """The record in a file, or None for a page that is not a record."""
    fields = header(text)
    ident = fields.get("id", "").strip("\"'")
    if not IDS.fullmatch(ident):
        if not RECORD_NAME.match(Path(path).name):
            return None
        raise Unreadable("it has no record id" if fields else "it has no head block")
    status = fields.get("status", "")
    if status not in STATUSES:
        raise Unreadable(f"its status is {status or 'missing'}, not a plain status word")
    successors = mentioned = IDS.findall(fields.get("superseded_by", ""))
    if status == "cancelled":
        for line in text.splitlines():
            if line.startswith("- scope:"):
                scope = line.removeprefix("- scope:")
                successors, mentioned = went_to(scope), IDS.findall(scope)
    unique = tuple(dict.fromkeys(name for name in successors if name != ident))
    others = tuple(
        name for name in dict.fromkeys(mentioned) if name != ident and name not in unique
    )
    return Record(ident, status, path, text, unique, others)


def is_old(record: Record) -> bool:
    if record.id.startswith("ADR-"):
        return record.status == "superseded" or bool(record.successors)
    return record.status == "cancelled"


def fate(record: Record) -> str:
    """What the old record itself says about where its work or rule went."""
    successors = ", ".join(record.successors)
    if record.id.startswith("ADR-"):
        if record.status == "superseded":
            return f"replaced by {successors or 'a decision it does not name'}"
        return (
            f"still {record.status}; its superseded_by names {successors}, "
            "please check which part still holds"
        )
    text = f"successor: {successors or 'none named'}"
    if record.mentioned:
        text += f"; named there, please check: {', '.join(record.mentioned)}"
    return text


def blocks(text: str) -> list[tuple[int, str]]:
    """Paragraphs, list items and table rows as (first line, joined text).

    The frontmatter, HTML comments, fenced code and headings are left out.
    """
    found: list[tuple[int, str]] = []
    start, parts = 0, []
    fence = comment = False
    lines = text.splitlines()
    skip_until = 0
    if lines and lines[0].strip() == "---":
        for number, line in enumerate(lines[1:], 2):
            if line.strip() == "---":
                skip_until = number
                break

    def close() -> None:
        nonlocal parts
        if parts:
            found.append((start, " ".join(parts)))
            parts = []

    for number, line in enumerate(lines, 1):
        if number <= skip_until:
            continue
        stripped = line.strip()
        if comment:
            comment = "-->" not in stripped
            continue
        if stripped.startswith(("```", "~~~")):
            close()
            fence = not fence
            continue
        if fence:
            continue
        if stripped.startswith("<!--"):
            close()
            comment = "-->" not in stripped
            continue
        if not stripped or stripped.startswith("#"):
            close()
            continue
        if ITEM.match(line) or stripped.startswith("|"):
            close()
        if not parts:
            start = number
        parts.append(stripped)
    close()
    return found


def live(sentence: str, target: str) -> bool:
    """Whether the sentence gives the target work to do or waits for it."""
    # An origin mention ("was TSK-1", "from TSK-1") hands nothing over.
    rest = re.sub(ORIGIN + re.escape(target) + r"\b", "", sentence, flags=re.IGNORECASE)
    name = re.escape(target) + r"\b"
    return bool(
        re.search(name + TAIL + DOES, rest, re.IGNORECASE)
        or re.search(GIVEN + LIST + name, rest, re.IGNORECASE)
    )


def scan(record: Record, old: dict[str, Record]) -> list[Finding]:
    """The sentences of one open record that name old work as if it were live."""
    found: list[Finding] = []
    for line, block in blocks(record.text):
        if NON_GOAL.search(block):
            continue
        for sentence in SENTENCE_END.split(block):
            if CLOSED.search(sentence):
                continue
            targets = tuple(
                target
                for target in dict.fromkeys(IDS.findall(sentence))
                if target in old and target != record.id and live(sentence, target)
            )
            if targets:
                found.append(Finding(record.path, line, targets, sentence))
    return found


def load(root: Path) -> tuple[list[Record], list[str]]:
    """The records, and one line for each file that could not be read."""
    records: list[Record] = []
    unread: list[str] = []
    for folder in FOLDERS:
        for path in sorted((root / folder).glob("*.md")):
            name = path.relative_to(root).as_posix()
            try:
                record = parse(name, path.read_text(encoding="utf-8"))
            except UnicodeDecodeError as error:
                unread.append(f"{name}: it is not UTF-8 (byte {error.start})")
            except OSError as error:
                unread.append(f"{name}: {error.strerror}")
            except Unreadable as error:
                unread.append(f"{name}: {error}")
            else:
                if record:
                    records.append(record)
    return records, unread


def old_records(records: list[Record]) -> dict[str, Record]:
    return {record.id: record for record in records if is_old(record)}


def report(records: list[Record]) -> list[Finding]:
    old = old_records(records)
    findings: list[Finding] = []
    for record in records:
        if record.id.startswith("TSK-") and record.status in OPEN:
            findings.extend(scan(record, old))
    return findings


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    options = parser.parse_args(argv)
    records, unread = load(options.root)
    if unread:
        files = "1 file was" if len(unread) == 1 else f"{len(unread)} files were"
        print(f"INCOMPLETE: {files} not read, so links in or to those records may be missing.")
        for line in unread:
            print(f"  {line}")
    if not records:
        print(f"record-links: no records under {options.root}", file=sys.stderr)
        return 2
    old = old_records(records)
    findings = report(records)
    for item in findings:
        named = "; ".join(f"{target} ({fate(old[target])})" for target in item.targets)
        print(f"{item.path}:{item.line}: {named}")
        print(f"  {item.sentence}")
    sources = len({item.path for item in findings})
    print(f"{len(findings)} sentences in {sources} open tasks. Read each one: "
          "docs/verification/record-links.md says how often this report errs."
          + (" It is incomplete: see its first lines." if unread else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
