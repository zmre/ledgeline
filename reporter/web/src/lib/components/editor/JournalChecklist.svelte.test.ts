// The journal checklist: Space acts on the row the user last touched.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {expect, it} from "vitest";
import JournalChecklist from "./JournalChecklist.svelte";

it("takes Space for the clicked journal, not the row chosen before", async () => {
    render(JournalChecklist, {journals: ["a.journal", "b.journal", "c.journal"]});
    const box = (name: string) => screen.getByTestId(`journal-${name}.journal`) as HTMLInputElement;
    await fireEvent.click(box("c"));
    expect(box("c").checked).toBe(true);
    await fireEvent.keyDown(box("c"), {key: " "});
    await tick();
    expect([box("a").checked, box("c").checked]).toEqual([false, false]);
});
