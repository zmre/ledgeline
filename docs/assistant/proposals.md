---
title: Proposed changes
description: "How the AI assistant changes your books: what it can propose, the checks every proposal must pass, approving or sending it back, accounts and comments, undo, and bulk edits."
order: 40
tags: []
---

# Proposed changes

At [Propose access](access-and-privacy.md#what-the-assistant-may-do), the assistant can't change your books itself. It proposes a change, and Ledgeline checks the change and shows it to you. Ledgeline writes nothing until you approve it.

![A proposal card: the change, its checks all passed, the diff of the journal file, and the Approve button](images/proposal.png)

A proposal is a list of edits of a fixed set of kinds:

- add a transaction;
- change a transaction: its date, description, status, a posting's account, a tag, its comment, or replace some of its postings (which is how a split works);
- delete a transaction;
- declare an account, optionally with its type;
- declare a commodity;
- add `P` price lines for a commodity;
- remove an account's declaration, described [below](#accounts-and-comments);
- change or delete one comment, blank line or `account` line outside every transaction, described [below](#accounts-and-comments);
- a bulk edit, described [below](#big-changes).

An edit to an existing transaction names it by its position and by its date and description. If the transaction has changed since the assistant read it, the edit is refused rather than applied to the wrong entry. One proposal can hold up to 200 edits.

Before changing a transaction's postings, the assistant can look the transaction up (`show_transaction`): its journal text, and each posting numbered the way the edits count them, with the amount hledger works out for a posting you left blank.

For the three changes asked for most, the assistant has shortcuts that take only what you'd say yourself, and Ledgeline builds the full proposal from them:

- **Add a transaction**: the date, description and postings. An account your books don't have is refused (usually a typo) unless you asked for a new account, which is then declared.
- **Recategorize**: the transactions, the account their postings are in now, and the one they belong in. Ledgeline finds the postings itself.
- **Rename an account**: the old and new names. Its subaccounts move with it, and so do their `account` lines, renamed where they are.

When your books declare their accounts, the shortcuts declare any new account too, with the type of the one it replaces. Each shortcut's proposal also carries the checks that should hold, such as "the number of transactions doesn't change" for a recategorize. Shortcut proposals are staged, checked and shown exactly like any other.

The assistant can also propose **new import files**: a fetcher recipe (`.largs`) and the rules file that reads its CSV, for importing from an API. These are whole new files inside your books folder, never a change to one that exists, and the card shows each in full. See [Asking the assistant to write one](../imports/fetcher.md#asking-the-assistant-to-write-one) for what is checked. Undo removes them.

A proposal that can't be staged never reaches you. Ledgeline tells the assistant which edit was wrong and how: an edit of the wrong shape gets the shape it should have had, and one that doesn't apply gets the posting or amount that went wrong, or how much the transaction is out of balance. Every problem is listed at once, and the assistant is told to fix just those and try again. You see each attempt in the chat as a refused tool call.

## The checks

Ledgeline applies the proposal to a copy of your books in memory and checks the result. Your files aren't touched. The proposal card lists every check under two headings.

**Checks** are the ones every proposal gets:

- The journal parses and every transaction balances.
- Only the proposed transactions change. No transaction the proposal doesn't name may change.
- `hledger check`, `hledger check accounts` and `hledger check commodities`, run on copies of the books before and after. A check that passed before and fails after fails the proposal. A check that was already failing before is shown as "not run" and doesn't block. When hledger isn't available, or the books include a file by an absolute or `~/` path, or one outside the books' folder (the copies would still point at the real file, so hledger wouldn't see the change), Ledgeline answers the three checks itself, from the books it has read, with the results hledger gives and the same rule. A check it can't answer exactly, such as one on books whose included CSV data Ledgeline doesn't read, is shown as "not run" with the reason, and doesn't block.

Separately, an amount in a commodity your books don't have is refused before the proposal is staged, unless the proposal declares that commodity. So is an amount or a price with no currency at all (a house priced at `410000` rather than `$410,000.00`), when your books use currencies.

An amount your books' decimal mark would read differently is refused too. In books that write `$1,000.00`, `$2,99` would be read as $299.00, so the assistant is asked to write `$2.99`; in books that write `1.000,00 €`, `0.99 €` is refused the same way. A separator other than the decimal mark may only group thousands in threes. A posting on a virtual account, written `(assets:cash)` or `[assets:cash]`, is refused, as is a comment that would set a different date (a `date:` or `date2:` tag, or a `[2026-04-01]` date).

**Promised by the assistant** are the checks the proposal declares for itself, saying what must not change:

- the balance of some accounts, in total or at every month end, optionally at cost or market value;
- the postings of some accounts;
- the number of transactions, which must change by exactly a given amount;
- which accounts may change at all.

Ledgeline checks each promise by running hledger on the books before and after and comparing exact amounts. Where hledger can't run (the iOS app, or books that include a file by an absolute path or from outside their folder), Ledgeline checks balance and posting promises itself, with the same query language and exact amounts. It can't value at market prices that way, so a market-value promise counts as failed there. Any promise that can't be checked counts as failed.

When only the assistant's own promises fail, either the change or the promise is wrong, and the assistant is told to work out which. Often it's the promise: one that claims something the change alters on purpose. For example, turning a house into a priced commodity changes its market value but not its cost. The assistant may narrow or drop such a promise, but it must say why in the proposal's reason, which you see on the card.

A proposal can also carry a **note**, which is advice rather than a check and never blocks approval. When a change leaves an account your books declare with nothing posted to it, the note names it, and the assistant is told to remove the declaration unless you want to keep it.

Below the checks the card shows the diff for each file that would change.

New transactions go next to others with the same date. With **Settings → Journal → Keep in date order** on, Ledgeline also re-sorts each file the proposal changes, so a transaction whose date the proposal changes moves to the right place too. The diff shows that reordering before you approve, and **Undo** reverses it along with the rest of the change.

## Approving

If every check passes, the card offers **Approve**, **Send back…** and **Discard**.

**If any check fails, the proposal can't be approved.** There is no "approve anyway". The card says "A check failed, so this can't be approved", shows what failed (for a balance, the months and accounts that differ), and offers only **Send back…** and **Discard**.

**Send back…** returns the proposal to the assistant with the failed checks and any comment you add under "What should change?". The assistant revises it, and the new version is staged and checked again from the start. Send it back too when a check passes but the change is wrong, or when the assistant promised the wrong thing, such as "no balances change" for a change that is meant to move money.

To approve only part of a proposal, untick the edits you don't want. The button changes to **Approve 2 of 5**, say, and the edits you kept are checked again on their own before anything is written.

**A change to which files your books are read from gets a warning.** If a proposal would add, remove or change an `include` line, the card says so in red above **Approve**, line by line: what is added, to which file, and that Ledgeline (and hledger) will read that file as part of your books, even if it is outside your folder. **Approve** stays off until you tick "I've reviewed the include change". No edit the assistant can propose today writes an `include` line (see below), so this is a safeguard in case one ever does.

**The assistant never changes a file outside your books' folder.** A proposal that would edit or delete a transaction kept in a file your journal includes from outside its folder (`include ../shared/rules.journal`) is refused before it is checked, and new transactions always go into the folder. Make that change yourself; see [Files outside the journal's folder](../index.md#files-outside-the-journals-folder).

Approving writes the files the same way the rest of Ledgeline does, only if they haven't changed on disk since they were read. If your books changed after the proposal was checked, because you edited them or a sync brought something in, Ledgeline doesn't write. It checks the proposal again against the books as they are now, and the card says: "The books changed since this was checked. It has been checked again; review it before approving."

## Accounts and comments

Many books keep their `account` lines, and comments about them, in a file of their own. Proposals keep those in step with the transactions:

- **A renamed account is renamed where it is declared.** The `account` line keeps its place, its type and its comment. If some postings stay with the old name (a rename of only this year's transactions, say), the old line stays and the new name is declared beside it with the same type. If the new name is declared already, the two merge: the old line goes, and the tags the existing line lacks and the old comment's text move onto it. A merge where both lines give one tag different values (`type:`) is refused.
- **An account nothing uses any more can have its declaration removed.** The `account` line goes, with the indented comment lines under it. Ledgeline refuses while any posting, budget or rule would still use the account or one below it, counting the proposal's other edits, so a proposal can empty an account and remove it in one go.
- **A comment the change makes untrue can be changed or deleted.** The assistant names the file, the line number and the line's current text, which must still match. Only comments, blank lines and `account` lines can be changed this way, never a line of a transaction, an `include` or any other directive, and every transaction must come out byte for byte the same.

The diff shows these files too, and all the checks apply as usual.

## Undo

Every approved change can be undone. After you approve, the card shows **Applied** and an **Undo** button. **Changes** in the chat header lists the changes the assistant made to the books you have open, newest first, each with **Undo**.

Ledgeline keeps the last 50 changes, and they survive quitting the app, so you can undo a change you made yesterday. They are kept in the `ai-changesets` folder in [Ledgeline's config folder](../settings/settings-files.md#the-config-folder), never in your books folder. Each holds the earlier contents of the files it changed, so that folder holds copies of parts of your journal. For books in a protected file, they are kept inside the file instead. If the file is nearly full, Ledgeline drops the oldest changes to make room.

Undo puts each file back exactly as it was before the change, but only if the file still holds exactly what the change wrote. If you, a sync or another program has changed one of the files since, undo refuses, names the files, and changes nothing. That means an older change can't be undone once a newer one has written to the same file, until the newer one is undone first.

There is no git integration. If your books are in git, your own history works alongside this as usual.

## Big changes

A change to hundreds of transactions, written out one edit at a time by a model, is likely to contain mistakes. For those, the assistant proposes a **bulk edit** instead: an hledger query that picks the transactions, plus one operation that Ledgeline applies to each of them. The operations are:

- move postings from one account (and its subaccounts) to another;
- set or remove a tag;
- delete the transactions;
- turn each matched revaluation entry into a `P` price for a commodity, at the running value of some accounts on that date.

The model only has to get one query and one operation right. The card still lists every transaction it changes, the diff still shows every line, and all the checks still apply. A bulk edit can touch up to 2,000 transactions.

### A house as a commodity

Say your books track a house as `assets:home:cost` plus `assets:home:unrealized`, with an entry every so often that moves the unrealized gain to match a new valuation. You ask the assistant to track the house as a commodity with prices instead. It can propose:

1. declare a commodity `HOUSE`;
2. change the purchase so it buys `1 HOUSE @ $500,000.00` into `assets:home`;
3. a bulk edit over every transaction touching `assets:home:unrealized`, turning each revaluation into a `P` price for `HOUSE` at the home's value on that date;
4. a `P` price on the purchase date, so the house has a value from the start.

And it promises: assets at market value unchanged at every month end, liabilities unchanged at every month end, and only `assets:home` and the unrealized equity account touched.

The revaluation entries were the only postings to `assets:home:unrealized` and the unrealized equity account, so the same proposal can remove those declarations and correct the comments that describe the old way.

If the assistant forgets the price on the purchase date, hledger can't value the house for the months before the first revaluation, so market-value assets change for those months. That promise fails, the card shows which months differ, and the proposal can't be approved until it is fixed. Reports at cost will change after this kind of edit. Net worth at market value is what must stay the same.

Ledgeline writes amounts in edits without thousands separators (`$520000.00`), as it does for every edit.
