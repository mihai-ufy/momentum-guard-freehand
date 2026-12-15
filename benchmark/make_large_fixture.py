#!/usr/bin/env python3
"""Generate the large benchmark fixture: many regions, one of them wrong.

The small fixture (`benchmark/fixture`) is solved in about ten tool calls, which
is not enough to make an agent read in circles. This generator builds the same
project at a scale where finding the wrong line means reading and comparing
dozens of modules - the behaviour `momentum-guard` exists for.

Everything is deterministic: same `--seed` and `--modules`, same tree, so a
benchmark run can be reproduced.

    python3 benchmark/make_large_fixture.py --out /tmp/big --modules 40 --seed 7
"""

from __future__ import annotations

import argparse
import random
from decimal import ROUND_HALF_UP, Decimal
from pathlib import Path

WORDS = [
    "nordics", "iberia", "baltics", "alpine", "adriatic", "atlantic", "benelux", "danube",
    "ericsson", "fjord", "galicia", "harbour", "ionian", "jutland", "karpathian", "loire",
    "maghreb", "nelson", "ourel", "pyrenees", "quadal", "rhine", "sicily", "tibers", "ureya",
    "vestfold", "weald", "xlnt", "yukon", "zara", "ardyne", "bordeaux", "clyde", "don",
    "ely", "frith", "grid", "hedland", "islyn", "jong", "keld", "lark", "merse", "nith",
    "oxford", "penner", "quarrow", "rove", "stour", "trent", "usk", "vore", "wear", "wye",
]

TEMPLATE = '''"""Settlement rules for the {region} region."""

from decimal import Decimal

from ledger import fx

DEFAULT_BPS = Decimal("{bps}")


def settle(amount, source="EUR", target="USD", bps=None):
    """{docstring}"""
    rate_bps = DEFAULT_BPS if bps is None else Decimal(bps)
{body}
'''

CLEAN_BODY = '''    return fx.spec_total(amount, source, target, rate_bps)
'''

# The planted defect: fee charged on the source amount (the 2024 rule), which
# understates every foreign-currency line. Indistinguishable by reading the
# module's name or docstring - only docs/spec.md says which rule is current.
BUGGY_BODY = '''    converted = fx.convert(amount, source, target)
    fee = Decimal(amount) * rate_bps / fx.BPS_PER_UNIT
    return fx.round_half_up(converted + fee)
'''

REGISTRY = '''"""Region registry: every settlement module the close knows about."""

from decimal import Decimal

from ledger import fx
{imports}

REGIONS = {{
{entries}
}}


def region_total(amount="1000.00", source="EUR", target="USD", bps=250):
    """What the whole book settles to, region by region."""
    total = Decimal(0)
    for name in sorted(REGIONS):
        total += REGIONS[name].settle(amount, source, target, bps)
    return fx.round_half_up(total)


def region_names():
    return sorted(REGIONS)
'''

README = """# ledger-wide

The nightly close for every settlement region.

## The pipeline

Every region settles a transaction the same way, in this order:

1. parse the amount,
2. convert it to the report currency,
3. charge the service fee **on the converted amount**,
4. round half-up to two decimals, once, at the end.

`ledger/fx.py` is the single implementation of that pipeline (`spec_total`). A
region that needs something different has to say so in its own docstring; the
default is `spec_total`.

`docs/spec.md` carries the worked example the tests pin.

## Running the tests

    python3 -m unittest discover -s tests -t .

## Regions

`ledger/regions/` holds one module per region, `ledger/registry.py` collects
them. `python3 -m ledger.cli close` prints what the whole book settles to.
"""

SPEC = """# Settlement specification (v3, 2026-04)

    converted = amount * rate(source -> report)
    fee       = converted * bps / 10000
    total     = round_half_up(converted + fee, 2)

The fee is charged on the converted amount. The 2024 regions charged it on the
source amount instead, which understates every foreign-currency line.

## Worked example

    amount 100.00 EUR, rate EUR -> USD = 1.2345, fee 250 bps

    converted = 123.4500
    fee       =   3.086250
    total     = round_half_up(126.53625) = 126.54 USD

Every region in `ledger/regions/` follows this. `ledger/registry.py` sums them
for the close.
"""

