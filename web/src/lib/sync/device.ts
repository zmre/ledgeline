// "Not set up on this device": shared books (a spouse, a bookkeeper) are
// often synced from one device only, so a connection or a fetcher whose
// secret lives elsewhere is a normal state here, not a problem.
//
// Everything that counts or colours problems — the header dot, the Problems
// badge and drawer, the Sync now toast — asks these helpers first, so that
// state never reads as something wrong. Pure; relative imports only.

import {hintCommand} from "./sourceModel";
import type {WireConnection, WireProblem, WireSourceProblem, WireSourceStatus, WireSyncStatus} from "./types";

/** The engine says this device has no access key for the connection. */
export const connectionNotHere = (c: WireConnection): boolean => c.notOnThisDevice === true;

/** The ids of connections that aren't set up on this device. */
export function notHereConnectionIds(status: WireSyncStatus): Set<string> {
    return new Set(status.connections.filter(connectionNotHere).map((c) => c.id));
}

/**
 * The problem codes that only say "not on this computer" — what a run reports
 * for a link this device can't sync. They never make a toast say "failed".
 */
const NOT_HERE_PROBLEM_CODES: ReadonlySet<WireProblem["code"]> = new Set(["not-connected", "elsewhere"]);
export const isNotHereProblem = (p: WireProblem): boolean => NOT_HERE_PROBLEM_CODES.has(p.code);

/** What a source row shows under its summary. */
export type SourceNotice =
    | {type: "none"}
    /** Muted "Not set up on this device", unless dismissed; `command` is the sign-in to copy. */
    | {type: "notHere"; dismissed: boolean; command: string | null; problem: WireSourceProblem}
    | {type: "problem"; problem: WireSourceProblem; command: string | null};

export function sourceNotice(source: WireSourceStatus): SourceNotice {
    const problem = source.problem;
    if (problem === undefined) return {type: "none"};
    const command = hintCommand(problem.hint);
    if (problem.code === "notOnThisDevice") return {type: "notHere", dismissed: source.dismissed === true, command, problem};
    return {type: "problem", problem, command};
}

/** A source that runs on this device and has something wrong — what may colour the header dot. */
export function sourceNeedsAttention(source: WireSourceStatus): boolean {
    return source.enabled && source.problem !== undefined && source.problem.code !== "notOnThisDevice";
}

/** Sources set up on this device: what Sync now runs here. */
export function sourcesRunHere(status: WireSyncStatus): WireSourceStatus[] {
    return status.sources.filter((s) => s.problem?.code !== "notOnThisDevice");
}

/** Linked accounts this device syncs: not under a connection that is set up elsewhere. */
export function accountsSyncedHere(status: WireSyncStatus): WireSyncStatus["accounts"] {
    const away = notHereConnectionIds(status);
    return status.accounts.filter((a) => !away.has(a.connectionId));
}
