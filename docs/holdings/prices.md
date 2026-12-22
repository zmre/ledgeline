---
title: Prices and valuation
description: "Where Holdings gets its prices, how they differ from the reports', how Update prices writes P directives from Yahoo Finance, how to keep them up to date automatically, and exchange rates for books in more than one currency."
order: 20
tags: [holdings, prices]
---

# Prices and valuation

## Valuation sources, and why the three reports differ

| Report                  | Prices used                                                 |
|-------------------------|-------------------------------------------------------------|
| Reports, Show in        | Explicit `P` **plus** prices inferred from `@`/`@@` costs   |
| Reports, Market value   | `P` first, then a holding's own purchase price              |
| Other holdings          | Explicit `P` **plus** prices inferred from `@`/`@@` costs   |
| Stocks holdings         | `P` first, then a cost annotation as a per-symbol fallback  |

The Other tab infers prices from cost annotations because the common case is a
single `1 HOME @ $420,000.00` and no `P` directive at all. Reading only explicit
directives would report that house as unpriced, which helps nobody. Show in
matches `hledger bal -X --infer-market-prices`. Market value, Net Worth's
default, matches `hledger bal -V` wherever a holding has a `P` price, and
otherwise names the purchase price it used (see
[Valuation](../reports/net-worth.md#valuation)).

## Updating prices from Yahoo Finance

![An arrow pointing at the Update prices button beside the Holdings tab strip](images/update-prices.png)

The **Update prices** button sits beside the tab strip while the Stocks tab is
open. One press fetches the latest close for every symbol the tab currently
shows and adds a `P` directive per symbol to your journal.

It appears only when there is something for it to do: a journal Ledgeline can
write to, at least one stock currently held, and somewhere to put a price. A
ticked [exchange rate](#exchange-rates) that is due counts too, so books
holding no stock still get the button.

### Where the prices are written

Each symbol's price goes to its own file, chosen symbol by symbol:

| The symbol                                                  | Where its new price goes                                  |
|-------------------------------------------------------------|-----------------------------------------------------------|
| Already has `P` directives in one or more files             | The file holding its most recent one                       |
| Has none yet, and your journal includes `prices/*.prices`   | A new `prices/SYMBOL.prices`                               |
| Has none yet, other symbols have prices somewhere           | The file holding the most `P` directives                   |
| Has none yet, and no file anywhere holds a `P` directive    | A new `prices/SYMBOL.prices`, and `include prices/*.prices` added to your main journal |

**A symbol's prices are found by their directives, not by a filename.** If
your AAPL prices live in `history.journal`, `kurse.journal` or `2026/prices.j`,
Ledgeline finds them there and keeps writing AAPL's there. When two files hold
a symbol's prices, the one with the newer latest price wins. If the dates tie,
the file with more of that symbol's prices wins.

**The `prices/` folder** is the layout hledger 2's
[`get` command](https://hledger.org/2.0/hledger.html#get) uses: one file per
commodity beside your main journal, holding only `P` lines. A journal with no
prices at all gets this layout on the first press:

- the `prices/` folder, beside your main journal;
- one file per symbol, starting with a short comment, then that symbol's `P`
  line;
- one line, `include prices/*.prices`, at the **end** of your main journal.

Once your journal includes `prices/*.prices`, whether Ledgeline or you added
it, a symbol you start holding later gets its own new file there.

Ledgeline checks that every file it changes or creates will reparse together
before it writes any of them. If any of those files changed on disk while
prices were being fetched, nothing is written, and the update says to try
again. It never writes over a file it did not create, and it never includes a
`prices/` folder that already holds `.prices` files your journal does not read.
In that case, or when `prices` is a file rather than a folder, prices go to
the file holding the most `P` directives, else to a file with no transactions
in it, else your main journal.

**File names.** A file is named after the commodity symbol. Letters `A`–`Z`
and `a`–`z`, digits, `.`, `_` and `-` are kept, and every other character
becomes `_`, so `BRK'B` is written to `prices/BRK_B.prices`. A name never
starts with `.` (a leading `.` becomes `_`). Windows device names such as `CON`
or `NUL` get a trailing `_`, and very long symbols are cut at 100 characters.
When two symbols would get the same name, including names that differ only in
upper and lower case, the second one gets `-2`, then `-3`, and so on:
`prices/BRK_B-2.prices`. A file already at the name is used only if your
journal reads it and it holds no other commodity's prices.

The summary after each press names the file each price went to.

### The yahoo tag

Prices are looked up under the commodity's own symbol. When Yahoo Finance knows
a holding by a different ticker than your journal does, name that ticker on the
`commodity` directive. This happens often, because hledger commodity symbols
cannot contain every character a ticker can.

```journal
commodity 1.0000 BRKB   ; yahoo: BRK-B
commodity 1.0000 VTSAX  ; yahoo: VTSAX
```

| Tags on the commodity                      | Looked up as                                     |
|--------------------------------------------|--------------------------------------------------|
| `yahoo: X`                                 | `X`, whatever else is tagged                     |
| `type: crypto` or `assetclass: crypto`     | the coin's pair in your [default price currency](#the-default-price-currency): `BTC-USD`, `BTC-EUR`, or `BTC-CAD` when `$` is [tagged `currency: CAD`](#the-currency-tag) |
| neither                                    | the commodity symbol                             |

The tag goes on the `commodity` directive line itself, not on an indented line
under it. It can sit beside any other tag you keep there. Anything Yahoo
Finance quotes works: stocks, ETFs, mutual funds by their NAV, and index symbols
like `^GSPC`.

A coin needs `type: crypto` (or a `yahoo:` tag naming its pair). On Yahoo
Finance `BTC`, `ETH` and `USDC` are other securities (`BTC` is a Grayscale
ETF), so an untagged `BTC` is priced as that ETF, and the summary and the
Holdings page say so. See [Crypto](crypto.md).

### The currency a price is written in

Yahoo Finance says which currency it quotes each ticker in. Ledgeline writes
each price in your journal's own commodity for that currency, whatever other
currencies your books use. A US stock's price goes in `$` and a German
listing's in `€`:

```journal
P 2026-06-30 AAPL $210.00
P 2026-06-30 SAP €180.00
```

When your books have two commodities for one currency, such as `$` and `USD`,
the price goes in the one the symbol is already priced in. A symbol with no
price yet takes your [default price currency](#the-default-price-currency) if it
is that currency, else the one of the two your entries use most.

`¥`, `kr` and `₨` each stand for several currencies. Untagged, each takes a
price in any of them: `¥` takes yen and yuan, `kr` Swedish, Norwegian, Danish
and Icelandic crowns, and `₨` Pakistani, Sri Lankan, Nepalese and Indian
rupees. Books kept in `¥` get `P 2026-06-30 TOYOTA ¥2612`, with no note.

If nothing in your books stands for the currency, Ledgeline writes the price
with the currency's code, `P 2026-06-30 SAP 180.00 EUR`, and the summary says
so. hledger reads that line as it is. If one of your commodities is that
currency, give it a [`currency:` tag](#the-currency-tag), and the next price
uses it.

Books written in bare numbers are the exception. Their prices are written as
bare numbers, `P 2026-06-30 VTI 300.00`, never with a code. The summary
suggests a `currency:` tag on your bare numbers, such as
`commodity 1,000.00 ; currency: USD`, until one says they are the price's
currency.

London, Johannesburg and Tel Aviv quote some listings in hundredths of their
currency: pence (`GBp`), cents (`ZAc`) and agorot (`ILA`). Ledgeline divides
those by 100, so a close of 7,100.50p is written as `£71.005`.

A reply that doesn't name its currency isn't recorded, and the summary says
why: written in your default price currency, it could be the wrong money. A
coin is the exception. It is asked for as its pair in your
[default price currency](#the-default-price-currency), such as `BTC-USD`, so
its reply is in that currency either way.

#### The default price currency

When a coin needs a pair, Ledgeline uses the currency your `P` lines price the
most of your current stocks in. On a tie, or with no stocks held, it takes the
currency your `P` lines use most. Books with no `P` lines yet use the currency
their entries use most. Exchange rates don't use this: each is priced as
[Which pair each currency gets](#which-pair-each-currency-gets) describes.

### The currency tag

Ledgeline knows which currency most symbols stand for. `$` is the US dollar,
`€` the euro, `₹` the Indian rupee, `C$` the Canadian dollar, `R$` the
Brazilian real, and so on. When one of yours means something else, put a
`currency:` tag with its three-letter code on its `commodity` directive:

```journal
commodity $1,000.00   ; currency: CAD
commodity ¥1,000      ; currency: JPY
commodity 1,000.00    ; currency: USD
```

The last line is for books written in bare numbers. hledger ignores the tag,
and Ledgeline reads it wherever it needs a currency's code:

- Update prices and the automatic updates write a Canadian-dollar price in
  `$`, and a US-dollar price as `USD`.
- A coin is looked up as its pair in that currency, `BTC-CAD`.
- Today's delayed quotes on the Holdings chart count only when their currency
  is the one the stock is priced in.
- [Benchmarks](benchmarks.md), which are priced in US dollars, draw only when
  the Holdings chart is drawn in US dollars.

Without the tag, `$` is the US dollar. `¥` (the yen and the yuan), `kr` and
`₨` each stand for several currencies. Untagged, they take prices in any of
them, but a coin has no pair in them until you tag them. A tag makes one of
them a single currency: a `¥` tagged `CNY` takes no yen.

The code can be in any case: `cad` reads as `CAD`. Ledgeline ignores a value
that isn't three letters, such as `currency: C$`, and lists it under
[Problems](../journal/problems.md#unknown-commodity-tag-value). A later
`commodity` directive for the symbol that names a different currency is listed
there too. The later one counts.

### What a press does

- **It never writes the same price twice.** A symbol that already has a `P` line for the
  fetched date is reported as *already current* and nothing is appended, so
  pressing the button repeatedly does not grow the file.
- **One failed symbol does not stop the others.** A ticker Yahoo has no
  quote for, or a request that fails outright, is listed by name in the summary;
  every other symbol is still written. Each written price names what Yahoo
  priced ("Bitcoin USD"), so a ticker that points at the wrong instrument is
  visible.
- **Checks what it priced.** A commodity tagged `type: crypto` whose ticker
  Yahoo answers with something that is not a coin (an ETF, a stock) is *not
  recorded*, and the summary says what came back. A well-known coin symbol
  with no tags (`BTC`, `ETH`, `SOL`, …) priced as something that is not a coin
  is recorded, because you may hold that ETF, and the summary and the Holdings
  page warn about it.
- **Writes in your journal's own style.** The fetched quote is written in the
  style your journal already uses for the commodity it goes in, rounded to six
  significant digits but never to fewer decimals than that style has. An
  update reads as `P 2026-08-31 AAPL $315.23` rather than the ten-digit float
  Yahoo answers with, while a price under a dollar keeps the digits that
  matter: `$0.0412` for a penny stock, `$0.99874` for a stablecoin. A price is
  never written with more than ten decimals, hledger's own limit.
- **Keeps the file in date order.** Each new line goes straight after the
  last `P` line dated on or before it, so same-day prices stay together; a
  price older than every other goes before the first, and a file with no `P`
  lines yet is appended to. Nothing already in the file moves: your comments,
  blank lines and other directives stay where they are, and a file that is
  already out of order stays exactly as out of order as it was (the new line
  goes after the last line, counting from the end, dated on or before it).
- **Only records closes.** During market hours Yahoo's daily series ends with
  today's still-forming candle, whose "close" is just the last trade so far.
  Ledgeline drops a candle until the exchange's own regular session for that
  day has ended, so a press at lunchtime records yesterday's close, and a press
  after the bell records today's.

## Automatic price updates

Turn on **Settings → Prices → Keep stock prices up to date in the background**
and Ledgeline keeps the prices current for you while it is open:

- **Shortly after it starts**, and then **about once an hour**, it checks your
  journal for stocks missing the **latest closing price**: today's once US
  markets have closed (after 21:30 UTC on a weekday), otherwise the previous
  weekday's. A coin's latest close is yesterday's (midnight UTC) on every day
  of the week; see [Crypto](crypto.md).
- **It fills in weekly history.** For each of the last *N* Monday-to-Sunday
  weeks (6 by default, 0 to 52), a stock with no `P` line anywhere in that week
  gets the week's Friday close, or the week's last trading day when the
  Friday was a holiday. A price on any day of the week counts, so prices you
  add yourself mid-week are respected. Set the weeks to 0 to fetch only the
  latest close.
- **It prices what you held.** A stock needs a price for a date if you held it
  at some point between that date and today. A stock bought last month still
  gets the weeks before you bought it, because a chart of it shows that
  history. A stock you sold all of in September gets nothing after the week you
  sold it, and one sold yesterday does not need today's close.

New lines go where **Update prices** would put them, each symbol to its own
file, in date order, in your own style. A line already there for that date is
never duplicated.

### It needs a prices file first

Nothing happens until some file in your journal holds a `P` directive, or your
journal includes `prices/*.prices`. The automatic update never decides where a
journal's first price goes, and never creates the `prices/` folder itself.
Click **Update prices** once: it creates the folder (or finds the files you
already use), and from then on the automatic updates add to them. Inside a
`prices/` folder your journal includes, the automatic update also creates the
file for a symbol you start holding later, as the button would. Holdings shows
*Click Update prices once to start automatic updates* until you do.

A read-only journal is never written to.

### Limits on requests to Yahoo Finance

- The hourly check is done **on your own journal**, with no network at all. A
  request goes out only for a stock that is actually missing a price.
- **One request per stock**, however many weeks are being filled in.
- At most **two requests at a time**, started at least a quarter of a second
  apart.
- If Yahoo Finance answers *too many requests*, the run stops at once and
  automatic updates pause for an hour, then two, four, and so on up to a day.
  Holdings says when they resume. The **Update prices** button still works
  during a pause.
- A stock Yahoo has nothing new for, such as on a market holiday or for a
  delisted ticker, is asked about once per trading day, not every hour.
- [Today's delayed quotes](index.md#the-value-over-time-chart) on the 1 week
  and 1 month views, once you tick **Intraday values**, use the same pacing, skip any stock priced in the last 15
  minutes, and stop for 15 minutes after a *too many requests*. They are never
  written to the prices file.

Next to the **Update prices** button, Holdings shows what the last automatic
run did, such as *Prices auto-updated 2 h ago*.

### Settings for one ledger

The setting is shared by every ledger unless you tick **Use for this ledger
only** on the Prices settings tab, which keeps both the on/off switch and the
number of weeks in that ledger's `ledgeline.toml` (see
[Settings files](../settings/settings-files.md)). This lets your real books
update automatically while a sample ledger you use for demos does not. The keys are
`autoPrices` and `autoPricesWeeks`.

## Exchange rates

Books kept in more than one currency need `P` lines between those currencies
before hledger's `-X` and `--value`, or Ledgeline's **Show in** on the
reports, can put them together. Ledgeline can fetch those rates from Yahoo
Finance too, for the currencies you choose. Every currency is off until you
tick it.

### Choosing currencies

**Settings → Prices → Exchange rates** lists your books' currencies, most used
first. Stocks, coins and counting units such as reward points are not listed.
The most used currency is your books' main currency, and it isn't listed
either: the others are priced in it. Books in a single currency don't see the
section at all.

Each row says what the rate is fetched as, such as `€ in $, as EURUSD=X`,
when the currency was last held or used, and which file its rates go to. Tick
a box to fetch that currency's rates. ↑ and ↓ move between the boxes, and Space
ticks one.

The list is kept for each ledger separately. **Keep in this ledger's
`ledgeline.toml`** moves it into the ledger's own file. A `ledgeline.toml` that
sets `exchangeRates` wins over the list kept in your settings (see
[Settings files](../settings/settings-files.md)). The section shows only where
Ledgeline keeps your settings in files, since the fetching reads the list from
there.

### Which pair each currency gets

A rate is a `P` line pricing one currency in another, fetched from Yahoo's
pair ticker for those two currencies:

```journal
P 2026-11-06 € $1.16
```

| Your books                                                         | The rate fetched                                          |
|--------------------------------------------------------------------|-----------------------------------------------------------|
| Already price the currency against your main one, either way round | The same direction as the latest such `P` line            |
| Already price it against another of your currencies                | That pair, as written: `P € $1.08` keeps getting `EURUSD=X` |
| Don't price it yet                                                 | The currency in your main one: `€` in `$` is `EURUSD=X`   |

Rates are written with your books' own symbols, `€` and `$`, never `EUR` and
`USD` when your books write the symbols. Each side needs a currency code. An
untagged `¥` has none, since it stands for both the yen and the yuan, so its
row asks for a [`currency:` tag](#the-currency-tag) instead. Two symbols for
one currency, such as `$` and `USD`, need no rate between them.

### When rates are fetched: while a currency is held or used

A currency is **held** while an asset or liability account has a balance in
it, and **used** on any day a posting's amount or cost is in it. Rates are
fetched only for those dates:

- **Update prices** fetches the latest rate for each ticked currency held or
  used since the latest close. Currency markets close every weekday, so that
  is the previous weekday's rate.
- **Automatic price updates** also fill in a weekly rate for the weeks set in
  **Fill in a weekly closing price for the last … weeks**, with the same rule
  as for a stock: a week gets a rate only if the currency was held or used in
  it or later.
- Once the currency's balance is back to zero and no more postings use it,
  nothing more is fetched. Tick `€` for a trip, and you get rates for the
  trip's dates, then they stop.

Ticking a currency never fetches anything by itself. Rates ride on the same
choice as stock prices: a press of **Update prices**, or automatic price
updates turned on. They tell Yahoo Finance only which currencies you hold.

### Where rates are written

Each rate follows the [same rules as a stock's price](#where-the-prices-are-written).
It goes to the file holding the latest `P` line for the currency it prices. A
currency with no rates yet goes where a new stock's price would, named by its
code:
`prices/EUR.prices` when your journal includes `prices/*.prices`. New lines
are kept in date order, and a rate already there for the date is never
written twice, including one written with a commodity alias: under
`commodity USD ; alias: $`, `P 2026-11-06 € $1.16` is a rate in `USD`. A reply
in a currency other than the pair's is not recorded, and the summary says so.

Books that price one currency in two others, such as `P $ €0.92` and
`P $ £0.79`, get both rates when both `€` and `£` are ticked, in the one file
that holds `$`'s rates.

The summary after a press counts the rates apart from the prices, such as
*1 price and 1 exchange rate updated*, and names each one:
*€ rate: $1.1234 as of 2026-11-06 → prices/EUR.prices*.

hledger reads the rates like any other `P` line. To check them:

```sh
hledger -f main.journal prices
hledger -f main.journal bal -X '$'
```
