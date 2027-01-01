// The Commodities control, mounted: when it shows, what its button says,
// what each part of the panel hands back, and — because the Reports page is
// meant to be driven from the keyboard — the keyboard path, open to pick.
//
// The offer mirrors fixtures/conversions/multi-currency.journal: rupees,
// dollars and euros, points and a token, shares in three markets.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import type {ReportCommodities} from "#lib/reports/types.js";
import {AS_RECORDED, type CommodityChoice} from "./commodityChoice";
import CommoditiesControl from "./CommoditiesControl.svelte";

const OFFER: ReportCommodities = {
    present: ["₹", "$", "€", "POINTS", "TOK", "AAPL", "SAP", "VTI"],
    showIn: ["₹", "$", "€"],
    hasCosts: true,
};

function mount(choice: CommodityChoice = AS_RECORDED, offer: ReportCommodities | null = OFFER) {
    const onChoose = vi.fn<(next: CommodityChoice) => void>();
    const onReveal = vi.fn();
    render(CommoditiesControl, {offer, choice, onChoose, onReveal, openKey: "c"});
    return {onChoose, onReveal};
}

const control = (): HTMLDetailsElement | null => screen.queryByTestId("commodities") as HTMLDetailsElement | null;
const label = (): string => screen.getByTestId("commodities-label").textContent?.trim() ?? "";
const byTestId = <T extends HTMLElement>(id: string): T => screen.getByTestId(id) as T;

async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    await tick();
}

const helpLabels = (): string[] => keymap.help.flatMap((section) => (section.group === "Reports" ? section.rows.map((row) => `${row.keys} ${row.label}`) : []));

afterEach(() => {
    keymap.reset();
});

describe("COMPONENT CommoditiesControl — when it shows", () => {
    it("is hidden without an offer, and under two commodities", () => {
        mount(AS_RECORDED, null);
        expect(control()).toBeNull();
        document.body.innerHTML = "";
        mount(AS_RECORDED, {present: ["$"], showIn: [], hasCosts: true});
        expect(control()).toBeNull();
        expect(helpLabels()).not.toContain("c Choose commodities…");
    });

    it("shows the engine's main money while nothing is chosen, and any change starts from it", async () => {
        const onChoose = vi.fn<(next: CommodityChoice) => void>();
        render(CommoditiesControl, {offer: OFFER, choice: null, mainMoney: "₹", onChoose});
        expect(label()).toBe("In ₹");
        expect(byTestId<HTMLInputElement>("commodities-show-in-₹").checked).toBe(true);
        await fireEvent.click(byTestId("commodities-include-TOK"));
        expect(onChoose).toHaveBeenLastCalledWith({showIn: "₹", atCost: false, except: ["TOK"]});
        await fireEvent.click(byTestId("commodities-show-in-recorded"));
        expect(onChoose, "As recorded is there to be chosen").toHaveBeenLastCalledWith(AS_RECORDED);
    });

    it("reads As recorded when the engine found no money to show it in", () => {
        render(CommoditiesControl, {offer: OFFER, choice: null, mainMoney: null, onChoose: vi.fn()});
        expect(label()).toBe("As recorded");
    });

    it("stays shown under two commodities while a choice narrows the report, so it can be undone", () => {
        mount({showIn: null, atCost: false, only: ["$"]}, {present: ["$"], showIn: [], hasCosts: false});
        expect(control()).not.toBeNull();
        expect(byTestId<HTMLInputElement>("commodities-include-$").checked).toBe(true);
    });

    it("follows the parent's own rule when it passes one", () => {
        const oneWithAnother = {present: ["$"], showIn: ["€"], hasCosts: false};
        render(CommoditiesControl, {offer: oneWithAnother, choice: AS_RECORDED, onChoose: vi.fn(), openKey: "c", offered: true});
        expect(control()).not.toBeNull();
        expect(helpLabels()).toContain("c Choose commodities…");
        expect(byTestId<HTMLInputElement>("commodities-include-$").checked).toBe(true);
        document.body.innerHTML = "";
        keymap.reset();
        render(CommoditiesControl, {offer: {...OFFER}, choice: AS_RECORDED, onChoose: vi.fn(), offered: false});
        expect(control()).toBeNull();
    });

    it("shows a refused choice from an empty offer, says why, and can switch back", async () => {
        const onChoose = vi.fn<(next: CommodityChoice) => void>();
        const refusal = "cannot show this report in '€': no price directive or cost connects any commodity on it to it";
        render(CommoditiesControl, {offer: {present: [], showIn: [], hasCosts: false}, choice: {showIn: "€", atCost: false, except: []}, onChoose, refusal});
        expect(control()).not.toBeNull();
        expect(label()).toBe("In €");
        expect(byTestId("commodities-refused").textContent).toContain(refusal);
        expect(byTestId<HTMLInputElement>("commodities-show-in-€").checked).toBe(true);
        await fireEvent.change(byTestId("commodities-show-in-recorded"));
        expect(onChoose).toHaveBeenCalledWith({showIn: null, atCost: false, except: []});
    });

    it("lists a commodity the choice names but the report lacks", () => {
        mount({showIn: "CHF", atCost: false, except: ["DOGE"]});
        expect(byTestId("commodities-include-DOGE")).toBeTruthy();
        expect(byTestId("commodities-show-in-CHF")).toBeTruthy();
    });
});

