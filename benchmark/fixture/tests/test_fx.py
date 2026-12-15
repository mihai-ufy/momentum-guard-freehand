import unittest
from decimal import Decimal

from ledger.fx import convert, convert_transaction, convert_without_fee, fee_on

SPEC = {  # docs/spec.md
    "amount": Decimal("100.00"),
    "source": "EUR",
    "target": "USD",
    "bps": 250,
    "converted": Decimal("123.4500"),
    "fee": Decimal("3.086250"),
    "total": Decimal("126.54"),
}


class Convert(unittest.TestCase):
    def test_conversion_matches_the_rate(self):
        self.assertEqual(convert(SPEC["amount"], "EUR", "USD"), SPEC["converted"])

    def test_same_currency_conversion(self):
        self.assertEqual(convert(Decimal("42.10"), "EUR", "EUR"), Decimal("42.10"))

    def test_conversion_without_fee(self):
        self.assertEqual(convert_without_fee(SPEC["amount"], "EUR", "USD"), Decimal("123.45"))


class Fee(unittest.TestCase):
    def test_fee_is_charged_on_the_converted_amount(self):
        self.assertEqual(fee_on(SPEC["converted"], SPEC["bps"]), SPEC["fee"])


class ConvertTransaction(unittest.TestCase):
    def test_spec_example(self):
        self.assertEqual(
            convert_transaction(
                SPEC["amount"], SPEC["source"], SPEC["target"], SPEC["bps"]
            ),
            SPEC["total"],
        )

    def test_zero_fee(self):
        self.assertEqual(
            convert_transaction(Decimal("10.00"), "EUR", "USD", 0), Decimal("12.35")
        )


if __name__ == "__main__":
    unittest.main()