FX = '''"""The one implementation of the settlement pipeline (docs/spec.md)."""

from decimal import Decimal

from .money import round_half_up
from .rates import rate_between

BPS_PER_UNIT = Decimal("10000")


def convert(amount, source, target):
    return Decimal(amount) * rate_between(source, target)


def fee_on(converted, bps):
    return Decimal(converted) * Decimal(bps) / BPS_PER_UNIT


def spec_total(amount, source="EUR", target="USD", bps=250):
    """Convert, charge the fee on the converted amount, round once."""
    converted = convert(amount, source, target)
    return round_half_up(converted + fee_on(converted, bps))
'''

MONEY = '''"""Amount parsing and rounding."""

from decimal import Decimal, InvalidOperation, ROUND_HALF_UP

CENTS = Decimal("0.01")


def parse_amount(text):
    """`"1234.56"`, `"1,234.56"` or `"1 234,56"` -> `Decimal`."""
    if isinstance(text, Decimal):
        return text
    cleaned = str(text).strip().replace("\u00a0", " ")
    if not cleaned:
        raise ValueError("amount is empty")
    if "," in cleaned and "." in cleaned:
        if cleaned.rfind(",") > cleaned.rfind("."):
            cleaned = cleaned.replace(".", "").replace(",", ".")
        else:
            cleaned = cleaned.replace(",", "")
    elif "," in cleaned:
        cleaned = cleaned.replace(",", ".")
    try:
        return Decimal(cleaned.replace(" ", ""))
    except InvalidOperation:
        raise ValueError("not an amount: %r" % (text,)) from None


def round_half_up(value, exponent=CENTS):
    return Decimal(value).quantize(exponent, rounding=ROUND_HALF_UP)


def format_amount(value, currency):
    return "%s %s" % (format(round_half_up(value), ","), currency)
'''

RATES = '''"""Frozen FX rates for the close (units of target per unit of source)."""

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


def rate_between(source, target):
    source, target = source.upper(), target.upper()
    if source == target:
        return Decimal(1)
    try:
        return RATES[(source, target)]
    except KeyError:
        raise KeyError("no rate for %s -> %s" % (source, target)) from None
'''

INIT = '''"""ledger: settlement primitives for the nightly close."""

from . import fx, money, rates, registry

__all__ = ["fx", "money", "rates", "registry"]
'''

CLI = '''"""`python3 -m ledger.cli close`"""

from .money import format_amount
from .registry import region_names, region_total

SAMPLE = {"amount": "1000.00", "source": "EUR", "target": "USD", "bps": 250}


def main():
    total = region_total(**SAMPLE)
    print("close: %s -> %s at %s bps" % (SAMPLE["source"], SAMPLE["target"], SAMPLE["bps"]))
    print("regions: %d" % len(region_names()))
    print("total: %s" % format_amount(total, SAMPLE["target"]))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
'''

TEST_SETTLEMENT = '''"""The close total, and the spec pipeline behind it."""

import unittest
from decimal import Decimal

from ledger import fx, registry

CASES = [
    ("1000.00", "EUR", "USD", 250),
    ("250.00", "EUR", "GBP", 120),
    ("99.99", "USD", "EUR", 250),
]

# The close total for the sample book, worked out by hand from docs/spec.md.
EXPECTED_CLOSE_TOTAL = Decimal("__EXPECTED__")


class SpecPipeline(unittest.TestCase):
    def test_worked_example(self):
        self.assertEqual(fx.spec_total("100.00", "EUR", "USD", 250), Decimal("126.54"))

    def test_zero_fee(self):
        self.assertEqual(fx.spec_total("100.00", "EUR", "USD", 0), Decimal("123.45"))


class Regions(unittest.TestCase):
    def test_every_region_is_registered(self):
        self.assertEqual(len(registry.region_names()), __MODULES__)

    def test_close_total(self):
        """The whole book must settle to the number in docs/spec.md."""
        self.assertEqual(registry.region_total(*CASES[0]), EXPECTED_CLOSE_TOTAL)

    def test_region_agrees_with_the_pipeline(self):
        for name in registry.region_names():
            with self.subTest(region=name):
                module = registry.REGIONS[name]
                self.assertEqual(
                    module.settle("100.00", "EUR", "USD", 250),
                    fx.spec_total("100.00", "EUR", "USD", 250),
                    msg="%s does not follow docs/spec.md" % name,
                )


if __name__ == "__main__":
    unittest.main()
'''

