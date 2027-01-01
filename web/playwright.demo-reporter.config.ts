import {fileURLToPath} from "node:url";
import {defineConfig} from "@playwright/test";
import {NO_PROTECTED_FILES} from "../packages/ui/src/lockedBooks/madeUpWorld";
import {DEMO_RECORDING} from "./playwright.demo.config";

// Ledgeline Reporter's demo video:
//
//     just demo-video-reporter
//
// Records demo-video/reporter.demo.ts over the samples Reporter itself writes
// (Open sample…), whose dates it moves to end today. The server gets a HOME of
// its own, so the samples stay out of the real cache. scripts/demo-video.sh
// joins the shots.

export const REPORTER_TOKEN = "ledgeline-reporter-demo";
export const REPORTER_PORT = 5234;
const START = "../target/demo-video-books/reporter";
export const REPORTER_HOME = fileURLToPath(new URL("../target/demo-video-books/reporter-home", import.meta.url));

const BIN = process.env.LEDGELINE_REPORTER_BIN ?? "../target/debug/ledgeline-reporter";

export default defineConfig({
    ...DEMO_RECORDING,
    testMatch: "**/reporter.demo.ts",
    webServer: {
        command: `rm -rf ${START} ${REPORTER_HOME} && mkdir -p ${REPORTER_HOME} && cp -R ../reporter/crates/ledgeline-reporter/tests/fixtures/shell ${START} && exec ${BIN} --server ${START} --port ${REPORTER_PORT}`,
        env: {
            ...NO_PROTECTED_FILES,
            LEDGELINE_REPORTER_TOKEN: REPORTER_TOKEN,
            LEDGELINE_UI_PREFS_IN_BROWSER: "1",
            LEDGELINE_IGNORE_USER_HLEDGER_CONF: "1",
            LEDGELINE_REPORTER_NO_REOPEN: "1",
            HOME: REPORTER_HOME,
            XDG_CACHE_HOME: `${REPORTER_HOME}/.cache`,
        },
        url: `http://127.0.0.1:${REPORTER_PORT}/app/`,
        reuseExistingServer: false,
    },
});
