// The reconcile routes: what each one is asked and what it answers, checked
// field by field (`ApiShapeError` rather than a quiet zero). The shapes are in
// `types.ts`; `LedgelineApi` only carries the requests.

import {ApiShapeError} from "#lib/api/client.js";
import {arr, bool, num, obj, str, strings} from "#lib/api/journalViewDecode.js";
import type {AddTransactionBody, LedgelineApi, ReplaceTransactionBody, WireBatchEdit} from "#lib/api/native.js";
import {decodeDec} from "#lib/api/nativeDecode.js";
import type {Dec} from "#lib/domain/money.js";
import type {TxnStatus} from "#lib/domain/types.js";
import {localToday} from "#lib/stores/filters.svelte.js";
import type {
    AccountKind,
    Affected,
    ChangedPeriod,
    Checked,
    Explained,
    Explanation,
    Finished,
    Fix,
    ReconcileAccount,
    ReconcileAccounts,
    RowGroup,
    Session,
    SessionRow,
    Ticking,
} from "./types";

type Raw = Record<string, unknown>;

const dec = (raw: unknown, context: string): Dec => decodeDec(raw as Parameters<typeof decodeDec>[0], context);
const decOrNull = (raw: unknown, context: string): Dec | null => (raw === null || raw === undefined ? null : dec(raw, context));
const strOrNull = (raw: unknown, context: string): string | null => (raw === null || raw === undefined ? null : str(raw, context));

function word<T extends string>(raw: unknown, words: readonly T[], context: string): T {
    const value = str(raw, context);
    const found = words.find((candidate) => candidate === value);
    if (found === undefined) throw new ApiShapeError(`${context}: unknown value ${JSON.stringify(value)}`);
    return found;
}

/** An object field that may be null. */
function maybe<T>(raw: unknown, context: string, read: (value: Raw, context: string) => T): T | null {
    return raw === null || raw === undefined ? null : read(obj(raw, context), context);
}

const list = <T>(raw: unknown, context: string, read: (value: Raw, context: string) => T): T[] =>
    arr(raw, context).map((item, i) => read(obj(item, `${context}[${i}]`), `${context}[${i}]`));

/** An amount as the routes take it. */
export const wireDec = (value: Dec): {mantissa: string; places: number} => ({mantissa: value.m.toString(), places: value.p});

// --- Accounts --------------------------------------------------------------

const KINDS: readonly AccountKind[] = ["bank", "card", "other"];

function decodeAccount(raw: Raw, at: string): ReconcileAccount {
    return {
        account: str(raw.account, `${at}.account`),
        commodity: str(raw.commodity, `${at}.commodity`),
        kind: word(raw.kind, KINDS, `${at}.kind`),
        owed: bool(raw.owed, `${at}.owed`),
        reconciled: maybe(raw.reconciled, `${at}.reconciled`, (value, where) => ({
            date: str(value.date, `${where}.date`),
            statement: decOrNull(value.statement, `${where}.statement`),
            state: word(value.state, ["matches", "changed", "unknown"], `${where}.state`),
            off: decOrNull(value.off, `${where}.off`),
            index: num(value.index, `${where}.index`),
        })),
        changed: bool(raw.changed, `${at}.changed`),
        entriesSince: num(raw.entriesSince, `${at}.entriesSince`),
        balance: dec(raw.balance, `${at}.balance`),
        lastEntry: strOrNull(raw.lastEntry, `${at}.lastEntry`),
        draft: maybe(raw.draft, `${at}.draft`, (value, where) => ({date: str(value.date, `${where}.date`), ticked: num(value.ticked, `${where}.ticked`)})),
    };
}

export function decodeAccounts(raw: unknown): ReconcileAccounts {
    const value = obj(raw, "accounts");
    return {
        generation: str(value.generation, "accounts.generation"),
        canFinish: bool(value.canFinish, "accounts.canFinish"),
        suggestedDate: str(value.suggestedDate, "accounts.suggestedDate"),
        accounts: list(value.accounts, "accounts", decodeAccount),
    };
}

export async function fetchAccounts(api: LedgelineApi, today: string): Promise<ReconcileAccounts> {
    return decodeAccounts(await api.reconcileRead("accounts", {today}));
}

// --- Session ---------------------------------------------------------------

const GROUPS: readonly RowGroup[] = ["waiting", "older", "current", "after"];
const STATUSES: readonly TxnStatus[] = ["unmarked", "pending", "cleared"];
const LOCKS: readonly NonNullable<SessionRow["locked"]>[] = ["csv", "outsideFolder", "readOnly"];

