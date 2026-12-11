// A live reload that fails while older figures stay on screen says so, with
// the engine's reason and a Retry, instead of only warning in the console.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import RefreshFailed from "./RefreshFailed.svelte";

describe("RefreshFailed", () => {
    it("shows nothing without an error", () => {
        render(RefreshFailed, {props: {error: null, onRetry: vi.fn()}});
        expect(screen.queryByTestId("refresh-failed")).toBeNull();
    });

    it("names the failure and retries", async () => {
        const onRetry = vi.fn();
        render(RefreshFailed, {props: {error: new Error("the books folder is not readable"), onRetry}});
        expect(screen.getByTestId("refresh-failed").textContent).toContain("Couldn't refresh: the books folder is not readable.");
        await fireEvent.click(screen.getByRole("button", {name: "Retry"}));
        expect(onRetry).toHaveBeenCalledTimes(1);
    });
});
