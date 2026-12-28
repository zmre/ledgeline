---
title: Goals
description: "Goals in Ledgeline Reporter are hledger periodic budget rules: setting them in the app, rest days with every weekday, stacked goals, level targets, and charting goals with --budget."
order: 90
tags: [reporter, budget]
---

# Goals

A goal is an hledger budget rule: a `~` periodic transaction with a posting to the tracker's account. Ledgeline's [Budget](../budget.md) tab reads the same rules, and `hledger bal --budget` reports against them.

```journal
~ weekly from 2026-06-01
    (fitness:run)        20.0 mi

~ every weekday from 2026-06-01
    (habits:floss)          1

~ monthly
    expenses:groceries   $520.00
    assets:checking
```

## Setting a goal

In a tracker's detail, **Set a goal** (<kbd>G</kbd>) takes an amount and a period: daily, weekly, monthly, quarterly, yearly, or every weekday. **New tracker** asks for one too. Reporter writes the rule into the file that holds the tracker's other goals, else the first file with any `~` rule, else the main journal, and reads it back before saving.

The card on Metrics measures the goal's period: a weekly goal gives a weekly card with a ring toward it.

A rule's `from` and `to` say when its goal applies. To raise a goal and keep the old one on record, end the old rule and start another: `~ weekly from 2026-06-01 to 2026-09-01`, then `~ weekly from 2026-09-01`. The card uses the one that applies today, and the streak judges each past week, month or day by the goal it had, as `hledger bal --budget` does. Raising a goal this way keeps the streak you earned under the old one, while changing the amount of a rule with no dates judges every past period by the new amount. Periods with no goal count when you logged anything. Change a weekly goal on a Monday and a monthly one on the 1st: if one rule hands over to the next midweek, hledger adds both goals in that week. Edit a goal with dates in your journal: **Set a goal** changes only goals without them, and would add a second goal beside it.

## Income and liabilities

Income and liability entries are negative in hledger, so their goals are too: `~ monthly` with `(income:freelance)  $-4000`. A negative goal is reached by going further below zero, so $-4500 reaches it and $-3000 doesn't. The ring and the streak count it that way.

Charts read goals the same way, and an amount on the other side of zero from its goal is no progress toward it: a $-1500 loss doesn't meet a $1000 goal, and a refund isn't spending. So a `goal=` you type over income is negative too (`Value goal=-4000`), or add `--invert` to the source to show the income as a positive number and give it a positive goal.

## Rest days

`~ every weekday` sets a goal for Monday to Friday only. Weekends have no goal, so they're rest days: a [Streak](display-types.md#streak) with `of=goal` skips them instead of counting them as missed. The Metrics card does the same.

## Goals of several periods add up

A tracker may have goals of more than one period, but hledger adds every rule's goal that falls in a report's period. A weekly 25 mi goal and a monthly 90 mi goal give December a 190 mi budget. Reporter allows it and warns: the card shows "goals stack", and the detail and `ledgeline-reporter trackers` name each goal.

## Levels

A level, such as weight, has no budget: hledger budgets changes, not readings. Set its `target:` tag instead (`target: 175`) in Settings → Accounts. Reporter shows the target, and a Value tile measures against it, but `--budget` doesn't see it.

## Charting goals

Add `--budget` to a `balance` source, and display it with [ActualVsGoal](display-types.md#actualvsgoal), which draws a bar per account with the goal and today's pace:

```text
bal fitness:run expenses:groceries -M --budget

ActualVsGoal
```

[Streak](display-types.md#streak) and [Calendar](display-types.md#calendar) take a goal too: `of=goal` reads the `~` rules through `--budget`, and Calendar's `goal=N` takes a number.
