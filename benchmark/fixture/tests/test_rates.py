import unittest
from decimal import Decimal

from ledger.rates import known_currencies, rate_between


class RateBetween(unittest.TestCase):
    def test_same_currency_is_one(self):
        self.assertEqual(rate_between("EUR", "EUR"), Decimal(1))

    def test_lookup_is_case_insensitive(self):
        self.assertEqual(rate_between("eur", "usd"), Decimal("1.2345"))

    def test_missing_pair_raises(self):
        with self.assertRaises(KeyError):
            rate_between("EUR", "JPY")


class KnownCurrencies(unittest.TestCase):
    def test_table_currencies(self):
        self.assertEqual(known_currencies(), ["CHF", "EUR", "GBP", "USD"])


if __name__ == "__main__":
    unittest.main()
