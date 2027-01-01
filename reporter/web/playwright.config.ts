import {fileURLToPath} from "node:url";
import {defineConfig} from "@playwright/test";
import {NO_PROTECTED_FILES} from "../../packages/ui/src/lockedBooks/madeUpWorld";

/**
 * Reporter's e2e suite, on its own ports so it can run beside
 * Ledgeline's (5092–5099, 4173) and the invoicer's (5192–5199, 4273):
 *   - 5181: the main server, over a scratch copy of the CLI's `books` fixture;
 *   - 5182: a second copy, which live.e2e.ts appends to;
 *   - 5183: a scratch copy of the `editor` fixture, which editor.e2e.ts
 *     edits (blocks saved, added, moved, deleted, reports created);
 *   - 5184: a copy of the `track` fixture, which track.e2e.ts and
 *     accounts.e2e.ts write into (Track's entries, goals, a new tracker);
 *   - 5185: a copy of `books` whose assistant runs a scripted model
 *     (assistant.e2e.ts; needs a `--features test-fakes` build);
 *   - 5186: a copy of the `sync` fixture, a watched folder of statements
 *     that sync.e2e.ts imports with Sync now; its own HOME and data dir, so
 *     the device id and the cache never touch the real ones;
 *   - 5190: the `editor` fixture in a made-up protected file
 *     (locked-books.e2e.ts; needs a `--features test-fakes` build);
 *   - 5188: a copy of the `shell` fixture (shell.e2e.ts): two
 *     standalone journals, a report with none, a deep folder; only read.
 * Every spec loads the SPA the server EMBEDS (`/app/`): report pages carry a
 * CSP naming the server's own origin, so a vite preview on another port could
 * not frame them. Run it with `just reporter-e2e` (builds the SPA, then the
 * debug binary that embeds it). $LEDGELINE_REPORTER_BIN overrides the binary.
 * hledger comes from $LEDGELINE_HLEDGER, else PATH.
 */

/** The token the servers are launched with. */
export const API_TOKEN = "ledgeline-reporter-e2e-token";

export const SERVER_URL = "http://127.0.0.1:5181";
export const COPY = "../../target/e2e-reporter-books";

export const LIVE_SERVER_URL = "http://127.0.0.1:5182";
export const LIVE_COPY = "../../target/e2e-reporter-live";

// The block editor's server.
export const EDITOR_SERVER_URL = "http://127.0.0.1:5183";
export const EDITOR_COPY = "../../target/e2e-reporter-editor";

// A third server for assistant.e2e.ts,
// over its own copy, whose model is a script (LEDGELINE_AI_FAKE; honoured only
// by a build with `--features test-fakes`, which `just reporter-e2e` builds).
export const AI_SERVER_URL = "http://127.0.0.1:5185";
export const AI_COPY = "../../target/e2e-reporter-ai";
const AI_SCRIPT = fileURLToPath(new URL("./e2e/fixtures/assistant-script.json", import.meta.url));

/** The fixture the first two copies (and the assistant's) are made from. */
const FIXTURE = "../crates/ledgeline-reporter/tests/fixtures/books";
const EDITOR_FIXTURE = "../crates/ledgeline-reporter/tests/fixtures/editor";

// Track's own books, on their own server.
export const TRACK_SERVER_URL = "http://127.0.0.1:5184";
export const TRACK_COPY = "../../target/e2e-reporter-track";
const TRACK_FIXTURE = "../crates/ledgeline-reporter/tests/fixtures/track";

// Sync now over a watched folder.
export const SYNC_SERVER_URL = "http://127.0.0.1:5186";
export const SYNC_COPY = "../../target/e2e-reporter-sync";
export const SYNC_HOME = fileURLToPath(new URL("../../target/e2e-reporter-sync-home", import.meta.url));
const SYNC_FIXTURE = "../crates/ledgeline-reporter/tests/fixtures/sync";

// The shell's server.
export const SHELL_SERVER_URL = "http://127.0.0.1:5188";
export const SHELL_COPY = "../../target/e2e-reporter-shell";
const SHELL_FIXTURE = "../crates/ledgeline-reporter/tests/fixtures/shell";

// Open sample… writes under the cache dir, so this
// server gets its own HOME (macOS and Linux caches live under it) and never
// touches the real one. It starts on the shell fixture and opens samples.
export const SAMPLES_SERVER_URL = "http://127.0.0.1:5189";
export const SAMPLES_COPY = "../../target/e2e-reporter-samples";
export const SAMPLES_HOME = fileURLToPath(new URL("../../target/e2e-reporter-samples-home", import.meta.url));