describe("COMPONENT CommoditiesControl — the button and the panel", () => {
    it("labels the button with the choice", () => {
        mount();
        expect(label()).toBe("As recorded");
        document.body.innerHTML = "";
        mount({showIn: "₹", atCost: true, except: ["POINTS"]});
        expect(label()).toBe("In ₹ · at cost · 1 hidden");
    });

    it("offers As recorded, then each commodity the prices reach", () => {
        mount({showIn: "$", atCost: false, except: []});
        const radios = [...control()!.querySelectorAll<HTMLInputElement>("input[type=radio]")];
        expect(radios.map((radio) => radio.dataset.testid)).toEqual([
            "commodities-show-in-recorded",
            "commodities-show-in-₹",
            "commodities-show-in-$",
            "commodities-show-in-€",
        ]);
        expect(radios.map((radio) => radio.checked)).toEqual([false, false, true, false]);
    });

    it("hands back Show in, keeping the rest of the choice", async () => {
        const {onChoose} = mount({showIn: null, atCost: true, except: ["TOK"]});
        await fireEvent.click(byTestId("commodities-show-in-₹"));
        expect(onChoose).toHaveBeenCalledWith({showIn: "₹", atCost: true, except: ["TOK"]});
    });

    it("offers At cost only when the report has costs, or the choice already asks", async () => {
        mount(AS_RECORDED, {...OFFER, hasCosts: false});
        expect(screen.queryByTestId("commodities-at-cost")).toBeNull();
        document.body.innerHTML = "";
        mount({showIn: null, atCost: true, except: []}, {...OFFER, hasCosts: false});
        expect(byTestId<HTMLInputElement>("commodities-at-cost").checked).toBe(true);
        document.body.innerHTML = "";
        const {onChoose} = mount();
        await fireEvent.click(byTestId("commodities-at-cost"));
        expect(onChoose).toHaveBeenCalledWith({showIn: null, atCost: true, except: []});
    });

    it("unticking a commodity hides it", async () => {
        const {onChoose} = mount();
        await fireEvent.click(byTestId("commodities-include-TOK"));
        expect(onChoose).toHaveBeenCalledWith({showIn: null, atCost: false, except: ["TOK"]});
    });

    it('"only" keeps one commodity alone, as an only list', async () => {
        const {onChoose} = mount({showIn: "$", atCost: true, except: ["TOK"]});
        await fireEvent.click(byTestId("commodities-only-AAPL"));
        expect(onChoose).toHaveBeenCalledWith({showIn: "$", atCost: true, only: ["AAPL"]});
    });

    it("never unticks the last commodity included", () => {
        mount({showIn: null, atCost: false, only: ["AAPL"]});
        expect(byTestId<HTMLInputElement>("commodities-include-AAPL").disabled).toBe(true);
        expect(byTestId<HTMLInputElement>("commodities-include-SAP").disabled).toBe(false);
    });

    it("a name the report lacks doesn't let the last real commodity go", async () => {
        const {onChoose} = mount({showIn: null, atCost: false, only: ["AAPL", "GONE"]});
        expect(byTestId<HTMLInputElement>("commodities-include-AAPL").disabled).toBe(true);
        expect(byTestId<HTMLInputElement>("commodities-include-GONE").disabled).toBe(false);
        await fireEvent.click(byTestId("commodities-include-GONE"));
        expect(onChoose).toHaveBeenCalledWith({showIn: null, atCost: false, only: ["AAPL"]});
    });

    it("All includes every commodity again, offered only while some are hidden", async () => {
        mount();
        expect(screen.queryByTestId("commodities-all")).toBeNull();
        document.body.innerHTML = "";
        const {onChoose} = mount({showIn: "€", atCost: false, only: ["AAPL"]});
        await fireEvent.click(byTestId("commodities-all"));
        expect(onChoose).toHaveBeenCalledWith({showIn: "€", atCost: false, except: []});
    });
});

