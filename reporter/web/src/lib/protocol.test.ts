import {describe, expect, it} from "vitest";
import {frameMessage, hostMessage, keyMessage} from "./protocol";

describe("frame messages", () => {
    it("accept well-formed messages", () => {
        expect(frameMessage({lr: 1, type: "ready", path: "r.md", blocks: [{id: "lr-1", ordinal: 0}]})).not.toBeNull();
        expect(frameMessage({lr: 1, type: "expand", id: "lr-1", mark: {series: "a", x: "2026-01", value: "3"}})).not.toBeNull();
        expect(frameMessage({lr: 1, type: "focus", id: null})).not.toBeNull();
        expect(frameMessage({lr: 1, type: "tap", extra: 1})).toEqual({lr: 1, type: "tap"});
        expect(frameMessage(keyMessage({key: "j", code: "KeyJ", ctrlKey: false, metaKey: false, altKey: false, shiftKey: false}))).not.toBeNull();
    });

    it("refuse anything else", () => {
        expect(frameMessage(null)).toBeNull();
        expect(frameMessage({type: "edit", id: "x"})).toBeNull();
        expect(frameMessage({lr: 2, type: "edit", id: "x"})).toBeNull();
        expect(frameMessage({lr: 1, type: "nope"})).toBeNull();
        expect(frameMessage({lr: 1, type: "key", key: "j"})).toBeNull();
        expect(frameMessage({lr: 1, type: "expand", id: "x".repeat(500)})).toBeNull();
    });

    // Code review 2026-12-08, finding 29: a mark it can't use is dropped;
    // the block still expands. Labels up to 1000 characters are kept.
    it("expand a block without a mark it can't use", () => {
        expect(frameMessage({lr: 1, type: "expand", id: "x", mark: "bad"})).toEqual({lr: 1, type: "expand", id: "x"});
        expect(frameMessage({lr: 1, type: "expand", id: "x", mark: {series: "a", x: "x".repeat(1001), value: "3"}})).toEqual({lr: 1, type: "expand", id: "x"});
        const long = {series: "s".repeat(1000), x: "x".repeat(1000), value: "v".repeat(1000)};
        expect(frameMessage({lr: 1, type: "expand", id: "x", mark: long})).toEqual({lr: 1, type: "expand", id: "x", mark: long});
    });
});

describe("host messages", () => {
    it("accept the known actions only", () => {
        expect(hostMessage({lr: 1, type: "scroll", action: "top"})).not.toBeNull();
        expect(hostMessage({lr: 1, type: "scroll", action: "sideways"})).toBeNull();
        expect(hostMessage({lr: 1, type: "block", move: "next"})).not.toBeNull();
        expect(hostMessage({lr: 1, type: "changed", paths: ["a.journal"]})).not.toBeNull();
        expect(hostMessage({lr: 1, type: "changed", paths: [1]})).toBeNull();
        expect(hostMessage({lr: 1, type: "claim", keys: ["j", "k"]})).not.toBeNull();
        expect(hostMessage({lr: 1, type: "insets", top: 59, right: 0, bottom: 34, left: 0})).not.toBeNull();
        expect(hostMessage({lr: 1, type: "insets", top: "59px", right: 0, bottom: 34, left: 0})).toBeNull();
        expect(hostMessage({lr: 1, type: "insets", top: 5900, right: 0, bottom: 34, left: 0})).toBeNull();
    });
});
