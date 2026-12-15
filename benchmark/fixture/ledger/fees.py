"""Service-fee tiers.

The tier is a property of the account, never of the transaction currency: a
priority account pays the same basis points in every currency.
"""

from decimal import Decimal

BPS_PER_UNIT = Decimal("10000")

TIERS = {
    "standard": Decimal("250"),
    "priority": Decimal("120"),
    "internal": Decimal("0"),
}

DEFAULT_TIER = "standard"


def fee_bps(tier=None):
    """Basis points for `tier`; unknown tiers fall back to `standard`."""
    return TIERS.get((tier or DEFAULT_TIER).lower(), TIERS[DEFAULT_TIER])


def tier_names():
    return sorted(TIERS)
