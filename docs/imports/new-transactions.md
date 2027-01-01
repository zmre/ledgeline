---
title: New transactions
description: "Drop a statement, pick the rules file that reads it, check the preview, and write the transactions into your journal."
order: 10
tags: [imports]
---

# New transactions

The New Transactions tab imports one statement file into your journal. Ledgeline writes nothing until you have seen exactly what hledger proposes and pressed **Write changes**.

## Drop a statement

Drag a file onto the dashed panel, or press **Choose file…** to pick one. Ledgeline takes one file at a time, because one import is one statement going into one journal. (Apple receipt emails are the exception: see below.) If the file is in a format it can't read, such as a PDF, Ledgeline refuses it and says why.

![The New Transactions tab before a drop: the dashed drop panel with its Choose file button](images/new-transactions.png)

Ledgeline converts the file to a CSV and shows a short preview of the rows it read. It also reports anything it had to guess, such as the delimiter, the text encoding, or which sheet of a workbook it read. If the statement's own totals don't match its rows, it says so, which usually means a column was misread.

While you work, the converted copy sits in a private temporary folder that only your user account can open. Ledgeline removes the folder when you quit. If the app crashes or is forced to quit, the next start removes it.

If the file is a QuickBooks Online Journal export, Ledgeline opens a different panel. See [Importing from QuickBooks](quickbooks.md).

### Apple receipt emails

Drag Apple's "Your receipt from Apple." emails out of Mail onto the panel, as `.eml` files, or drop a mailbox exported from Mail (the `mbox` file inside the exported `.mbox` folder). Several `.eml` dropped together become one import. Ledgeline turns the receipts into one CSV with a row per item, the same CSV the `ledgeline-apple-email-import` command writes, and then reads it like any other. A rules file with that CSV's `fields` line is the match. If you have none yet, **Create rules file…** starts from the rules that come with the importer: each item is booked to `expenses:unknown`, or by category, against `assets:clearing:apple`, the account your card's `APPLE.COM/BILL` charges should pay into. Change the accounts to your own.

Ledgeline imports the receipts it can read and skips the rest. A receipt that can't be read or doesn't add up is left out, and a warning above the preview names it by date and order number with the reason (the first five; the rest are counted). Book a skipped receipt by hand, or the clearing account comes up short. Emails in the drop that aren't Apple receipts are skipped too, and the preview says how many. Only a drop with nothing to import is refused: no Apple receipt in it, every receipt skipped, or every item free.

### A file with several accounts

Some banks put every account in one download, especially QuickBooks Web Connect (`.qbo`) files. Ledgeline lists the accounts above the preview, each with the last four digits of its number, its type, how many transactions it holds and its balance. It reads one account at a time. Import the first, then choose the next and import that. Each account gets its own rules file and its own CSV, and the CSV name includes the last four digits (`download-7592.csv`). That keeps each account's `.latest` record separate.

## Choose a rules file

Under **Read it with**, Ledgeline lists the `*.rules` files beside your journal that fit this data, best match first. Each card shows a score, the signals behind it (for example, whether the columns and dates line up), and a sample of the transactions that file would produce. Pick the one whose sample looks right.

The last option, **Don't import, just save the CSV**, writes the converted file and leaves your journal alone.

If no rules file fits, the list says so and offers **Create rules file…**. That drafts a new one from your data. See [Creating a rules file](create-rules.md). The same button appears under the list when files do fit, as **Create a new rules file…**. Use it when a file fits the columns but belongs to a different account. Every QBO file has the same columns, so a rules file written for one bank's QBO fits every other bank's too.

When files score the same percentage, the one whose name or `account1` shares a word with the statement's file name, or the account's last four digits, is listed first. With `amex-activity.qbo`, `amex.csv.rules` comes before `chase.csv.rules`.

## Where it goes

The **Where it goes** box has two fields.

- **CSV file** is where the converted CSV is saved, relative to the folder your journal is in. hledger keeps its import state, a `.latest` file, beside this CSV, so use the same name each time you import from the same account. If a line in that file (or in the `.seen` file that rules with `dedup uid` use) is damaged, the import stops and names the line, as hledger's does. Correct or delete the line, and import again.
- **Import into** is the journal file the transactions are appended to. Ledgeline lists the journal files it can see and can write to. In a journal split across `include`d files, pick the file for the year or account you are importing.

