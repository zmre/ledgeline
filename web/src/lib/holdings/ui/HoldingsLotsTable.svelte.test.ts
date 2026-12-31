// The holdings per-lot view and the "track lots" dialog,
// mounted: one row per lot with its gains, the realised gains below, and the
// keys (`j`, `T`) that reach both.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import type {AmountStyle} from "#lib/domain/types.js";
import type {HoldingsLots} from "#lib/holdings/lots.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import HoldingsLotsTable from "./HoldingsLotsTable.svelte";
import TrackLotsDialog from "./TrackLotsDialog.svelte";

vi.mock("#lib/journal/openJournal.js", () => ({openFromReport: vi.fn(() => Promise.resolve())}));

const MONEY: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};
const styleOf = (): AmountStyle => MONEY;
const d = (m: bigint, p = 0) => ({m, p});

const REPORT: HoldingsLots = {
    asOf: "2026-03-01",
    base: "$",
    lots: [
        {
            account: "assets:broker",
            lotAccount: "assets:broker:{2026-01-15, $50}",
            commodity: "AAPL",
            date: "2026-01-15",
            label: null,
            units: d(6n),
            unitCost: d(50n),
            costCommodity: "$",
            cost: d(300n),
            realised: d(80n),
            currency: "$",
            price: {qty: d(7000n, 2), date: "2026-02-28", source: "directive"},
            value: d(42000n, 2),
            basis: d(300n),
            unrealised: d(12000n, 2),
        },
        {
            account: "assets:broker",
            lotAccount: 'assets:broker:{2026-02-01, "L2", $60}',
            commodity: "AAPL",
            date: "2026-02-01",
            label: "L2",
            units: d(10n),
            unitCost: d(60n),
            costCommodity: "$",
            cost: d(600n),
            realised: null,
            currency: "$",
            price: null,
            value: null,
            basis: null,
            unrealised: null,
        },
    ],
    realised: [{account: "assets:broker", commodity: "AAPL", gain: d(80n), gainCommodity: "$"}],
};

afterEach(() => keymap.reset());

describe("COMPONENT HoldingsLotsTable", () => {
    it("lists each lot with its gains, and the realised gains below", () => {
        render(HoldingsLotsTable, {props: {report: REPORT, styleOf}});
        const rows = screen.getAllByTestId("holdings-lot");
        expect(rows).toHaveLength(2);
        expect(rows[0].textContent).toContain("2026-01-15");
        expect(rows[0].textContent).toContain("$120.00");
        expect(rows[1].textContent).toContain('"L2"');
        expect(screen.getByTestId("holdings-realised").textContent).toContain("$80.00");
    });

    it("shows each lot in its own currency, and a lot bought in another one at its converted cost", () => {
        const euroLot = {
            ...REPORT.lots[0],
            lotAccount: "assets:broker:{2026-03-02, €160}",
            date: "2026-03-02",
            units: d(5n),
            unitCost: d(160n),
            costCommodity: "€",
            cost: d(800n),
            realised: null,
            currency: "$",
            price: {qty: d(21000n, 2), date: "2026-06-30", source: "directive" as const},
            value: d(105000n, 2),
            basis: d(1024n),
            unrealised: d(26n),
        };
        render(HoldingsLotsTable, {props: {report: {...REPORT, base: "€", lots: [REPORT.lots[0], euroLot]}, styleOf}});
        const rows = screen.getAllByTestId("holdings-lot");
        // `base` is not what a lot is in: its own `currency` is.
        expect(rows[0].textContent).toContain("$420.00");
        expect(rows[0].querySelector('[data-testid="holdings-lot-basis"]')).toBeNull();
        expect(rows[1].textContent).toContain("€800.00");
        const basis = rows[1].querySelector('[data-testid="holdings-lot-basis"]');
        expect(basis?.textContent).toBe("$1,024.00");
        expect(basis?.getAttribute("title")).toBe("In $ at the rate on 2026-03-02");
        expect(rows[1].textContent).toContain("$1,050.00");
        expect(rows[1].textContent).toContain("$26.00");
    });

    it("T on the cursor lot tracks its commodity", async () => {
        const onTrack = vi.fn();
        render(HoldingsLotsTable, {props: {report: REPORT, styleOf, onTrack}});
        keymap.handle(new KeyboardEvent("keydown", {key: "j", cancelable: true}));
        await tick();
        keymap.handle(new KeyboardEvent("keydown", {key: "T", cancelable: true}));
        expect(onTrack).toHaveBeenCalledWith("AAPL");
    });

    it("says what to do when nothing is held by lot", () => {
        render(HoldingsLotsTable, {props: {report: {...REPORT, lots: [], realised: []}, styleOf}});
        expect(screen.getByTestId("holdings-lots-empty")).toBeTruthy();
    });
});

describe("COMPONENT TrackLotsDialog", () => {
    const methods = ["FIFO", "LIFO", "HIFO", "AVERAGE"];

    it("starts a new commodity on FIFO and saves the chosen method", async () => {
        const onSave = vi.fn();
        render(TrackLotsDialog, {
            props: {commodities: ["VTI", "AAPL"], commodity: "VTI", methodOf: () => null, methods, saving: false, error: null, onSave, onCancel: vi.fn()},
        });
        const method = screen.getByTestId("track-lots-method") as HTMLSelectElement;
        expect(method.value).toBe("FIFO");
        await fireEvent.change(method, {target: {value: "HIFO"}});
        await fireEvent.click(screen.getByTestId("track-lots-save"));
        expect(onSave).toHaveBeenCalledWith("VTI", "HIFO");
        expect(screen.queryByTestId("track-lots-stop")).toBeNull();
    });

    it("offers to stop tracking a tracked commodity", async () => {
        const onSave = vi.fn();
        render(TrackLotsDialog, {
            props: {
                commodities: ["AAPL"],
                commodity: "AAPL",
                methodOf: (symbol: string) => (symbol === "AAPL" ? "LIFO" : null),
                methods,
                saving: false,
                error: null,
                onSave,
                onCancel: vi.fn(),
            },
        });
        expect((screen.getByTestId("track-lots-method") as HTMLSelectElement).value).toBe("LIFO");
        expect((screen.getByTestId("track-lots-save") as HTMLButtonElement).disabled).toBe(true);
        await fireEvent.click(screen.getByTestId("track-lots-stop"));
        expect(onSave).toHaveBeenCalledWith("AAPL", null);
    });

    it("Escape cancels", () => {
        const onCancel = vi.fn();
        render(TrackLotsDialog, {
            props: {commodities: ["AAPL"], commodity: "AAPL", methodOf: () => null, methods, saving: false, error: null, onSave: vi.fn(), onCancel},
        });
        keymap.handle(new KeyboardEvent("keydown", {key: "Escape", cancelable: true}));
        expect(onCancel).toHaveBeenCalled();
    });
});