function decodeRow(raw: Raw, at: string): SessionRow {
    return {
        id: str(raw.id, `${at}.id`),
        index: num(raw.index, `${at}.index`),
        posting: num(raw.posting, `${at}.posting`),
        fingerprint: strOrNull(raw.fingerprint, `${at}.fingerprint`),
        date: str(raw.date, `${at}.date`),
        description: str(raw.description, `${at}.description`),
        code: str(raw.code, `${at}.code`),
        account: str(raw.account, `${at}.account`),
        others: strings(raw.others, `${at}.others`),
        quantity: dec(raw.quantity, `${at}.quantity`),
        group: word(raw.group, GROUPS, `${at}.group`),
        ticked: bool(raw.ticked, `${at}.ticked`),
        status: word(raw.status, STATUSES, `${at}.status`),
        fromBank: bool(raw.fromBank, `${at}.fromBank`),
        locked: raw.locked === null ? null : word(raw.locked, LOCKS, `${at}.locked`),
    };
}

export function decodeSession(raw: unknown): Session {
    const value = obj(raw, "session");
    return {
        generation: str(value.generation, "session.generation"),
        account: str(value.account, "session.account"),
        commodity: str(value.commodity, "session.commodity"),
        date: str(value.date, "session.date"),
        inclusive: bool(value.inclusive, "session.inclusive"),
        owed: bool(value.owed, "session.owed"),
        previous: maybe(value.previous, "session.previous", (previous, at) => ({
            date: str(previous.date, `${at}.date`),
            statement: decOrNull(previous.statement, `${at}.statement`),
        })),
        opening: dec(value.opening, "session.opening"),
        statement: decOrNull(value.statement, "session.statement"),
        revision: str(value.revision, "session.revision"),
        adjustAgainst: str(value.adjustAgainst, "session.adjustAgainst"),
        rows: list(value.rows, "session.rows", decodeRow),
        draft: maybe(value.draft, "session.draft", (draft, at) => ({
            date: str(draft.date, `${at}.date`),
            reopen: strOrNull(draft.reopen, `${at}.reopen`),
            statement: decOrNull(draft.statement, `${at}.statement`),
            ticked: strings(draft.ticked, `${at}.ticked`),
            lost: list(draft.lost, `${at}.lost`, (lost, where) => ({
                id: str(lost.id, `${where}.id`),
                date: str(lost.date, `${where}.date`),
                quantity: dec(lost.quantity, `${where}.quantity`),
                description: str(lost.description, `${where}.description`),
            })),
        })),
    };
}

export interface SessionAsk {
    account: string;
    commodity: string;
    date: string;
    inclusive?: boolean;
    reopen?: string | null;
}

export async function fetchSession(api: LedgelineApi, ask: SessionAsk): Promise<Session> {
    return decodeSession(
        await api.reconcileRead("session", {
            account: ask.account,
            commodity: ask.commodity,
            date: ask.date,
            inclusive: ask.inclusive === undefined ? undefined : String(ask.inclusive),
            reopen: ask.reopen ?? undefined,
            today: localToday(),
        })
    );
}

// --- Draft, explain, finish, remove ----------------------------------------

export const ticking = (from: Ticking) => ({...from, statement: from.statement === null ? null : wireDec(from.statement)});

export async function saveDraft(api: LedgelineApi, from: Ticking): Promise<void> {
    await api.reconcileWrite("PUT", "draft", ticking(from));
}

/** Throw away the draft of the account's next statement, or with `reopen` the one of that statement done again. */
export async function discardDraft(api: LedgelineApi, account: string, commodity: string, reopen: string | null): Promise<void> {
    await api.reconcileWrite("DELETE", `draft?${new URLSearchParams({account, commodity, ...(reopen === null ? {} : {reopen})})}`);
}

function decodeFix(raw: Raw, at: string): Fix {
    const type = str(raw.type, `${at}.type`);
    switch (type) {
        case "tick":
        case "untick":
            return {type, ids: strings(raw.ids, `${at}.ids`)};
        case "show":
        case "changed":
            return {type};
        case "delete":
            return {type, index: num(raw.index, `${at}.index`), fingerprint: strOrNull(raw.fingerprint, `${at}.fingerprint`)};
        case "statement":
            return {type, statement: dec(raw.statement, `${at}.statement`)};
        case "date":
            return {type, date: str(raw.date, `${at}.date`)};
        case "add":
            return {type, quantity: dec(raw.quantity, `${at}.quantity`)};
        default:
            throw new ApiShapeError(`${at}.type: unknown fix ${JSON.stringify(type)}`);
    }
}

const decodeExplanation = (raw: Raw, at: string): Explanation => ({
    kind: str(raw.kind, `${at}.kind`),
    fact: bool(raw.fact, `${at}.fact`),
    message: str(raw.message, `${at}.message`),
    entries: list(raw.entries, `${at}.entries`, (entry, where) => ({
        index: num(entry.index, `${where}.index`),
        fingerprint: strOrNull(entry.fingerprint, `${where}.fingerprint`),
        date: str(entry.date, `${where}.date`),
        description: str(entry.description, `${where}.description`),
    })),
    fix: decodeFix(obj(raw.fix, `${at}.fix`), `${at}.fix`),
});

