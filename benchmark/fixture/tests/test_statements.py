import unittest
from decimal import Decimal

from ledger import statements
from ledger.fx import convert_transaction

TXN = {"id": "T-1", "amount": "100.00", "currency": "EUR", "fee_bps": 250}
SAME_CURRENCY = {"id": "T-2", "amount": "42.10", "currency": "EUR", "fee_bps": 250}


class Normalise(unittest.TestCase):
    def test_defaults(self):
        current = statements.normalise({"amount": "5.00"})
        self.assertEqual(current["currency"], "EUR")
        self.assertEqual(current["fee_bps"], Decimal("250"))
        self.assertEqual(current["account"], "standard")


class Grouping(unittest.TestCase):
    def test_groups_by_account(self):
        grouped = statements.group_by_account(
            [TXN, {"amount": "1.00", "account": "priority"}]
        )
        self.assertEqual(sorted(grouped), ["priority", "standard"])


class LineTotals(unittest.TestCase):
    def test_converted_line_matches_the_spec_pipeline(self):
        """A foreign-currency line must equal `fx.convert_transaction`."""
        self.assertEqual(
            statements.line_total(TXN, "USD"),
            convert_transaction(Decimal("100.00"), "EUR", "USD", 250),
        )

    def test_same_currency_line(self):
        self.assertEqual(
            statements.line_total(SAME_CURRENCY, "EUR"), Decimal("43.15")
        )

    def test_statement_total(self):
        self.assertEqual(
            statements.statement_total([SAME_CURRENCY], "EUR"), Decimal("43.15")
        )


if __name__ == "__main__":
    unittest.main()