// Books in a made-up protected file (scripts/stage-locked-books.sh). A build
// without the test fakes can't start on it, so a binary of the caller's own
// gets this server only when it is said to have them, as CI's is.
export const LOCKED_SERVER_URL = "http://127.0.0.1:5190";
export const LOCKED_WORLD = "../../target/e2e-reporter-locked";
export const HAS_LOCKED_SERVER = process.env.LEDGELINE_REPORTER_BIN === undefined || process.env.REQUIRE_SCRIPTED_MODEL !== undefined;

const BIN = process.env.LEDGELINE_REPORTER_BIN ?? "../../target/debug/ledgeline-reporter";

const SERVER_ENV: Record<string, string> = {
    ...NO_PROTECTED_FILES,
    LEDGELINE_REPORTER_TOKEN: API_TOKEN,
    LEDGELINE_UI_PREFS_IN_BROWSER: "1",
    LEDGELINE_IGNORE_USER_HLEDGER_CONF: "1",
    // A shared server must not reopen one test's report in the next; the
    // editor server keeps it on to test it (in memory, like the UI prefs).
    LEDGELINE_REPORTER_NO_REOPEN: "1",
    ...(process.env.LEDGELINE_HLEDGER ? {LEDGELINE_HLEDGER: process.env.LEDGELINE_HLEDGER} : {}),
};

const stage = (copy: string, port: number, fixture = FIXTURE): string =>
    `rm -rf ${copy} && mkdir -p ../../target && cp -R ${fixture} ${copy} && exec ${BIN} --server ${copy} --port ${port}`;

export default defineConfig({
    webServer: [
        {command: stage(COPY, 5181), env: SERVER_ENV, url: `${SERVER_URL}/app/`, reuseExistingServer: false},
        {command: stage(LIVE_COPY, 5182), env: SERVER_ENV, url: `${LIVE_SERVER_URL}/app/`, reuseExistingServer: false},
        {
            command: stage(EDITOR_COPY, 5183, EDITOR_FIXTURE),
            env: {...SERVER_ENV, LEDGELINE_REPORTER_NO_REOPEN: ""},
            url: `${EDITOR_SERVER_URL}/app/`,
            reuseExistingServer: false,
        },
        {command: stage(TRACK_COPY, 5184, TRACK_FIXTURE), env: SERVER_ENV, url: `${TRACK_SERVER_URL}/app/`, reuseExistingServer: false},
        {command: stage(AI_COPY, 5185), env: {...SERVER_ENV, LEDGELINE_AI_FAKE: AI_SCRIPT}, url: `${AI_SERVER_URL}/app/`, reuseExistingServer: false},
        {
            command: `rm -rf ${SYNC_HOME} && ${stage(SYNC_COPY, 5186, SYNC_FIXTURE)}`,
            env: {
                ...SERVER_ENV,
                HOME: SYNC_HOME,
                XDG_CACHE_HOME: `${SYNC_HOME}/.cache`,
                LEDGELINE_CONFIG_DIR: `${SYNC_HOME}/config`,
                LEDGELINE_DATA_DIR: `${SYNC_HOME}/data`,
            },
            url: `${SYNC_SERVER_URL}/app/`,
            reuseExistingServer: false,
        },
        {command: stage(SHELL_COPY, 5188, SHELL_FIXTURE), env: SERVER_ENV, url: `${SHELL_SERVER_URL}/app/`, reuseExistingServer: false},
        {
            command: `rm -rf ${SAMPLES_HOME} && ${stage(SAMPLES_COPY, 5189, SHELL_FIXTURE)}`,
            env: {...SERVER_ENV, HOME: SAMPLES_HOME, XDG_CACHE_HOME: `${SAMPLES_HOME}/.cache`},
            url: `${SAMPLES_SERVER_URL}/app/`,
            reuseExistingServer: false,
        },
        ...(HAS_LOCKED_SERVER
            ? [
                  {
                      command: `../../scripts/stage-locked-books.sh ${LOCKED_WORLD} ${EDITOR_FIXTURE} && exec ${BIN} --server '${LOCKED_WORLD}/Our Books.dmg' --port 5190`,
                      env: {
                          ...SERVER_ENV,
                          LEDGELINE_LOCKED_BOOKS_FAKE: LOCKED_WORLD,
                          LEDGELINE_CONFIG_DIR: `${LOCKED_WORLD}/config`,
                          LEDGELINE_DATA_DIR: `${LOCKED_WORLD}/data`,
                      },
                      url: `${LOCKED_SERVER_URL}/app/`,
                      reuseExistingServer: false,
                  },
              ]
            : []),
    ],
    use: {baseURL: SERVER_URL, timezoneId: "America/Denver", colorScheme: "dark", permissions: ["clipboard-read", "clipboard-write"]},
    testDir: "e2e",
    testMatch: "**/*.e2e.{ts,js}",
    // The main server's copy is only read; live.e2e.ts writes its own.
    fullyParallel: false,
});
