"""Archived 2024 arithmetic. Kept for the exported yearly archives.

Do not call this from the live pipeline: it charged the service fee on the
source amount and rounded half-even, both of which the 2026 spec changed.
See `docs/spec.md`.
"""

from decimal import Decimal

from .fees import BPS_PER_UNIT
from .money import round_bankers
from .rates import rate_between


def convert_with_source_fee(amount, source, target, bps, table=None):
    """2024 behaviour: fee in the source currency, half-even rounding."""
    converted = Decimal(amount) * rate_between(source, target, table)
    fee = Decimal(amount) * Decimal(bps) / BPS_PER_UNIT
    return round_bankers(converted + fee)


def archive_total(amounts, source, target, bps, table=None):
    return sum(
        (convert_with_source_fee(a, source, target, bps, table) for a in amounts),
        Decimal("0"),
    )
