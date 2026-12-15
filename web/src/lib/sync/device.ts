// "Not set up on this device": shared books (a spouse, a bookkeeper) are
// often synced from one device only, so a connection or a fetcher whose
// secret lives elsewhere is a normal state here, not a problem.
//
// Everything that counts or colours problems — the header dot, the Problems
// badge and drawer, the Sync now toast — asks these helpers first, so that
// state never reads as something wrong. A fetcher this device hasn't allowed
// yet ("Added on another device") is the same kind of state: it waits for a
// click here, and nothing is broken. Pure; relative imports only.

import {hintCommand} from "./sourceModel";
import type {WireConnection, WireElsewhere, WireProblem, WireSourceProblem, WireSourceStatus, WireSyncStatus} from "./types";

/** The engine says this device has no access key for the connection. */
export const connectionNotHere = (c: WireConnection): boolean => c.notOnThisDevice === true;

/**
 * "Syncing on another device": another device (per the books' shared device
 * files) is running this connection or source right now, so this one left it.
 * A normal state for shared books, said quietly; null when nothing holds it.
 */
export function elsewhereText(held: WireElsewhere | undefined): string | null {
    if (held === undefined) return null;
    return held.app === "reporter" ? "Syncing on another device, in Ledgeline Reporter" : "Syncing on another device";
}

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
    /** Muted "Added on another device — contacts …" with Allow on this device; `fingerprint` is what Allow approves. */
    | {type: "approve"; hosts: string[]; fingerprint: string | null; problem: WireSourceProblem}
    | {type: "problem"; problem: WireSourceProblem; command: string | null};

/** Problem codes that are a state of this device, not something wrong: never amber, never "failed". */
const DEVICE_STATE_CODES: ReadonlySet<WireSourceProblem["code"]> = new Set(["notOnThisDevice", "needsApproval"]);
export const isDeviceStateProblem = (p: WireSourceProblem): boolean => DEVICE_STATE_CODES.has(p.code);

export function sourceNotice(source: WireSourceStatus): SourceNotice {
    const problem = source.problem;
    if (problem === undefined) return {type: "none"};
    const command = hintCommand(problem.hint);
    if (problem.code === "notOnThisDevice") return {type: "notHere", dismissed: source.dismissed === true, command, problem};
    if (problem.code === "needsApproval") return {type: "approve", hosts: problem.hosts ?? [], fingerprint: problem.fingerprint ?? null, problem};
    return {type: "problem", problem, command};
}

/** "Added on another device — contacts api.example.com and 127.0.0.1:8080." */
export function approveText(hosts: readonly string[]): string {
    if (hosts.length === 0) return "Added on another device, and not allowed to run here yet.";
    const list = hosts.length === 1 ? hosts[0] : `${hosts.slice(0, -1).join(", ")} and ${hosts[hosts.length - 1]}`;
    return `Added on another device — contacts ${list}.`;
}

/** A source that runs on this device and has something wrong — what may colour the header dot. */
export function sourceNeedsAttention(source: WireSourceStatus): boolean {
    return source.enabled && source.problem !== undefined && !isDeviceStateProblem(source.problem);
}

/** Sources set up (and allowed) on this device: what Sync now runs here. */
export function sourcesRunHere(status: WireSyncStatus): WireSourceStatus[] {
    return status.sources.filter((s) => s.problem === undefined || !isDeviceStateProblem(s.problem));
}

/** Linked accounts this device syncs: not under a connection that is set up elsewhere. */
export function accountsSyncedHere(status: WireSyncStatus): WireSyncStatus["accounts"] {
    const away = notHereConnectionIds(status);
    return status.accounts.filter((a) => !away.has(a.connectionId));
}
