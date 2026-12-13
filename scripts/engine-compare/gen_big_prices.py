#!/usr/bin/env python3
"""Synthetic "huge price file" journal, shaped after a forum report of slow
hledger on Indian mutual-fund NAV histories.

Reported shape (the real one is private; this only mimics its statistics):
  main ledger : ~7,850 txns 2014-04-01..2026-12-12, ~1,400 payees,
                ~635 accounts (depth 8), 42 commodities, base INR, 8 includes
  prices      : one P per commodity per day, 2019-01-01..2026-07-09,
                2,232 days with entries, median 347/day, mean 2,639/day,
                min 2, max 7,740  -> ~5.89M P lines, ~225 MB
  hledger 1.x : stats took 26.9 s, 3.7 GB live

Usage:
  python3 gen_big_prices.py OUT_DIR [--prices N] [--seed S]

Writes OUT_DIR/main.journal and its 8 includes. --prices sets the total P
count (default 5_889_963; 633_000 gives the smaller test case). Deterministic
for a given seed.
"""

import argparse
import datetime as dt
import math
import random
from pathlib import Path

PRICE_START = dt.date(2019, 1, 1)
PRICE_END = dt.date(2026, 7, 9)
PRICE_DAYS = 2232
MAX_PER_DAY = 7740
MIN_PER_DAY = 2
FUND_UNIVERSE = 8200
TXN_START = dt.date(2014, 4, 1)
TXN_END = dt.date(2026, 12, 12)
TXN_COUNT = 7847
PAYEES = 1395
ACCOUNTS = 635
JOURNAL_FUNDS = 40  # + INR + USD = 42 commodities in the ledger


def per_day_counts(rng: random.Random, total: int) -> list[int]:
    """Bimodal day sizes: ~36% "full" days (most of the universe reports),
    the rest a lognormal tail of a few hundred. Rescaled to hit `total`."""
    raw = [
        rng.uniform(6000, MAX_PER_DAY) if rng.random() < 0.358 else rng.lognormvariate(math.log(161), 1.0)
        for _ in range(PRICE_DAYS)
    ]
    scale = total / sum(raw)
    counts = [max(MIN_PER_DAY, min(MAX_PER_DAY, round(c * scale))) for c in raw]
    # nudge the remainder onto the largest days that still have room
    diff = total - sum(counts)
    order = sorted(range(PRICE_DAYS), key=lambda i: -counts[i])
    i = 0
    while diff != 0:
        j = order[i % PRICE_DAYS]
        step = 1 if diff > 0 else -1
        if MIN_PER_DAY <= counts[j] + step <= MAX_PER_DAY:
            counts[j] += step
            diff -= step
        i += 1
    counts[rng.randrange(PRICE_DAYS)] = MIN_PER_DAY  # the reported minimum
    counts[order[0]] = MAX_PER_DAY  # and maximum
    return counts


def write_prices(path: Path, rng: random.Random, funds: list[str], total: int) -> None:
    span = (PRICE_END - PRICE_START).days
    days = sorted(rng.sample(range(span + 1), PRICE_DAYS))
    days[0], days[-1] = 0, span
    counts = per_day_counts(rng, total)
    nav = [rng.uniform(10, 900) for _ in funds]
    with path.open("w") as f:
        f.write("; synthetic mutual-fund NAV history\n\n")
        for day, n in zip(days, counts):
            date = (PRICE_START + dt.timedelta(days=day)).isoformat()
            lines = []
            for k in range(n):  # the first n of a fixed order: core funds report daily
                nav[k] = max(1.0, nav[k] * (1 + rng.gauss(0.0003, 0.01)))
                lines.append(f'P {date} "{funds[k]}" {nav[k]:.4f} INR\n')
            f.write("".join(lines))
    s = sorted(counts)
    print(
        f"prices: {sum(counts):,} lines over {PRICE_DAYS} days; "
        f"min {s[0]} median {s[len(s) // 2]} mean {sum(s) / len(s):.0f} max {s[-1]}"
    )


