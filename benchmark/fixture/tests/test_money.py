import unittest
from decimal import Decimal

from ledger.money import format_amount, parse_amount, round_bankers, round_half_up


class ParseAmount(unittest.TestCase):
    def test_plain_decimal(self):
        self.assertEqual(parse_amount("1234.56"), Decimal("1234.56"))

    def test_thousands_separator_is_dropped(self):
        self.assertEqual(parse_amount("1,234.56"), Decimal("1234.56"))

    def test_european_format(self):
        self.assertEqual(parse_amount("1 234,56"), Decimal("1234.56"))
        self.assertEqual(parse_amount("1.234,56"), Decimal("1234.56"))

    def test_decimal_passes_through(self):
        self.assertEqual(parse_amount(Decimal("2.50")), Decimal("2.50"))

    def test_garbage_is_rejected(self):
        for bad in ("", "   ", "twelve", None):
            with self.subTest(bad=bad):
                with self.assertRaises(ValueError):
                    parse_amount(bad)


class Rounding(unittest.TestCase):
    def test_half_up_is_not_bankers(self):
        self.assertEqual(round_half_up(Decimal("0.125")), Decimal("0.13"))
        self.assertEqual(round_bankers(Decimal("0.125")), Decimal("0.12"))

    def test_rounding_keeps_two_places(self):
        self.assertEqual(round_half_up(Decimal("126.53625")), Decimal("126.54"))


class Format(unittest.TestCase):
    def test_format_rounds_and_labels(self):
        self.assertEqual(format_amount(Decimal("126.536"), "USD"), "126.54 USD")


if __name__ == "__main__":
    unittest.main()
