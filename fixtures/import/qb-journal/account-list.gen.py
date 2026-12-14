"""Writes account-list.xlsx and account-list.csv: QuickBooks Online's Account
List report (Reports -> Account List -> Export), in the shape a real export
has, for an invented company.

Shape: a title band (company, "Account List"), a blank row, the header row,
one row per account, a TOTAL row and a generation-timestamp footer. Numbered
and unnumbered accounts, Parent:Child sub-accounts with the number in its own
column (one two deep, with an unnumbered middle), every account Type the
importer maps, a few Descriptions, and a Total balance column that is partly
filled in the workbook and blank in the CSV.

The accounts cover every account report.xlsx and simple.xlsx post to, plus
some neither uses. uncategorized.xlsx's "6999 Uncategorized Expense" is
deliberately missing.

    python3 fixtures/import/qb-journal/account-list.gen.py

needs openpyxl. Writes next to itself.
"""

import csv
import os

import openpyxl

HERE = os.path.dirname(os.path.abspath(__file__))

COMPANY = "Harbor Lantern Supply Co."
FOOTER = " Saturday, December 12, 2026 10:43 PM GMT-07:00"
HEADER = ["Account #", "Account Name", "Type", "Detail type", "Description", "Total balance"]

# (number, name, type, detail, description, total balance)
ACCOUNTS = [
    ("", "Riverbank BUSINESS CHECKING (0002)", "Bank", "Checking", "", 48210.55),
    ("1010", "Reserve Savings", "Bank", "Savings", "", 12000),
    ("1020", "Sweep Money Market", "Bank", "Money Market", "", None),
    ("", "Cash Drawer", "Bank", "Cash on hand", "Front counter float", None),
    ("1200", "Accounts Receivable (A/R)", "Accounts receivable (A/R)", "Accounts Receivable (A/R)", "", 3150),
    ("1300", "Inventory Asset", "Other Current Assets", "Inventory", "", None),
    ("1310", "Prepaid Insurance", "Other Current Assets", "Prepaid Expenses", "Annual policy; renews each March", None),
    ("1350", "Undeposited Funds", "Other Current Assets", "Undeposited Funds", "", None),
    ("1400", "Staff Advances", "Other Current Assets", "Employee Cash Advances", "", None),
    ("1410", "Deposits Held", "Other Current Assets", "Other Current Assets", "", None),
    ("1520", "Computer & Office Equipment", "Fixed Assets", "Furniture & Fixtures", "", 2400),
    ("1521", "Computer & Office Equipment:Computer & Equipment - Accum Depr", "Fixed Assets", "Accumulated Depreciation", "Straight line: three years", -800),
    ("1525", "Delivery Van", "Fixed Assets", "Vehicles", "", None),
    ("1530", "Website Build", "Other Assets", "Other Long-term Assets", "", None),
    ("1531", "Website Build:Accumulated Amortization", "Other Assets", "Accumulated Amortization of Other Assets", "", None),
    ("2000", "Accounts Payable", "Accounts payable (A/P)", "Accounts Payable (A/P)", "", -540.25),
    ("2005", "Northbank Credit Card", "Credit Card", "Credit Card", "", -79.99),
    ("2007", "Fuel Card", "Credit Card", "Credit Card", "", None),
    ("2100", "Line of Credit", "Other Current Liabilities", "Line of Credit", "", None),
    ("2200", "Payroll Clearing", "Other Current Liabilities", "Payroll Clearing", "", None),
    ("2210", "Payroll Tax Payable", "Other Current Liabilities", "Payroll Tax Payable", "", None),
    ("2300", "Sales Tax Payable", "Other Current Liabilities", "Sales Tax Payable", "", None),
    ("2400", "Client Trust", "Other Current Liabilities", "Trust Accounts - Liabilities", "", None),
    ("2500", "Deferred Revenue", "Other Current Liabilities", "Deferred Revenue", "", None),
    ("2600", "Shareholder Note", "Long Term Liabilities", "Shareholder Notes Payable", "", None),
    ("2610", "Equipment Loan", "Long Term Liabilities", "Other Long Term Liabilities", "", None),
    ("3000", "Member Equity", "Equity", "Owner's Equity", "", -70000),
    ("3100", "Common Stock", "Equity", "Common Stock", "", None),
    ("3200", "Preferred Stock", "Equity", "Preferred Stock", "", None),
    ("", "Opening Balance Equity", "Equity", "Opening Balance Equity", "", None),
    ("3900", "Retained Earnings", "Equity", "Retained Earnings", "", None),
    ("4000", "Sales", "Income", "Sales of Product Income", "", None),
    ("4100", "Sales:Discounts Given", "Income", "Discounts/Refunds Given", "", None),
    ("4710", "Unapplied Cash Payment Income", "Income", "Unapplied Cash Payment Income", "", None),
    ("4800", "Interest Earned", "Other Income", "Interest Earned", "", None),
    ("5000", "Cost of Goods Sold", "Cost of Goods Sold", "Supplies & Materials - COGS", "", None),
    ("6000", "Sales and Marketing", "Expenses", "Advertising/Promotional", "", None),
    ("6001", "Sales and Marketing:Sales & Marketing Tools", "Expenses", "Advertising/Promotional", "", None),
    ("6100", "G&A", "Expenses", "Office/General Administrative Expenses", "", None),
    ("6130", "G&A:Bank Service Charges", "Expenses", "Bank Charges", "", None),
    ("6300", "Professional Fees", "Expenses", "Legal & Professional Fees", "", None),
    ("6310", "Professional Fees:Legal Fees", "Expenses", "Legal & Professional Fees", "Outside counsel only", None),
    ("6600", "Facilities & Ops", "Expenses", "Rent or Lease of Buildings", "", None),
    ("6620", "Facilities & Ops:Software and Cloud Services", "Expenses", "Dues & subscriptions", "", None),
    ("", "Facilities & Ops:Cleaning", "Expenses", "Repair & Maintenance", "", None),
    ("6641", "Facilities & Ops:Cleaning:Window Service", "Expenses", "Repair & Maintenance", "", None),
    ("7000", "Depreciation Expense", "Other Expense", "Depreciation", "", None),
    ("7100", "Late Fees", "Other Expense", "Penalties & Settlements", "", None),
    ("8000", "Interest Paid", "Expenses", "Interest Paid", "", None),
]


