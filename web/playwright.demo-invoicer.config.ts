import {defineConfig} from "@playwright/test";
import {NO_PROTECTED_FILES} from "../packages/ui/src/lockedBooks/madeUpWorld";
import {DEMO_RECORDING} from "./playwright.demo.config";

// Ledgeline Invoicer's demo video:
//
//     just demo-video-invoicer
//
// Records demo-video/invoicer.demo.ts over a staged copy of the sample books
// (Juniper Studio, crates/ledgeline-core/src/sample_books), served by the
// Invoicer with its own embedded SPA. scripts/demo-video.sh joins the shots.

export const INVOICER_TOKEN = "ledgeline-invoicer-demo";
export const INVOICER_PORT = 5233;
/** The staged books, relative to web/; `scripts` and specs write only here. */
export const INVOICER_BOOKS = "../target/demo-video-books/invoicer";

const BIN = process.env.LEDGELINE_INVOICER_BIN ?? "../target/debug/ledgeline-invoicer";

export default defineConfig({
    ...DEMO_RECORDING,
    testMatch: "**/invoicer.demo.ts",
    webServer: {
        command: `rm -rf ${INVOICER_BOOKS} && mkdir -p ../target/demo-video-books && cp -R ../crates/ledgeline-core/src/sample_books ${INVOICER_BOOKS} && exec ${BIN} --server ${INVOICER_BOOKS}/books.journal --port ${INVOICER_PORT}`,
        env: {...NO_PROTECTED_FILES, LEDGELINE_INVOICER_TOKEN: INVOICER_TOKEN, LEDGELINE_UI_PREFS_IN_BROWSER: "1", LEDGELINE_IGNORE_USER_HLEDGER_CONF: "1"},
        url: `http://127.0.0.1:${INVOICER_PORT}/app/`,
        reuseExistingServer: false,
    },
});
