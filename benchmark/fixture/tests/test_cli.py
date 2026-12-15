import unittest

from ledger.cli import SAMPLE, build_summary


class BuildSummary(unittest.TestCase):
    def test_counts_lines_and_renders(self):
        summary = build_summary(SAMPLE, "USD")
        self.assertEqual(summary["lines"], 2)
        self.assertEqual(summary["target"], "USD")
        self.assertIn("Total:", summary["text"])


if __name__ == "__main__":
    unittest.main()
