#!/usr/bin/env python3
"""Design Systems v7.2 contrast, brand-distance, and custom theme contract tests."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
KIT_DIR = ROOT / "assets/base/agents/skills/cf-present/resources/design-system"
VALIDATOR = KIT_DIR / "validate_theme_and_contrast.py"
TOKENS_V72 = KIT_DIR / "tokens-v7.2.json"
CONTRACT_V72 = KIT_DIR / "theme-contract-v7.2.json"
EXAMPLE_THEME = KIT_DIR / "example-project-theme.json"
KIT_TOKENS = KIT_DIR / "tokens.json"

V72_FILES = (
    "tokens-v7.2.json",
    "theme-contract-v7.2.json",
    "example-project-theme.json",
    "validate_theme_and_contrast.py",
)

MIRROR_ROOTS = (
    "assets/base/agents/skills/cf-present/resources/design-system",
    "assets/base/agents/skills/cf-docs-portal/resources/design-system",
    ".agents/skills/cf-present/resources/design-system",
    ".agents/skills/cf-docs-portal/resources/design-system",
    ".claude/skills/cf-present/resources/design-system",
    ".claude/skills/cf-docs-portal/resources/design-system",
    ".codeflow/.baseline/.agents/skills/cf-present/resources/design-system",
    ".codeflow/.baseline/.agents/skills/cf-docs-portal/resources/design-system",
    ".codeflow/.baseline/.claude/skills/cf-present/resources/design-system",
    ".codeflow/.baseline/.claude/skills/cf-docs-portal/resources/design-system",
)


def run_validator(
    theme_path: Path,
    json_out: Path | None = None,
    contract_path: Path = CONTRACT_V72,
) -> subprocess.CompletedProcess[str]:
    cmd = [
        sys.executable,
        "-B",
        str(VALIDATOR),
        "--tokens",
        str(TOKENS_V72),
        "--contract",
        str(contract_path),
        "--theme",
        str(theme_path),
    ]
    if json_out is not None:
        cmd.extend(["--json", str(json_out)])
    return subprocess.run(cmd, capture_output=True, text=True, check=False)


class DesignV72ContractTests(unittest.TestCase):
    def test_vendored_v72_tokens_and_example_theme_pass_with_zero_failures(self):
        with tempfile.TemporaryDirectory() as tmp:
            report_path = Path(tmp) / "report.json"
            result = run_validator(EXAMPLE_THEME, report_path)
            self.assertEqual(
                result.returncode,
                0,
                f"validator failed:\n{result.stdout}\n{result.stderr}",
            )
            self.assertIn("RESULT: PASS (0 failed checks)", result.stdout)
            report = json.loads(report_path.read_text(encoding="utf-8"))
            self.assertEqual(report["result"], "PASS")
            self.assertEqual(report["failures"], [])
            contrast = report["contrast"]
            self.assertEqual(contrast["default_contract"], [0, 266])
            self.assertEqual(contrast["default_added"], [0, 22])
            self.assertEqual(contrast["optional"], [0, 3192])
            self.assertEqual(contrast["all"], [0, 3480])
            self.assertEqual(report["theme"]["fails"], 0)
            self.assertEqual(report["theme"]["checks"], 288)
            darkest = report["brand"]["darkest_green"]
            self.assertEqual(darkest["after"], "#07312e")
            self.assertGreaterEqual(darkest["nearest_after"][1], 0.105)

    def test_invalid_themes_fail_closed(self):
        base = json.loads(EXAMPLE_THEME.read_text(encoding="utf-8"))
        cases = [
            (
                "low-contrast-text",
                lambda t: t["light"].update({"accent": "#d0d0d0", "accent-ink": "#d0d0d0"}),
                "Contrast with the theme applied",
            ),
            (
                "low-contrast-border-control",
                lambda t: (
                    t["light"].update({"border-control": "#e0e0e0"}),
                    t["dark"].update({"border-control": "#262626"}),
                ),
                "Contrast with the theme applied",
            ),
            (
                "fleet-brand-green-floor-violation",
                lambda t: (
                    t.update({"kind": "fleet"}),
                    t["light"].update({"accent-strong": "#0e5e58"}),
                ),
                "Fleet theme: each colour it sets is 0.105 or more",
            ),
            (
                "missing-dark-parity",
                lambda t: t["dark"].pop("accent-strong"),
                "Parity:",
            ),
            (
                "fixed-token-override",
                lambda t: t.update({"radii": {"gap-section": "20px"}}),
                "No fixed token is set",
            ),
            (
                "missing-required-key",
                lambda t: t.pop("contract"),
                "Every required key is present",
            ),
            (
                "wrong-contract-value",
                lambda t: t.update({"contract": "theme-contract-v999.json"}),
                "Theme file declares contract theme-contract-v7.2.json",
            ),
            (
                "null-contract-value",
                lambda t: t.update({"contract": None}),
                "Theme file declares contract theme-contract-v7.2.json",
            ),
            (
                "empty-contract-value",
                lambda t: t.update({"contract": ""}),
                "Theme file declares contract theme-contract-v7.2.json",
            ),
            (
                "unknown-top-level-key",
                lambda t: t.update({"extra": {}}),
                "No unknown top-level key",
            ),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            for name, mutate, expected_message in cases:
                with self.subTest(case=name):
                    theme = json.loads(json.dumps(base))
                    mutate(theme)
                    theme_path = Path(tmp) / f"{name}.json"
                    theme_path.write_text(json.dumps(theme, indent=2), encoding="utf-8")
                    result = run_validator(theme_path)
                    self.assertNotEqual(
                        result.returncode,
                        0,
                        f"{name} unexpectedly passed:\n{result.stdout}",
                    )
                    self.assertIn("RESULT: FAIL", result.stdout)
                    self.assertIn(expected_message, result.stdout)

    def test_css_html_delimiters_rejected_in_name_id_and_typefaces(self):
        base = json.loads(EXAMPLE_THEME.read_text(encoding="utf-8"))
        delimiters = ("/*", "*/", ";", "{", "}", "<", ">", "\r", "\n", "\0", "\\")
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            contract_with_id = json.loads(CONTRACT_V72.read_text(encoding="utf-8"))
            contract_with_id["theme_file"]["optional"] = [
                *contract_with_id["theme_file"]["optional"],
                "id",
            ]
            contract_with_id_path = tmp_path / "contract-with-id.json"
            contract_with_id_path.write_text(
                json.dumps(contract_with_id, indent=2), encoding="utf-8"
            )

            for idx, delim in enumerate(delimiters):
                with self.subTest(field="name", delimiter=repr(delim)):
                    theme = json.loads(json.dumps(base))
                    theme["name"] = f"Heather{delim}Theme"
                    theme_path = tmp_path / f"bad-name-{idx}.json"
                    theme_path.write_text(json.dumps(theme, indent=2), encoding="utf-8")
                    result = run_validator(theme_path)
                    self.assertNotEqual(result.returncode, 0, result.stdout)
                    self.assertIn("RESULT: FAIL", result.stdout)
                    self.assertIn(
                        "Theme name is a non-empty string free of CSS/HTML delimiters",
                        result.stdout,
                    )

                with self.subTest(field="id", delimiter=repr(delim)):
                    theme = json.loads(json.dumps(base))
                    theme["id"] = f"heather{delim}id"
                    theme_path = tmp_path / f"bad-id-{idx}.json"
                    theme_path.write_text(json.dumps(theme, indent=2), encoding="utf-8")
                    result = run_validator(theme_path, contract_path=contract_with_id_path)
                    self.assertNotEqual(result.returncode, 0, result.stdout)
                    self.assertIn("RESULT: FAIL", result.stdout)
                    self.assertIn(
                        "Theme id is a non-empty string free of CSS/HTML delimiters",
                        result.stdout,
                    )

                with self.subTest(field="typefaces", delimiter=repr(delim)):
                    theme = json.loads(json.dumps(base))
                    theme["typefaces"]["font-display"] = f"Georgia{delim}x, serif"
                    theme_path = tmp_path / f"bad-face-{idx}.json"
                    theme_path.write_text(json.dumps(theme, indent=2), encoding="utf-8")
                    result = run_validator(theme_path)
                    self.assertNotEqual(result.returncode, 0, result.stdout)
                    self.assertIn("RESULT: FAIL", result.stdout)
                    self.assertIn(
                        "Every typeface value is free of CSS/HTML delimiters",
                        result.stdout,
                    )

    def test_generated_kit_tokens_carry_v72_default_look_values(self):
        v72 = json.loads(TOKENS_V72.read_text(encoding="utf-8"))
        kit = json.loads(KIT_TOKENS.read_text(encoding="utf-8"))
        light = kit["graphite-light"]
        dark = kit["graphite-dark"]
        for role in (
            "border-control",
            "fig-line-soft",
            "positive",
            "warning",
            "fig-warn",
            "accent-strong",
            "accent",
        ):
            self.assertEqual(
                light[role],
                v72["default_look"]["light"][role],
                f"graphite-light.{role} drifted from v7.2",
            )
        for role in ("border-control", "fig-line-soft", "accent", "accent-strong"):
            self.assertEqual(
                dark[role],
                v72["default_look"]["dark"][role],
                f"graphite-dark.{role} drifted from v7.2",
            )

    def test_v72_files_are_byte_identical_across_all_mirrors(self):
        for filename in V72_FILES:
            canonical = (KIT_DIR / filename).read_bytes()
            for mirror in MIRROR_ROOTS:
                copy_path = ROOT / mirror / filename
                with self.subTest(file=filename, mirror=mirror):
                    self.assertTrue(copy_path.is_file(), f"missing {copy_path}")
                    self.assertEqual(copy_path.read_bytes(), canonical, f"drift in {copy_path}")


if __name__ == "__main__":
    unittest.main()
