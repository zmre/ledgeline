---
title: Accounts
description: "Declare, tag, rename and close accounts from Settings → Accounts, without hand-editing account directives."
order: 10
tags: [account-tags, reports, holdings]
---

# Accounts

Settings → Accounts edits your chart of accounts: the `account` directives in your journal. Each directive names an account and can carry tags in its comment:

```journal
account assets:bank:checking  ; type: C, bsgroup: Cash and cash equivalents, opened 2019
```

The comment can continue on indented `;` lines directly under the directive. Ledgeline reads tags there exactly as hledger does:

```journal
account expenses:food  ; type: X
  ; budget: monthly
  ; groceries and eating out, track: sum
```

- Only `;` lines count, indented by at least one space or a tab. The first line that isn't one ends the comment: a blank line, a line at the left edge, an indented `#` or `*` comment, or a subdirective such as `alias groceries` or `note …`. Tags after that are not the account's, in hledger or in Ledgeline.
- A tag's value runs to the next comma or the end of its line.
- A tag written twice keeps both values (`tag:dup=one` and `tag:dup=two` both match). Where only one value can count, such as `type:`, the first one wins.

Ledgeline's reports read several of those tags. This tab puts each one in a labelled field, so you don't have to remember the spelling or the allowed values. It can also rename an account, tag several accounts at once, and close one.

![Settings → Accounts with assets:bank:checking open in the editor](images/accounts.png)

## The account table

