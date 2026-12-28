<img src="https://raw.githubusercontent.com/zmre/ledgeline/main/web/static/ledgeline-icon.svg" width="96" alt="Ledgeline">

# ledgeline-apple-email-import

Your card statement shows one opaque `APPLE.COM/BILL` charge. Apple's
**"Your receipt from Apple."** email says what it was for. This tool turns
those emails into a CSV with **one row per line item**, and the shipped
hledger rules book each row against a clearing account:

```
bank rules:     APPLE.COM/BILL       →  assets:clearing:apple   (+ receipt total)
receipt rows:   expenses:<category>  ←  assets:clearing:apple   (− item + its tax)
```

When every charge has its receipt, `assets:clearing:apple` is zero. Anything
left over is a charge with no receipt, or a receipt that hasn't posted yet.

Parsing is deterministic. Each receipt's arithmetic is checked: the items
must add up to the subtotal, and subtotal plus tax must equal the total. A
receipt that fails either check is rejected, not written.

## Commands

```sh
# From IMAP (read-only), the last 90 days unless --since:
ledgeline-apple-email-import fetch --account proton --since 2026-08-01 -o apple.csv

# From local files: .eml files, folders of them (searched recursively), or mbox files:
ledgeline-apple-email-import parse ~/Receipts/Apple -o apple.csv

# Store an account's IMAP password in the OS keychain (hidden prompt):
ledgeline-apple-email-import auth set proton
```

Both `fetch` and `parse` take these options:

| Option            | Meaning                                                                    |
| ----------------- | -------------------------------------------------------------------------- |
| `-o FILE`         | Write the CSV here (default: stdout).                                      |
| `--rejects DIR`   | Save every rejected receipt's `.eml` here, to look at or report.           |
| `--allow-partial` | Write the receipts that passed even if some were rejected, and exit 0.     |
| `--keep-free`     | Keep $0.00 items (dropped by default).                                     |
| `--currency CODE` | What `$` and `¥` on the receipts mean, such as `CAD`. See below.           |

`fetch` also takes `--save-eml DIR`, which keeps each fetched receipt as
`<date>-<order id>.eml` as a source document.

Exit codes: `0` means success. `2` means at least one receipt was rejected;
then **nothing is written** unless you pass `--allow-partial`. `1` means the
run itself failed (config, keychain, network, TLS, login).

Only `Your receipt from Apple.` emails from `no_reply@email.apple.com` count.
Other Apple mail (marketing, developer news, "Subscription Renewal" notices,
Apple Store orders) is skipped and counted on stderr. Two copies of the same
order (say, an mbox and an `.eml`) are written once.

## Accounts file

`apple-email-import.toml` in the config directory every Ledgeline app
shares:

