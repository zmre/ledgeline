import {ApiShapeError} from "#lib/api/client.js";
import {describe, expect, it} from "vitest";
import {decodeCreatedLedger, decodeNewLedgerStatus, decodePicked, decodeTemplate, decodeUnlockedPlace} from "./decode";

describe("UNIT onboarding decode", () => {
    it("reads the status", () => {
        expect(decodeNewLedgerStatus({desktop: true, journalOpen: false})).toEqual({desktop: true, journalOpen: false, protectedFiles: false});
        expect(decodeNewLedgerStatus({desktop: true, journalOpen: false, protectedFiles: true}).protectedFiles).toBe(true);
        expect(() => decodeNewLedgerStatus({desktop: "yes"})).toThrow(ApiShapeError);
        expect(() => decodeNewLedgerStatus(null)).toThrow(ApiShapeError);
    });

    it("reads a template's accounts and tags", () => {
        const accounts = decodeTemplate({
            accounts: [
                {name: "assets", tags: [{name: "type", value: "A"}]},
                {name: "transfers", tags: [{name: "clearing", value: ""}]},
            ],
        });
        expect(accounts).toEqual([
            {name: "assets", tags: [{name: "type", value: "A"}]},
            {name: "transfers", tags: [{name: "clearing", value: ""}]},
        ]);
        expect(Object.isFrozen(accounts)).toBe(true);
        expect(() => decodeTemplate({accounts: [{name: "x"}]})).toThrow(ApiShapeError);
    });

    it("reads a picked folder, a protected file's question, and a cancelled picker as neither", () => {
        const folder = {id: "abc", name: "Books", empty: true};
        expect(decodePicked({folder})).toEqual({folder: {...folder, protected: null, problem: null}, locked: null});
        expect(decodePicked({folder: null})).toEqual({folder: null, locked: null});
        expect(decodePicked({folder: null, locked: {state: "locked", name: "My Books", hasPassword: true}}).locked).toMatchObject({name: "My Books"});
        expect(() => decodePicked({folder: {id: 1}})).toThrow(ApiShapeError);
        expect(() => decodePicked({folder: {...folder, protected: {name: "My Books"}}})).toThrow(ApiShapeError);
    });

    it("reads what unlocking a protected file came to", () => {
        const status = {state: "none"};
        const folder = {id: "abc", name: "My Books", empty: true, protected: {name: "My Books", hasPassword: true, top: true}, problem: "read-only"};
        expect(decodeUnlockedPlace({result: "ok", status, folder})).toMatchObject({answer: {outcome: {result: "ok"}}, folder});
        expect(decodeUnlockedPlace({result: "wrongPassword", status, folder: null}).folder).toBeNull();
        expect(() => decodeUnlockedPlace({folder})).toThrow(ApiShapeError);
    });

    it("reads what was created", () => {
        expect(decodeCreatedLedger({folder: "Books", files: ["main.journal", "accounts.journal"]})).toEqual({
            folder: "Books",
            files: ["main.journal", "accounts.journal"],
        });
        expect(() => decodeCreatedLedger({folder: "Books"})).toThrow(ApiShapeError);
    });
});
