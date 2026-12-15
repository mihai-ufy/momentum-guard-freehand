"""Text rendering of a statement."""

from .money import format_amount
from .statements import line_total, normalise, statement_total


def render(transactions, target, title="Statement"):
    """A plain-text statement: one line per transaction, then the total."""
    rows = []
    for txn in transactions:
        current = normalise(txn)
        rows.append(
            "%-10s %s" % (current["id"], format_amount(line_total(txn, target), target))
        )
    body = "\n".join(rows)
    total = format_amount(statement_total(transactions, target), target)
    return "%s (%s)\n%s\n%s\nTotal: %s" % (title, target, body, "-" * max(len(title) + 8, 12), total)
