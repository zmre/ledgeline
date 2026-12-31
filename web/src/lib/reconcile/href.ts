// The reconcile page's address: which account, and which statement of it. In
// the URL, so Back, reload and a link from anywhere land in the same place.

import {resolve} from "$app/paths";

export interface ReconcileTarget {
    account?: string;
    commodity?: string;
    /** The statement's last day. */
    date?: string;
    /** `date` is a statement already finished, to be done again. */
    reopen?: boolean;
    /** Show what changed in this account's finished statements. */
    changed?: boolean;
}

export function reconcileHref(target: ReconcileTarget = {}): string {
    const query = new URLSearchParams();
    if (target.account !== undefined) query.set("account", target.account);
    if (target.commodity !== undefined) query.set("commodity", target.commodity);
    if (target.date !== undefined) query.set("date", target.date);
    if (target.reopen === true) query.set("reopen", "1");
    if (target.changed === true) query.set("changed", "1");
    const search = query.toString();
    return resolve("/reconcile") + (search === "" ? "" : `?${search}`);
}

export function readTarget(search: Pick<URLSearchParams, "get">): ReconcileTarget {
    return {
        account: search.get("account") ?? undefined,
        commodity: search.get("commodity") ?? undefined,
        date: search.get("date") ?? undefined,
        reopen: search.get("reopen") === "1",
        changed: search.get("changed") === "1",
    };
}
