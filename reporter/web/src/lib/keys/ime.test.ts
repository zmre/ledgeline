import {describe, expect, it} from "vitest";
import {imeComposing} from "./ime";

const key = (init: {key: string; isComposing?: boolean; keyCode?: number}): KeyboardEvent =>
    ({isComposing: false, keyCode: 13, ...init}) as unknown as KeyboardEvent;

describe("IME composition", () => {
    it("is composing when the event says so, or Safari's keyCode 229", () => {
        expect(imeComposing(key({key: "Enter", isComposing: true}))).toBe(true);
        expect(imeComposing(key({key: "Enter", keyCode: 229}))).toBe(true);
        expect(imeComposing(key({key: "Enter"}))).toBe(false);
    });
});
