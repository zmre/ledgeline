---
title: Invoicer keyboard shortcuts
description: "Every keyboard shortcut in Ledgeline Invoicer, page by page: going to a section, moving through lists, sorting, writing and sending an invoice, and the bill table's row keys."
order: 60
tags: [invoicer]
---

# Keyboard shortcuts

You can write, send and export an invoice without using the mouse. The invoicer uses the same keys as [Ledgeline](../journal/keyboard.md): <kbd>j</kbd> and <kbd>k</kbd> (or <kbd>↓</kbd> and <kbd>↑</kbd>) move, <kbd>/</kbd> searches, and <kbd>g</kbd> followed by a letter goes to a page.

## Press `?` for help

<kbd>?</kbd> opens a sheet of the shortcuts that work on the page you are on, in the order of the sections below. It lists only keys that do something right now: the Send key doesn't appear on a sent invoice. Press <kbd>Esc</kbd> or <kbd>?</kbd> again to close it.

## Typing and shortcuts

Single-letter shortcuts are off while you type in a field, so <kbd>j</kbd> in the search box types a "j". Press <kbd>Esc</kbd> to leave the field and get the shortcuts back. Saving and the bill table's row keys work from inside a field too.

A capital letter means Shift: <kbd>N</kbd> is <kbd>Shift</kbd>+<kbd>N</kbd>. A sequence such as <kbd>g</kbd> <kbd>i</kbd> means press <kbd>g</kbd>, let go, then press <kbd>i</kbd>.

<kbd>Cmd</kbd> on macOS is <kbd>Ctrl</kbd> on Linux, and <kbd>Option</kbd> is <kbd>Alt</kbd>.

## Everywhere

| Keys                        | Does                                                                           |
|-----------------------------|--------------------------------------------------------------------------------|
| <kbd>?</kbd>                | Show the keyboard shortcuts                                                    |
| <kbd>n</kbd>                | New invoice                                                                    |
| <kbd>d</kbd>                | New deposit invoice                                                            |
| <kbd>N</kbd>                | Open the New menu (deposit invoice, customer, catalog item, snippet, template) |
| <kbd>/</kbd>                | Search this list (on pages with a search box)                                  |
| <kbd>T</kbd>                | Open or close the time tracker beside the sidebar's light                      |
| <kbd>Esc</kbd>              | Leave the field you are typing in                                              |
| <kbd>Cmd</kbd>+<kbd>,</kbd> | Open Settings, from inside a field too                                         |
| <kbd>Cmd</kbd>+<kbd>+</kbd> | Larger text                                                                    |
| <kbd>Cmd</kbd>+<kbd>−</kbd> | Smaller text                                                                   |
| <kbd>Cmd</kbd>+<kbd>0</kbd> | Actual size                                                                    |

The text size keys work from inside a field too, and over a dialog. The desktop app's View menu has the same three. See [Appearance](settings.md#appearance).

In the New menu, <kbd>j</kbd> and <kbd>k</kbd> (or <kbd>↓</kbd> and <kbd>↑</kbd>) move, and <kbd>Enter</kbd> makes the one you're on.

## Go to

| Keys                      | Goes to                      |
|---------------------------|------------------------------|
| <kbd>g</kbd> <kbd>d</kbd> | Home (the dashboard)         |
| <kbd>g</kbd> <kbd>i</kbd> | Invoices                     |
| <kbd>g</kbd> <kbd>u</kbd> | To bill                      |
| <kbd>g</kbd> <kbd>w</kbd> | Time (its overview)          |
| <kbd>g</kbd> <kbd>e</kbd> | Time entries                 |
| <kbd>g</kbd> <kbd>r</kbd> | Track                        |
| <kbd>g</kbd> <kbd>c</kbd> | Customers                    |
| <kbd>g</kbd> <kbd>k</kbd> | Catalog, in the Library      |
| <kbd>g</kbd> <kbd>s</kbd> | Snippets, in the Library     |
| <kbd>g</kbd> <kbd>t</kbd> | Templates, in the Library    |
| <kbd>g</kbd> <kbd>a</kbd> | Time accounts, in the Library |
| <kbd>g</kbd> <kbd>,</kbd> | Settings                     |

