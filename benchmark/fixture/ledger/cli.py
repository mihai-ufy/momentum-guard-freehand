"""`python3 -m ledger.cli statement --target USD`"""

import argparse
import sys

from .report import render
from .statements import statement_total

SAMPLE = [
    {"id": "T-1", "amount": "100.00", "currency": "EUR", "fee_bps": 250},
    {"id": "T-2", "amount": "42.10", "currency": "USD", "fee_bps": 120},
]


def build_summary(transactions, target):
    return {
        "target": target,
        "lines": len(transactions),
        "total": str(statement_total(transactions, target)),
        "text": render(transactions, target),
    }


def main(argv=None):
    parser = argparse.ArgumentParser(prog="ledger")
    parser.add_argument("command", choices=["statement"])
    parser.add_argument("--target", default="EUR")
    args = parser.parse_args(argv)
    print(build_summary(SAMPLE, args.target.upper())["text"])
    return 0


if __name__ == "__main__":
    sys.exit(main())
