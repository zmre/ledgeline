---
title: Problems
description: "The background checks Ledgeline runs on your journal, what each finding means, and how to fix it."
order: 20
tags: [journal, account-tags]
---

# Problems

Ledgeline checks your whole journal in the background every time it loads. The checks look for mistakes hledger would reject, and for things hledger accepts that are probably not what you meant.

## Where problems show up

When there is at least one finding, a warning triangle with a count appears in the top bar. Its colour follows the worst finding: red for an error, amber for a warning, blue for information. A clean journal shows no triangle at all.

![The right-hand end of the top bar, with the problems triangle and its count of 6 circled](images/problems-badge.png)

Click the triangle to open the Problems drawer. Findings are grouped by check, with a count beside each group.

![The Problems drawer open over the journal, listing six findings grouped by check](images/problems-drawer.png)

Most findings point at a transaction. Click one and Ledgeline closes the drawer, opens the Journal, scrolls to that transaction and pulses it. If the transaction falls outside the current date filter, the range widens just enough to include it. Account and search filters stay as they are, so clear them if the row doesn't appear.

A few findings are about an account instead of a transaction. Those show the account name and aren't clickable. A few others are about a line that isn't part of a transaction: [syntax hledger 2 refuses](#syntax-hledger-2-refuses), an [included CSV](#included-csv-not-read), an [`assert` directive](#assert-directive) or a [currency tag](#unknown-commodity-tag-value) on a `commodity` directive. Those are listed with their file and line at the start of the message, and they aren't clickable either.

Two findings also carry a fix button under them, when the journal can be edited: **Find match** on [In transit](#in-transit) and **Unlink** on [Broken match](#broken-match). Every warning and info on a transaction also has **Ignore…**, which hides it (see [Ignoring problems](#ignoring-problems)).

In the journal table, a flagged transaction has a coloured dot before its description. Hover the dot to read the findings.

The filter bar doesn't change what is checked: the checks always run on the whole journal. What the drawer leaves out is only what you chose to hide, as described next.

## Ignoring problems

Some findings are fine as they are: an old transaction you will never clean up, a future-dated payment you meant to schedule, an account that is supposed to go negative. You can hide them, so the count in the top bar only shows what still needs attention. Errors can't be hidden, because hledger would refuse the journal over them.

### One transaction

Under a warning or info on a transaction, click **Ignore…** and choose:

- **This check here** hides that one check on that transaction.
- **All checks on this entry** hides every check on it except errors.

Ledgeline records the choice as a `problems:` tag on the transaction's first line, so it is saved in your journal and works in any copy of it:

```journal
2025-03-14 ! Corner shop  ; problems: pending future-date
    expenses:groceries   $12.40
    assets:bank:checking

2024-11-02 Old import  ; problems: ignore
    expenses:unknown     $80.00
    assets:bank:checking
```

The value is `ignore` for every check, or a list of check ids separated by spaces (hledger ends a tag's value at a comma, so don't use commas). Choosing another check on a transaction that already has the tag adds its id to the list. You can also type the tag yourself.

A transaction tagged `reviewed: ignore` in the [review queue](review.md) also hides its [Uncategorized](#uncategorized) finding, since you already said not to ask about it.

### An account

Put the same tag on an `account` directive to hide findings about that account. It applies to its subaccounts too, unless a subaccount has a `problems:` tag of its own:

```journal
account assets:bank:overdraft  ; type: C, problems: negative-cash
```

On an account, the tag hides the findings about the account itself, such as [Negative cash balance](#negative-cash-balance) or [Unknown account tag value](#unknown-account-tag-value), and leaves that account out of [Recurring revenue moved to deferred](#recurring-revenue-moved-to-deferred). It doesn't hide findings on the transactions that post to the account. Findings about a file and line, such as an `include` or an `assert` rule, can't be hidden.

### Everything before a date

To hide old findings in bulk, set a cutoff at the bottom of the Problems drawer, under **Ignore problems through**. Click **Set…**, pick a date and confirm. Every warning and info on a transaction dated on or before that day is hidden. Findings about accounts aren't affected, because they describe balances as of today. [Due in a closed period](#due-in-a-closed-period) is never hidden by the date, because the closed period is what it is about.

If the ledger has a closing date (`closed-through`, see [Closed periods](../accounting/reconciliation-and-closing.md#closing-a-month-or-quarter-closed-periods)), **Use closing date** sets the cutoff to it in one click. The two dates are separate settings: changing one doesn't change the other. **Clear** removes the cutoff.

The cutoff is saved as `ignore-problems-through` in the ledger's [`ledgeline.toml`](../settings/settings-files.md), which Ledgeline creates if it isn't there.

[Customer name variants](#customer-name-variants) and [Recurring revenue moved to deferred](#recurring-revenue-moved-to-deferred) each sum up many transactions in one finding. A hidden transaction is left out before they are counted, so the finding's count and names change, or it goes away when fewer than two spellings (or no transactions) are left.

The [Unknowns](review.md) review queue leaves out a transaction whose Uncategorized finding is hidden, by the tag or the date, so it counts the same transactions as the drawer.

### Seeing what is hidden

The bottom of the drawer says how many findings are hidden, for example **3 hidden · Show**. Click **Show** to list them in place, each marked with why it is hidden. Click **Hide** to put them away again. To bring one back for good, remove its id from the `problems:` tag, or move the cutoff earlier.

### Check ids

| Check | Id |
| --- | --- |
| [Unbalanced](#unbalanced) | `unbalanced` (an error) |
| [Balance assertion](#balance-assertion) | `assertion` (an error) |
| [Assert directive](#assert-directive) | `assert-rule` |
| [Syntax hledger 2 refuses](#syntax-hledger-2-refuses) | `strict-syntax` (an error) |
| [Included CSV not read](#included-csv-not-read) | `csv-include` |
| [Wildcard include not read in full](#wildcard-include-not-read-in-full) | `include-skipped` |
| [Lot tracking](#lot-tracking) | `lots` (an error) |
| [Automatic posting rule](#automatic-posting-rule) | `auto-rule` (an error) |
| [Unknown account in a rule](#unknown-account-in-a-rule) | `auto-account` |
| [Unknown account tag value](#unknown-account-tag-value) | `account-tag` |
| [Unknown commodity tag value](#unknown-commodity-tag-value) | `commodity-tag` |
| [Account declared more than once](#account-declared-more-than-once) | `duplicate-account-declaration` |
| [Postings to an account with no type](#postings-to-an-account-with-no-type) | `untyped-parent` |
| [An account named for its type, with no type](#an-account-named-for-its-type-with-no-type) | `untyped-type-name` |
| [Startup metric role on the wrong type](#startup-metric-role-on-the-wrong-type) | `kpi-type-mismatch` |
| [Customer name variants](#customer-name-variants) | `customer-name-variants` |
| [Recurring revenue moved to deferred](#recurring-revenue-moved-to-deferred) | `recurring-billing-clearing` |
| [Stock checks](#stock-checks) | `stock-missing-basis`, `stock-negative`, `stock-unpriced` |
| [Pending](#pending) | `pending` |
| [Uncategorized](#uncategorized) | `uncategorized` |
| [Negative cash balance](#negative-cash-balance) | `negative-cash` |
| [Missing description](#missing-description) | `missing-description` |
| [Future date](#future-date) | `future-date` |
| [In transit](#in-transit) | `in-transit` |
| [Broken match](#broken-match) | `broken-match` |
| [Unusual clearing posting](#unusual-clearing-posting) | `unusual-clearing` |
| [Posting to a closed account](#posting-to-a-closed-account) | `posted-after-closed` |
| [Reconciled period changed](#reconciled-period-changed) | `reconciled-changed` |
| [Recognition file included](#recognition-file-included) | `recognition-file-included` |
| [Duplicate recognition entry](#duplicate-recognition-entry) | `recognition-duplicate` |
| [Schedule total mismatch](#schedule-total-mismatch) | `recognition-sum` |
| [Schedule without a rule or source](#schedule-without-a-rule-or-source) | `recognition-orphan` |
| [Due in a closed period](#due-in-a-closed-period) | `recognition-closed-due` |
| [Undeclared account in a schedule](#undeclared-account-in-a-schedule) | `recognition-rule-account` |

## The checks

| Check | Severity | Anchored to |
| --- | --- | --- |
| [Unbalanced](#unbalanced) | error | transaction |
| [Balance assertion](#balance-assertion) | error | transaction |
| [Assert directive](#assert-directive) | error or warning | file and line |
| [Syntax hledger 2 refuses](#syntax-hledger-2-refuses) | error | transaction, or file and line |
| [Included CSV not read](#included-csv-not-read) | error or warning | file and line |
| [Wildcard include not read in full](#wildcard-include-not-read-in-full) | warning | file and line |
| [Lot tracking](#lot-tracking) | error | transaction, or file and line |
| [Automatic posting rule](#automatic-posting-rule) | error | transaction |
| [Unknown account in a rule](#unknown-account-in-a-rule) | warning | account |
| [Unknown account tag value](#unknown-account-tag-value) | warning | account |
| [Unknown commodity tag value](#unknown-commodity-tag-value) | warning | file and line |
| [Account declared more than once](#account-declared-more-than-once) | warning | account |
| [Postings to an account with no type](#postings-to-an-account-with-no-type) | warning | account |
| [An account named for its type, with no type](#an-account-named-for-its-type-with-no-type) | warning | account |
| [Startup metric role on the wrong type](#startup-metric-role-on-the-wrong-type) | warning | account |
| [Customer name variants](#customer-name-variants) | warning | transaction |
| [Recurring revenue moved to deferred](#recurring-revenue-moved-to-deferred) | info | transaction |
| [Stock checks](#stock-checks) | warning | transaction |
| [Pending](#pending) | warning | transaction |
| [Uncategorized](#uncategorized) | warning | transaction |
| [Negative cash balance](#negative-cash-balance) | warning | account |
| [Missing description](#missing-description) | info | transaction |
| [Future date](#future-date) | info | transaction |
| [In transit](#in-transit) | info | transaction |
| [Broken match](#broken-match) | warning | transaction |
| [Unusual clearing posting](#unusual-clearing-posting) | info | transaction |
| [Posting to a closed account](#posting-to-a-closed-account) | warning | transaction |
| [Reconciled period changed](#reconciled-period-changed) | warning | transaction |
| [Recognition file included](#recognition-file-included) | warning | transaction |
| [Duplicate recognition entry](#duplicate-recognition-entry) | warning | transaction |
| [Schedule total mismatch](#schedule-total-mismatch) | warning | transaction |
| [Schedule without a rule or source](#schedule-without-a-rule-or-source) | info | transaction |
| [Due in a closed period](#due-in-a-closed-period) | warning | transaction |
| [Undeclared account in a schedule](#undeclared-account-in-a-schedule) | warning | account |

The first fifteen come from Ledgeline's engine. If you point the app at a plain `hledger-web` server instead, those engine checks are missing, and Ledgeline runs a simpler balance check of its own.

### Unbalanced

A transaction's postings don't sum to zero. The message says what is left over.

Ledgeline balances the way hledger does. A posting with a cost (`10 AAPL @ $150`) counts in the cost commodity. An entry with no cost written that leaves two commodities over, one going in and one going out (`-90 EUR` and `$100`), is a conversion: hledger works out the cost, and so does Ledgeline. Two commodities that both go the same way, or a third amount left over beside them, is unbalanced. Real postings and `[bracketed]` virtual postings each balance on their own. `(parenthesized)` virtual postings don't have to balance. Each group may leave out one amount, and two missing amounts in one group is also an error.

To fix it, correct the amount that is wrong, or leave one posting's amount blank so hledger fills it in.

### Balance assertion

A posting asserts a balance (`assets:checking  $-20 = $880`) and the account's running balance at that point is different. The message shows the asserted balance, the calculated balance and the difference.

Usually a transaction is missing, duplicated or entered with the wrong amount before that date. Find the difference, then fix the transaction that causes it. Change the assertion only if the assertion itself was wrong.

### Assert directive

An `assert` rule in the journal failed. hledger 2 added these rules: each one names a query and says that no posting, or some posting, should match it, once overall or in every period. For example, this rule says no asset account may ever go below zero:

```journal
assert none daily  type:A balance:<0
```

The message is the one hledger 2 prints, with the periods that failed and the balances that matched:

> books.journal:12: This assert directive failed in 27 of 57 periods: 2026-02-03, 2026-02-04, … These balances matched: 2026-02-03  assets:checking  $-700 …

Usually the rule found a real mistake, such as a missing deposit, so fix the transactions. If the rule is wrong, change it. A `skip DATE` or `skip FROM..TO` line indented under the rule leaves those dates out.

The same group shows a **warning** for a rule Ledgeline can't check. Ledgeline doesn't evaluate `any:`, `all:` or `expr:` queries, `depth:REGEX=N`, or relative dates such as `this month` or `last year`. The warning names what it couldn't check. hledger 2 still checks those rules, so run `hledger check` in a terminal to see whether they pass.

hledger 1.x doesn't check `assert` rules at all. See [hledger 2](../hledger-2.md).

### Syntax hledger 2 refuses

A line that hledger 1.x read without complaint, but that hledger 2.0 refuses. hledger 2 won't open the journal until the line is fixed. Ledgeline opens it anyway, reads the line the way hledger 1 did, and reports it here with hledger 2's message. The cases are:

- a number that contradicts the journal's `decimal-mark` directive: with `decimal-mark .`, `1.000,50` or `1.2.34`;
- an account name with an empty part, such as `assets::bank` or `expenses:`;
- a transaction code that is never closed: `2026-01-05 (K.17 HARBOR`. hledger 1.x refused this too. Ledgeline reads the `(` as part of the description. Close the code, or put `()` in front;
- a commodity symbol in parentheses with no quotes, such as `(A) 10`. hledger 2 reads `(` as the start of an amount expression. Quote the symbol: `"(A)" 10`;
- an `end apply year` or `end apply account` with no matching `apply`;
- a lot written as a subaccount (`assets:broker:{2026-01-15, $50}`) that isn't a valid lot;
- a regular-expression `alias` that hledger can't use, such as one whose replacement names a group the pattern doesn't have. Ledgeline leaves that alias out;
- a commodity alias claimed by two commodities, or an alias of an alias. Ledgeline keeps the first;
- a `commodity`, `format` or `D` amount with no decimal mark, such as `commodity $1000`, or `commodity $1000.00` after `decimal-mark ,`. hledger 1.x refused this too. Write `commodity $1000.00`.

Fix the line as the message says. See [hledger 2](../hledger-2.md).

### Included CSV not read

The journal `include`s [CSV data](../hledger-2.md#included-csv-data) (or a rules file) that Ledgeline couldn't turn into transactions, so they're missing from every tab. The message names the file and the row or rule to look at. It is:

- **an error** when hledger 2 refuses the journal too: there is no rules file beside the CSV, the CSV isn't there, a row has a date or amount the rules can't read, or a rule isn't valid;
- **a warning** when only Ledgeline doesn't read it: the rules hold a command (`source … |`), which Ledgeline never runs, or the file is in a place Ledgeline won't read. While it stands, Ledgeline doesn't run hledger on these books, because hledger would run the command.

Fix the row or the rule. For rules with a command, run the command yourself, save its output as a CSV file, and name that file in `source` instead.

### Wildcard include not read in full

An `include` with a wildcard, such as `include bank/*.journal`, also matches something hledger would read and Ledgeline won't. Everything else it matches is read. The message names what was left out:

- **a link** to a file or folder in a hidden or system location or on a network share, or, on iPhone and iPad, outside the folder you shared;
- **a hidden file or folder** (its name starts with a dot). hledger enters one that is two or more levels below a `**`, so an app's backups in `bank/.versions` can be read twice there;
- a pipe, socket or device, a name that can't be used on every system, or a folder with more than 10,000 files.

While it stands, the numbers here may differ from hledger's, and Ledgeline doesn't run hledger on these books, because it hasn't checked what hledger would read. Make the wildcard narrower, move the file into your journal's folder, or `include` the files by name. On iPhone and iPad, a linked file included by name can be found with **Locate…**.

### Lot tracking

hledger 2's lot tracking refuses an entry or a `lots:` tag. The message is hledger's own, followed by how it read each posting, for example:

> books.journal:7: Insufficient lots for commodity AAPL in account assets:broker: need 15 but only 10 available
>
> Postings were read as: dispose, unclassified.

Common causes:

- a sale of more units than the account's lots hold, often because a purchase or an opening balance is missing;
- a sale that names a lot the account doesn't hold;
- a purchase whose lot cost and price differ, such as `10 AAPL {$50} @ $55`;
- a `lots:` tag with a value hledger doesn't know, or `lots: NONE` on a `commodity` directive, where it isn't allowed. `NONE` goes on an `account` directive.

hledger 2 refuses the whole journal at the first such error. Ledgeline reports every one. It leaves the failing entry as it is written and carries on with the lots as they stood before it, so the numbers after it may be off until you fix it. See [Lots](../holdings/lots.md).

### hledger 1.x and lots

This group isn't a check on the journal. It appears when the book uses lots and the hledger Ledgeline runs for imports is version 1.x:

> This book uses lots, and the hledger Ledgeline runs (1.52.4) is 1.x, which reads lots differently: its own reports won't match Ledgeline's. Imports still work. …

Ledgeline's own numbers are unaffected. hledger 1.x tracks no lots, so `hledger` reports in a terminal, and anything Ledgeline runs through hledger, read the book differently. Switch to hledger 2 as described in [hledger 1.x and lots](../hledger-2.md#hledger-1x-and-lots).

### Automatic posting rule

With `--auto` on, an `=` rule would make hledger refuse the journal at this transaction. Either the rule's postings don't balance, or the rules added more than one posting without an amount here, or a rule's posting has only a balance. The message names the rule and its file and line. See [Automatic postings](automatic-postings.md#problems-a-rule-can-cause) for how to fix each.

### Unknown account in a rule

An `=` rule posts to an account that no `account` directive declares and no transaction uses. It is usually a typo. Correct the rule, or declare the account if it is new on purpose. See [Automatic postings](automatic-postings.md).

### Unknown account tag value

An `account` directive uses one of Ledgeline's account tags with a value it doesn't recognize. Ledgeline ignores the tag and falls back to its default, and the message says what that changes:

| Tag | Accepted values | What happens when the value is wrong |
| --- | --- | --- |
| `type:` | `A`, `L`, `E`, `R`, `X`, `C`, `V`, `G`, or `Asset`, `Liability`, `Equity`, `Revenue`, `Expense`, `Cash`, `Conversion`, `Gain` | The type is guessed from the account name. |
| `issection:` | `revenue`, `cogs`, `opex`, `depreciation`, `interest`, `tax`, `other` | The account goes to its default P&L section. |
| `cfsection:` | `operating`, `investing`, `financing`, `cash` | The account goes to its default cash flow section. |
| `bsterm:` | `current`, `noncurrent` | The account gets the default balance sheet grouping. |
| `holdings:` | `stocks`, `other`, `none` | The account lands on a Holdings tab by whether it holds a non-currency commodity. |
| `valuation:` | `cost`, `unrealized`, `depreciation`, `adjustment` | The account counts as cost basis, so any unrealized gain on that holding reads as zero. |
| `kpi:` | `recurring`, `usage`, `deferred-revenue`, `sales-marketing`, `rnd`, `ga`, `receivable`, `payable`, `prepaid` | The account has no role in the [startup metrics](../reports/startup-metrics.md) or in [revenue and expense recognition](accrual-recognition.md), so the figures that need it leave it out or hide. |
| `closed:` | a date written `YYYY-MM-DD` | The account is not treated as closed. |

The `valuation:` case matters most, because a zero gain looks like a holding that hasn't moved. Fix the spelling in the `account` directive. An empty value (`; bsterm:`) counts as no tag and is not reported.

The same warning appears for a correctly spelled tag on an account of the wrong statement, because the tag is ignored there:

| Tag | Ignored on | Why |
| --- | --- | --- |
| `issection:`, `isgroup:` | asset, liability and equity accounts | The income statement only shows revenue and expense accounts. |
| `bsgroup:`, `bsterm:` | revenue and expense accounts | The balance sheet only shows asset, liability and equity accounts. |
| `cfsection:`, `cfgroup:` | revenue and expense accounts | The [cash flow statement](../reports/cash-flow.md) counts those accounts only through net income. |

The type that decides this is the account's effective type, declared or guessed from its name. Remove the tag, or move it to the account it was meant for.

#### A type that looks like a typo

The same group also warns when an account's declared `type:` disagrees with its name and with one more piece of evidence. For example:

```journal
account expenses:ga        ; type:A, issection:opex, isgroup:G&A
account expenses:ga:rent   ; type:X
```

The message names the account, the type you wrote, the evidence and the file and line of the directive:

> account 'expenses:ga' is declared `type: A` (asset), but its name reads as an expense, its subaccounts are declared `type: X` (expense), and it carries `issection:` and `isgroup:`, which only income-statement accounts use. Did you mean `type: X`? … (declared at books.journal:11)

It warns only when the name's type differs from the declared type, and at least one of these is also true:

- the account has subaccounts with their own `type:`, and every one of them matches the name
- the account carries a tag that only the name's statement uses, such as `issection:` or `isgroup:` on an account declared as an asset, or `bsgroup:`, `bsterm:`, `cfsection:` or `cfgroup:` on one declared as an expense

A disagreement with the name alone is not reported, because it is often deliberate. `expenses:prepaid ; type: A` is not reported, and neither is a parent whose subaccounts have mixed types. Cash, Gain and Conversion count as Asset, Revenue and Equity, so `assets:bank ; type: C` is not a disagreement.

This warning is advice. Ledgeline still classifies the account by the type you declared, so until you fix it the account appears on the balance sheet, and anything posted to it directly, including a projection, is booked as an asset. When this warning fires, the separate "tag is ignored" warnings for the same account are left out, since fixing the type fixes those too.

The tags are explained on [Accounts](../settings/accounts.md), [Balance sheet](../reports/balance-sheet.md), [Income statement](../reports/income-statement.md) and [Holdings](../holdings/index.md).

### Unknown commodity tag value

A `commodity` directive has a `currency:` tag Ledgeline can't use. The value must be a three-letter currency code, such as `CAD`. Lower case is fine: `cad` reads as `CAD`. The message names the file and line.

Ledgeline ignores the tag, so the symbol keeps the currency it has without one: `$` is the US dollar, and `¥` has no code. Fix the value, or remove the tag.

The same warning appears when a later directive for the symbol names a different currency. Ledgeline uses the later one. Keep one `currency:` tag per symbol. See [The currency tag](../holdings/prices.md#the-currency-tag).

### Account declared more than once

The same account has more than one `account` directive. This often happens when each year's file declares its accounts at the top and the main journal includes both, or when a file is included twice. The message names the account and every file and line that declares it.

hledger accepts this and reads the directives as one account, and so does Ledgeline:

- Tags from every declaration apply, so `note: first` on one and `note: second` on the other both match.
- The account's position and order come from the first declaration.
- If the declarations give different types, hledger doesn't take the first. It ranks the types `A`, `L`, `E`, `R`, `X`, `C`, `V`, `G` and uses the one that comes latest in that list, whichever declaration has it. `type: C` and `type: A` give Cash; `type: L` and `type: E` give Equity. The message tells you which type is used.

Settings → Accounts shows and edits the first declaration and lists where the others are. A tag on another declaration still applies, so an edit on the first may not be the whole story. Keep one declaration and delete the others. To keep them on purpose, add `problems: duplicate-account-declaration` to any of the account's declarations. The **Ignore problems through** date doesn't hide this warning, because a declaration has no date.

### Postings to an account with no type

An account has postings of its own but no type, while the accounts declared under it all have one. In this journal, `ingresos` has no `type:` and its name isn't one hledger recognises, but its subaccounts are declared as revenue:

```journal
account ingresos:consultoria  ; type: R
account ingresos:cursos       ; type: R

2026-03-01 Client payment
    activo:banco             $500
    ingresos                $-500
```

Reports classify each posting by its own account's type, so the $500 posted to `ingresos` itself is left out of the income statement, as hledger leaves it out. The `ingresos` row of a report still reads as revenue, because a row stands for all the accounts under it.

Declare the parent's type, here `account ingresos  ; type: R`, or move the postings to one of the subaccounts.

### An account named for its type, with no type

An account has no type, but its name is the word for one in another language. hledger reads only English names as types, so in this journal nothing has a type, and every report leaves these postings out:

```journal
2026-03-01 Client payment
    Activo:Caja                 $500
    Ingresos:Consultoría       $-500
```

Problems names each account the words type: `Ingresos` is the Spanish word for revenue, and `Caja`, under an asset root, the word for a bank or cash account. The message gives the line to add, such as `account Ingresos  ; type: R`, and **Settings → Accounts** offers to declare all of them at once (see [Suggestions](../settings/accounts.md#suggestions)). A declared type puts the postings back in Ledgeline's reports, in Reporter's and in hledger's.

The words cover Spanish, German, French, Italian, Portuguese, Dutch, Japanese and Chinese. They come from GnuCash's translated account charts: the top-level names for the five main types, such as `Aktiva`, `Passif` or `資産`, and the names of bank and cash accounts under an asset root, such as `Girokonto` or `Conta corrente`. Case and accents don't matter, and `Ertraege` reads as `Erträge`. Ledgeline never classifies an account by these words on its own; they only suggest what to declare. An account with a `track:` tag, or with only `(account)` postings, isn't checked.

### Startup metric role on the wrong type

An account's `kpi:` tag doesn't fit its type. Each role expects one kind of account:

| `kpi:` | Expected type |
| --- | --- |
| `recurring`, `usage` | Revenue |
| `deferred-revenue`, `payable` | Liability |
| `sales-marketing`, `rnd`, `ga` | Expense |
| `receivable`, `prepaid` | Asset |

For example, `kpi: recurring` on `expenses:software` counts a cost as subscription revenue. The startup metrics still read the account in the role you gave it, so the figures are wrong until you fix it. The type that decides this is the account's effective type, declared or guessed from its name, and Cash counts as Asset. Usually the tag is on the wrong account, or the account's `type:` is wrong. Move the tag, or fix the type in [Settings → Accounts](../settings/accounts.md).

Only an account that declares `kpi:` itself is checked. A subaccount that inherits the role from its parent never triggers it, and neither does an account Ledgeline treats as a receivable or payable only because of its name. See [Startup metrics](../reports/startup-metrics.md#the-kpi-tag).

### Customer name variants

Two or more `customer:` values look like the same customer spelled differently. Ledgeline compares them after lowercasing, removing punctuation and spaces, and dropping a trailing legal suffix: `inc`, `llc`, `ltd`, `corp`, `co`, `gmbh`, `plc`, `sa` or `bv`. So `Contoso Ltd`, `Contoso Ltd.` and `contoso` are reported together. `Acme` and `Acme Labs` are not, because they differ by more than a suffix. The suffix has to be a separate word, so `Acme Co` reads as `acme` but `Costco` stays `costco`.

The finding lists every spelling in the group, with the date and description of one transaction for each, and points at the first of them. The [startup metrics](../reports/startup-metrics.md#customer-tags) count each spelling as its own customer, so one customer can read as a churn in one month and a new customer in the next. Pick one spelling and change the others, or give every variant the same `customer-id:` tag.

### Recurring revenue moved to deferred

A transaction debits an account tagged `kpi: recurring` and credits one tagged `kpi: deferred-revenue`. That is the "invoice to revenue, then move to deferred revenue" pattern. It is valid bookkeeping, and MRR still comes out right. But any `customer:` tag on the invoice is then on billings, not recognised revenue, so the startup metrics can't build per-customer figures from it.

The finding is reported once per recurring account. It points at the first such transaction, and the message gives how many there are. To get customer metrics, tag the recognition entries with `customer:` instead, or invoice straight to deferred revenue. See [Deferred revenue books](../reports/startup-metrics.md#deferred-revenue-books).

### Stock checks

Three checks come from the same engine as the [Holdings](../holdings/index.md) tab, so the two always agree:

- **Stock with no cost basis**: shares were acquired with no cost annotation, so their cost basis is unknown. Add a cost to the purchase, such as `10 AAPL @ $150.00`.
- **Negative share count**: the share count went below zero. An opening position was probably never entered. Add the purchase or an opening balance that brought the shares in.
- **Stock with no price**: a position has no market price and no usable cost, so Holdings leaves it out of the totals. Add a `P` price directive, or fetch prices from the Holdings tab.

These checks cover the whole journal, including transactions dated in the future. They skip counters: a unit that only appears in unbalanced virtual postings like `(github:stars)  1 star` is not a stock (see [Which tab an account lands on](../holdings/index.md#which-tab-an-account-lands-on)).

### Pending

The transaction is marked pending with `!`. Pending usually means "not yet confirmed by the bank". Once it clears, mark it cleared: click its status icon, or press <kbd>s</kbd> with the row under the cursor, until it shows a tick.

### Uncategorized

A posting goes to an account that was never categorized. The check flags:

- any account whose last part is `unknown` or `uncategorized`, such as `expenses:unknown`
- a bare top-level income or expense account with no subaccount, such as `expenses` on its own

"Top-level income or expense" is decided by account type, so it works for charts of accounts rooted at other names, like `cogs`. Recategorize the posting by clicking its account chip in the journal, or press <kbd>c</kbd> on the row.

hledger's CSV import writes `expenses:unknown` and `income:unknown` when no rule matched, so this check also finds imported rows that still need a category. A rule in your rules file fixes future imports. See [Imports](../imports/index.md).

### Negative cash balance

A cash account's balance is below zero today. A negative bank balance is either an overdraft or a booking mistake, such as a payment recorded against the wrong account or a missing deposit.

This check uses the same accounts as the Balances tab of the journal's insights panel. A red row there always has a finding here. Liabilities are not checked, because a negative liability balance means you owe money, which is normal. Accounts tagged `bsterm: noncurrent` are excluded.

### Missing description

The transaction has no description. Click the description cell or press <kbd>e</kbd> to add one.

### Future date

The transaction is dated after today. That is fine for scheduled payments. Otherwise it is usually a typo in the year or month.

### In transit

A posting on a clearing account is more than 10 days old and Find Matches has no partner to propose for it. The other half of the transfer was never imported, or a rule sent it somewhere else, or it was paid out in several pieces.

Click **Find match** under the finding. Ledgeline goes to the transaction in the journal and opens [Find match](transfer-matching.md#find-match-for-one-transaction) on it, which shows every exact partner at any date, combinations that add up, and nearby postings you can pick by hand. If the other half was never imported, import the missing statement or fix the rule. If the posting really has no other half, click **Ignore this side** there. See [Transfer matching](transfer-matching.md#problems).

### Broken match

A `match:` id isn't a valid link: it's on only one posting, on postings in different clearing accounts or in one transaction, on a posting outside a clearing account, or on postings that no longer add up to zero. Usually one half of a linked transfer was edited or deleted after it was linked.

Click **Unlink** under the finding, then **Unlink** again to confirm. That removes the broken `match:` id from every posting that carries it, and the transactions are otherwise left as they are. Then match them again. See [Transfer matching](transfer-matching.md#problems).

### Unusual clearing posting

A posting on a clearing account has a cost (`@`) or a balance assertion, so Find Matches can never pair it. Move the cost or assertion to the real account's posting.

### Posting to a closed account

A posting is dated after its account's `closed:` date. The date can be on the account itself or on a parent, since subaccounts inherit it:

```journal
account assets:bank:old  ; closed: 2026-06-30
```

A posting on the closing date itself is fine. The transaction may be a late entry for the wrong account, or the account isn't really closed yet. Move the posting to the account that replaced it, or change or remove the `closed:` tag in [Settings → Accounts](../settings/accounts.md). A closed account also no longer appears in account pickers and autocomplete after its date.

### Reconciled period changed

A `Statement balance` entry records what your statement said (`statement:995.00`), and the entries on that statement no longer add up to it. The problem is on that entry, and the message says how far off it is:

> March 31 no longer matches your checking statement. It's off by $7.50 since you reconciled it. “Bookshop” on March 20 isn't cleared, so it may be new.

Something dated by that day was added, deleted, or given another amount, date or account since you reconciled. When one entry is exactly the difference and either isn't cleared or looks like a copy of another, the message names it. That is a likely cause, not a certain one: the journal keeps no copy of what it said before, so a deleted or edited entry can't be named.

**See what changed** opens the [Reconcile](reconciling.md) page on that account. For each likely entry, choose:

- **It wasn't on that statement** when the entry is real but the bank hadn't seen it yet. Ledgeline corrects the statement's record and any later ones, and the entry waits for the next statement.
- **It's a duplicate, delete it** when it is in your books twice.
- **Open it** to put its amount, date or account back.

When no entry stands out, or the statement itself was reconciled wrongly, **Reopen** goes through it again. Only an account's newest statement can be reopened. When there are later ones, take those back first.

[Undo](index.md#undo) takes back any of these.

A change carries into every later statement, so only the first period it touches is listed. Changing a payee, a category or a note never causes this. If the entry's `statement:` value isn't a plain number, the message says the period can't be checked.

This check counts everything through the end of the statement's day. hledger's [balance assertion](#balance-assertion) stops at the entry's place in the file, so an entry of the same day further down is caught here and not by hledger. See [Reconciled entries](../imports/qif.md#reconciled-entries) for how the tags work.

The next six checks run only when the [revenue and expense recognition](accrual-recognition.md) helpers are on. They compare the journal with the schedules in the recognition file.

### Recognition file included

The journal `include`s the recognition file. hledger and the Budget tab then read every schedule as a budget goal. Ledgeline doesn't load the file a second time and keeps every recognition rule out of the budget, but hledger itself will still count them. Remove the `include` line, and read the file with `-f` next to the journal instead. See [The recognition file](accrual-recognition.md#the-recognition-file).

### Duplicate recognition entry

Two or more transactions carry the same `recognition:` and `recognized:` values, so each is the entry for the same schedule and period. The period's revenue (or expense) is counted twice. Each copy is flagged. Delete all but one.

### Schedule total mismatch

A schedule no longer adds up. Either its rules, posted entries and adjustments don't sum to the deferred line they spread, or a posted entry's amount differs from its rule's. This usually means the source transaction or an entry was edited outside Ledgeline. Open the source transaction in the editor and save the schedule again. The [restatement preview](accrual-recognition.md#changing-a-schedule-restatement) shows what it will rewrite.

### Schedule without a rule or source

A schedule id is incomplete. Either a posted entry or a source posting names an id with no rule in the recognition file, or a rule's id has no source posting carrying `recognition:` with that id. Usually the recognition file was edited, replaced or not committed alongside the journal. Restore the rules, or open the source in the editor and set up the schedule again. This is information, not an error, because the entries already posted are real transactions and count as they are.

### Due in a closed period

An entry fell due on or before the ledger's `closed-through` date and was never posted. Ledgeline won't post into a closed month. Post it from the Recognition overlay's closed-period row, which writes one adjustment dated today. See [Closed periods](accrual-recognition.md#closed-periods).

### Undeclared account in a schedule

A recognition rule posts to an account that no `account` directive declares. `hledger check` with strict account checking would refuse the entries it generates. Declare the account, or correct the rule's account in the editor.

## Related pages

- [The journal](index.md)
- [Accounts](../settings/accounts.md)
- [Revenue and expense recognition](accrual-recognition.md)
- [Keyboard shortcuts](keyboard.md)
