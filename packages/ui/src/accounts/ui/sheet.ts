// What every tab of the account sheet reads: the form as edited, what the
// engine knows, and the one way to change the form. Built by AccountSheet as
// a `$derived` object, so a tab re-renders when any of it moves.

import type {AccountsApp, BankLink} from "../api";
import type {AccountForm, EffectiveType, FormProblem, TrackerKind} from "../model";
import type {AccountEntry, AccountFile, AccountInfo} from "../types";

/** The sheet's tabs, in `1`–`4` order. */
export const SHEET_TABS = ["basics", "money", "tracking", "advanced"] as const;
export type SheetTab = (typeof SHEET_TABS)[number];
export const SHEET_TAB_LABELS: Readonly<Record<SheetTab, string>> = {basics: "Basics", money: "Money", tracking: "Tracking", advanced: "Advanced"};

export interface SheetContext {
    readonly app: AccountsApp;
    readonly name: string;
    readonly form: AccountForm;
    /** The declaration as last read or written, or null for an undeclared account. */
    readonly base: AccountEntry | null;
    readonly info: AccountInfo | null;
    readonly declared: ReadonlyMap<string, AccountEntry>;
    readonly files: readonly AccountFile[];
    readonly type: EffectiveType;
    readonly tracker: TrackerKind | null;
    readonly disabled: boolean;
    readonly problems: readonly FormProblem[];
    readonly bankLink: BankLink | null;
    readonly bankLinkWhere: string;
    setForm(form: AccountForm): void;
}

/** The first problem about tag `key`, for the line under its field. */
export function problemFor(ctx: SheetContext, key: string): string | null {
    return ctx.problems.find((problem) => problem.key === key)?.message ?? null;
}

/** A stable id for a field's control, unique per sheet. */
export function fieldId(name: string, key: string): string {
    return `accounts-field-${key}-${name.replace(/[^A-Za-z0-9_-]/g, "_")}`;
}
