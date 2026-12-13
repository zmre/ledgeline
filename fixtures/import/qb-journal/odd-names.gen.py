"""Writes odd-names.xlsx: a QuickBooks Online Journal report, in simple.xlsx's
shape, whose account names can't be written into a journal as they are.

Group 501 posts to "6100 G&A:6130 Bank #Fees; wire" (a `;` starts a journal
comment and Ledgeline refuses a `#` in a declared name); group 502 to
"(Legacy) Petty Cash" (hledger reads a leading `(` as a virtual posting). Both
also post to simple.xlsx's checking account, whose name is fine as it is.
Totals are plain numbers rather than formulas, so the file needs no
recalculation to read.

    python3 fixtures/import/qb-journal/odd-names.gen.py

needs openpyxl. Writes next to itself.
"""

import os

import openpyxl

HERE = os.path.dirname(os.path.abspath(__file__))

HEADER = [
    None, "Transaction date", "Transaction type", "Num", "Name", "Description",
    "Distribution account number", "Account Name", "Debit", "Credit",
    "Item class", "Balance", "Customer full name", "Vendor",
]
CHECKING = "Riverbank BUSINESS CHECKING (0002)"

# (id, date, type, name, description, [(number, account, debit, credit)])
GROUPS = [
    ("501", "02/03/2026", "Expense", "Riverbank", "WIRE FEE 0203", [
        ("", CHECKING, None, 12.5),
        ("6130", "6100 G&A:6130 Bank #Fees; wire", 12.5, None),
    ]),
    ("502", "02/09/2026", "Transfer", "", "Float top-up", [
        ("", CHECKING, None, 40),
        ("", "(Legacy) Petty Cash", 40, None),
    ]),
]


def main():
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "Sheet1"
    ws.append(["Harbor Lantern Supply Co."])
    ws.append(["Journal"])
    ws.append(["All Dates"])
    ws.append([])
    ws.append(HEADER)
    total = 0
    for group, date, kind, name, description, rows in GROUPS:
        ws.append([group])
        debit_sum = credit_sum = 0
        for number, account, debit, credit in rows:
            debit_sum += debit or 0
            credit_sum += credit or 0
            ws.append([None, date, kind, "", name, description, number, account,
                       debit, credit, "", None, "", ""])
        ws.append([f"Total for {group}", None, None, None, None, None, None, None,
                   debit_sum, credit_sum])
        total += debit_sum
    ws.append(["TOTAL", None, None, None, None, None, None, None, total, total])
    ws.append([])
    ws.append([" Thursday, February 12, 2026 09:15 AM GMT-07:00"])
    wb.save(os.path.join(HERE, "odd-names.xlsx"))


if __name__ == "__main__":
    main()
