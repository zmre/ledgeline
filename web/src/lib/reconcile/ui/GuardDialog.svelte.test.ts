// jsdom has no layout, so what is over what is read from the classes.

import {render, screen} from "@testing-library/svelte";
import {expect, it} from "vitest";
import LockQuestionDialog from "#ui/lockedBooks/LockQuestionDialog.svelte";
import type {LockedBooks} from "#ui/lockedBooks/store.svelte.js";
import GuardDialog from "./GuardDialog.svelte";

const layer = (dialog: Element | null): number => Number(/z-\[(\d+)\]/.exec(dialog?.className ?? "")?.[1] ?? "999");

it("COMPONENT GuardDialog is over Lock Books' question, whose Save may have raised it", () => {
    const store = {working: false, keepOpen: () => {}} as unknown as LockedBooks;
    render(LockQuestionDialog, {store, question: {kind: "unsaved", edits: []}});
    render(GuardDialog, {question: {kind: "status"}});
    const lock = screen.getByTestId("lock-question").closest(".modal");
    expect(layer(screen.getByTestId("reconciled-guard"))).toBeGreaterThan(layer(lock));
});