export function decodeExplained(raw: unknown): Explained {
    const value = obj(raw, "explain");
    return {
        difference: dec(value.difference, "explain.difference"),
        explanations: list(value.explanations, "explain.explanations", decodeExplanation),
        partial: bool(value.partial, "explain.partial"),
        exact: maybe(value.exact, "explain.exact", (exact, at) => ({
            which: word(exact.which, ["cleared", "fromBank", "clearedOrFromBank", "all"], `${at}.which`),
            ids: strings(exact.ids, `${at}.ids`),
        })),
        revision: str(value.revision, "explain.revision"),
    };
}

export async function explain(api: LedgelineApi, from: Ticking): Promise<Explained> {
    return decodeExplained(await api.reconcileWrite("POST", "explain", {...ticking(from), today: localToday()}));
}

/** Write the difference off, against another account. */
export async function adjust(api: LedgelineApi, from: Ticking, revision: string, against: string): Promise<void> {
    await api.reconcileWrite("POST", "adjust", {...ticking(from), revision, against});
}

export function decodeFinished(raw: unknown): Finished {
    const value = obj(raw, "finish");
    return {
        account: str(value.account, "finish.account"),
        commodity: str(value.commodity, "finish.commodity"),
        date: str(value.date, "finish.date"),
        statement: dec(value.statement, "finish.statement"),
        ticked: num(value.ticked, "finish.ticked"),
        marked: num(value.marked, "finish.marked"),
        outstanding: num(value.outstanding, "finish.outstanding"),
        index: num(value.index, "finish.index"),
    };
}

export async function finish(api: LedgelineApi, from: Ticking, revision: string, markCleared: boolean): Promise<Finished> {
    return decodeFinished(await api.reconcileWrite("POST", "finish", {...ticking(from), revision, markCleared, today: localToday()}));
}

export async function removeStatement(api: LedgelineApi, account: string, commodity: string, date: string): Promise<void> {
    await api.reconcileWrite("POST", "remove", {account, commodity, date});
}

// --- Changing a reconciled period ------------------------------------------

interface Entry {
    index: number;
    fingerprint: string;
}

/** A change not made yet, or entries already there that broke a period. */
export type PeriodQuestion =
    | {change: {add: AddTransactionBody}}
    | {change: {replace: Entry & {transaction: ReplaceTransactionBody}}}
    | {change: {delete: Entry}}
    | {change: {edits: WireBatchEdit[]}}
    | {entries: Entry[]};

const decodeAffected = (raw: Raw, at: string): Affected => ({
    account: str(raw.account, `${at}.account`),
    commodity: str(raw.commodity, `${at}.commodity`),
    date: str(raw.date, `${at}.date`),
    statementOff: dec(raw.statementOff, `${at}.statementOff`),
    bookOff: dec(raw.bookOff, `${at}.bookOff`),
    removed: bool(raw.removed, `${at}.removed`),
    newest: bool(raw.newest, `${at}.newest`),
});

export async function checkChange(api: LedgelineApi, question: PeriodQuestion): Promise<Checked> {
    const value = obj(await api.reconcileWrite("POST", "check", question), "check");
    return {
        affected: list(value.affected, "check.affected", decodeAffected),
        canSetAside: bool(value.canSetAside, "check.canSetAside"),
        why: strOrNull(value.why, "check.why"),
    };
}

/** What `absorb` answers: `edited` reads as a batch's does. */
export interface Absorbed {
    index: number | null;
    raw: unknown;
}

export async function absorbChange(api: LedgelineApi, question: PeriodQuestion): Promise<Absorbed> {
    const raw = await api.reconcileWrite("POST", "absorb", question);
    const value = obj(raw, "absorb");
    return {index: value.index === null || value.index === undefined ? null : num(value.index, "absorb.index"), raw};
}

export async function fetchChanged(api: LedgelineApi, account?: string, commodity?: string): Promise<ChangedPeriod[]> {
    const value = obj(await api.reconcileRead("changed", {account, commodity}), "changed");
    return list(value.periods, "changed.periods", (raw, at) => ({
        account: str(raw.account, `${at}.account`),
        commodity: str(raw.commodity, `${at}.commodity`),
        date: str(raw.date, `${at}.date`),
        index: num(raw.index, `${at}.index`),
        statement: decOrNull(raw.statement, `${at}.statement`),
        off: dec(raw.off, `${at}.off`),
        likely: list(raw.likely, `${at}.likely`, (cause, where) => ({
            index: num(cause.index, `${where}.index`),
            fingerprint: strOrNull(cause.fingerprint, `${where}.fingerprint`),
            date: str(cause.date, `${where}.date`),
            description: str(cause.description, `${where}.description`),
            quantity: dec(cause.quantity, `${where}.quantity`),
            uncleared: bool(cause.uncleared, `${where}.uncleared`),
            likeIndex: cause.likeIndex === null ? null : num(cause.likeIndex, `${where}.likeIndex`),
            whole: bool(cause.whole, `${where}.whole`),
        })),
    }));
}
