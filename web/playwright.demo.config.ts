import {defineConfig, type PlaywrightTestConfig} from "@playwright/test";
import {NO_PROTECTED_FILES} from "../packages/ui/src/lockedBooks/madeUpWorld";

// The README / docs-home demo video.
//
//     just demo-video
//
// Not a test and not part of e2e or the docs screenshots: its spec is
// demo-video/demo.demo.ts (invoicer.demo.ts and reporter.demo.ts have configs of their own). It drives the real app over staged copies
// of fixtures (docs-screenshots/stage.ts `demo` and `demoReview`), records each
// shot's frames with demo-video/recorder.ts, and scripts/demo-video.sh turns
// them into docs/images/demo.{webp,mp4,webm,gif}.
//
// Same-origin like the docs shots: the engine serves the SPA it embeds, so the
// recipe builds the SPA before the binary.

/** Access token the demo engines are launched with. */
export const DEMO_TOKEN = "ledgeline-demo-token";

/** Fixture set → engine port (clear of e2e's 5099 and the docs shots' 521x). */
export const DEMO_ENGINES = {
    demo: 5231,
    demoReview: 5232,
} as const;
export type DemoJournal = keyof typeof DEMO_ENGINES;

const JOURNAL_FILE: Readonly<Record<DemoJournal, string>> = {
    demo: "sample.journal",
    demoReview: "review.journal",
};

const BIN = process.env.LEDGELINE_BIN ?? "../target/debug/ledgeline";

const engine = (set: DemoJournal) => ({
    command: `bun docs-screenshots/stage.ts ${set} && exec ${BIN} --server ../target/docs-screenshots/${set}/${JOURNAL_FILE[set]} --port ${DEMO_ENGINES[set]}`,
    env: {...NO_PROTECTED_FILES, LEDGELINE_TOKEN: DEMO_TOKEN, LEDGELINE_UI_PREFS_IN_BROWSER: "1"},
    url: `http://127.0.0.1:${DEMO_ENGINES[set]}/`,
    reuseExistingServer: false,
});

/** How every demo is recorded; the Invoicer's and Reporter's configs share it. */
export const DEMO_RECORDING = {
    use: {
        timezoneId: "America/Denver",
        locale: "en-US",
        // 16:9, recorded at 2× and scaled down by ffmpeg: sharper text than a 1× capture.
        viewport: {width: 1280, height: 720},
        deviceScaleFactor: 2,
        colorScheme: "dark",
        // A missing element fails its shot at once, not at the test timeout.
        actionTimeout: 5_000,
    },
    testDir: "demo-video",
    // One shot after another, in file order: the video is cut in that order.
    workers: 1,
    fullyParallel: false,
    retries: 0,
    timeout: 60_000,
    reporter: [["list"]],
} satisfies PlaywrightTestConfig;

export default defineConfig({
    ...DEMO_RECORDING,
    testMatch: "**/demo.demo.ts",
    webServer: (Object.keys(DEMO_ENGINES) as DemoJournal[]).map(engine),
});
