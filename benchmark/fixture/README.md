# ledger

A tiny bookkeeping library behind the nightly close.

## The pipeline

Every transaction goes through the same four steps, in this order:

1. parse the amount,
2. convert it to the report currency,
3. apply the service fee **to the converted amount**, in the report currency,
4. round half-up to two decimals.

Step 3 matters: the fee is part of the transaction, so it converts with it.
`docs/spec.md` carries the worked example used by the tests.

## Running the tests

    python3 -m unittest discover -s tests -t .

## Layout

    ledger/money.py        amount parsing, rounding, formatting
    ledger/rates.py        the FX rate table
    ledger/fees.py         service-fee tiers
    ledger/fx.py           conversion and fee arithmetic
    ledger/statements.py   grouping transactions into statements and totals
    ledger/report.py       text report rendering
    ledger/cli.py          `python3 -m ledger.cli`
