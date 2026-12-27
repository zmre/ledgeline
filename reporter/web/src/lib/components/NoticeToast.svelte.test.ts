import {fireEvent, render, screen} from "@testing-library/svelte";
import {flushSync} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {app} from "#lib/app.svelte.js";
import NoticeToast from "./NoticeToast.svelte";

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
    vi.useRealTimers();
    app.notice = null;
    app.busy = null;
});

const later = (ms: number): void => {
    vi.advanceTimersByTime(ms);
    flushSync();
};

describe("the notice", () => {
    it("goes after a few seconds", () => {
        app.say("Saved the block.");
        render(NoticeToast);
        expect(screen.getByTestId("notice").textContent).toContain("Saved the block.");
        later(5000);
        expect(screen.queryByTestId("notice")).toBeNull();
    });

    it("stays when it is an error, until it is dismissed", async () => {
        app.say("The block wasn't saved: disk full", "error");
        render(NoticeToast);
        later(60_000);
        expect(screen.getByRole("alert").textContent).toContain("disk full");
        await fireEvent.click(screen.getByLabelText("Dismiss"));
        expect(screen.queryByTestId("notice")).toBeNull();
    });

    it("gives way to the next one", () => {
        app.say("The block wasn't saved: disk full", "error");
        render(NoticeToast);
        app.say("Saved the block.");
        flushSync();
        expect(screen.queryByRole("alert")).toBeNull();
        later(5000);
        expect(screen.queryByTestId("notice")).toBeNull();
    });
});
