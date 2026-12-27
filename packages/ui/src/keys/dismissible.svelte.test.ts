// `dismissible` exists because six overlays in this app each roll their own
// dismissal and NONE of them restores focus. The focus-restore and
// topmost-only tests are the two that justify the file: the first is the
// behaviour every overlay is missing, the second is what lets nested overlays
// work without `stopPropagation` (which this codebase never uses).
//
// jsdom has no layout engine, so nothing here asserts geometry — only which
// element holds focus and whether the dismiss callback ran.

import {render, screen} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import {dismissible} from "./dismissible";
import DismissibleProbe from "#ui/testing/fixtures/DismissibleProbe.svelte";

function escape(): void {
    document.dispatchEvent(new KeyboardEvent("keydown", {key: "Escape"}));
}

describe("COMPONENT dismissible", () => {
    it("dismisses on Escape", () => {
        let dismissed = 0;
        render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => (dismissed += 1)})}});

        escape();

        expect(dismissed).toBe(1);
    });

    it("leaves the Escape that ends a composition to the input method, however the browser reports it", () => {
        let dismissed = 0;
        render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => (dismissed += 1)})}});

        document.dispatchEvent(new KeyboardEvent("keydown", {key: "Escape", isComposing: true}));
        document.dispatchEvent(new KeyboardEvent("keydown", {key: "Escape", keyCode: 229}));

        expect(dismissed).toBe(0);
    });

    it("focuses the first focusable child when trapping", () => {
        render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => {}, trap: true})}});

        expect(document.activeElement).toBe(screen.getByText("first"));
    });

    it("focuses the `initial` element instead when given one", () => {
        render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => {}, trap: true, initial: "button:last-child"})}});

        expect(document.activeElement).toBe(screen.getByText("last"));
    });

    it("leaves the focus with an overlay that opened as this one closed", () => {
        const [opener, menu, dialog] = [document.createElement("button"), document.createElement("div"), document.createElement("div")];
        menu.innerHTML = "<button>Add block</button>";
        dialog.innerHTML = "<button>Cancel</button>";
        document.body.append(opener, menu, dialog);
        opener.focus();
        const menuAction = dismissible(menu, {onDismiss: () => {}});
        menu.querySelector("button")?.focus();
        const dialogAction = dismissible(dialog, {onDismiss: () => {}, trap: true});
        menuAction.destroy();
        expect(document.activeElement).toBe(dialog.querySelector("button"));
        dialogAction.destroy();
        for (const el of [opener, menu, dialog]) el.remove();
    });

    it("restores focus to whatever opened it", () => {
        // The single highest-value line in the action. Today, closing the column
        // menu leaves focus on <body>, so the next keystroke goes nowhere useful.
        const opener = document.createElement("button");
        document.body.append(opener);
        opener.focus();

        const view = render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => {}, trap: true})}});
        expect(document.activeElement).not.toBe(opener);

        view.unmount();

        expect(document.activeElement).toBe(opener);
        opener.remove();
    });

    it("only the topmost instance responds to Escape", () => {
        // How nested overlays behave correctly with no `stopPropagation`:
        // Escape closes the dropdown, not the modal behind it.
        let outer = 0;
        let inner = 0;
        render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => (outer += 1)})}});
        render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => (inner += 1)})}});

        escape();

        expect({outer, inner}).toEqual({outer: 0, inner: 1});
    });

    it("hands Escape back to the layer below once the top one goes away", () => {
        let outer = 0;
        render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => (outer += 1)})}});
        const top = render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => {}})}});

        top.unmount();
        escape();

        expect(outer).toBe(1);
    });

    it("does not dismiss on a pointerdown outside unless asked to", () => {
        // Modals use a backdrop button; only dropdowns want outside-click.
        let dismissed = 0;
        render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => (dismissed += 1)})}});

        document.body.dispatchEvent(new PointerEvent("pointerdown", {bubbles: true}));

        expect(dismissed).toBe(0);
    });

    it("dismisses on an outside pointerdown when opted in", () => {
        let dismissed = 0;
        render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => (dismissed += 1), outside: true})}});

        document.body.dispatchEvent(new PointerEvent("pointerdown", {bubbles: true}));

        expect(dismissed).toBe(1);
    });

    it("does not dismiss on a pointerdown inside itself", () => {
        let dismissed = 0;
        render(DismissibleProbe, {props: {optionsOf: () => ({onDismiss: () => (dismissed += 1), outside: true})}});

        screen.getByText("first").dispatchEvent(new PointerEvent("pointerdown", {bubbles: true}));

        expect(dismissed).toBe(0);
    });
});
