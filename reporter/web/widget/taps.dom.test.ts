import {beforeEach, describe, expect, it} from "vitest";
import {watchTaps} from "./taps";

let taps = 0;

/** jsdom has no PointerEvent: a MouseEvent with a pointer's fields. */
function press(type: string, target: Element, {x = 0, at = 0, id = 1, primary = true} = {}): void {
    const event = new MouseEvent(type, {bubbles: true, clientX: x, clientY: 0, button: 0});
    Object.defineProperties(event, {pointerId: {value: id}, isPrimary: {value: primary}, timeStamp: {value: at}});
    target.dispatchEvent(event);
}

describe("UNIT taps on a report", () => {
    beforeEach(() => {
        document.body.innerHTML = `<p id="empty">text</p><a id="link" href="#x"><b id="in-link">x</b></a><svg><g class="mark"><rect id="mark"/></g><rect id="chart"/></svg>`;
        taps = 0;
    });
    watchTaps(window, () => (taps += 1));

    const at = (id: string): Element => document.getElementById(id) as Element;

    it("count on empty page and a chart's own background", () => {
        for (const id of ["empty", "chart"]) {
            press("pointerdown", at(id));
            press("pointerup", at(id), {at: 80});
        }
        expect(taps).toBe(2);
    });

    it("don't count on a link or a chart mark", () => {
        for (const id of ["in-link", "mark"]) {
            press("pointerdown", at(id));
            press("pointerup", at(id), {at: 80});
        }
        expect(taps).toBe(0);
    });

    it("don't count as a drag, a hold, a scroll or a second finger", () => {
        const empty = at("empty");
        press("pointerdown", empty);
        press("pointerup", empty, {x: 30, at: 80});
        press("pointerdown", empty);
        press("pointerup", empty, {at: 900});
        press("pointerdown", empty);
        press("pointercancel", empty);
        press("pointerup", empty, {at: 80});
        press("pointerdown", empty);
        press("pointerdown", empty, {id: 2, primary: false});
        press("pointerup", empty, {at: 80});
        expect(taps).toBe(0);
    });
});