The table lists every account the journal knows about: every account a posting uses, plus every account an `account` directive declares, even if nothing posts to it yet. For each one it shows the type, the tracker kind if any, when it was last used, and its tags. Its balance is at the top of the account when you open it (this year's total for revenue and expenses). An account that holds several commodities shows the currency your books use most and how many more there are, as in `$1,200.00 and 60 more`.

An account that only appears in postings is shown in italics with an **undeclared** badge. hledger accepts such accounts, but they have no directive, so they have no tags and no declared type. A type in italics with a dashed underline is guessed from the name; a grey one is inherited from a parent.

The views above the table narrow it to **Money** accounts (those with a type), **Trackers**, or **Needs a look**: accounts with a suggestion, or used in postings but never declared. The filter box matches account names, and also takes:

| Filter | Shows |
| --- | --- |
| `type:X` | accounts of that type (`type:a` includes Cash) |
| `track:` or `track:sum` | trackers, or one kind |
| `undeclared` | accounts with no directive |
| `closed` | accounts with a `closed:` date |
| `issection:opex` | accounts whose own tag has that value |

To add an account nothing uses yet, press **New account** (<kbd>n</kbd>), type its full name and press **Open**. Nothing is written until you press **Save**.

## Editing an account

Click an account, or move to it with <kbd>j</kbd> and <kbd>k</kbd> and press <kbd>Enter</kbd>. It opens in place under its row. The left side says what the account is: its type and where that comes from, how many postings it has, when it was first and last used, and which file and line declare it. Suggestions sit below that. The right side has four tabs, <kbd>1</kbd> to <kbd>4</kbd>.

**Basics** holds the Type, the Display name and the Note. Pick one of the five main types; Cash, Gain and Conversion are a checkbox under Asset, Revenue and Equity. With the Type buttons focused, <kbd>A</kbd> <kbd>L</kbd> <kbd>E</kbd> <kbd>R</kbd> <kbd>X</kbd> pick a type and <kbd>C</kbd> <kbd>G</kbd> <kbd>V</kbd> toggle the subtype. A type that is only guessed or inherited shows dashed, and nothing is written until you pick one yourself.

**Money** shows only what applies to the type: the income statement section and line for revenue and expenses; the balance sheet line and term and the cash flow section and line for assets, liabilities and equity; and the Holdings tab and valuation role for non-cash assets. Then the roles: the `kpi:` role (only the roles that fit the type), the Clearing account checkbox and the Closed date. A Ledgeline bank link on the account is shown here too, read-only.

**Tracking** appears only when the account already has Track tags or looks like a tracker. Ledgeline keeps these tags but doesn't use them; Ledgeline Reporter, a separate app, shows such accounts in Track. Goals are budget lines, edited in [Budget](../budget.md).

**Advanced** lists every tag: the account's own (editable), the ones it inherits from a parent (with **Override**), and any you removed (with **Undo**). Each row says what reads the tag. You can also edit the `account` line itself: change the text and the fields follow it. For an undeclared account, Advanced shows which file the new line goes into, and you can change it.

| Field | Tag | Values | Read by |
| --- | --- | --- | --- |
| Type | `type:` | Asset (`A`), Liability (`L`), Equity (`E`), Revenue (`R`), Expense (`X`), Cash (`C`), Conversion (`V`), Gain (`G`) | Every report. See [account types](#account-types) below |
| Display name | `name:` | Free text | Row labels on the [P&L](../reports/income-statement.md#how-accounts-inside-a-line-are-laid-out), [Balance sheet](../reports/balance-sheet.md) and [Cash flow](../reports/cash-flow.md); not inherited by subaccounts. [Holdings › Other](../holdings/index.md) also reads it, and there a subaccount does inherit it |
| Income statement section | `issection:` | `revenue`, `cogs`, `opex`, `depreciation`, `interest`, `tax`, `other` | [Income statement](../reports/income-statement.md) |
| Income statement line | `isgroup:` | Free text | [Income statement](../reports/income-statement.md) |
| Balance sheet line | `bsgroup:` | Free text, with suggestions such as "Cash and cash equivalents" and "Investments" | [Balance sheet](../reports/balance-sheet.md) |
| Balance sheet term | `bsterm:` | `current`, `noncurrent` | [Balance sheet](../reports/balance-sheet.md), [Cash flow](../reports/cash-flow.md) |
| Cash flow section | `cfsection:` | `operating`, `investing`, `financing`, `cash` | [Cash flow](../reports/cash-flow.md) |
| Cash flow line | `cfgroup:` | Free text | [Cash flow](../reports/cash-flow.md) |
| Holdings tab | `holdings:` | `stock`, `other`, `none` | [Holdings](../holdings/index.md) |
| Valuation role | `valuation:` | `cost`, `unrealized`, `depreciation`, `adjustment`, `mark` | [Holdings](../holdings/index.md), [Cash flow](../reports/cash-flow.md) |
| Role | `kpi:` | `recurring`, `usage` (revenue); `sales-marketing`, `rnd`, `ga` (expenses); `receivable`, `prepaid` (assets); `payable`, `deferred-revenue` (liabilities) | [Startup metrics](../reports/startup-metrics.md) on Insights, aging, and [revenue and expense recognition](../journal/accrual-recognition.md#when-the-helpers-appear). It doesn't change any statement |
| Clearing account | `clearing:` | No value | [Transfer matching](../journal/transfer-matching.md) |
| Closed | `closed:` | A date, `YYYY-MM-DD` | Account pickers and [Problems](../journal/problems.md) |

A clearing account holds both halves of transfers between your own accounts while they are in transit, and Find Matches pairs the halves on it. Subaccounts inherit the tag, so on a subaccount of a clearing account the box shows ticked and greyed out, with the account it comes from.

If a fixed-value tag in your file holds a value Ledgeline doesn't know, such as `holdings: shares`, the field shows "Not set" and Advanced flags the row: "Not a holdings value… Kept as written." A save keeps it, so nothing in your file disappears because the editor didn't recognise it.

## Suggestions

When an account is missing something a report needs, a card says what to add and why, for example "Set the type to Expense" on an account whose type is only guessed from its name. **Apply** (<kbd>a</kbd> for the first card) fills in the field; nothing is written until you save. **Not now** hides the card for that account. Ledgeline remembers that per ledger in `ui-prefs.toml`, never in your journal.

| Suggests | When |
| --- | --- |
| A `type:` | The type is only guessed from the name, so renaming the top-level account (or a non-English chart) would drop it from the reports |
| The type its name gives | Its name is a type's word in another language, such as `Ingresos` (revenue) or `Girokonto` (a bank account), and nothing declares its type. It's written on the account the word names, usually the top-level one, which covers the accounts under it. See [Names in other languages](#names-in-other-languages) |
| Picking a type | The account has postings but no type at all, and its name doesn't suggest one |
| `type: C` | An asset named bank, checking, savings or cash (or a bank or cash account's name in another language, such as `Girokonto`), or linked to bank sync, is declared `A` |
| `kpi: receivable` or `kpi: payable` | The account sits under a parent named receivable (or payable), or its postings carry `invoice:` (or `bill:`), and no role is set. It is written on that parent, which covers every customer account under it; aging and recognition read a parent's role |
| `kpi: deferred-revenue` | A liability named deferred or unearned has no role |
| `bsterm: noncurrent` | An asset or liability named mortgage, loan, property or vehicle has no term |
| A sibling's tag | At least half of its declared siblings of the same type share an `issection:`, `bsgroup:`, `bsterm:`, `cfsection:` or `kpi:` it lacks |
| `clearing:` | An account named transfers or clearing whose postings net to zero |

### Names in other languages

hledger reads only English names as types, so a chart of accounts in another language, such as `Activo`, `Pasivo`, `Ingresos` and `Gastos`, has no types until you declare them, and the reports leave it out. When the names are the words for account types, a box above the table lists each account with the type its name gives, such as `Ingresos → Revenue (Spanish)`. **Declare these types** writes a `type:` on each in one save, into the file that holds the accounts' declarations. **Not now** hides the box for those accounts, as a card's **Not now** does. The same accounts show in [Problems](../journal/problems.md#an-account-named-for-its-type-with-no-type).

The words cover Spanish, German, French, Italian, Portuguese, Dutch, Japanese and Chinese, from GnuCash's translated account charts: the top-level names for the five main types, and the names of bank and cash accounts under an asset root. A word that is equity under a liability root, such as `Passiva:Eigenkapital` in a German chart, is offered as Equity. The words never type an account by themselves: what you declare is what Ledgeline, Reporter and hledger all read.

## Tagging several accounts at once

Tick the box on each row, or press <kbd>space</kbd> on the row under the cursor. <kbd>⌘A</kbd> (<kbd>Ctrl+A</kbd>) selects every account shown. A bar appears at the bottom: pick a tag and a value, or tick **Remove this tag instead**. The table shows the pending tag on each row that would change, and the bar counts how many lines change and how many are new declarations. **Save** writes them all in one go. If any file changed on disk since Ledgeline read it, nothing is written.

## Renaming an account

**Rename…** (<kbd>r</kbd>) renames the account and every account under it, in every posting and in their `account` directives. First press **Preview**: it counts the postings, transactions and declarations it would change, file by file. Then press **Rename**. All files are written or none are, and Ledgeline refuses if the journal changed since the preview.

A few things to know:

- Renaming into an account that already exists merges the two. The preview says so, and the merge can't be undone from here.
- In a merge, the old `account` line goes, with its indented comment lines, but what it said moves onto the existing account's line: any tag that account doesn't have yet (tags on its indented `;` lines included), and the comment's text. The preview lists the tags that move. If both accounts have the same tag with different values (`type: A` and `type: L`, say), Ledgeline refuses the merge and says which tag; change one first. A comment too long to fit on the line, or an indented `#` comment that hledger ignores, is listed in the preview and goes with the old line.
- If the old `account` line has `alias` lines (or another subdirective, such as `note`) under it, the merge keeps that line and its subdirectives, and the preview warns you. Its postings still move and its other tags still move onto the existing account. Remove the old line by hand once you no longer need its aliases.
- Budget goals (`~`) and automatic posting rules (`=`) that name the old account are left as written. The preview counts them, so you can change them by hand.
- A rename is your own edit, so it writes through to included files outside your journal's folder. The preview lists them. Any new `account` line it adds goes into your journal's folder.

Save or revert other changes to the account before renaming it.

## Closing an account

Set **Closed** on the Money tab to the account's last day. After that date the account no longer appears in the account pickers where you enter or recategorize postings, and any posting dated later shows up in [Problems](../journal/problems.md) as a posting to a closed account. Reports and filters still show its history. Subaccounts inherit the date. hledger itself ignores the tag.

## What a save writes

The editor shows the line a save will write along the bottom, with added tags in green and removed or changed ones in red. <kbd>y</kbd> copies it.

Saving an existing account rewrites only that line's comment, from the `;` to the end of the line. The account name and anything before the comment stay exactly as they were. The new comment lists the tags in the table's order, then the Track tags, then your other tags, then the note, all joined by commas:

```journal
account assets:brokerage:vti  ; type: A, holdings: stock, yahoo: VTI, bought through work
```

This means hand formatting inside a comment, such as extra spaces or a different tag order, is normalised the first time you save that account from here. A comment that continues on indented `;` lines is folded onto the `account` line, since all its tags are written there. Lines you don't touch are left byte for byte. Changing one tag from Ledgeline Reporter's Track or from the assistant is different: it edits the tag on whichever line holds it and leaves the other lines alone.

Saving an undeclared account adds a new `account` line. It goes right after the last `account` line in the target file, or at the end of the file if that file has none.

**Remove declaration** (<kbd>⌘⌫</kbd>, on the Advanced tab) deletes the declaration line, and the indented lines under it, when you save. The save doesn't touch transactions that use the account, so the account goes back to being undeclared.

## Where declarations live

Ledgeline finds the files that already hold `account` directives and lists only those. It never guesses from file names.

An account can be declared more than once, for example when each year's file declares the same accounts. hledger reads all the declarations as one account with every declaration's tags. The table lists the account once. Opening it shows and edits the first declaration, and lists where the others are. [Problems](../journal/problems.md#account-declared-more-than-once) warns about each such account and explains which type hledger uses when the declarations disagree.

When your journal declares no accounts yet, the tab offers to create `accounts.journal`. Pressing **Create accounts.journal** writes that file next to your main journal, with a short comment header, and then appends `include accounts.journal` to the end of the main journal. The file is written first, so a failure on the second step leaves an unused file rather than a journal that can't be read. Ledgeline won't create the file if your journal already declares accounts, and it never overwrites an existing `accounts.journal`.

A new declaration goes into the file that declares its nearest parent, so a new customer account lands beside the others. Otherwise it goes into the last file in the list. Right after you create `accounts.journal`, that is the new file. You can pick another on the Advanced tab.

## What the editor refuses

The editor checks your input as you save, and the engine checks it again before writing. It refuses:

- an account name that is empty, starts or ends with a space, contains a control character, contains `;` or `#`, or contains two spaces in a row (hledger reads two spaces as the end of the name)
- a comma in any tag value, because tags are separated by commas
- a tag name with a space, a comma or a colon in it
- the same field's tag twice, such as two `type:` tags
- a Closed date that isn't a real `YYYY-MM-DD` date
- a note that would read back as a tag. A note like `see: invoice 12` contains a colon, so hledger would read it as a tag named `see`. Remove the colon or the comma before it

If the file changed on disk after Ledgeline read it, Ledgeline refuses the save and writes nothing. Use **Reload and discard my changes**, then make the edit again.

## Keys

Press <kbd>?</kbd> for the full list. In the table:

| Key | Does |
| --- | --- |
| <kbd>j</kbd> <kbd>k</kbd>, <kbd>g g</kbd> <kbd>G</kbd> | Next, previous, first, last account |
| <kbd>Enter</kbd> or <kbd>e</kbd> | Open the account |
| <kbd>/</kbd> | Filter |
| <kbd>v</kbd> | Next view |
| <kbd>n</kbd> | New account |
| <kbd>space</kbd>, <kbd>⌘A</kbd> | Select a row, select all shown |
| <kbd>t</kbd>, <kbd>⌘S</kbd>, <kbd>Esc</kbd> | With a selection: set a tag, save, clear |

With an account open:

| Key | Does |
| --- | --- |
| <kbd>1</kbd>–<kbd>4</kbd> | Basics, Money, Tracking, Advanced |
| <kbd>a</kbd> | Apply the first suggestion |
| <kbd>t</kbd> | Add a tag |
| <kbd>E</kbd> | Edit the directive text |
| <kbd>y</kbd> | Copy the directive |
| <kbd>[</kbd> <kbd>]</kbd> | Previous or next account, kept open |
| <kbd>r</kbd> | Rename |
| <kbd>⌘S</kbd>, <kbd>z</kbd> | Save, revert |
| <kbd>⌘⌫</kbd> | Remove the declaration (Save confirms) |
| <kbd>Esc</kbd> | Leave the field, then close the account |

## Account types

Reports use hledger's account types to decide whether an account is an asset, a liability, income and so on. Ledgeline works out an account's effective type in this order, the same everywhere: reports, journal searches, `=` rules and `assert` directives:

1. The account's own `type:` tag.
2. The `type:` tag of its nearest declared parent. A `type: L` on `liabilities` covers `liabilities:visa`.
3. A guess from the name, the same one hledger 2 makes. The top-level name must be one of these words exactly, in any case: `asset` or `assets`; `liability`, `liabilities`, `debt` or `debts`; `equity`; `income`, `incomes`, `revenue` or `revenues`; `expense` or `expenses`. So `debts:visa` is a liability, but `incometax:federal` gets no type. An asset account with a segment named `cash`, `bank`, `check`, `checking`, `cheque`, `chequing`, `savings`, `saving` or `current` is treated as Cash. Under `equity`, a second segment of `trading`, `trade(s)` or `conversion` is Conversion. Under an income root, a second segment such as `gains`, `losses` or `capital gains` is Gain.

A name that stands for a group of accounts has one more step: when none of the three gives it a type, it takes the type all its declared subaccounts agree on. That's a report row cut to a depth, a parent in the accounts list with no postings of its own, a budget goal or projection line on a parent, and the signs of an automatic posting rule's amounts when it matches a parent. A posting is never classified this way. A posting to `ingresos` itself, with no type of its own, is left out of the reports even when its subaccounts are revenue, and [Problems](../journal/problems.md#postings-to-an-account-with-no-type) says so.

hledger differs in one case. When some account declares a Cash, Conversion or Gain type, hledger stops guessing that type from other accounts' names unless the base type (Asset, Equity or Revenue) is declared too. With only `account assets:checking  ; type: C` declared, hledger reads `assets:savings` as a plain asset and Ledgeline reads it as Cash. Declaring `account assets  ; type: A`, or a type on each account, makes the two agree.

If none of these steps gives an account a type, the type-based reports leave it out. If a report shows zero where you expect money, check the account's type here first. This matters most for charts of accounts that don't use English root names, such as `activo` or `gastos`. Those get nothing from step 3 and need a `type:` tag. When the names are type words in another language, Ledgeline offers to declare them for you; see [Names in other languages](#names-in-other-languages).

Cash (`C`) counts as an Asset, Gain (`G`) as Revenue and Conversion (`V`) as Equity, matching hledger.

A declared type always wins over the name, even when the two disagree. `expenses:prepaid ; type: A` is a fine way to keep prepaid expenses on the balance sheet. When a declared type disagrees with the name *and* with something else about the account, it is more likely a typo, and [Problems](../journal/problems.md#a-type-that-looks-like-a-typo) says so. Ledgeline still classifies the account by the type you declared.

The dropdown writes the single-letter codes. If you edit the file by hand, hledger also accepts the singular words (`Asset`, `Liability`, `Expense` and so on), and Ledgeline reads every spelling hledger 2 does. Ledgeline also reads the plurals and `income`, which hledger rejects, so it classifies those accounts instead of dropping them. Use the single letters if you also run hledger from a terminal.
