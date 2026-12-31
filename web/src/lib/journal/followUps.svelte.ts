// What might follow a quick edit: the same change for every similar entry, and
// a rule so the next import makes it by itself.
//
// Both are offers in the change bar, never questions: they take no focus and
// go when the bar does. Closing the bar with them in it keeps them away from
// that payee until Ledgeline is opened again.

import {similarOps, type CardChange} from "#lib/api/editMapping.js";
import {LedgelineApi} from "#lib/api/native.js";
import {decodeKeySimilarSet} from "#lib/api/reviewDecode.js";
import type {RuleChoice} from "#lib/imports/reviewTypes.js";
import {similarRows, type SimilarRow} from "#lib/review/card.js";
import {loadRuleChoice} from "#lib/review/journalRules.js";
import type {QueueItem} from "#lib/review/types.js";
import {editing} from "#lib/stores/editing.svelte.js";
import {localToday} from "#lib/stores/filters.svelte.js";
import {lastChange, type Offer} from "#lib/stores/lastChange.svelte.js";
import {settings} from "#lib/stores/settings.svelte.js";

/** A quick edit that was saved, and what it changed. */
export interface QuickSaved {
    /** The entry before the edit. */
    item: QueueItem;
    change: CardChange;
    /** Its index now. */
    index: number;
    /** The change's id in the undo log. */
    undo: number;
}

/** The rule being made from a quick edit, for its dialog. */
export interface RuleDraft {
    item: QueueItem;
    change: CardChange;
    choice: RuleChoice;
    /** Offers still open when the dialog was: they come back after it. */
    offers: Offer[];
}

/** The longest payee name an offer spells out. */
const LONGEST_NAME = 28;

let rule = $state.raw<RuleDraft | null>(null);
/** Payees whose offers were closed, for as long as the page lives. */
let quiet: readonly string[] = [];

const payeeOf = (item: QueueItem): string => item.key ?? item.txn.description;

/**
 * The payee as the offers say it: the name the edit gave it, or the entry's
 * own up to where it stops naming the payee ("BLUE BOTTLE COFFEE", not its
 * store number).
 */
export function payeeName(item: QueueItem, change: CardChange): string {
    const written = item.txn.description;
    const own = item.key !== null && written.toLowerCase().startsWith(item.key) ? written.slice(0, item.key.length) : written;
    return change.description || own || "this payee";
}

const shortened = (name: string): string => (name.length > LONGEST_NAME ? `${name.slice(0, LONGEST_NAME - 1).trimEnd()}…` : name);

/** The other entries the change applies to. */
async function similar({item, change, index}: QuickSaved): Promise<SimilarRow[]> {
    const url = settings.serverUrl;
    if (url === null || item.key === null) return [];
    const set = decodeKeySimilarSet(await new LedgelineApi(url).reviewSimilarKey(item.key, localToday()));
    return similarRows(set.candidates, [], change).filter((row) => row.txn.txn.index !== index && row.txn.fingerprint !== null);
}

async function changeAll(rows: readonly SimilarRow[], change: CardChange, ruleOffer: Offer | null): Promise<void> {
    const result = await editing.batch(rows.map(({txn}) => ({index: txn.txn.index, fingerprint: txn.fingerprint as string, ops: similarOps(txn.txn, change)})));
    if (!result.ok) {
        if (result.failure.kind !== "conflict") editing.reportFailure(result.failure);
        return;
    }
    const undo = lastChange.notice?.undo?.id;
    if (undo !== undefined && ruleOffer !== null) lastChange.offer(undo, ruleOffer);
}

/** Offer what might follow `saved`, as each turns out to apply. */
export async function offerFollowUps(saved: QuickSaved): Promise<void> {
    const {item, change, index, undo} = saved;
    const payee = payeeOf(item);
    if (quiet.includes(payee)) return;
    const dismissed = (): void => void (quiet = [...quiet, payee]);
    // Offers are extras: one that can't be worked out is not made.
    const [choice, rows] = await Promise.all([loadRuleChoice(index).catch(() => null), similar(saved).catch(() => [])]);
    const ruleOffer: Offer | null =
        choice === null
            ? null
            : {
                  keys: "R",
                  label: `Always do this for ${shortened(payeeName(item, change))}`,
                  run: () => (rule = {item, change, choice, offers: (lastChange.notice?.offers ?? []).filter((offer) => offer.keys !== "R")}),
                  dismissed,
              };
    if (ruleOffer !== null) lastChange.offer(undo, ruleOffer);
    if (rows.length > 0) {
        lastChange.offer(undo, {
            keys: "A",
            label: `Also change ${rows.length} like it`,
            run: () => void changeAll(rows, change, ruleOffer),
            dismissed,
        });
    }
}

export const followUps = {
    /** The rule being made, while its dialog is open. */
    get rule(): RuleDraft | null {
        return rule;
    },
    closeRule(): void {
        rule = null;
    },
    /** Test-only: module-level runes state is shared across a test file. */
    reset(): void {
        rule = null;
        quiet = [];
    },
};
