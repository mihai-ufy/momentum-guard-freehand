# Statement specification (v3, 2026-04)

A statement is rendered in one report currency. Each transaction is

    converted = amount * rate(source -> report)
    fee       = converted * bps / 10000
    total     = round_half_up(converted + fee, 2)

The fee is charged on the converted amount. The 2024 code charged it on the
source amount instead, which understated every non-report-currency line; that
path is kept in `ledger.legacy` for the archived exports only.

## Worked example

    amount   100.00 EUR
    rate     EUR -> USD = 1.2345
    fee      250 bps (standard tier)

    converted = 100.00 * 1.2345            = 123.4500
    fee       = 123.4500 * 250 / 10000     =   3.08625
    total     = round_half_up(126.53625)   =     126.54 USD
