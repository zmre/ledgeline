import {describe, expect, it} from "vitest";
import {ApiTimeoutError, ApiUnreachableError} from "./client";
import {classify} from "./editFailure";
import {EngineError, EngineRefusalError} from "./native";

describe("UNIT editFailure — classify", () => {
    // The whole point of EngineRefusalError (native.ts): a refusal surfaced on
    // a READ — a 400 from the refetch after an edit, or from a report route —
    // is the same fact as a write-path ValidationError. Before this mapping it
    // fell through to ApiUnreachableError's "network" kind, which sent the user
    // to check their connection instead of their input.
    //
    // The example was a mistyped `holdings:` tag until that became an
    // `account-tag` finding in the Problems drawer instead of a 400. The
    // mapping still matters for the 400s that remain, of which an unpriceable
    // `valueIn` is one.
    it("maps a read-path engine refusal to `validation`, never to `network`", () => {
        const sentence = "cannot value these holdings in 'XYZZY': no price directive or cost annotation connects any holding in scope to it";
        expect(classify(new EngineRefusalError(sentence))).toEqual({kind: "validation", message: sentence});
    });

    // A 500 with the engine's sentence ("the import was undone because …") is
    // the engine answering: its own kind, so nobody is told to check the
    // connection.
    it("maps a 5xx engine sentence to `server`, never to `network`", () => {
        const sentence = "Internal error: the server could not assemble its response.";
        expect(classify(new EngineError(sentence, 500))).toEqual({kind: "server", message: sentence});
    });

    it("still maps genuine connectivity failures (and timeouts, their subclass) to `network`", () => {
        expect(classify(new ApiUnreachableError("Cannot reach the Ledgeline engine")).kind).toBe("network");
        expect(classify(new ApiTimeoutError("GET /api/journal timed out after 30s")).kind).toBe("network");
    });
});
