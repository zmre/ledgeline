import {describe, expect, it} from "vitest";
import {decodeOpened, decodeStatus, ExternalEditorError, externalEditorApi} from "./externalEditor.js";

const reply = (status: number, body: unknown): typeof fetch => (async () => new Response(JSON.stringify(body), {status})) as typeof fetch;

describe("decodeStatus", () => {
    it("reads a full status", () => {
        expect(decodeStatus({supported: true, enabled: true, available: true, program: "/bin/ed", problem: null})).toEqual({
            supported: true,
            enabled: true,
            available: true,
            program: "/bin/ed",
            problem: null,
        });
    });

    it("never calls an unsupported or disabled editor available", () => {
        expect(decodeStatus({supported: false, enabled: true, available: true})?.available).toBe(false);
        expect(decodeStatus({supported: true, enabled: false, available: true})?.available).toBe(false);
    });

    it("refuses a body with no supported flag", () => {
        expect(decodeStatus({enabled: true})).toBeNull();
        expect(decodeStatus(null)).toBeNull();
        expect(decodeStatus([])).toBeNull();
    });

    it("treats empty text as none", () => {
        expect(decodeStatus({supported: true, enabled: true, available: false, program: "", problem: ""})).toMatchObject({program: null, problem: null});
    });
});

describe("decodeOpened", () => {
    it("needs a file and a line", () => {
        expect(decodeOpened({file: "a.journal", line: 3})).toEqual({file: "a.journal", line: 3});
        expect(decodeOpened({file: "a.journal"})).toBeNull();
    });
});

describe("externalEditorApi", () => {
    it("throws the engine's own sentence on a refusal", async () => {
        const api = externalEditorApi("", reply(409, {error: "The external editor is off."}));
        await expect(api.open({transaction: 1})).rejects.toMatchObject({status: 409, message: "The external editor is off."});
    });

    it("throws on an answer that isn't a status", async () => {
        const api = externalEditorApi("", reply(200, {state: "idle"}));
        await expect(api.status()).rejects.toBeInstanceOf(ExternalEditorError);
    });
});
