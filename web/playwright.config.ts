import {defineConfig} from "@playwright/test";
import {NO_PROTECTED_FILES} from "../packages/ui/src/lockedBooks/madeUpWorld";

/** Access token the engine is launched with, and that every spec seeds. */
export const API_TOKEN = "ledgeline-e2e-token";

/**
 * Every engine's environment. `LEDGELINE_UI_PREFS_IN_BROWSER` keeps the SPA's
 * view state in each browser context's localStorage, as before the engine kept it:
 * otherwise a save lands in the developer's own global `ui-prefs.toml`. Every
 * spec also seeds its own view state in localStorage and expects to start
 * clean, which one shared server-side file would leak between specs.
 */
const ENGINE_ENV = {...NO_PROTECTED_FILES, LEDGELINE_TOKEN: API_TOKEN, LEDGELINE_IGNORE_USER_HLEDGER_CONF: "1", LEDGELINE_UI_PREFS_IN_BROWSER: "1"};

export default defineConfig({
    webServer: [
        {
            // Fixture API for the e2e suite. The `ledgeline` binary in --server
            // (headless) mode serves BOTH the wire endpoints (journal view +
            // checks) and the native /api/* report/holdings endpoints the
            // reports/holdings pages now consume.
            //
            // The suite runs the built SPA at :4173 and the engine at :5099 —
            // CROSS-ORIGIN — so it needs both halves of the SEC-1 opt-in:
            //   --allow-origin http://localhost:4173  (exact origin; never '*')
            //   LEDGELINE_TOKEN=...                   (deterministic, so the
            //     specs can seed it into localStorage alongside serverUrl)
            // The packaged app needs neither: it serves the SPA same-origin.
            // Build it first: `cargo build -p ledgeline-server` (see the repo
            // README/plans); the compiled binary lives at ../target/debug/ledgeline.
            // $LEDGELINE_BIN overrides that path: CI has no cargo target dir, it
            // runs the Nix-built binary (`nix build .#ledgeline` → result/bin/ledgeline).
            command: `${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../fixtures/sample.journal --port 5099 --allow-origin http://localhost:4173`,
            // LEDGELINE_IGNORE_USER_HLEDGER_CONF: never read the developer's own
            // ~/.hledger.conf (Settings › hledger config would show it).
            env: ENGINE_ENV,
            // The SPA shell, not /version: every wire route now needs the token.
            url: "http://127.0.0.1:5099/",
            reuseExistingServer: false,
        },
        {
            // The transaction-review engine (e2e/review.e2e.ts), over
            // fixtures/review/ so sample.journal's totals never move. Same
            // cross-origin opt-in as the engine above.
            //
            // It runs over a SCRATCH COPY (target/e2e-review/, gitignored): the
            // review spec saves, and a save must never rewrite a committed
            // fixture. Re-staged on every run, so each run starts from the
            // fixture's bytes. `review-2025.journal` is the main file's include.
            command: `rm -rf ../target/e2e-review && mkdir -p ../target/e2e-review && cp ../fixtures/review/review.journal ../fixtures/review/review-2025.journal ../target/e2e-review/ && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-review/review.journal --port 5098 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5098/",
            reuseExistingServer: false,
        },
        {
            // The import-review engine (the "review before
            // writing" test in e2e/imports.e2e.ts). That test WRITES twice — a
            // rule into the rules file, then the import into the journal — so,
            // like the review engine, it runs over a scratch copy staged fresh
            // on every run (target/e2e-import-review/, gitignored): an empty
            // journal and `imports/checking.csv.rules`, the docs' checking
            // account rules.
            command: `rm -rf ../target/e2e-import-review && mkdir -p ../target/e2e-import-review/imports && cp ../fixtures/rules/simple/checking.csv.rules ../target/e2e-import-review/imports/ && echo "; Staged by web/playwright.config.ts for the import-review e2e. Not a fixture." > ../target/e2e-import-review/main.journal && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-import-review/main.journal --port 5097 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5097/",
            reuseExistingServer: false,
        },
        {
            // The journal-rules engine ("Remember as a rule from
            // the Journal" in e2e/review.e2e.ts), over fixtures/review-rules/:
            // the only fixture whose journal's unknowns came from rules files
            // beside it. fixtures/review/ has none, so the review engine above
            // never offers the toggle. The test saves a rule and a card, so
            // this is a scratch copy too (target/e2e-review-rules/, gitignored),
            // staged fresh on every run. `cp -R` keeps the `.latest.*` markers.
            command: `rm -rf ../target/e2e-review-rules && mkdir -p ../target && cp -R ../fixtures/review-rules ../target/e2e-review-rules && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-review-rules/main.journal --port 5096 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5096/",
            reuseExistingServer: false,
        },
        {
            // The default-projection engine (e2e/projectionDefault.e2e.ts),
            // over a SCRATCH COPY of fixtures/projection-default/
            // (target/e2e-projection-default/, gitignored), staged fresh on every
            // run: the spec stars, un-stars and saves scenario files, and a write
            // must never touch a committed fixture. The two scenarios are
            // committed as `*.scenario` and renamed to `projection-*.journal` in
            // the copy: under their real names the 5099 engine's scan of
            // fixtures/ would list them beside sample.journal.
            command: `rm -rf ../target/e2e-projection-default && mkdir -p ../target && cp -R ../fixtures/projection-default ../target/e2e-projection-default && mv ../target/e2e-projection-default/alpha.scenario ../target/e2e-projection-default/projection-alpha.journal && mv ../target/e2e-projection-default/beta.scenario ../target/e2e-projection-default/projection-beta.journal && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-projection-default/main.journal --port 5095 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5095/",
            reuseExistingServer: false,
        },
        {
            // The startup-metrics engine (e2e/startupMetrics.e2e.ts),
            // over fixtures/saas/startup.journal: a small SaaS business whose
            // expected figures are listed in fixtures/saas/README.md. Served in
            // place, read-only: the spec only reads (and exports) and never
            // saves, so there is no scratch copy to stage.
            command: `${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../fixtures/saas/startup.journal --port 5094 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5094/",
            reuseExistingServer: false,
        },
        {
            // The bank-sync engine (e2e/sync.e2e.ts): sample.journal in
            // a SCRATCH COPY (target/e2e-sync/, gitignored) staged fresh on every
            // run, because linking writes rules files, `ledgeline.toml` and the
            // first sync's transactions beside the journal. LEDGELINE_FEED_FAKE
            // serves fixtures/feeds/fake-bridge/ instead of SimpleFIN, with
            // credentials in memory and sync state in a temp folder; it needs a
            // `--features test-fakes` build (`just e2e` makes one). CI's Nix
            // binary has no fakes, so the spec skips when $LEDGELINE_BIN is set.
            command: `rm -rf ../target/e2e-sync && mkdir -p ../target/e2e-sync && cp ../fixtures/sample.journal ../target/e2e-sync/ && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-sync/sample.journal --port 5093 --allow-origin http://localhost:4173`,
            env: {...ENGINE_ENV, LEDGELINE_FEED_FAKE: "../fixtures/feeds/fake-bridge"},
            url: "http://127.0.0.1:5093/",
            reuseExistingServer: false,
        },
        {
            // The accrual engine (e2e/accrual.e2e.ts): fixtures/accrual/
            // in a SCRATCH COPY (target/e2e-accrual/, gitignored) staged fresh on
            // every run, because the spec posts recognition entries, writes
            // schedules into recognition.journal, links an invoice and closes the
            // books in ledgeline.toml. The fixture's clock is 2026-11-17; the
            // spec pins the browser there, and the client's `today` lowers the
            // engine's.
            command: `rm -rf ../target/e2e-accrual && mkdir -p ../target && cp -R ../fixtures/accrual ../target/e2e-accrual && rm -rf ../target/e2e-accrual/expected && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-accrual/books.journal --port 5092 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5092/",
            reuseExistingServer: false,
        },
        // :5091 is spoken for: accrual.e2e.ts's fixme'd "no recognition.journal" engine.
        {
            // The assistant engine (e2e/assistant.e2e.ts): sample.journal
            // in a SCRATCH COPY (target/e2e-ai/, gitignored) staged fresh on every
            // run, because approving a proposal writes to the journal. The model
            // is LEDGELINE_AI_FAKE's script (fixtures/ai-e2e/script.json), keyed
            // by the user's message, so no request leaves the machine; it needs
            // a `--features test-fakes` build (`just e2e` makes one), and CI's
            // Nix binary has none, so the spec skips when $LEDGELINE_BIN is set.
            //
            // LEDGELINE_CONFIG_DIR is a scratch folder beside the copy: undo's
            // changeset records and the recents list are written there, never
            // in the developer's own config. (Profiles stay in the engine's
            // memory: LEDGELINE_UI_PREFS_IN_BROWSER keeps them out of
            // ui-prefs.toml.) LEDGELINE_FEED_FAKE is here only for its in-memory
            // secret store, so reading a profile's key never touches the
            // developer's keychain; no spec here syncs.
            command: `rm -rf ../target/e2e-ai && mkdir -p ../target/e2e-ai/config && cp ../fixtures/sample.journal ../target/e2e-ai/ && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-ai/sample.journal --port 5090 --allow-origin http://localhost:4173`,
            env: {
                ...ENGINE_ENV,
                LEDGELINE_AI_FAKE: "../fixtures/ai-e2e/script.json",
                LEDGELINE_CONFIG_DIR: "../target/e2e-ai/config",
                LEDGELINE_FEED_FAKE: "../fixtures/feeds/fake-bridge",
            },
            url: "http://127.0.0.1:5090/",
            reuseExistingServer: false,
        },
        {
            // The lots engine (e2e/lots.e2e.ts): fixtures/lots-e2e/
            // in a SCRATCH COPY (target/e2e-lots/, gitignored) staged fresh on
            // every run, because the spec writes a lot onto the opening balance
            // and a `lots:` tag onto a commodity.
            command: `rm -rf ../target/e2e-lots && mkdir -p ../target && cp -R ../fixtures/lots-e2e ../target/e2e-lots && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-lots/books.journal --port 5089 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5089/",
            reuseExistingServer: false,
        },
        // Books in a protected file (e2e/lockedBooks.e2e.ts): sample.journal in a
        // made-up world (target/e2e-locked/, gitignored; its config, which
        // remembers opened files, is in there too), staged fresh on every run.
        // The fake needs a `--features test-fakes` build, and a binary without
        // it can't start on the made-up file, so there is no such server for
        // CI's Nix binary ($LEDGELINE_BIN), and the spec skips.
        ...(process.env.LEDGELINE_BIN === undefined
            ? [
                  {
                      command:
                          "../scripts/stage-locked-books.sh ../target/e2e-locked ../fixtures/sample.journal && exec ../target/debug/ledgeline --server '../target/e2e-locked/Our Books.dmg' --port 5085 --allow-origin http://localhost:4173",
                      env: {
                          ...ENGINE_ENV,
                          LEDGELINE_LOCKED_BOOKS_FAKE: "../target/e2e-locked",
                          LEDGELINE_CONFIG_DIR: "../target/e2e-locked/config",
                          LEDGELINE_FEED_FAKE: "../fixtures/feeds/fake-bridge",
                          // What the New ledger wizard's folder picker answers.
                          LEDGELINE_PICKS_FAKE: "../target/e2e-locked/picks",
                      },
                      url: "http://127.0.0.1:5085/",
                      reuseExistingServer: false,
                  },
              ]
            : []),
        {
            // The quick-edit engine (e2e/quickEdit.e2e.ts): another scratch copy
            // of fixtures/review-rules/ (target/e2e-quick-edit/, gitignored),
            // because the spec edits the journal and adds a rule while
            // review.e2e.ts is counting on its own copy's entries.
            command: `rm -rf ../target/e2e-quick-edit && mkdir -p ../target && cp -R ../fixtures/review-rules ../target/e2e-quick-edit && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-quick-edit/main.journal --port 5088 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5088/",
            reuseExistingServer: false,
        },
        {
            // The Reports > Custom engine (e2e/customReport.e2e.ts), over
            // fixtures/custom-report/: invented books with three Reporter
            // reports beside them. Served in place, read-only: the spec
            // chooses blocks (kept in the engine's memory) and saves nothing.
            command: `${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../fixtures/custom-report/books.journal --port 5077 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5077/",
            reuseExistingServer: false,
        },
        {
            // The reconcile engine (e2e/reconcile.e2e.ts): fixtures/reconcile/
            // in a SCRATCH COPY (target/e2e-reconcile/, gitignored) staged fresh
            // on every run, because the spec finishes a statement, which writes
            // the journal, and keeps a draft beside it.
            command: `rm -rf ../target/e2e-reconcile && mkdir -p ../target && cp -R ../fixtures/reconcile ../target/e2e-reconcile && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-reconcile/books.journal --port 5087 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5087/",
            reuseExistingServer: false,
        },
        {
            // The whole-book import engine (e2e/bookImport.e2e.ts): an empty
            // journal in target/e2e-book-import/, gitignored and staged fresh on
            // every run, because the spec imports a Quicken file into it.
            command: `rm -rf ../target/e2e-book-import && mkdir -p ../target/e2e-book-import && echo "; Staged by web/playwright.config.ts for the whole-book import e2e. Not a fixture." > ../target/e2e-book-import/main.journal && exec ${process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline"} --server ../target/e2e-book-import/main.journal --port 5084 --allow-origin http://localhost:4173`,
            env: ENGINE_ENV,
            url: "http://127.0.0.1:5084/",
            reuseExistingServer: false,
        },
        {command: "bun run build && bun run preview", port: 4173},
    ],
    // With multiple webServers playwright does not infer baseURL from `port`.
    // timezoneId matches the vitest pin in vite.config.ts so both suites exercise
    // a negative-offset zone rather than whatever the runner happens to be in.
    // Dark, like the app before the default theme followed the OS:
    // every older spec was written against default-dark. appearance.e2e.ts
    // emulates light explicitly.
    use: {baseURL: "http://localhost:4173", timezoneId: "America/Denver", colorScheme: "dark"},
    testDir: "e2e",
    testMatch: "**/*.e2e.{ts,js}",
});
