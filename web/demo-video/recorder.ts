// Frame recorder for the demo video.
//
// Playwright's own `recordVideo` encodes VP8 at a low bitrate, which smears UI
// text. Instead this asks Chromium for its screencast (DevTools
// `Page.startScreencast`): one JPEG per repaint, at device resolution (2× the
// viewport), each with its timestamp. Nothing arrives while the page is still,
// so each frame is held until the next one — the ffconcat file written by
// `stop()` carries those durations, and ffmpeg replays the shot at real speed.
import {mkdirSync, rmSync, writeFileSync} from "node:fs";
import {join} from "node:path";
import type {CDPSession, Page} from "@playwright/test";

type Frame = {file: string; at: number};

export type Recording = {
    /** Stops capturing and writes `<dir>/shot.ffconcat`. Returns the shot's length in seconds. */
    stop: () => Promise<number>;
};

/** Seconds since the epoch, as the screencast's `metadata.timestamp` counts. */
const nowSeconds = () => Date.now() / 1000;

/**
 * Records `page` into `dir` (emptied first) until `stop()`. `holdLast` keeps
 * the last frame on screen that much longer, so a shot can end on a beat.
 */
export async function record(page: Page, dir: string, {holdLast = 0} = {}): Promise<Recording> {
    rmSync(dir, {recursive: true, force: true});
    mkdirSync(dir, {recursive: true});
    const cdp: CDPSession = await page.context().newCDPSession(page);
    const frames: Frame[] = [];
    const viewport = page.viewportSize() ?? {width: 1280, height: 720};
    cdp.on("Page.screencastFrame", (event: {data: string; sessionId: number; metadata: {timestamp?: number}}) => {
        const file = `f${String(frames.length).padStart(5, "0")}.jpg`;
        writeFileSync(join(dir, file), Buffer.from(event.data, "base64"));
        frames.push({file, at: event.metadata.timestamp ?? nowSeconds()});
        // Unacknowledged frames stop the stream; never await this in the handler.
        void cdp.send("Page.screencastFrameAck", {sessionId: event.sessionId}).catch(() => undefined);
    });
    await cdp.send("Page.startScreencast", {
        format: "jpeg",
        quality: 92,
        maxWidth: viewport.width * 2,
        maxHeight: viewport.height * 2,
        everyNthFrame: 1,
    });
    // A still page sends one frame at the start; nudge a repaint so there is one.
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r(null))));

    return {
        stop: async () => {
            const end = nowSeconds() + holdLast;
            await cdp.send("Page.stopScreencast");
            await cdp.detach();
            if (frames.length === 0) throw new Error(`no frames recorded into ${dir}`);
            const lines = ["ffconcat version 1.0"];
            frames.forEach((frame, i) => {
                const next = i + 1 < frames.length ? frames[i + 1].at : end;
                // A frame shorter than one output frame is fine: fps= drops it.
                lines.push(`file ${frame.file}`, `duration ${Math.max(next - frame.at, 0.001).toFixed(4)}`);
            });
            // The concat demuxer ignores the last entry's duration unless the file repeats.
            lines.push(`file ${frames[frames.length - 1].file}`);
            writeFileSync(join(dir, "shot.ffconcat"), lines.join("\n") + "\n");
            return end - frames[0].at;
        },
    };
}
