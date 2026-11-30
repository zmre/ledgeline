import {describe, expect, it} from "vitest";
import {downloadingText, shownName} from "./downloads.js";

describe("downloadingText", () => {
    it("is nothing when nothing is downloading", () => {
        expect(downloadingText(undefined, "iCloud")).toBeNull();
        expect(downloadingText([], "iCloud")).toBeNull();
    });

    it("names one file, and the provider when the folder says", () => {
        expect(downloadingText(["customers/Bluebird Bakery.md"], "iCloud")).toBe("Downloading “Bluebird Bakery” from iCloud…");
        expect(downloadingText(["customers/Bluebird Bakery.md"], null)).toBe("Downloading “Bluebird Bakery”…");
    });

    it("counts several and names the first few", () => {
        const paths = [
            "company/Juniper Studio.md",
            "customers/Bluebird Bakery.md",
            "invoices/2026-11-17 Bluebird Bakery Invoice 1007.md",
            "invoices/tpl/classic.html",
            "time/2026-11.timedot",
        ];
        expect(downloadingText(paths.slice(0, 2), "iCloud")).toBe("Downloading 2 files from iCloud: Juniper Studio, Bluebird Bakery.");
        expect(downloadingText(paths, "iCloud")).toBe(
            "Downloading 5 files from iCloud: Juniper Studio, Bluebird Bakery, 2026-11-17 Bluebird Bakery Invoice 1007, and 2 more."
        );
    });

    it("shows a file by its name, never its folder or extension", () => {
        expect(shownName("invoices/tpl/classic.html")).toBe("classic");
        expect(shownName("ledgeline.toml")).toBe("ledgeline");
        expect(shownName(".mbr/config.toml")).toBe("config");
        expect(shownName("README")).toBe("README");
    });
});