def account_tree(rng: random.Random) -> list[tuple[str, str]]:
    """~ACCOUNTS declared accounts (parents included), depth up to 8."""
    words = (
        "Bank Card Cash Wallet Savings Current Fixed Recurring Food Groceries Dining Travel Fuel "
        "Rent Utilities Power Water Gas Internet Phone Medical Insurance Life Health Motor Tax GST "
        "TDS Salary Bonus Interest Dividend Gifts Kids School Fees Books Clothing Home Repairs "
        "Household Maid Driver Entertainment Subscriptions Charity Temple Family Parents Loans "
        "Home Car Personal Equity Debt Hybrid LargeCap MidCap SmallCap Flexi Index ELSS Liquid "
        "Gilt Corporate Overnight Direct Regular Growth IDCW Folio HDFC ICICI SBI Axis Kotak "
        "Mirae Parag Nippon UTI Tata DSP Quant Motilal Edelweiss Mumbai Pune Delhi Joint Primary"
    ).split()
    tops = [("Assets", "A"), ("Liabilities", "L"), ("Equity", "E"), ("Income", "R"), ("Expenses", "X")]
    accounts: dict[str, str] = {name: t for name, t in tops}
    weights = [0.38, 0.08, 0.02, 0.10, 0.42]
    while len(accounts) < ACCOUNTS:
        top, t = rng.choices(tops, weights)[0]
        depth = rng.choices(range(2, 9), [30, 30, 18, 9, 6, 4, 3])[0]
        path = top
        for _ in range(depth - 1):
            path += ":" + rng.choice(words)
            accounts.setdefault(path, t)
    return sorted(accounts.items())[:ACCOUNTS]


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("out", type=Path)
    ap.add_argument("--prices", type=int, default=5_889_963)
    ap.add_argument("--seed", type=int, default=2026)
    args = ap.parse_args()
    rng = random.Random(args.seed)
    out: Path = args.out
    out.mkdir(parents=True, exist_ok=True)

    funds = [str(c) for c in rng.sample(range(100000, 160000), FUND_UNIVERSE)]
    ledger_funds = funds[:JOURNAL_FUNDS]  # always priced: they lead the order
    accounts = account_tree(rng)
    by_type = {t: [a for a, at in accounts if at == t] for t in "ALERX"}
    banks = [a for a in by_type["A"] if "Bank" in a or "Savings" in a][:6] or by_type["A"][:6]
    fund_accts = [a for a in by_type["A"] if a not in banks]
    cards = by_type["L"][:4]

    with (out / "accounts.journal").open("w") as f:
        f.writelines(f"account {a}  ; type: {t}\n" for a, t in accounts)
    with (out / "commodities.journal").open("w") as f:
        f.write("commodity 1,000.00 INR\ncommodity 1,000.00 USD\n")
        f.writelines(f'commodity 1,000.0000 "{c}"\n' for c in ledger_funds)

    payees = [f"{rng.choice(['Shop', 'Store', 'Mart', 'Cafe', 'Clinic', 'Agency', 'Services', 'Traders'])} {i:04d}" for i in range(PAYEES)]
    span = (TXN_END - TXN_START).days
    dates = sorted(TXN_START + dt.timedelta(days=rng.randrange(span + 1)) for _ in range(TXN_COUNT))

    def txn(d: dt.date) -> str:
        r = rng.random()
        head = f"{d.isoformat()} {rng.choice(payees)}\n"
        if r < 0.15:
            fund = rng.choice(ledger_funds)
            units = rng.uniform(5, 500)
            nav = rng.uniform(10, 900)
            return (
                head
                + f'    {rng.choice(fund_accts)}  {units:.4f} "{fund}" @ {nav:.4f} INR\n'
                + f"    {rng.choice(banks)}\n"
            )
        if r < 0.20:
            return head + f"    {rng.choice(banks)}  {rng.uniform(40000, 250000):.2f} INR\n    {rng.choice(by_type['R'])}\n"
        if r < 0.23:
            return head + f"    {rng.choice(by_type['X'])}  {rng.uniform(5, 300):.2f} USD\n    {rng.choice(cards)}\n"
        src = rng.choice(banks + cards)
        legs = rng.choice([1, 1, 1, 2, 3])
        body = "".join(f"    {rng.choice(by_type['X'])}  {rng.uniform(20, 15000):.2f} INR\n" for _ in range(legs))
        return head + body + f"    {src}\n"

    chunks = [(2014, 2016), (2017, 2019), (2020, 2022), (2023, 2024), (2025, 2026)]
    for lo, hi in chunks:
        with (out / f"txns-{lo}-{hi}.journal").open("w") as f:
            f.write("\n".join(txn(d) for d in dates if lo <= d.year <= hi))

    write_prices(out / "prices.journal", rng, funds, args.prices)
    includes = ["accounts", "commodities", *(f"txns-{lo}-{hi}" for lo, hi in chunks), "prices"]
    (out / "main.journal").write_text("".join(f"include {n}.journal\n" for n in includes))
    print(f"journal: {TXN_COUNT} txns, {len(accounts)} accounts, {len(payees)} payees, {len(includes)} includes -> {out}")


if __name__ == "__main__":
    main()
