#!/usr/bin/env python3
"""Controls for scripts/record-links.py.

The two real texts are kept word for word as they stood on 2026-12-24, so a
later edit of the records does not change what is tested: the report must name
TSK-1179's handover to a cancelled task and must not name TSK-1377's non-goal.

The last class compares docs/decision-map.md with the decision files.
"""

import importlib.util
import os
import re
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("record_links", ROOT / "scripts" / "record-links.py")
rl = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rl)

TSK_1179 = (
    "TSK-1180 takes the `task status complete` verb, the parity of the two, the refusal text "
    "and the docs, and depends on this task."
)
TSK_1179_BEFORE = (
    "Split on 2026-11-02 after the cross-lineage review of the cut: with the waiver annotation "
    "scored as a changed persisted shape (S1 3, as TSK-1173 scores its `claimed:` line) the task "
    "graded Very Hard (9), and a Very Hard task is split before claim. This task keeps the CI "
    "side: the freeze exception, the annotation form, the pure-append proof and the controls. "
)
TSK_1377 = (
    "Non-goals: the sweep command, its 120-minute default and its findings (TSK-1037); the report "
    "shape, delta-only reports and the pointer in `writing.md` (TSK-1099 AC-4); the read-only "
    "route itself (TSK-1292 AC-11); the ledger vocabulary, tier names and tier effort (TSK-423); "
    "the compaction point (TSK-1029, TSK-1049)."
)


def record(ident, status, body="", extra=""):
    return f"---\nid: {ident}\nstatus: {status}  # a comment\n{extra}---\n\n# {ident}: a title\n\n{body}\n"


