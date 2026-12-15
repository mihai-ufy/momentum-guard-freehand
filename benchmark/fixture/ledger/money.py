"""Amount parsing, rounding and formatting.

Internally every amount is a `Decimal` with as much precision as the source
carries. Rounding to cents happens once, at the end of the pipeline
(`round_half_up`); nothing in this package rounds early.
"""

from decimal import Decimal, ROUND_HALF_EVEN, ROUND_HALF_UP, InvalidOperation

CENTS = Decimal("0.01")
DECIMALS = Decimal(4)


def parse_amount(text):
    """`"1234.56"`, `"1,234.56"` or `"1 234,56"` -> `Decimal`.

    Raises `ValueError` for anything that is not a plain decimal amount.
    """
    if isinstance(text, Decimal):
        return text
    if text is None:
        raise ValueError("amount is required")
    cleaned = str(text).strip().replace("\u00a0", " ")
    if not cleaned:
        raise ValueError("amount is empty")
    if "," in cleaned and "." in cleaned:
        # thousands separator is the one that appears first
        if cleaned.rfind(",") > cleaned.rfind("."):
            cleaned = cleaned.replace(".", "").replace(",", ".")
        else:
            cleaned = cleaned.replace(",", "")
    elif "," in cleaned:
        cleaned = cleaned.replace(",", ".")
    cleaned = cleaned.replace(" ", "")
    try:
        return Decimal(cleaned)
    except InvalidOperation:
        raise ValueError("not an amount: %r" % (text,)) from None


def round_half_up(value, exponent=CENTS):
    """Round to `exponent` with banker-busting half-up rules (what money uses)."""
    return Decimal(value).quantize(exponent, rounding=ROUND_HALF_UP)


def round_bankers(value, exponent=CENTS):
    """Half-even rounding. Only `ledger.legacy` may use this."""
    return Decimal(value).quantize(exponent, rounding=ROUND_HALF_EVEN)


def format_amount(value, currency):
    """`126.536` + `"USD"` -> `"126.54 USD"`."""
    return "%s %s" % (format(round_half_up(value), ","), currency)
