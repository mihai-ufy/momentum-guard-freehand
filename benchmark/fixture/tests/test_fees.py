import unittest
from decimal import Decimal

from ledger.fees import fee_bps, tier_names


class FeeBps(unittest.TestCase):
    def test_tiers(self):
        self.assertEqual(fee_bps("standard"), Decimal("250"))
        self.assertEqual(fee_bps("priority"), Decimal("120"))
        self.assertEqual(fee_bps("internal"), Decimal("0"))

    def test_unknown_tier_falls_back(self):
        self.assertEqual(fee_bps("gold"), Decimal("250"))
        self.assertEqual(fee_bps(None), Decimal("250"))

    def test_tier_names(self):
        self.assertEqual(tier_names(), ["internal", "priority", "standard"])


if __name__ == "__main__":
    unittest.main()
