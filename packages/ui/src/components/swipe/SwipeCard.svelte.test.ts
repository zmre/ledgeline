// SwipeCard (Ledgeline plan 42 phase 3, shared with the invoicer by plan 51
// phase 4), driven with synthetic pointer events: jsdom has no layout, but
// the card's offset is its own inline transform, and what it reveals and runs
// is DOM. The thresholds themselves are swipe.test.ts's.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import SwipeProbe from "#ui/testing/fixtures/SwipeProbe.svelte";
import {swipe, swipeLayer} from "#ui/testing/swipe.js";
import {swipeOpen} from "./swipeOpen.svelte.js";
import type {SwipeAction} from "./swipe.js";

/** The element that moves: the card's content layer, the one with the handlers. */
const layer = (id: string): HTMLElement => swipeLayer(screen.getByTestId(`card-${id}`));
const drag = swipe;

const action = (label: string, extra: Partial<SwipeAction> = {}): SwipeAction => ({label, tone: "info", run: vi.fn(), testid: `act-${label}`, ...extra});

afterEach(() => {
    swipeOpen.set(null);
    vi.useRealTimers();
});

describe("COMPONENT SwipeCard", () => {
    it("reveals the trailing actions on a swipe left, as labelled buttons", async () => {
        const edit = action("Edit", {ariaLabel: "Edit invoice 1005"});
        render(SwipeProbe, {cards: [{id: "a", leading: null, trailing: [edit]}]});
        expect(screen.queryByTestId("act-Edit")).toBeNull();

        await drag(layer("a"), 300, 100);
        expect(swipeOpen.current).toBe("a");
        const button = screen.getByTestId("act-Edit");
        expect(button.getAttribute("aria-label")).toBe("Edit invoice 1005");
        expect(button.closest("[inert]")).toBeNull();

        await fireEvent.click(button);
        expect(edit.run).toHaveBeenCalledOnce();
        expect(swipeOpen.current).toBeNull();
    });

    it("runs the leading action on a swipe right past the commit line, and swallows the tap that ends it", async () => {
        const send = action("Send…", {tone: "success"});
        const onTap = vi.fn();
        render(SwipeProbe, {cards: [{id: "a", leading: send, trailing: [], onTap}]});

        await drag(layer("a"), 50, 250);
        expect(send.run).toHaveBeenCalledOnce();
        await fireEvent.click(screen.getByTestId("card-a"));
        expect(onTap).not.toHaveBeenCalled();
        // The next, plain tap reaches the card.
        await fireEvent.click(screen.getByTestId("card-a"));
        expect(onTap).toHaveBeenCalledOnce();
    });

    it("keeps one card open at a time", async () => {
        render(SwipeProbe, {
            cards: [
                {id: "a", leading: null, trailing: [action("A")]},
                {id: "b", leading: null, trailing: [action("B")]},
            ],
        });
        await drag(layer("a"), 300, 100);
        expect(swipeOpen.current).toBe("a");
        expect(layer("a").style.transform).toMatch(/translateX\(-/);

        await drag(layer("b"), 300, 100);
        expect(swipeOpen.current).toBe("b");
        expect(layer("b").style.transform).toMatch(/translateX\(-/);
        // The first sprang back.
        expect(layer("a").style.transform).toBe("");
    });

    it("opens nothing to the left when there is nothing to reveal", async () => {
        render(SwipeProbe, {cards: [{id: "a", leading: action("Open"), trailing: []}]});
        await drag(layer("a"), 300, 100);
        expect(swipeOpen.current).toBeNull();
        expect(layer("a").style.transform).toBe("");
    });

    it("leaves a mouse alone, and swipes nothing when disabled", async () => {
        const send = action("Send…");
        const {unmount} = render(SwipeProbe, {cards: [{id: "a", leading: send, trailing: [action("Edit")]}]});
        await drag(layer("a"), 50, 250, "mouse");
        await drag(layer("a"), 300, 100, "mouse");
        expect(send.run).not.toHaveBeenCalled();
        expect(swipeOpen.current).toBeNull();
        unmount();

        render(SwipeProbe, {cards: [{id: "a", leading: send, trailing: [action("Edit")]}], enabled: false});
        await drag(layer("a"), 50, 250);
        await drag(layer("a"), 300, 100);
        expect(send.run).not.toHaveBeenCalled();
        expect(swipeOpen.current).toBeNull();
    });

    it("runs the long press after a still finger, not after a drag", async () => {
        vi.useFakeTimers();
        const onLongPress = vi.fn();
        const onTap = vi.fn();
        render(SwipeProbe, {cards: [{id: "a", leading: null, trailing: [], onLongPress, onTap}]});
        const el = layer("a");
        await fireEvent.pointerDown(el, {pointerId: 1, pointerType: "touch", clientX: 10, clientY: 10});
        vi.advanceTimersByTime(600);
        expect(onLongPress).toHaveBeenCalledOnce();
        await fireEvent.pointerUp(el, {pointerId: 1, pointerType: "touch", clientX: 10, clientY: 10});
        // Letting go does not also tap the card.
        await fireEvent.click(screen.getByTestId("card-a"));
        expect(onTap).not.toHaveBeenCalled();
    });

    it("ticks the warning haptic for a destructive action, in the app", async () => {
        const post = vi.fn();
        const w = window;
        w.__LEDGELINE_NATIVE__ = {platform: "ios", idiom: "phone", version: 1};
        w.webkit = {messageHandlers: {ledgeline: {postMessage: post}}};
        try {
            const remove = action("Delete", {tone: "error", destructive: true});
            render(SwipeProbe, {cards: [{id: "a", leading: null, trailing: [action("Edit"), remove]}]});
            await drag(layer("a"), 300, 50);
            post.mockClear();
            await fireEvent.click(screen.getByTestId("act-Delete"));
            expect(post).toHaveBeenCalledWith({type: "haptic", style: "warning"});
            expect(remove.run).toHaveBeenCalledOnce();
        } finally {
            delete w.webkit;
            delete w.__LEDGELINE_NATIVE__;
        }
    });
});
