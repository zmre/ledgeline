// The accounts that could have a statement, most in need first, as the engine
// lists them. Read again whenever the journal changes, and after a statement is
// left half done.

import {classify} from "#lib/api/editFailure.js";
import {LedgelineApi, NativeApiUnavailableError} from "#lib/api/native.js";
import type {ISODate} from "#lib/domain/types.js";
import {addDays} from "#lib/reports/periods.js";
import {localToday} from "#lib/stores/filters.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";
import type {ReconcileAccount, ReconcileAccounts} from "./types";
import {fetchAccounts} from "./wire";

let data = $state.raw<ReconcileAccounts | null>(null);
let error = $state<string | null>(null);
let loading = $state(false);
let reading = 0;

export const accounts = {
    get data(): ReconcileAccounts | null {
        return data;
    },
    get list(): readonly ReconcileAccount[] {
        return data?.accounts ?? [];
    },
    get error(): string | null {
        return error;
    },
    get loading(): boolean {
        return loading;
    },
    async load(): Promise<void> {
        const url = settings.serverUrl;
        if (url === null) return;
        reading += 1;
        const mine = reading;
        loading = true;
        try {
            const next = await fetchAccounts(new LedgelineApi(url), localToday());
            if (mine !== reading) return;
            data = next;
            error = null;
        } catch (cause) {
            if (mine === reading) error = cause instanceof NativeApiUnavailableError ? "This engine can't reconcile yet." : classify(cause).message;
        } finally {
            if (mine === reading) loading = false;
        }
    },
    find(account: string, commodity?: string): ReconcileAccount | null {
        return data?.accounts.find((entry) => entry.account === account && (commodity === undefined || entry.commodity === commodity)) ?? null;
    },
    reset(): void {
        reading += 1;
        data = null;
        error = null;
        loading = false;
    },
};

/** The day to try first when nobody said which: the one the engine suggests, or, once that is reconciled, the day after. */
export function guessDay(entry: ReconcileAccount | null, suggested: ISODate): ISODate {
    const through = entry?.reconciled?.date;
    return through === undefined || through < suggested ? suggested : addDays(through, 1);
}

/** Whether an account has something to do: new entries, a change to look into, or a statement half done. */
export const inNeed = (entry: ReconcileAccount): boolean => entry.changed || entry.draft !== null || entry.entriesSince > 0;

/** The next account worth reconciling after `account`: the first bank or card in need. */
export function nextInNeed(list: readonly ReconcileAccount[], account: string, commodity: string): ReconcileAccount | null {
    return list.find((entry) => entry.kind !== "other" && inNeed(entry) && !(entry.account === account && entry.commodity === commodity)) ?? null;
}
