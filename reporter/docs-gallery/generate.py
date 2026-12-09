#!/usr/bin/env python3
"""Write books.journal: invented data for the manual's display-type images.

No real data and no randomness: every amount comes from a fixed formula, so
running this again writes the same file. Run render.sh afterwards.
"""
import datetime as dt
from pathlib import Path

START = dt.date(2026, 6, 1)
END = dt.date(2026, 12, 8)  # the "today" the images are drawn for

out = []
w = out.append

w("; Invented books for the Reporter manual's display-type gallery.")
w("; Written by generate.py (fixed formulas, no randomness). No real data.")
w("")
w("commodity $1,000.00")
w("commodity 1.0 mi")
w("commodity 1.0 lb")
w("")
w("account assets:checking        ; type: C")
w("account income:salary          ; type: R")
w("account expenses               ; type: X")
w("account expenses:rent")
w("account expenses:groceries")
w("account expenses:dining")
w("account expenses:coffee")
w("account expenses:utilities")
w("account expenses:transport")
w("account expenses:books")
w("account fitness:run            ; track: sum, unit: mi, tags: type, better: up")
w("account body:weight            ; track: level, unit: lb, better: down, target: 175")
w("account habits:meditate        ; track: check")
w("")
w("~ monthly from 2026-06-01")
w("    expenses:groceries        $520.00")
w("    expenses:dining           $220.00")
w("    expenses:coffee            $70.00")
w("    expenses:transport        $120.00")
w("    assets:checking")
w("")
w("~ weekly from 2026-06-01")
w("    (fitness:run)             12.0 mi")
w("")
w("~ daily from 2026-06-01")
w("    (habits:meditate)            1")
w("")

entries = []  # (date, text)


def txn(date, desc, *lines):
    entries.append((date, "\n".join([f"{date.isoformat()} {desc}", *lines])))


def money(amount):
    return f"${amount:,.2f}"


day = START
i = 0
while day <= END:
    dom = day.day
    wd = day.weekday()  # 0 = Monday
    if dom == 1:
        txn(day, "Payroll", f"    assets:checking        {money(4800)}", "    income:salary")
    if dom == 3:
        txn(day, "Rent", f"    expenses:rent          {money(1650)}", "    assets:checking")
    if dom == 12:
        txn(day, "City utilities", f"    expenses:utilities     {money(110 + (day.month * 7) % 45)}", "    assets:checking")
    if wd == 5:  # Saturday: groceries
        txn(day, "Green Market", f"    expenses:groceries     {money(88 + (i * 13) % 57)}", "    assets:checking")
    if wd in (2, 5) and dom % 3 != 0:  # dining out
        txn(day, "Corner Bistro", f"    expenses:dining        {money(24 + (i * 17) % 39)}", "    assets:checking")
    if wd in (0, 1, 3, 4) and dom % 4 != 1:  # coffee
        txn(day, "Bean There", f"    expenses:coffee        {money(4.5 + (i % 3) * 0.75)}", "    assets:checking")
    if wd == 0 and dom <= 7:
        txn(day, "Transit pass", f"    expenses:transport     {money(95)}", "    assets:checking")
    if dom == 20 and day.month % 2 == 0:
        txn(day, "Bookshop", f"    expenses:books         {money(32 + day.month)}", "    assets:checking")
    # Runs: Tuesday, Thursday, Sunday; a long run on Sunday.
    if wd in (1, 3):
        miles = 3.0 + ((i * 7) % 9) / 10
        kind = "trail" if dom % 5 == 0 else "easy"
        txn(day, "Run", f"    (fitness:run)          {miles:.1f} mi  ; type:{kind}")
    if wd == 6 and not (day.month == 12 and dom > 6):
        miles = 6.0 + ((i * 3) % 25) / 10
        txn(day, "Long run", f"    (fitness:run)          {miles:.1f} mi  ; type:long")
    # Weight: Monday weigh-ins, trending down with a wobble.
    if wd == 0:
        weeks = (day - START).days // 7
        lb = 186.0 - weeks * 0.32 + ((weeks * 5) % 7) * 0.3
        txn(day, "Weigh-in", f"    (body:weight)          = {lb:.1f} lb")
    # Meditation: most days, a few misses, an unbroken run lately.
    missed = (i % 9 == 4 or i % 13 == 7) and day < dt.date(2026, 11, 20)
    if not missed:
        txn(day, "Meditate", "    (habits:meditate)      1")
    day += dt.timedelta(days=1)
    i += 1

for _, text in sorted(entries, key=lambda e: e[0]):
    w(text)
    w("")

Path(__file__).with_name("books.journal").write_text("\n".join(out))
