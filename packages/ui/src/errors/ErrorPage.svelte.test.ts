// The error page shows the real message, the status and the page, and its
// Retry and Copy details buttons work.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import ErrorPage from "./ErrorPage.svelte";

describe("ErrorPage", () => {
    it("shows the message, status and page, never a bare 'Internal Error'", () => {
        render(ErrorPage, {props: {status: 500, message: "Invalid time value", route: "/settings", onRetry: vi.fn()}});
        expect(screen.getByRole("heading").textContent).toBe("Something went wrong");
        expect(screen.getByTestId("error-page-message").textContent).toBe("Invalid time value");
        const page = screen.getByTestId("error-page").textContent ?? "";
        expect(page).toContain("500");
        expect(page).toContain("/settings");
        expect(page).not.toContain("Internal Error");
    });

    it("Retry calls back, and Copy details copies a report", async () => {
        const onRetry = vi.fn();
        const writeText = vi.fn(() => Promise.resolve());
        Object.defineProperty(navigator, "clipboard", {value: {writeText}, configurable: true});
        render(ErrorPage, {props: {status: 500, message: "boom", route: "/x", app: "Ledgeline", onRetry}});
        await fireEvent.click(screen.getByRole("button", {name: "Retry"}));
        expect(onRetry).toHaveBeenCalledTimes(1);
        await fireEvent.click(screen.getByRole("button", {name: "Copy details"}));
        expect(writeText).toHaveBeenCalledTimes(1);
        expect(String((writeText.mock.calls[0] as unknown as [string])[0])).toContain("Message: boom");
        expect(await screen.findByRole("button", {name: "Copied"})).toBeTruthy();
    });

    it("a 404 says the page was not found", () => {
        render(ErrorPage, {props: {status: 404, message: "Not Found", route: "/nope", onRetry: vi.fn()}});
        expect(screen.getByRole("heading").textContent).toBe("Page not found");
    });
});
