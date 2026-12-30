---
title: Running without a window
description: "ledgeline --server: run Ledgeline headless and use it from a browser. Starting it, the access token in the launch address, host and port options, binding beyond this computer, and what works differently from the desktop app."
order: 7
---

# Running without a window

Ledgeline can run without a window and serve the app to your web browser instead. This is useful on a machine without a desktop, such as a home server you reach over SSH, or when you'd rather keep Ledgeline in a browser tab. The browser gets the same app as the desktop window, and the journal is read and written in the same way.

For jobs with no browser either, such as imports and exports from a script, see [Command line](cli/index.md).

## Starting it

Every build does this with `--server` (or `-s`):

```sh
ledgeline --server ~/finance/2026.journal
```

In the macOS app the binary is `/Applications/Ledgeline.app/Contents/MacOS/ledgeline`. The Windows installer puts `ledgeline.exe` in `%LOCALAPPDATA%\Programs\Ledgeline`. Neither is on your `PATH`.

The build from crates.io without the window needs no GUI libraries, which suits a server:

```sh
cargo install ledgeline --no-default-features --features watcher,external-tools
```

That build always runs headless. Without `--server` it says so once and carries on. It also leaves out the [assistant](assistant/index.md), connecting a bank for [bank sync](imports/bank-sync.md), which keeps its credentials in the system keychain, and the [update check](settings/updates.md). Add the ones you want to the feature list: `ai`, `keychain` and `update-check`. On Linux, `keychain` needs a running Secret Service, such as GNOME Keyring.

The journal works as it does in the desktop app: open your main file, and Ledgeline follows its `include` directives. With no journal named, Ledgeline serves the last journal you opened, in either mode. If there is none, it looks for `fixtures/sample.journal` in the current folder, which exists only in a copy of Ledgeline's source code, so name a journal the first time.

## The address and the access token

When it's ready, Ledgeline prints something like this:

```text
ledgeline listening on http://127.0.0.1:5000/ (journal: /Users/you/finance/2026.journal)
ledgeline: open http://127.0.0.1:5000/#token=4f9c…e21a in a browser
ledgeline: access token: 4f9c…e21a
ledgeline: send it as `Authorization: Bearer <token>` on every /api and wire request (set $LEDGELINE_TOKEN to choose it yourself)
```

Open the second address, the one with `#token=`, in your browser.

The token is there because the server can read and rewrite your whole journal, and any web page you have open can send requests to `127.0.0.1`. Every request for your data has to carry the token. A page from somewhere else can't read it, and the token is a random 64-character value it can't guess. The page Ledgeline serves doesn't contain the token either, so another program can't pick it up by loading the page. It only reaches your browser through the address you open.

The part after `#` never leaves your browser. When the page loads, it keeps the token for that tab and removes it from the address bar, so it doesn't end up in your history, bookmarks or an address you copy. Reloading the tab keeps working. A new tab where you type the address without the token can't load your data. Open the printed address again instead.

Each run makes a new token, so an address from a previous run stops working. To keep the same one, set `LEDGELINE_TOKEN` before you start Ledgeline:

```sh
LEDGELINE_TOKEN=pick-a-long-random-string ledgeline --server ~/finance/2026.journal
```

A token you choose must be 16 to 128 characters long, using only letters, digits, `.`, `_` and `-`. Ledgeline refuses to start with anything else. Scripts and other programs send it in an `Authorization: Bearer <token>` header.

Anyone who can see the terminal can see the token, and with it reach the journal.

## Options

