"""The FX rate table.

Rates are units of the target currency per one unit of the source currency,
frozen for the close at 2026-11-30. Anything missing from the table is an
error rather than a silent 1.0: a missing rate is a data problem, not a
zero-rate transaction.
"""

from decimal import Decimal

AS_OF = "2026-11-30"

RATES = {
    ("EUR", "USD"): Decimal("1.2345"),
    ("EUR", "GBP"): Decimal("0.8612"),
    ("USD", "EUR"): Decimal("0.8101"),
    ("GBP", "USD"): Decimal("1.4360"),
    ("GBP", "EUR"): Decimal("1.1612"),
    ("USD", "GBP"): Decimal("0.6964"),
    ("CHF", "EUR"): Decimal("0.9715"),
    ("EUR", "CHF"): Decimal("1.0293"),
}


def rate_between(source, target, table=None):
    """Rate from `source` to `target`; 1 for identical currencies."""
    source = source.upper()
    target = target.upper()
    if source == target:
        return Decimal(1)
    table = table or RATES
    try:
        return table[(source, target)]
    except KeyError:
        raise KeyError("no rate for %s -> %s as of %s" % (source, target, AS_OF)) from None


def known_currencies(table=None):
    table = table or RATES
    found = set()
    for source, target in table:
        found.add(source)
        found.add(target)
    return sorted(found)
