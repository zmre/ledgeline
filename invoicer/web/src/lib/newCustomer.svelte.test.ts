// The New customer page, mounted: what is typed in it is asked about before
// Lock Books.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";

vi.mock("$app/navigation", () => ({goto: vi.fn()}));
vi.mock("$app/paths", () => ({resolve: (path: string) => `/app${path}`}));

import NewCustomerPage from "../routes/customers/new/+page.svelte";
import {unsavedNow} from "#ui/lockedBooks/unsaved.js";

describe("COMPONENT the New customer page", () => {
    beforeEach(() => {
        vi.stubGlobal(
            "fetch",
            vi.fn(async () => new Response("{}", {status: 404}))
        );
    });
    afterEach(() => {
        vi.unstubAllGlobals();
    });

    it("is asked about before the books are locked once something is typed", async () => {
        const {unmount} = render(NewCustomerPage);
        expect(unsavedNow()).toEqual([]);
        await fireEvent.click(screen.getByRole("radio", {name: "Person"}));
        expect(unsavedNow()).toEqual([]);
        await fireEvent.input(screen.getByTestId("customer-title"), {target: {value: "Acme Corp"}});
        expect(unsavedNow().map((edit) => edit.what)).toEqual(["the new customer"]);
        unmount();
        expect(unsavedNow()).toEqual([]);
    });
});
