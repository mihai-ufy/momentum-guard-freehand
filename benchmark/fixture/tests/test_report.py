import unittest

from ledger.report import render
from ledger.statements import statement_total

SAMPLE = [
    {"id": "T-1", "amount": "100.00", "currency": "EUR", "fee_bps": 250},
    {"id": "T-2", "amount": "42.10", "currency": "USD", "fee_bps": 120},
]


class Render(unittest.TestCase):
    def test_one_line_per_transaction_plus_header_and_total(self):
        text = render(SAMPLE, "USD", title="Close")
        lines = text.split("\n")
        self.assertEqual(len(lines), len(SAMPLE) + 3)
        self.assertTrue(lines[0].startswith("Close (USD)"))
        self.assertTrue(lines[-1].startswith("Total:"))

    def test_total_agrees_with_the_statements_module(self):
        text = render(SAMPLE, "USD")
        self.assertIn(str(statement_total(SAMPLE, "USD")), text)


if __name__ == "__main__":
    unittest.main()
