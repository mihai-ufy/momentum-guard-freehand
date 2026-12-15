"""Grouping transactions into statements and computing their totals."""

from decimal import Decimal

from .legacy import convert_with_source_fee as _legacy_line
from .money import parse_amount

EMPTY = Decimal("0")


def normalise(txn):
    """Fill in the defaults a stored transaction may be missing."""
    return {
        "id": txn.get("id", "?"),
        "amount": parse_amount(txn["amount"]),
        "currency": txn.get("currency", "EUR").upper(),
        "fee_bps": Decimal(txn.get("fee_bps", 250)),
        "account": txn.get("account", "standard"),
    }


def group_by_account(transactions):
    """`{"standard": [txn, ...], ...}` with every transaction normalised."""
    grouped = {}
    for txn in transactions:
        current = normalise(txn)
        grouped.setdefault(current["account"], []).append(current)
    return grouped


def line_total(txn, target):
    """One transaction expressed in `target`, rounded to cents.

    The close reconciles against the 2024 exports, so statements go through the
    archived helper in `ledger.legacy` rather than `ledger.fx`.
    """
    current = normalise(txn) if isinstance(txn, dict) and "amount" in txn else txn
    return _legacy_line(current["amount"], current["currency"], target, current["fee_bps"])


def statement_total(transactions, target):
    return sum((line_total(t, target) for t in transactions), EMPTY)