The sidebar's **Library** is a button: <kbd>Tab</kbd> to it and press <kbd>Enter</kbd> or <kbd>Space</kbd> to open or close it.

Time tracking also has keys that work on every screen: <kbd>T</kbd> opens the [tracker beside the sidebar's light](../time/tracking.md#the-tracker-beside-the-light), and <kbd>Option</kbd>+<kbd>Cmd</kbd>+<kbd>1</kbd> starts slot 1. Its pages have keys of their own. See [Tracking time](../time/tracking.md#keys-on-every-screen) and [Entries and accounts](../time/entries-and-accounts.md). On a Mac, [Ledgeline Timer](../time/menu-bar-timer.md) adds <kbd>Control</kbd>+<kbd>Option</kbd>+<kbd>Command</kbd>+<kbd>T</kbd>, which opens the tracker from any app while the Timer runs. <kbd>m</kbd> on Track, or in the tracker beside the light, opens the Timer.

## Home

| Keys                                                     | Does                                                                |
|----------------------------------------------------------|---------------------------------------------------------------------|
| <kbd>1</kbd> <kbd>2</kbd> <kbd>3</kbd>                   | Open Drafts, Outstanding or Paid                                    |
| <kbd>w</kbd> / <kbd>W</kbd>                              | A longer / shorter paid period                                      |
| <kbd>j</kbd> / <kbd>k</kbd>, <kbd>↓</kbd> / <kbd>↑</kbd> | Next / previous recently updated invoice; <kbd>Enter</kbd> opens it |
| <kbd>Shift</kbd>+<kbd>E</kbd>                            | Open the focused recently updated invoice in your editor            |

## Lists

These work on the Invoices, Customers, Snippets and Templates lists.

| Keys                                                     | Does                                                                |
|----------------------------------------------------------|---------------------------------------------------------------------|
| <kbd>j</kbd> / <kbd>k</kbd>, <kbd>↓</kbd> / <kbd>↑</kbd> | Next / previous row                                                 |
| <kbd>g</kbd> <kbd>g</kbd> / <kbd>G</kbd>                 | First / last row                                                    |
| <kbd>o</kbd>                                             | Open the row                                                        |
| <kbd>Enter</kbd>                                         | Open the row (with focus in the list)                               |
| <kbd>Esc</kbd>                                           | Clear the row cursor                                                |
| <kbd>s</kbd> / <kbd>S</kbd>                              | Sort by the next column / reverse the sort (Invoices and Customers) |
| <kbd>Shift</kbd>+<kbd>E</kbd>                            | Open the row's file in your editor                                  |

<kbd>Shift</kbd>+<kbd>E</kbd> needs [Edit files in my own editor](../settings/external-editor.md) turned on. A template that ships with the invoicer and isn't in your books yet has no file to open.

In the search box, <kbd>Esc</kbd> clears what you typed, and a second <kbd>Esc</kbd> leaves the box. <kbd>Enter</kbd> in the invoice search opens the invoice whose number you typed, or the only one left.

## An invoice

| Keys                          | Does                             |
|-------------------------------|----------------------------------|
| <kbd>e</kbd>                  | Edit the invoice                 |
| <kbd>P</kbd>                  | Export the PDF                   |
| <kbd>Shift</kbd>+<kbd>E</kbd> | Open its markdown in your editor |

## The invoice editor

| Keys                        | Does                                                       |
|-----------------------------|------------------------------------------------------------|
| <kbd>Cmd</kbd>+<kbd>S</kbd> | Save                                                       |
| <kbd>c</kbd>                | Go to the customer field                                   |
| <kbd>t</kbd>                | Go to the template field                                   |
| <kbd>S</kbd>                | Send… (a draft, once saved)                                |
| <kbd>R</kbd>                | Re-book… (a sent invoice, once saved)                      |
| <kbd>V</kbd>                | Void…                                                      |
| <kbd>a</kbd>                | Apply a payment… (cash books, a sent invoice not yet paid) |
| <kbd>D</kbd>                | Discard the changes, after asking                          |
| <kbd>P</kbd>                | Export the PDF                                             |

Send, Re-book, Void and Discard each open a confirmation with the focus on Cancel, so a stray key does nothing until you choose. Apply payment opens with the best-matching deposit chosen. <kbd>j</kbd> and <kbd>k</kbd>, or <kbd>↓</kbd> and <kbd>↑</kbd>, choose another. Only the Apply payment button applies the payment, and it waits for the preview.

In the customer field, <kbd>↓</kbd> opens the list of customers. Then <kbd>↑</kbd> and <kbd>↓</kbd> move through it, and <kbd>Enter</kbd> chooses one.

## The bill table

These work from any field on the editor page.

| Keys                                            | Adds                  |
|-------------------------------------------------|-----------------------|
| <kbd>Option</kbd>+<kbd>Shift</kbd>+<kbd>I</kbd> | An item row           |
| <kbd>Option</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd> | A percentage discount |
| <kbd>Option</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd> | A fixed discount      |
| <kbd>Option</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> | A subtotal            |
| <kbd>Option</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> | A tax row             |
| <kbd>Option</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> | A blank spacer row    |

Inside the table, <kbd>Option</kbd>+<kbd>↑</kbd> and <kbd>Option</kbd>+<kbd>↓</kbd> move the row you are in. In a description or code cell, <kbd>↓</kbd> opens the catalog.

## A customer

| Keys                          | Does                                                                         |
|-------------------------------|------------------------------------------------------------------------------|
| <kbd>e</kbd>                  | Edit the customer                                                            |
| <kbd>Cmd</kbd>+<kbd>S</kbd>   | Save, while editing                                                          |
| <kbd>Esc</kbd>                | Cancel editing; asks first if something is unsaved                           |
| <kbd>Shift</kbd>+<kbd>E</kbd> | Open the customer's note in your editor, or the invoice under the row cursor |

## To bill

| Keys                         | Does                                         |
|------------------------------|----------------------------------------------|
| <kbd>Shift</kbd>+<kbd>B</kbd> | Bill all…: each customer's main period in turn |
| <kbd>1</kbd> / <kbd>2</kbd>  | The To bill / To pay tab                     |
| <kbd>←</kbd> / <kbd>→</kbd>  | The other tab, once a tab has focus          |

See [Billing time](../time/billing.md).

## Catalog, snippets and templates

| Keys                                                            | Does                                                                                                                |
|-----------------------------------------------------------------|---------------------------------------------------------------------------------------------------------------------|
| <kbd>Cmd</kbd>+<kbd>S</kbd>                                     | Save                                                                                                                |
| <kbd>Option</kbd>+<kbd>↑</kbd> / <kbd>Option</kbd>+<kbd>↓</kbd> | Move the catalog row you are in                                                                                     |
| <kbd>Shift</kbd>+<kbd>E</kbd>                                   | Open the catalog note, the snippet (the one under the row cursor, else the open one) or the template in your editor |

The same key opens a note shown in the app, an entry's time file at its line on Time entries, today's time file on Track, and the accounts file on Time accounts. See [Editing in your own editor](../settings/external-editor.md).

In a template's code, <kbd>Tab</kbd> indents. To move on to the next control, press <kbd>Esc</kbd> and then <kbd>Tab</kbd>.

## Settings

| Keys                        | Does                                   |
|-----------------------------|----------------------------------------|
| <kbd>Cmd</kbd>+<kbd>S</kbd> | Save the changes on These books        |
| <kbd>1</kbd> / <kbd>2</kbd> | These books / Appearance               |
| <kbd>←</kbd> / <kbd>→</kbd> | The other tab, with the focus on a tab |

<kbd>Tab</kbd> moves through every setting in screen order. In a list of choices, <kbd>j</kbd> and <kbd>k</kbd>, or <kbd>↓</kbd> and <kbd>↑</kbd>, pick one. In a word list, <kbd>Enter</kbd> or <kbd>,</kbd> adds the word you typed. See [Settings](settings.md).

## Dialogs

While a confirmation is open, the page's shortcuts are off. <kbd>Esc</kbd> cancels, and <kbd>Tab</kbd> stays inside the dialog.
