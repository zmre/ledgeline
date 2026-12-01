---
title: Accounting glossary
description: "Short plain-language definitions of bookkeeping and accounting terms, with their hledger equivalents: accrual, asset, balance sheet, cost basis, COGS, credit, debit, deferred revenue, depreciation, equity, retained earnings and more."
order: 100
tags: [accounting]
---

# Accounting glossary

Short definitions of the terms in this guide, with the hledger equivalent where there is one. General educational material, not professional advice.

## Glossary A to C

- **Accounts payable (A/P):** bills you have received and not paid yet. A liability. See [Accounts payable](accruals-and-deferrals.md).
- **Accounts receivable (A/R):** invoices you have sent and not been paid for yet. An asset. See [Accounts receivable](accruals-and-deferrals.md).
- **Accrual basis:** counting income when earned and expenses when incurred, regardless of when cash moves. See [Cash and accrual basis](cash-and-accrual.md).
- **Accrued expense:** a cost already incurred but not yet billed or paid. A liability.
- **Accumulated depreciation:** the running total of depreciation taken on an asset, held in a contra-asset account with a negative balance.
- **Adjusting entry:** an entry at period end that records accruals, deferrals or depreciation so the period's figures are right.
- **Amortization:** spreading the cost of an intangible asset over its life; also, paying down a loan in installments.
- **Asset:** something you own or are owed. A debit (positive) balance in hledger. hledger type `A`, or `C` for cash.
- **Balance assertion:** in hledger, `= AMOUNT` after a posting, stating what the account's balance must be at that point. The usual way to record a reconciliation.
- **Balance sheet:** a statement of assets, liabilities and equity on one date. `hledger balancesheet`; Ledgeline's [Balance Sheet](../reports/balance-sheet.md) report.
- **Book value:** an asset's cost minus its accumulated depreciation.
- **Capitalize:** to record a purchase as an asset and spread its cost over time, instead of expensing it at once.
- **Cash basis:** counting income when received and expenses when paid.
- **Chart of accounts:** the list of all your accounts, usually arranged by type. In hledger, your `account` directives.
- **Contra account:** an account that offsets another of the same type, such as accumulated depreciation under fixed assets.
- **Cost basis:** what you paid for an investment or other asset, used to work out gains. Written with `@` or `@@` in hledger.
- **Cost of goods sold (COGS):** the cost of the goods you sold in a period. An expense. See [Inventory](inventory.md).
- **Credit:** the right-hand side of an entry. Increases liabilities, equity and revenue; decreases assets and expenses. A negative amount in hledger.

## Glossary D to L

- **Debit:** the left-hand side of an entry. Increases assets and expenses; decreases liabilities, equity and revenue. A positive amount in hledger.
- **Deferral:** an entry that holds cash received or paid on the balance sheet until it is earned or used.
- **Deferred revenue (unearned revenue):** money received for work not yet done. A liability.
- **Depreciation:** spreading a fixed asset's cost over its useful life. See [Fixed assets](fixed-assets.md).
- **Double entry:** the system in which every transaction is recorded in at least two accounts and the amounts sum to zero.
- **Draw:** money an owner takes out of a sole proprietorship or partnership. Reduces equity; not an expense.
- **Equity:** the owner's stake, equal to assets minus liabilities. A credit (negative) balance in hledger. hledger type `E`.
- **Expense:** a cost used up in a period. A debit (positive) balance in hledger. hledger type `X`.
- **Fiscal year:** the 12-month period a business reports on. It need not be the calendar year.
- **Fixed asset:** a long-lived asset used in the business, such as equipment or vehicles.
- **GAAP:** generally accepted accounting principles; in the US, the standards set by the FASB.
- **General ledger:** the complete record of all accounts and their transactions. In hledger, your journal.
- **Gross margin:** gross profit as a share of revenue.
- **Gross profit:** revenue minus cost of goods sold.
- **IFRS:** International Financial Reporting Standards, set by the IASB and used in many countries outside the US.
- **Income statement (profit and loss, P&L):** revenue and expenses over a period, and the net income they leave. `hledger incomestatement`; Ledgeline's [P&L](../reports/income-statement.md).
- **Intangible asset:** a non-physical asset such as a patent, license or trademark.
- **Inventory:** goods held for sale. An asset until sold.
- **Journal entry:** one transaction, with its date, description and postings.
- **Liability:** something you owe. A credit (negative) balance in hledger. hledger type `L`.

## Glossary M to Z

- **Market value:** what an asset would sell for now. In hledger, `-V` with `P` price directives.
- **Matching principle:** recording expenses in the same period as the revenue they help produce.
- **Net income (net profit):** revenue minus expenses for a period.
- **Normal balance:** the side, debit or credit, an account type usually carries. See [Normal balances](double-entry.md).
- **Opening balances:** the entry that sets each account's starting balance when you begin your books.
- **Posting:** one line of a transaction, with an account and an amount.
- **Prepaid expense:** something paid for in advance and not yet used. An asset.
- **Principal:** the amount borrowed on a loan, as opposed to the interest charged on it.
- **Realized gain:** the profit from selling an asset, equal to proceeds minus cost basis.
- **Reconciliation:** checking your books against a bank, card or other statement and resolving the differences.
- **Retained earnings:** profits kept in the business over its life, rather than paid to owners. Part of equity.
- **Revenue (income):** what you earned in a period. A credit (negative) balance in hledger. hledger type `R`.
- **Revenue recognition:** the rule for when a sale counts as earned.
- **Salvage value (residual value):** what an asset is expected to be worth at the end of its useful life.
- **Shrinkage:** inventory lost to breakage, theft or error.
- **Straight-line method:** depreciating or amortizing by the same amount each period.
- **Trial balance:** a list of every account's balance, checking that debits equal credits. `hledger balance` with no query is one.
- **Unrealized gain:** the difference between market value and cost basis on something you still own.
- **VAT (value-added tax), GST, sales tax:** taxes collected from customers on behalf of a government. A liability until paid over.
- **Withholding:** tax and other amounts an employer deducts from pay and passes to the government.
