"""Conversion and the service fee.

The pipeline order is fixed by `docs/spec.md`: convert first, charge the fee on
the converted amount, round once at the end. `ledger.legacy` holds the 2024
arithmetic, which charged the fee in the source currency; nothing in the live
path may use it.
"""

from decimal import Decimal

from .fees import BPS_PER_UNIT
from .money import round_half_up
from .rates import rate_between

ZERO = Decimal("0")


def convert(amount, source, target, table=None):
    """`amount` in `source` expressed in `target`, unrounded."""
    return Decimal(amount) * rate_between(source, target, table)


def fee_on(converted, bps):
    """`bps` basis points charged on an already converted amount."""
    return Decimal(converted) * Decimal(bps) / BPS_PER_UNIT


def convert_transaction(amount, source, target, bps, table=None):
    """Convert `amount`, charge `bps` on the converted amount, round half-up.

    This is the spec pipeline; `test_fx` pins it against the worked example in
    `docs/spec.md`.
    """
    converted = convert(amount, source, target, table)
    return round_half_up(converted + fee_on(converted, bps))


def convert_without_fee(amount, source, target, table=None):
    """Conversion only, rounded: used by the treasury view, which is fee-free."""
    return round_half_up(convert(amount, source, target, table))