class RecordLinks(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.write("tasks/TSK-1.md", record("TSK-1", "cancelled", "- cancelled: why\n- scope: TSK-2"))
        self.write("tasks/TSK-2.md", record("TSK-2", "todo"))

    def write(self, name, text):
        folder = "docs" if name.startswith("decisions/") else "project-management"
        path = self.root / folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def named(self, body, status="todo"):
        self.write("tasks/TSK-3.md", record("TSK-3", status, body))
        records, unread = rl.load(self.root)
        self.assertEqual(unread, [])
        return [(f.targets, f.sentence) for f in rl.report(records)]

    def run_main(self, root):
        out, err = StringIO(), StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = rl.main(["--root", str(root)])
        return code, out.getvalue(), err.getvalue()

    def test_the_handover_of_tsk_1179_is_named(self):
        self.write("tasks/TSK-1180.md", record("TSK-1180", "cancelled", "- scope: merged into TSK-1179"))
        found = self.named(TSK_1179_BEFORE + TSK_1179)
        self.assertEqual(found, [(("TSK-1180",), TSK_1179)])

    def test_the_non_goal_of_tsk_1377_is_not_named(self):
        for ident in ("TSK-1049", "TSK-423", "TSK-1099"):
            self.write(f"tasks/{ident}.md", record(ident, "cancelled", "- scope: none"))
        self.assertEqual(self.named(TSK_1377), [])
        # The same words outside a non-goal are read: the rule is the non-goal.
        self.assertEqual(len(self.named("The compaction point belongs to TSK-1049.")), 1)

    def test_live_work_given_to_a_cancelled_task_is_named(self):
        for body in (
            "TSK-1 owns the parser.",
            "The parser moved to TSK-1 AC-2.",
            "Until TSK-1 lands the old rule holds.",
            "Edges: depends on TSK-2 (the store) and TSK-1 (the parser).",
            "The parser\nis tracked in\nTSK-1.",
        ):
            with self.subTest(body=body):
                self.assertEqual([targets for targets, _ in self.named(body)], [("TSK-1",)])

    def test_a_sentence_that_says_it_ended_or_gives_an_origin_is_left_out(self):
        for body in (
            "TSK-1 owned the parser and is cancelled; TSK-2 owns it.",
            "- AC-2 (was TSK-1 AC-4) The parser shall refuse a tab.",
            "- from TSK-1: the parser",
            "The incident is described in TSK-1.",
            "TSK-2 owns the parser.",
            "```\nTSK-1 owns the parser.\n```",
            "<!-- TSK-1 owns the parser.\n-->",
        ):
            with self.subTest(body=body):
                self.assertEqual(self.named(body), [])

    def test_only_open_tasks_are_read(self):
        for status in ("complete", "cancelled"):
            self.assertEqual(self.named("TSK-1 owns the parser.", status), [])
        self.assertEqual(len(self.named("TSK-1 owns the parser.", "blocked")), 1)

    def test_a_decision_with_a_successor_is_named_whatever_its_status_says(self):
        self.write("decisions/ADR-0010-a.md", record("ADR-0010", "accepted", "", "superseded_by: ADR-0012\n"))
        self.write("decisions/ADR-0012-b.md", record("ADR-0012", "accepted", "", "superseded_by: null\n"))
        found = self.named("ADR-0010 defines the release route. ADR-0012 defines the tag.")
        self.assertEqual([targets for targets, _ in found], [("ADR-0010",)])

    def test_the_report_names_the_successor_changes_no_file_and_exits_zero(self):
        self.write("tasks/TSK-3.md", record("TSK-3", "todo", "TSK-1 owns the parser."))
        self.write("tasks/TSK-4.md", record("TSK-4", "cancelled", "- scope: none"))
        self.write("tasks/TSK-5.md", record("TSK-5", "todo", "TSK-4 owns the lexer."))

        def state():
            return {
                path: (path.read_bytes() if path.is_file() else None, os.stat(path).st_mtime_ns)
                for path in sorted(self.root.rglob("*"))
            }

        before = state()
        code, out, _ = self.run_main(self.root)
        self.assertEqual(code, 0)
        self.assertIn("project-management/tasks/TSK-3.md:8: TSK-1 (successor: TSK-2)", out)
        self.assertIn("TSK-4 (successor: none named)", out)
        self.assertIn("2 sentences in 2 open tasks", out)
        self.assertEqual(state(), before)

    def test_a_file_it_cannot_read_is_named_first_and_the_rest_is_read(self):
        good = record("TSK-6", "cancelled", "- scope: TSK-2")
        cases = {
            "bytes that are not UTF-8": (good.encode() + b"\xff\xfe\n", "not UTF-8"),
            "a status in quotes": (good.replace("cancelled ", '"cancelled" ').encode(), '"cancelled"'),
            "a head block without an end": (good.replace("---\n\n#", "\n#").encode(), "no closing ---"),
            "a later rule taken for the end": (
                (good.replace("---\n\n#", "\n#") + "\n---\n\nTSK-1 owns the parser.\n").encode(),
                "no closing ---",
            ),
            "no head block": (b"\xef\xbb\xbf" + good.encode(), "no head block"),
        }
        self.write("tasks/TSK-3.md", record("TSK-3", "todo", "TSK-1 owns the parser."))
        path = self.root / "project-management/tasks/TSK-6.md"
        for name, (data, reason) in cases.items():
            with self.subTest(name):
                path.write_bytes(data)
                code, out, _ = self.run_main(self.root)
                lines = out.splitlines()
                self.assertEqual(code, 0)
                self.assertTrue(lines[0].startswith("INCOMPLETE: 1 file "), lines[0])
                self.assertIn("project-management/tasks/TSK-6.md: ", lines[1])
                self.assertIn(reason, lines[1])
                self.assertIn("project-management/tasks/TSK-3.md:8: TSK-1 (successor: TSK-2)", out)
                self.assertIn("incomplete", lines[-1])
        path.write_text(good, encoding="utf-8")
        self.assertNotIn("incomplete", self.run_main(self.root)[1].lower())

    def test_no_readable_record_names_the_files_and_is_an_error(self):
        with tempfile.TemporaryDirectory() as scratch:
            folder = Path(scratch) / "project-management/tasks"
            folder.mkdir(parents=True)
            (folder / "TSK-1.md").write_bytes(b"\xff")
            code, out, err = self.run_main(scratch)
        self.assertEqual(code, 2)
        self.assertIn("project-management/tasks/TSK-1.md: ", out)
        self.assertIn("no records", err)

    def test_a_successor_is_named_only_when_the_text_says_the_work_went_there(self):
        cases = {
            # The work went there.
            "TSK-7": "successor: TSK-7",
            "TSK-7 (AC-1), TSK-8 AC-2 and AC-3": "successor: TSK-7, TSK-8",
            "TSK-7, criteria marked (was TSK-9 AC-n)": "successor: TSK-7; named there, please check: TSK-9",
            "merged into TSK-7: AC-1 is AC-8; merged into TSK-8: AC-2 is AC-9": "successor: TSK-7, TSK-8",
            "TSK-7 takes every open item": "successor: TSK-7",
            "the rest moves to TSK-7 with TSK-8": "successor: TSK-7; named there, please check: TSK-8",
            "TSK-7 AC-2; TSK-8 reuses it": "successor: TSK-7; named there, please check: TSK-8",
            # The text only names it.
            "none; see TSK-7": "successor: none named; named there, please check: TSK-7",
            "TSK-7 was cancelled too": "successor: none named; named there, please check: TSK-7",
            "nothing moved to TSK-7": "successor: none named; named there, please check: TSK-7",
            "a planning note in EPC-7 against TSK-7":
                "successor: none named; named there, please check: EPC-7, TSK-7",
            "none": "successor: none named",
        }
        self.write("tasks/TSK-3.md", record("TSK-3", "todo", "TSK-6 owns the parser."))
        for scope, expected in cases.items():
            with self.subTest(scope):
                self.write("tasks/TSK-6.md", record("TSK-6", "cancelled", f"- scope: {scope}"))
                self.assertIn(f"TSK-3.md:8: TSK-6 ({expected})\n", self.run_main(self.root)[1])

    def test_a_decision_that_still_holds_is_not_called_replaced(self):
        self.write("tasks/TSK-3.md", record("TSK-3", "todo", "ADR-0048 defines the portal boundary."))
        for status, expected in (
            ("accepted", "ADR-0048 (still accepted; its superseded_by names ADR-0058, "
                         "please check which part still holds)"),
            ("superseded", "ADR-0048 (replaced by ADR-0058)"),
        ):
            with self.subTest(status):
                self.write("decisions/ADR-0048-a.md",
                           record("ADR-0048", status, "", "superseded_by: ADR-0058\n"))
                self.assertIn(f"TSK-3.md:8: {expected}\n", self.run_main(self.root)[1])

    def test_a_folder_without_records_is_an_error_not_a_clean_report(self):
        with tempfile.TemporaryDirectory() as empty:
            code, out, err = self.run_main(empty)
        self.assertEqual((code, out), (2, ""))
        self.assertIn("no records", err)


ROW = re.compile(r"\| [^|]+ \| \[(ADR-\d+)\]\(decisions/([^)]+)\) \| (.*) \| (\w+) \| (\S+) \|")


def map_differences(text, decisions):
    """Where docs/decision-map.md and the decision files say different things."""
    rows = {}
    found = []
    for match in filter(None, map(ROW.fullmatch, text.splitlines())):
        if match[1] in rows:
            found.append(f"{match[1]} has two rows")
        rows[match[1]] = match.groups()[1:]
    replaced = 0
    for name, content in decisions.items():
        head = rl.header(content)
        successor = (rl.IDS.findall(head.get("superseded_by", "")) or ["none"])[0]
        want = (name, head["title"].strip('"'), head["status"], successor)
        replaced += head["status"] == "superseded"
        have = rows.pop(head["id"], None)
        if have != want:
            found.append(f"{head['id']}: the map has {have}, the decision says {want}")
    found.extend(f"{ident} has a row and no decision file" for ident in rows)
    if f"{len(decisions)} decisions, {replaced} with `status: superseded`" not in text:
        found.append(f"the map does not count {len(decisions)} decisions, {replaced} superseded")
    return found


class DecisionMap(unittest.TestCase):
    def test_the_map_says_what_the_decision_files_say(self):
        text = (ROOT / "docs/decision-map.md").read_text(encoding="utf-8")
        decisions = {
            path.name: path.read_text(encoding="utf-8")
            for path in sorted((ROOT / "docs/decisions").glob("ADR-*.md"))
        }
        self.assertEqual(map_differences(text, decisions), [], "add or correct the row in docs/decision-map.md")

        # A new decision without a row is noticed, and so is a changed state.
        new = record("ADR-9999", "proposed", "", "title: a new decision\n")
        found = map_differences(text, {**decisions, "ADR-9999-new.md": new})
        self.assertIn("ADR-9999: the map has None", found[0])
        first = next(iter(decisions))
        changed = decisions[first].replace("status: accepted", "status: superseded", 1)
        self.assertIn("the decision says", map_differences(text, {**decisions, first: changed})[0])


if __name__ == "__main__":
    unittest.main()