describe("COMPONENT CommoditiesControl — the keyboard", () => {
    it("its key opens the panel on the selected Show in, and is listed under Reports", async () => {
        const {onReveal} = mount({showIn: "$", atCost: false, except: []});
        await press("c");
        expect(control()!.open).toBe(true);
        expect(onReveal).toHaveBeenCalled();
        expect(document.activeElement).toBe(byTestId("commodities-show-in-$"));
        expect(helpLabels()).toContain("c Choose commodities…");
    });

    it("↓/↑ walk the radios and boxes without choosing, and stop at the ends", async () => {
        const {onChoose} = mount();
        await press("c");
        expect(document.activeElement).toBe(byTestId("commodities-show-in-recorded"));
        await fireEvent.keyDown(document.activeElement!, {key: "ArrowUp"});
        expect(document.activeElement).toBe(byTestId("commodities-show-in-recorded"));
        for (let step = 0; step < 4; step += 1) await fireEvent.keyDown(document.activeElement!, {key: "ArrowDown"});
        expect(document.activeElement).toBe(byTestId("commodities-at-cost"));
        await fireEvent.keyDown(document.activeElement!, {key: "ArrowDown"});
        expect(document.activeElement).toBe(byTestId("commodities-include-₹"));
        expect(onChoose).not.toHaveBeenCalled();
    });

    it('on an Include row, `o` keeps it alone and → reaches its "only"', async () => {
        const {onChoose} = mount();
        byTestId("commodities-include-SAP").focus();
        const event = new KeyboardEvent("keydown", {key: "o", bubbles: true, cancelable: true});
        document.activeElement!.dispatchEvent(event);
        expect(event.defaultPrevented).toBe(true);
        expect(onChoose).toHaveBeenCalledWith({showIn: null, atCost: false, only: ["SAP"]});
        await fireEvent.keyDown(document.activeElement!, {key: "ArrowRight"});
        expect(document.activeElement).toBe(byTestId("commodities-only-SAP"));
        await fireEvent.keyDown(document.activeElement!, {key: "ArrowLeft"});
        expect(document.activeElement).toBe(byTestId("commodities-include-SAP"));
    });

    it("Escape closes it", async () => {
        mount();
        await press("c");
        await fireEvent.keyDown(document.activeElement!, {key: "Escape"});
        expect(control()!.open).toBe(false);
    });
});
