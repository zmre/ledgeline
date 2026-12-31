// The write path's error taxonomy, in one place.
//
// Every mutating surface in the SPA — transaction add/edit/delete, and now the
// import-rules editor — has to answer the same four questions about a thrown
// error: is it a conflict (refetch and let the user re-apply), a validation
// refusal (show the server's sentence inline), a missing capability (turn the
// affordance off), or a network failure (retry)? Getting that mapping wrong is
// how a 409 becomes an anonymous red box, so it is written once here rather than
// re-derived per store.
//
// A pure module with no Svelte state, so it is unit-testable under node and can
// be shared by stores that must not import one another (`stores/editing.svelte`
// pulls in the whole journal feed; the rules editor has no business doing that).

import {ApiUnreachableError} from "./client";
import {ConflictError, EngineError, EngineRefusalError, NativeApiUnavailableError, NotFoundError, ValidationError} from "./native";

/** `cancelled`: the user was asked something about the change and backed out. */
export type EditFailureKind = "conflict" | "validation" | "notFound" | "unavailable" | "server" | "network" | "cancelled" | "unknown";

/** Thrown when the user backs out of a change: nothing was written, and there is nothing to report. */
export class ChangeCancelled extends Error {
    constructor(message = "Nothing was saved. The entry is as it was.") {
        super(message);
        this.name = "ChangeCancelled";
    }
}

export interface EditFailure {
    kind: EditFailureKind;
    /** The server's own plain-text message where there is one — shown to the user verbatim. */
    message: string;
}

export type EditResult = {ok: true} | {ok: false; failure: EditFailure};

/** Map any thrown error onto the edit failure taxonomy (message is user-facing). */
export function classify(error: unknown): EditFailure {
    if (error instanceof ChangeCancelled) return {kind: "cancelled", message: error.message};
    if (error instanceof ConflictError) return {kind: "conflict", message: error.message};
    if (error instanceof ValidationError) return {kind: "validation", message: error.message};
    // A read-path refusal (a 400 on a GET, e.g. the refetch after an edit) is
    // the same fact as a write-path ValidationError: the engine answered with a
    // sentence about the JOURNAL. Before this branch it fell through to
    // "network", which sent the user to check their connection instead.
    if (error instanceof EngineRefusalError) return {kind: "validation", message: error.message};
    if (error instanceof NotFoundError) return {kind: "notFound", message: error.message};
    if (error instanceof NativeApiUnavailableError) return {kind: "unavailable", message: error.message};
    // A 5xx carrying the engine's sentence: it answered, and failed on its
    // side. Not "network" — the connection is fine and retrying it is not the
    // remedy; the sentence says what happened (and whether anything was written).
    if (error instanceof EngineError) return {kind: "server", message: error.message};
    if (error instanceof ApiUnreachableError) return {kind: "network", message: error.message};
    return {kind: "unknown", message: error instanceof Error ? error.message : String(error)};
}
