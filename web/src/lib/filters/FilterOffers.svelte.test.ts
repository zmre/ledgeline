import {fireEvent, render, screen, waitFor} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {connectFakeEngine} from "#lib/testing/fakeEngine.js";
import FilterOffers from "./FilterOffers.svelte";

afterEach(() => vi.unstubAllGlobals());

const NAMED = "No account is named “corner”.";

describe("COMPONENT FilterOffers", () => {
    it("says what is wrong once, and hands over the one pressed", async () => {
        await connectFakeEngine({
            "/api/filter/instead": {
                offers: [
                    {reason: NAMED, label: "Show the payee Corner Market instead", text: "payee:corner", transactions: 87},
                    {reason: NAMED, label: "Look for “corner” anywhere", text: "find:corner", transactions: 90},
                ],
            },
        });
        const used: string[] = [];
        render(FilterOffers, {text: "corner", place: "reports", onUse: (text: string) => used.push(text)});
        await waitFor(() => expect(screen.getAllByText(NAMED)).toHaveLength(1));
        await fireEvent.click(screen.getByRole("button", {name: "Show the payee Corner Market instead"}));
        expect(used).toEqual(["payee:corner"]);
        expect(screen.getByText("87 transactions")).toBeTruthy();
    });

    it("draws nothing without an offer or an answer", async () => {
        await connectFakeEngine({"/api/filter/instead": {offers: []}});
        const view = render(FilterOffers, {text: "zzz", place: "journal", onUse: () => undefined});
        await new Promise((resolve) => setTimeout(resolve, 10));
        expect(view.queryByTestId("filter-offers")).toBeNull();
        await connectFakeEngine({});
        await view.rerender({text: "zzzz"});
        await new Promise((resolve) => setTimeout(resolve, 10));
        expect(view.queryByTestId("filter-offers")).toBeNull();
    });
});
