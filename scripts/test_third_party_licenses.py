"""Tests for the About license-display policy (no registry or network needed)."""
import importlib.util
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "licenses", Path(__file__).with_name("third-party-licenses.py")
)
licenses = importlib.util.module_from_spec(spec)
spec.loader.exec_module(licenses)


class DisplayLicenseTest(unittest.TestCase):
    def test_prefers_matching_original_text_over_reference(self):
        self.assertEqual(licenses.pick_license("MIT OR Apache-2.0", {"Apache-2.0"}), "Apache-2.0")

    def test_consistent_choice_when_both_alternatives_available(self):
        for expression in ("MIT OR Apache-2.0", "Apache-2.0 OR MIT"):
            self.assertEqual(licenses.pick_license(expression, {"MIT", "Apache-2.0"}), "MIT")

    def test_preserves_required_terms_and_exception(self):
        self.assertEqual(
            licenses.pick_license("(Apache-2.0 OR MIT) AND Unicode-3.0", {"MIT", "Unicode-3.0"}),
            "MIT AND Unicode-3.0",
        )
        self.assertEqual(
            licenses.pick_license("Apache-2.0 WITH LLVM-exception OR MIT", {"Apache-2.0", "LLVM-exception"}),
            "Apache-2.0 WITH LLVM-exception",
        )

    def test_rejects_unknown_selected_license_or_exception(self):
        for expression in ("Made-Up-License", "MIT AND Made-Up-License",
                           "Apache-2.0 WITH Unknown-exception"):
            with self.subTest(expression=expression), self.assertRaises(ValueError):
                licenses.validate_selection(expression)
        licenses.validate_selection("Apache-2.0 WITH LLVM-exception AND MIT")
        licenses.validate_selection("MPL-2.0")

    def test_rejects_non_spdx_syntax(self):
        for expression in ("MIT OR", "(MIT AND Apache-2.0", "MIT | Apache-2.0", "MIT PLUS Apache-2.0"):
            with self.subTest(expression=expression), self.assertRaises(ValueError):
                licenses.pick_license(expression, set())


if __name__ == "__main__":
    unittest.main()
