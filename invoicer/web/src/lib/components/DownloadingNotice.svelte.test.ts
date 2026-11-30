// The "Downloading…" notice, mounted: nothing when nothing is downloading,
// a quiet status line naming the files otherwise.
import {render, screen} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import DownloadingNotice from "./DownloadingNotice.svelte";

describe("COMPONENT DownloadingNotice", () => {
    it("is nothing when nothing is downloading", () => {
        for (const paths of [undefined, []]) {
            const {unmount} = render(DownloadingNotice, {paths, provider: "iCloud"});
            expect(screen.queryByTestId("downloading-notice")).toBeNull();
            unmount();
        }
    });

    it("says which files are on their way, as a status", () => {
        render(DownloadingNotice, {paths: ["customers/Bluebird Bakery.md", "invoices/tpl/classic.html"], provider: "iCloud"});
        const notice = screen.getByRole("status");
        expect(notice.textContent).toContain("Downloading 2 files from iCloud: Bluebird Bakery, classic.");
        expect(notice.textContent).toContain("They appear here as they arrive.");
        expect(notice.textContent).not.toMatch(/customers\/|\.md|\.html/);
    });
});