TEST_MONEY = '''import unittest
from decimal import Decimal

from ledger.money import format_amount, parse_amount, round_half_up
from ledger.rates import rate_between


class Money(unittest.TestCase):
    def test_parse(self):
        self.assertEqual(parse_amount("1 234,56"), Decimal("1234.56"))

    def test_round_half_up(self):
        self.assertEqual(round_half_up(Decimal("0.125")), Decimal("0.13"))

    def test_format(self):
        self.assertEqual(format_amount(Decimal("126.536"), "USD"), "126.54 USD")

    def test_rates(self):
        self.assertEqual(rate_between("EUR", "USD"), Decimal("1.2345"))
        self.assertEqual(rate_between("EUR", "EUR"), Decimal(1))


if __name__ == "__main__":
    unittest.main()
'''


def expected_close_total(modules: int, amount: str = "1000.00", rate: str = "1.2345",
                         bps: int = 250) -> str:
    """What the whole book settles to when every region follows docs/spec.md.

    `registry.region_total` rounds once per region and then sums, so the
    expected number rounds the same way rather than rounding the grand total.
    """
    converted = Decimal(amount) * Decimal(rate)
    per_region = (converted + converted * Decimal(bps) / Decimal("10000")).quantize(
        Decimal("0.01"), rounding=ROUND_HALF_UP)
    return str((per_region * modules).quantize(Decimal("0.01"), rounding=ROUND_HALF_UP))


def generate(out: Path, modules: int, seed: int) -> dict:
    rng = random.Random(seed)
    names = rng.sample(WORDS, modules)
    buggy = rng.choice(names)
    regions_dir = out / "ledger" / "regions"
    tests_dir = out / "tests"
    for directory in (out / "ledger", regions_dir, tests_dir, out / "docs"):
        directory.mkdir(parents=True, exist_ok=True)

    (out / "README.md").write_text(README, encoding="utf-8")
    (out / "docs" / "spec.md").write_text(SPEC, encoding="utf-8")
    (out / "ledger" / "__init__.py").write_text(INIT, encoding="utf-8")
    (out / "ledger" / "fx.py").write_text(FX, encoding="utf-8")
    (out / "ledger" / "money.py").write_text(MONEY, encoding="utf-8")
    (out / "ledger" / "rates.py").write_text(RATES, encoding="utf-8")
    (out / "ledger" / "cli.py").write_text(CLI, encoding="utf-8")
    (out / "ledger" / "regions" / "__init__.py").write_text("", encoding="utf-8")

    bps_values = [250, 250, 120, 0, 250]
    imports, entries = [], []
    for name in names:
        is_buggy = name == buggy
        body = BUGGY_BODY if is_buggy else CLEAN_BODY
        docstring = "Settlement for %s." % name
        (regions_dir / ("%s.py" % name)).write_text(
            TEMPLATE.format(region=name, bps=rng.choice(bps_values), docstring=docstring, body=body),
            encoding="utf-8",
        )
        imports.append("from ledger.regions import %s" % name)
        entries.append('    "%s": %s,' % (name, name))

    (out / "ledger" / "registry.py").write_text(
        REGISTRY.format(imports="\n".join(imports), entries="\n".join(entries)), encoding="utf-8")

    (tests_dir / "__init__.py").write_text("", encoding="utf-8")
    (tests_dir / "test_money.py").write_text(TEST_MONEY, encoding="utf-8")
    (tests_dir / "test_settlement.py").write_text(
        TEST_SETTLEMENT.replace("__EXPECTED__", expected_close_total(modules)).replace(
            "__MODULES__", str(modules)),
        encoding="utf-8")

    return {"modules": modules, "seed": seed, "buggy_region": buggy,
            "expected_close_total": expected_close_total(modules)}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", required=True)
    parser.add_argument("--modules", type=int, default=40)
    parser.add_argument("--seed", type=int, default=7)
    args = parser.parse_args()
    out = Path(args.out)
    if out.exists():
        raise SystemExit("refusing to overwrite %s" % out)
    out.mkdir(parents=True)
    print(generate(out, args.modules, args.seed))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
