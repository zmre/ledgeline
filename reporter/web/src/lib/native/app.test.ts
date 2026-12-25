import {describe, expect, it} from "vitest";
import {fullEntrySlot, openHealth, openLogSheet} from "./app.js";

describe("UNIT Reporter's app messages", () => {
    it("open no sheet outside the app", () => expect([openLogSheet(null), openHealth()]).toEqual([false, false]));

    it("read a full-entry request's favourite, or none", () => {
        expect([{slot: 0}, {slot: 7}, {}, null, {slot: "2"}, {slot: 12}].map(fullEntrySlot)).toEqual([0, 7, null, null, null, null]);
    });
});