| Platform | Default location                                                          |
| -------- | ------------------------------------------------------------------------- |
| macOS    | `~/Library/Application Support/ledgeline/apple-email-import.toml`         |
| Linux    | `~/.config/ledgeline/apple-email-import.toml` (or `$XDG_CONFIG_HOME`)     |
| Windows  | `%APPDATA%\ledgeline\apple-email-import.toml` (portable: `data\config\`) |

`$LEDGELINE_CONFIG_DIR` moves it, as it does Ledgeline's own settings. You
can also pass `--config PATH`. **Passwords never go in this file**; it refuses a
`password` key.

```toml
[accounts.proton]
host = "127.0.0.1"
port = 1143
security = "starttls"           # starttls | tls (there is no plaintext option)
username = "me@proton.me"
mailbox = "All Mail"            # the default; people file receipts away
tls_cert = "~/Library/Application Support/ledgeline/proton-bridge-cert.pem"
currency = "CAD"                # optional: what $ and ¥ mean; see below

[accounts.gmail]
host = "imap.gmail.com"
port = 993                      # the default for tls
security = "tls"                # the default
username = "me@gmail.com"
mailbox = "[Gmail]/All Mail"
```

The password lives in the OS keychain: service
`ledgeline.apple-email-import`, account = the `[accounts.NAME]` name. Run
`auth set NAME` to store or replace it. With no keychain (for example, Linux
with no Secret Service running), `fetch` refuses to run. There is no
plaintext fallback.

Over IMAP the tool only reads. It opens the mailbox with `EXAMINE`, never
`SELECT`. It runs `UID SEARCH SINCE … FROM "no_reply@email.apple.com" SUBJECT
"Your receipt from Apple"` on the server, so only receipts are downloaded.
It fetches them with `BODY.PEEK[]`, which leaves them unread.

### Proton Mail (Bridge)

Proton Mail's IMAP goes through **Proton Mail Bridge**, which runs on your
computer.

1. Install and sign in to Bridge.
2. Open the account in Bridge and look at its **mailbox configuration**:
   IMAP host `127.0.0.1`, port `1143`, security STARTTLS, a username, and a
   **password Bridge generated**. Use that password, not your Proton login.
3. Bridge serves IMAP with its own self-signed certificate. Export it:
   **Settings → Advanced settings → Export TLS certificates**, and pick a
   folder. Point `tls_cert` at the exported `cert.pem` (copying it to
   `proton-bridge-cert.pem` in the same folder keeps it beside the config).
   The tool then accepts exactly that certificate and nothing else. There
   is no "accept any certificate" option.
4. `ledgeline-apple-email-import auth set proton` and paste Bridge's password.

If Bridge makes a new certificate (after a reinstall or a reset), `fetch`
fails at the TLS handshake. Export the certificate again.

### Gmail (app password)

Google turned off password sign-in for IMAP in March 2025. This tool uses
an **app password**, not OAuth.

1. Turn on **2-Step Verification** for the Google account (app passwords
   need it).
2. Go to <https://myaccount.google.com/apppasswords>, create one (name it
   anything, e.g. "Ledgeline receipts"), and copy the 16-character password.
3. `ledgeline-apple-email-import auth set gmail` and paste it (spaces are
   fine to leave out).
4. The mailbox is `[Gmail]/All Mail`. On some locales it is
   `[Google Mail]/All Mail`.

A Google Workspace admin can turn app passwords off, and accounts in
Advanced Protection can't use them. If the page above says app passwords
aren't available, use the Mail.app route below.

### Without IMAP: Mail.app and saved `.eml` files

`parse` reads anything Mail.app can save:

- **Drag** receipts from Mail into a Finder folder. Each becomes an `.eml`.
  Then run `parse` on the folder.
- **File → Save As… → Format: Raw Message Source** saves one message as
  `.eml`.
- **Mailbox → Export Mailbox…** writes a `Name.mbox` folder. Pass the folder
  and the `mbox` file inside is read.
- To keep receipts flowing in, use a **Mail rule**:

  1. Save the script below as `save-apple-receipts.applescript`, then compile
     it into Mail's scripts folder:

     ```sh
     mkdir -p ~/Library/Application\ Scripts/com.apple.mail
     osacompile -o ~/Library/Application\ Scripts/com.apple.mail/Save\ Apple\ Receipts.scpt \
       save-apple-receipts.applescript
     ```

  2. In Mail → Settings → Rules, add a rule. If **all** of these hold:
     *From* contains `no_reply@email.apple.com` and *Subject* begins with
     `Your receipt from Apple`. Then *Run AppleScript* → **Save Apple
     Receipts**.
  3. Rules only see new mail. For older receipts, select them and choose
     Message → Apply Rules (⌥⌘L).

  ```applescript
  using terms from application "Mail"
      on perform mail action with messages theMessages for rule theRule
          set dest to (POSIX path of (path to home folder)) & "Documents/Receipts/Apple/"
          do shell script "mkdir -p " & quoted form of dest
          repeat with m in theMessages
              set msgId to ""
              set src to ""
              try
                  tell application "Mail"
                      set msgId to (id of m) as text
                      set src to (source of m) as text
                  end tell
                  if src is "" then error "empty source (message not downloaded yet?)"
                  set f to open for access (POSIX file (dest & msgId & ".eml")) with write permission
                  try
                      set eof f to 0
                      write src to f as «class utf8»
                      close access f
                  on error e
                      close access f
                      error e
                  end try
              on error e number n
                  do shell script "echo " & quoted form of ((current date) as text & " message " & msgId & ": " & e & " (" & n & ")") & " >> " & quoted form of (dest & "_errors.log")
              end try
          end repeat
      end perform mail action with messages
  end using terms from
  ```

  Each message is saved as `~/Documents/Receipts/Apple/<id>.eml`. Then run
  `parse ~/Documents/Receipts/Apple`. Saving the same message twice is
  harmless: duplicates are written once. Mail runs rule scripts silently, so
  the script logs failures to `_errors.log` in the same folder. "empty
  source" there means Mail had only the headers. Open the message once, or
  let the account download full messages.

  The script reads the source inside `tell application "Mail"` on purpose.
  Passing `source of m` straight to `write` can hand it an unresolved
  reference, which leaves an empty file.

## The clearing-account workflow

1. **Bank side.** In your card's CSV rules, send Apple's charges to the
   clearing account:

   ```
   if APPLE.COM/BILL
     account2 assets:clearing:apple
   ```

2. **Receipt side.** Fetch or parse the receipts, then import them with the
   example rules,
   [`examples/apple-receipts.csv.rules`](https://github.com/zmre/ledgeline/blob/main/crates/ledgeline-apple-email-import/examples/apple-receipts.csv.rules):

   ```sh
   ledgeline-apple-email-import fetch --account proton -o apple.csv
   hledger import apple.csv --rules examples/apple-receipts.csv.rules
   ```

   Each line item becomes its own transaction. The `code` is Apple's order
   id, the description is `app | item`, the expense posting holds the item
   plus its share of the tax, and the clearing posting carries
   `order:<order id>`. A four-item receipt is four transactions whose
   clearing postings add up to the one card charge:
   `hledger reg assets:clearing:apple tag:order=MABC123XYZ`.

3. **Check.** `hledger bal assets:clearing:apple` should be zero, apart
   from charges whose receipt hasn't arrived and receipts whose charge
   hasn't posted. In Ledgeline, Find Matches pairs each card charge with
   the receipt's items through their shared `order:` tag.

Edit the rules to suit your accounts. The `if` blocks route by `category`,
and the commented examples show how to name the subscription Apple leaves
unnamed (app and item both `Monthly`) by its price, and how to send a
family member's card to a clearing account of its own.

**Currencies.** The rules write dollars (USD, CAD, AUD, NZD, HKD, SGD and
TWD) as `$` and any other currency with its code: `EUR 9.99`. If your journal
writes yours another way, add a block such as `if %currency ^EUR$` with
`currency €` under it.

**Re-importing.** Each row has a stable `id` (`<order id>-<line>`), and the
example rules say `dedup uid %id`, so `hledger import` skips exactly the items
it has already imported, including a receipt that arrives late with an
earlier date than the last import. Fetch with as much overlap as you like.
`dedup` needs a newer hledger than the 2.0 release (Ledgeline bundles one);
with an older hledger, delete that line: import then remembers only the
latest date it saw, so a late receipt dated earlier would be skipped, and
the clearing balance is the check.

## The CSV

One row per line item, sorted by date, then order id, then line, with a
header row:

| Column          | Example                     | Notes                                                       |
| --------------- | --------------------------- | ----------------------------------------------------------- |
| `date`          | `2026-10-16`                | the receipt's date                                          |
| `order_id`      | `MABC123XYZ`                | → hledger `code`                                            |
| `document_no`   | `100000000001`              |                                                             |
| `line`, `lines` | `3`, `4`                    | place on the receipt (kept when free items are dropped)     |
| `id`            | `MABC123XYZ-3`              | stable row id                                               |
| `store`         | `Apple TV`                  | itemized receipts only                                      |
| `app`           | `Chatty`                    | app, show or service; `Apple TV` for a film; `Monthly` when Apple omits it |
| `item`          | `Chatty Pro (Monthly)`      | product, in-app purchase or title                           |
| `description`   | `Chatty \| Chatty Pro`      | hledger `payee \| note`, period suffix dropped              |
| `category`      | `Subscription`              | Apple's kind (`In-App Purchase`, `Movie`, `Movie Rental`, `TV Season`…), else `Apple Service`, `Subscription` or `Software` |
| `genre`         | `Thriller`                  | films                                                       |
| `subscription`  | `monthly`                   | `monthly` / `annual` / `weekly` / blank                     |
| `renews`        | `2026-11-16`                |                                                             |
| `price`         | `14.99`                     | before tax                                                  |
| `tax`           | `0.78`                      | the item's share (below)                                    |
| `amount`        | `15.77`                     | price + tax: what gets booked                               |
| `currency`      | `USD`                       |                                                             |
| `receipt_total` | `29.95`                     | the card charge                                             |
| `apple_account` | `pat@example.com`           | which Apple Account bought it                               |
| `payment`       | `Visa 4242`                 | card and last four                                          |
| `apple_pay`     | `yes` / `no`                |                                                             |
| `device`        | `Den`                       | itemized receipts only                                      |
| `content_id`    | `1000000001`                | Apple's content id (itemized receipts only)                 |
| `comment`       | `device: Den`               | device, extra product lines                                 |

**Tax.** A receipt gives one tax figure. Each item gets
`tax × price ÷ subtotal`, rounded down to the cent, and the leftover cents
go to the items with the largest remainders. The shares always add up to
the receipt's tax exactly. Apple's real rates differ by item type (video is
taxed higher than apps), so a share can be off by a few cents. The CSV keeps
`price` and `tax` apart, so you can redo the split.

**Amounts in other storefronts.** The currency comes from the symbol, on
either side of the number:

- `£` is GBP and `€` EUR.
- Prefixed dollars are one currency each: `HK$`, `S$`, `NT$`, `A$`, `C$`, `US$`, `R$`.
- So are glyphs such as `₹` and `₩`, and a code printed with the amount (`USD 5.99`).

`$` and `¥` are shared by several currencies, so a receipt's own storefront
decides them. Receipts name it in their Terms of Sale link
(`apple.com/legal/itunes/ca/sales.html`), in `cc=` or `storefront=` on their
other links, and in the email's `X-Country` header. Apple Canada Inc. and
iTunes K.K. (Japan) count too, since each sells in one country only. With a
Canadian storefront, `$` is CAD:

| Storefront | `$` is | Storefront | `$` is |
| ---------- | ------ | ---------- | ------ |
| US         | USD    | Chile      | CLP    |
| Canada     | CAD    | Colombia   | COP    |
| Australia  | AUD    | Taiwan     | TWD    |
| New Zealand | NZD   | Singapore  | SGD    |
| Mexico     | MXN    | Hong Kong  | HKD    |

`¥` is JPY in Japan and CNY in China. Everything the receipt names must
agree. A receipt that names two countries, or none, reads `$` as USD and `¥`
as JPY, and the run says how many receipts were read that way.

The tool never reads your books, so it can't guess from them. If a guess is
wrong, or your receipts name no storefront, say which currency `$` or `¥` is:
`currency = "CAD"` in the account's `[accounts.NAME]` table, or `--currency
CAD` on `fetch` or `parse`. The flag wins over the setting, and is the only
way to set it for `parse`. Either one wins over what the receipts say. Every
`$` and `¥` on that run's receipts is then that currency; no other symbol is
changed. The code must be three capital letters, such as `AUD`, `NZD`, `HKD`,
`SGD` or `CNY`.

The decimal mark comes from the number, because one currency is written
several ways (`€4.99`, `€ 4,99`, `4,99 €`). The last `.` or `,` with exactly
two digits after it is the decimal mark, and any other separator must group
thousands in threes (`1.234,56 €`, `$1,234.50`, `$6.990`). A number that fits
neither, such as `€ 4,9`, rejects the receipt instead of being misread.

## As a library

The `imap` feature (the IMAP source, the accounts file and the keychain) and
the `cli` feature (this command) are on by default. An app that only needs to
turn emails it already has into the CSV depends on the crate with
`default-features = false`: `source::RawMessage` in, `process`, then
`csv::rows` and `csv::write`. Ledgeline's Imports screen does this when an
Apple receipt `.eml` or mbox is dropped on it.

## Not supported yet

Refunds and credits, Apple Store hardware orders, and receipts paid partly
with store credit or a gift card. These are rejected with a message.

Only US receipts have been tested. The other storefronts in the table above
follow Apple's own store pages, not real receipts. A storefront whose
receipts name no country needs `currency` or `--currency`, described above.

## Links

- Project: https://github.com/zmre/ledgeline
- Watched files docs: https://zmre.github.io/ledgeline/imports/watched-files/
- Releases: https://github.com/zmre/ledgeline/releases
- Used by: [`ledgeline`](https://crates.io/crates/ledgeline)
- hledger: https://hledger.org

## License

AGPL-3.0-or-later, with an [additional permission for app stores](https://github.com/zmre/ledgeline/blob/main/APP_STORE_PERMISSION.md).