| Option | Does |
| --- | --- |
| `-s`, `--server` | Run without a window. |
| `--host HOST` | The address to listen on. Default: `127.0.0.1`. |
| `--port PORT` | The port. Default: 5000 with `--server`. `--port 0` picks any free port and prints it. |
| `--allow-origin ORIGIN` | For development only: let a page served from exactly `ORIGIN`, such as `http://localhost:5173`, call the API. Repeatable. No wildcards. |
| `-v`, `--verbose` | Print more to the terminal: `-v` for info, `-vv` for debug, `-vvv` for trace. See [Seeing what went wrong](#seeing-what-went-wrong). |
| `--debug` | Debug output plus one line per request. |

If the port is taken, Ledgeline stops with an error that names the address. Choose another with `--port`.

## Seeing what went wrong

Ledgeline writes errors to the terminal it was started from. This works for the desktop app too: start it from a terminal with `ledgeline my.journal` instead of from the Dock or Start menu. Without any option, it prints:

- every request that failed on the server's side, with its method, its path and the first line of the error message,
- every crash inside the server, with the file and line it happened at,
- every error in the app's pages. The page sends each uncaught error to the server, which prints it with the page's address and the error's stack. The desktop window has no developer console, so this is where those errors show up.

None of these lines include query strings, and server errors show only their first line, so account names and amounts from your journal stay out of the output unless an error message itself names them.

For more detail, add `-v` (info), `-vv` (debug) or `--debug` (debug plus a line per request, with the full text of each server error). Debug lines can include account names, payees and amounts. `LEDGELINE_LOG` and `RUST_LOG` take a filter instead, such as `LEDGELINE_LOG=debug` or `LEDGELINE_LOG=ledgeline=debug,tower_http=info`. A flag on the command line wins over both.

```sh
ledgeline --debug ~/finance/2026.journal 2> ledgeline.log
```

When a page itself fails, Ledgeline shows the error's real message, the page's address, **Retry** and **Copy details**. If one part of a page fails, such as one tab in Settings, only that part shows the message, and the rest of the page keeps working. **Copy details** puts a short report on the clipboard for a bug report.

## Staying on this computer

By default Ledgeline listens only on `127.0.0.1`, so only programs on the same computer can connect. It also checks the `Host` header of every request and answers only to `127.0.0.1`, `localhost` or `[::1]` on the port it's using. Anything else gets a "403 Forbidden" error. This stops a web page that has pointed its own domain name at your computer from reaching the server. One consequence: reaching the server under any other name or port is refused. That includes the computer's network name, an SSH tunnel to a different local port, and a reverse proxy that passes on its own host name. With an SSH tunnel, use the same port number on both ends:

```sh
ssh -L 5000:127.0.0.1:5000 homeserver
```

Then open the printed `http://127.0.0.1:5000/#token=…` address on your own computer.

`--host` with anything other than a loopback address, including `0.0.0.0`, publishes the journal to your network. Ledgeline refuses unless you have set `LEDGELINE_TOKEN` yourself. With the token set, it starts but prints a warning, and it no longer checks the `Host` header, because it can't know which names are legitimate. The connection is plain HTTP, so the token and your data cross the network unencrypted. Prefer an SSH tunnel.

## What's different from the desktop app

- **No menu bar.** There is no **File → Open**, **Open Recent**, **New** or **Export**. To switch journals, stop the server and start it again on another one. To export, use [`ledgeline export`](exports/index.md).
- **No new ledgers.** The [New ledger](new-ledger.md) wizard needs the system folder picker. In a browser it shows, but can't create anything.
- **No Open Ledgeline Invoicer.** The Invoices page links to the Invoicer's documentation instead. See [Invoice matching](journal/invoice-matching.md).
- **Links and downloads are the browser's.** Links to other sites open the way your browser opens them, and files you save, such as an [XLSX export](journal/export.md), go where your browser's download settings say.
- **The same background work.** Ledgeline still reloads when the journal changes on disk, and still runs [automatic price updates](holdings/prices.md#automatic-price-updates), [automatic bank sync](imports/bank-sync.md#sync-now-and-automatic-sync), [automatic recognition posting](journal/accrual-recognition.md#posting-automatically) and the [update check](settings/updates.md) if you've turned them on. They run while the server runs, whether or not a browser is open.
- **The same settings files.** View settings save to the same `ui-prefs.toml` as the desktop app's, and the journal goes to the top of the desktop app's recent list. To keep view settings in the browser and leave no settings files behind, see [Keeping view settings in the browser](settings/settings-files.md#keeping-view-settings-in-the-browser). In that mode none of the background updates above run, and there is no update check.

## Stopping it

Press <kbd>Ctrl</kbd>+<kbd>C</kbd> in the terminal, or send the process `SIGTERM`. Ledgeline finishes the requests in progress, removes its temporary copies of the statements you dropped on Imports, then exits. If the process is killed another way, or its terminal window is closed, the next start removes them. Once it has stopped, the browser tab can't reach it, and the token it used no longer works.

## On Windows

The installed `ledgeline.exe` is a windowed program. Started from a Command Prompt or PowerShell with `--server`, it runs, but prints nothing there, and the prompt returns at once. Redirect its output to a file to read the address:

```text
"%LOCALAPPDATA%\Programs\Ledgeline\ledgeline.exe" --server C:\finance\2026.journal > ledgeline.log
```

Or set `LEDGELINE_TOKEN` first and open `http://127.0.0.1:5000/#token=` followed by your token. To stop it, end `ledgeline.exe` in Task Manager.

## Ledgeline Invoicer

[Ledgeline Invoicer](invoicer/index.md) runs the same way with `ledgeline-invoicer --server`, on port 5199 by default. See [Running the app](invoicer/cli.md#running-the-app).

## Ledgeline Reporter

[Ledgeline Reporter](reporter/index.md) runs without a window too, with `ledgeline-reporter --server`, on port 5180 by default. See its [command line](reporter/cli.md).