Ledgeline always checks balances against the whole journal you opened, not only the file you are writing to. [Two journals](../development/imports-internals.md#two-journals-for-writing-and-for-reckoning) explains why that matters for split journals.

## Check the statement balance

The **Statement balance** box is optional. Type the closing balance from your statement, its date and the account it belongs to. OFX files often include the balance and the date, and then Ledgeline fills them in for you. Leave the date empty to use the newest date in the file.

Ledgeline adds up the account on that day with the new transactions in it, and says "Everything matches" or how far off it is. This is the same check the [Reconcile page](../journal/reconciling.md) makes:

- An entry the bank hasn't seen yet, such as an uncashed check, doesn't make a correct statement look wrong. Ledgeline can tell when the entry is tagged `outstanding:`, or when it is unmarked and the rest are marked cleared (`*`) or came from the bank. The preview names the entries it left out.
- An entry tagged `outstanding:` may have reached the bank since. If the statement only adds up with it, the preview names it, and recording the balance marks it as on this statement.
- When it can't tell, it doesn't guess. If one entry is exactly the difference, the preview asks about it by name.
- Entries dated after the statement don't count.
- Money in subaccounts counts if that is what makes it match. Otherwise the account is checked by itself, unless subaccounts are all it has.

An account your journal doesn't have is refused, with the likely name when there is one.

**Record it in the journal once it matches** is ticked to begin with. The import then adds the same `Statement balance` entry that finishing a statement on the Reconcile page does, and tags what the bank hadn't seen as `outstanding:`. The account is [reconciled](../journal/reconciling.md) through that day, and hledger checks the balance whenever it reads your journal. To take it back, remove that statement on the Reconcile page. While the balance is off, nothing is imported with this ticked. To import anyway, untick it, then use Reconcile to find the difference.

Nothing is recorded twice, and nothing is recorded behind a later statement. The preview says so when it applies.

## Preview before writing

Press **Test Import** to run a dry run. It writes nothing: Ledgeline works out what the import would add and shows the result under "Nothing has been written yet". The panel shows:

- a status line, and the proposed transactions exactly as they will be appended;
- a warning if the import would silently drop rows dated on or before the last import from this CSV, as `hledger import` does. Rows your journal already holds by [id](#re-downloading-a-statement) aren't counted, because they aren't missing;
- a note counting the rows a `skip` or `end` rule in your rules file dropped;
- the check numbers and memos the statement has and the rules file doesn't use, with their lines. A rules file that never mentions a column isn't an error, so nothing else would tell you. Give the column a field in [Edit Rules](rules-editor.md), `code` for a check number and `comment` for a memo, if you want to keep them;
- the balance check, if you gave a balance;
- any accounts your [account aliases](../settings/account-aliases.md) would rename, measured by running the import with and without them;
- a notice if a plain `hledger import` from a terminal would produce different account names, with a one-click fix that writes the matching `--alias` lines to `hledger.conf`;
- rows matched by id, described in [re-downloading a statement](#re-downloading-a-statement);
- a `ledgeline import …` command that repeats this import from a terminal.

If the rules file can't read the statement, the panel shows the error unedited. It names the rules line or the row it stopped at.

### When you edit the rules file

The dry run and the rules-file cards follow your rules files. If you change one while the import is open, in the [rules editor](rules-editor.md) or in another program, Ledgeline catches up within a few seconds:

- The cards under **Read it with** update their samples, scores and signals. That includes changes to any rules file a card's file brings in with `include`.
- If the dry run is showing, it runs again with the new rules.

Ledgeline compares the files' contents, so saving a file without changing it does nothing. The header's refresh button updates both straight away, and **Test Import** runs the dry run again.

The cards stay in the order they had when you dropped the file, even if a score changes, and the rules file you picked stays picked. A rules file you create while the import is open, in another program or in **Edit Rules**, is added after the other cards once it fits the data. If a card's file stops fitting, for example because an edit left it with an error hledger refuses, its card is removed until the file is fixed. Your choice is kept, and the card comes back selected. The automatic check doesn't read rules files that have no card, so if you fix one that didn't fit before, press the refresh button to see its card.

Your review edits stay through the dry run's re-run. An edit the new rules now make for you is dropped, and an edit to a row the rules changed is kept and counted under "need another look". After **Write changes**, nothing runs again and the cards stop updating.

## Review before writing

Once the dry run is ready, two buttons appear between the proposed transactions and **Write changes**. They open the same card-by-card [review](../journal/review.md) the Journal uses, over the transactions this import would add.

![The dry-run panel's review strip, boxed: Categorize 1 and Review All 5, a note that review is optional, and the Write changes button below it](images/review-before-write.png)

- **Categorize** brings up the transactions no rule categorized. Its count leaves out any you have already fixed.
- **Review All** brings up every transaction in the import.

Press <kbd>u</kbd> or <kbd>r</kbd> to open them from the keyboard.

Review here is optional, and nothing you do in it is written until you press **Write changes**. Categorizing, renaming, tagging, **Reviewed** and **Ignore** all become edits that **Write changes** applies along with the import. When you close the review after saving a card, the dry run runs again, and the proposed transactions show your edits exactly as they will be written. **Reviewed** writes the transaction with `reviewed:` and today's date. Transactions you don't review are written without the tag.

**Write changes** is always available. You can close the review halfway, or never open it, and the import writes whatever is left as hledger proposed it. Uncategorized rows stay in your fallback account, as they would without review.

A line under **Write changes** counts what the write will apply, for example "2 reviewed edits · 3 existing transactions edited". If the import changed under an edit, for example because the rules file was edited in another tab, the line adds "K need another look". Open it to see each such edit with what it does, and discard it or keep it.

The `ledgeline import …` command below doesn't carry review edits. When you have some, a note under it says how many, and that the command line imports without them.

### Similar transactions in two places

On an import card, Similar has two groups, each with its own count and its own check-all box.

- **Similar in this import** lists other transactions in the same statement. Checking them changes what the import writes.
- **Similar already in the journal** lists unreviewed transactions you imported before. Checking them edits those existing transactions.

Ledgeline holds edits to transactions already in the journal until you press **Write changes**, then applies them in the same write as the import. If you leave without writing, the journal is untouched. If the write fails, Ledgeline puts every file it changed back the way it was.

The ⋯ menu on an import card has no **Open in full editor**, because the transaction isn't in a file yet, and no **Settings**, because the review always covers the whole import.

## Remember as a rule

A card whose description or account you changed can save that change as a rule in the import's rules file, so the next statement arrives already categorized. The toggle reads **Remember as a rule**. Press <kbd>Shift</kbd>+<kbd>R</kbd> or click it. It starts off on every card, so rules are only written when you ask.

![An import card for HARDWARE STORE recategorized to expenses:home:supplies, with Remember as a rule on: Match description against hardware.*store, Then set account2 to expenses:home:supplies, Matches 1 of 5 rows in checking.csv, and the changed row expanded](images/review-rule.png)

**Match** says which column the rule tests and the pattern it looks for.

- The column defaults to `description` when the rules file names one in its `fields` line. You can pick any other field name, or **whole record** to test the whole CSV row.
- The pattern is a regular expression, matched case-insensitively anywhere in that column. Ledgeline fills it in from the statement's raw text for this row, without the numbers, joined with `.*`. `SQ *BLUE BOTTLE 4412 OAKLAND` becomes `sq.*blue.*bottle.*oakland`, which also matches the next visit with a different store number. Edit it to make it broader or narrower.

**Then set** lists what the rule assigns, one line per change on the card.

- Each account you changed is set through the field hledger uses for that posting. The second posting is `account2`. Account lines start ticked.
- A new description is set as `description`. It starts ticked only when the rename is the card's only change, because a rule that renames every match changes more than a one-off rename does.

The values come from the card. To change one, change the card.

Under that, a live check runs the import again with the rule added to a temporary copy of the rules file: "Matches 1 of 5 rows in checking.csv · 0 already categorised". The count covers the rows this import would add. "Already categorised" counts the matching rows another rule already handles. Expand "N would change" to see each affected row's lines before and after. A pattern that matches nothing gets a warning.

The rule is saved when you save the card. Ledgeline adds it at the end of the rules file, because in hledger the last matching rule wins:

```
if %description hardware.*store
    account2 expenses:home:supplies
```

A **whole record** match has no field name: `if hardware.*store`. A ticked description adds a `description Hardware Store` line.

After saving, the dry run runs again with the new rule. Ledgeline drops the review edits the rule now covers, because the import produces them by itself. If the import can't be regenerated with the new rule, the review shows the error above the cards. The rule is saved either way, and you can fix it under [Edit Rules](rules-editor.md). If the rule can't be saved, the card keeps your edits and the reason shows under the rule.

hledger reads `%` followed by a letter, digit, `_` or `-` in a rule's value as a CSV field reference. `%description` puts the row's description there, and an unknown name such as `%off` puts nothing there. hledger has no way to write a literal `%` before a letter, so a description such as "50%off" can't be set by a rule. The builder warns when a ticked line contains one. A `%` before a space, such as "50% off", is written as it is.

## Write the changes

Press **Write changes**. Ledgeline appends the text you just saw, unaltered, to the journal you chose. It applies any review edits to transactions already in the journal in the same write. It then tells hledger to record the import so the same rows aren't proposed again. If that last step fails, Ledgeline restores the journal to how it was and reports the whole import as failed.

New transactions can belong to a period you have already [reconciled](../journal/reconciling.md). They weren't on that statement, so Ledgeline tags them `outstanding:` and corrects the balance recorded for that day. They wait for the next statement, where a duplicate stands out because the bank never has it. The preview names each statement this happens to, and so does the result. If a review edit changes an entry that was on a statement, Ledgeline asks first, because that statement would stop adding up.

A statement that didn't match before the import is handled this way:

- If the new transactions are what it was missing and it matches with them, they go on that statement. They aren't tagged, and the balance recorded for that day is corrected to include them, even if it was wrong before.
- If it still doesn't match, the new transactions are tagged as usual and the statement stays off by the same amount. The balance recorded for that day (the amount after `=`) is corrected only if it was right for your journal before the import. One that was already wrong isn't changed until the statement matches. It is corrected once you [put the statement right](../journal/reconciling.md#changing-something-already-reconciled).

If you wrote a balance in the journal yourself (`= $500.00`) and the new transactions would make it wrong, nothing is imported, and the message says which balance it is. hledger would refuse to read the journal otherwise. This includes a balance on a line with no amount (`assets:checking    = $500.00`). When such a line belongs to an entry on a statement you have reconciled, the message also gives the amount to write there instead.

A rules file can also take the running balance from the bank's file, with a `balance` field. hledger then compares it with your journal on every row. Nothing is imported if they differ, and the message says it is the bank's figure. The usual reason is an entry the bank hasn't seen, such as a check that hasn't cleared, or an opening balance your journal doesn't have. To import without comparing the two, take the `balance` field out of the rules file.

The preview says so before you write anything when an import would be refused for one of these balances. From a terminal, `ledgeline import --dry-run` prints the same message and fails.

The result panel lists every file it wrote.

### Re-sorting by date

hledger appends at the end of the file. If that leaves the journal out of date order, the result panel lists the transactions that would move and offers to re-sort the file. Re-sorting moves only transactions. Directives, `include` lines and comments stay where they are.

To re-sort after every import, turn on **Settings → Journal → Keep in date order** (`autoSortJournal`). Ledgeline then re-sorts the file as part of the import, and the result panel says how many transactions moved instead of offering the re-sort. This is useful when a pre-commit hook runs `hledger check ordereddates`. The setting also covers [bank sync](bank-sync.md), [assistant](../assistant/proposals.md) changes, and changing a transaction's date in the editor or in Review. Ledgeline leaves a file alone if any of its transactions has a date with no year, because sorting that depends on a `Y` directive.

![Settings → Journal with Keep in date order switched off](../settings/images/journal.png)

### How amounts are written

Each amount keeps the decimals the statement gave it, written in your journal's style for its commodity, as `hledger import` writes it: the symbol on the same side with the same spacing, the same decimal mark and the same digit groups. A journal that declares `commodity $1,000.00` gets `$4,200.5` for a statement's `4200.5`, and one that declares `commodity 1.000,00 EUR` gets `925,50 EUR` even when the rules file says `currency EUR`. A commodity your journal doesn't declare is written the way the journal first writes it, with digit groups taken from the first amount that has them. A commodity your journal doesn't use at all is written the way the statement writes it. A whole number with digit groups ends in its decimal mark, such as `$1,234.`, which is how hledger writes it so that nobody reads `1,234` as one point two three four.

The one place Ledgeline differs from `hledger import` is the decimal mark under a `decimal-mark ,` directive, or under a `D` directive with a decimal comma such as `D EUR 1.000,00`. After either of these, hledger reads every undeclared commodity's amounts with a decimal comma, yet its import still writes a statement's `$-1000.00` with a point, which it then reads back as a hundred thousand. Ledgeline writes `$-1000,00`.

### Imported costs

Some statements move one commodity against another: a currency exchange takes dollars out and puts euros in. hledger reads an entry like that as a conversion and works out its cost. Ledgeline writes that cost into the entry, so the file says what hledger reads:

```journal
2026-02-01 Exchange
    assets:usd  $-1,000.00 @@ 925,50 EUR
    assets:eur  925,50 EUR
```

`@@` is the total cost. When the first commodity is on more than one posting, each gets a unit cost (`@`) instead. To write the two amounts alone, turn off **Settings → Journal → Imported costs** (`importExplicitCosts`). hledger and Ledgeline read both forms as the same conversion. An entry with a posting left blank for hledger to fill gets no cost either way.

## Re-downloading a statement

hledger de-duplicates imports by date. It remembers the newest date it imported from a CSV and skips every row on or before it. That works for statements that only ever grow, but not when you download the same period twice. A card charge that first appeared as a pending hold and later settled would never be updated.

Ledgeline can match rows by the bank's own transaction id instead. Add this line to the rules file:

```
comment id:%fitid
```

OFX, QFX and QBO files carry a `FITID` for every transaction, and Ledgeline exposes it as the `fitid` column. A rules file Ledgeline drafts from one of those files already has the line. Commas are removed from the id on the way in (`561,516` becomes `561516`), because hledger ends a tag's value at the first comma. Without that, two transactions whose ids differ only after a comma would look like the same transaction. With that line in place, every imported transaction carries an `id:` tag, and the dry run sorts each incoming row into one of four outcomes.

| Outcome | What happens |
| --- | --- |
| New | No transaction in the journal has this id. It is imported as usual. |
| Unchanged | The journal already has it, identically. It is skipped. |
| Status changed | Only the cleared status differs, such as a pending hold that has since cleared. Ledgeline updates the `*` or `!` mark on the existing transaction. |
| Conflicting | Something else differs, such as the amount. The row is reported with the differences and never imported or edited. |

The dry run lists the status changes and conflicts before you write anything. Each conflict shows a table of what differs, **Field**, **In your journal** and **In the statement**, with the differing words highlighted. **Show whole transactions** shows the journal's copy in full, and **Open in journal** opens it in the editor. A conflict usually means you edited the transaction yourself, so Ledgeline leaves your version alone; a CSV import never replaces it. Notes you add to a transaction's comment don't count as a difference.

Status changes only apply when the rules file sets a `status` field, and only to transactions in the file you are importing into. Rules files without an `id:` line keep hledger's date-based behaviour exactly.

If Ledgeline can't read the transactions hledger proposes, it can't check their ids against the journal. The dry run then says so, gives the reason, and **Write changes** is disabled, because writing could duplicate rows you already have. The same reason explains when the review buttons are missing. [Matching a re-download by row id](../development/imports-internals.md#matching-a-re-download-by-row-id) has the details.

### Fill in missing details

When you change a rules file to keep more, a check number or a memo for example, the transactions you imported before don't have it. Import their statement again with the new rules. The dry run then offers to **Fill in missing details**, with a list of what each transaction would get. It adds a note, check number or tag only where the transaction has none, and changes nothing else. A transaction that already has something else there keeps it, and is counted. This needs the `id:` line above, and works on transactions in the file you are importing into. From a terminal, use `--fill-details`.

## Doing it from a terminal

The dry-run panel shows a `ledgeline import` command for the import on screen. Run it from the folder that holds your journal to repeat the same import later with a new statement. For a file with several accounts, the command includes `--statement N`, which picks the Nth account, counting from 1. `ledgeline import --help` lists the options.