def write_xlsx(path):
    wb = openpyxl.Workbook()
    ws = wb.active
    ws.title = "Sheet1"
    ws.append([COMPANY])
    ws.merge_cells("A1:F1")
    ws.append(["Account List"])
    ws.merge_cells("A2:F2")
    ws.append([])
    ws.append(HEADER)
    for number, name, kind, detail, description, balance in ACCOUNTS:
        # Two numbers stored as numbers rather than text, as a re-saved
        # workbook can have them.
        cell_number = int(number) if number in ("1010", "6620") else number
        ws.append([cell_number or None, name, kind, detail, description or None, balance])
    ws.append(["TOTAL", None, None, None, None, 0])
    ws.append([])
    ws.append([FOOTER])
    wb.save(path)


def write_csv(path):
    with open(path, "w", newline="", encoding="utf-8") as out:
        writer = csv.writer(out)
        writer.writerow([COMPANY])
        writer.writerow(["Account List"])
        writer.writerow([])
        writer.writerow(HEADER)
        for number, name, kind, detail, description, _balance in ACCOUNTS:
            writer.writerow([number, name, kind, detail, description, ""])
        writer.writerow(["TOTAL", "", "", "", "", ""])
        writer.writerow([])
        writer.writerow([FOOTER])


if __name__ == "__main__":
    write_xlsx(os.path.join(HERE, "account-list.xlsx"))
    write_csv(os.path.join(HERE, "account-list.csv"))
