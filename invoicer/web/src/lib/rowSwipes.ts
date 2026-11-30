// What a finger does to a list row (plan 51 phase 4): the pure choice of
// actions per row, so each list's map is tested by status rather than by a
// swipe. The cards (packages/ui's SwipeCard) turn these into gestures: swipe
// right = `leading`, swipe left reveals `trailing`, long press = `longPress`.
//
// Every step is something the row's own page already does, reached the way
// its page reaches it: a swipe never books, voids or deletes by itself. A
// step that needs a page's dialog (Send…, Void…, Delete draft…) or panel
// (Share…) goes to that page with `?do=<step>` (as the New menu's `?new=1`),
// and the page opens its own confirmation, then drops the parameter.

import type {SwipeAction} from "#ui/components/swipe/swipe.js";
import type {CustomerRow} from "./customers.js";
import type {InvoiceEntry} from "./invoices.js";

/** Where an invoice step is done: its page (`view`), or its editor. */
export type InvoiceStep = "open" | "edit" | "send" | "share" | "void" | "delete";

export interface RowStep<S extends string> {
    step: S;
    /** The button's word. */
    label: string;
    tone: "success" | "info" | "error" | "neutral";
    /** VoiceOver's reading of the revealed button. */
    ariaLabel: string;
    /** Reverses or removes something (after the page's own confirmation). */
    destructive?: boolean;
}

export interface RowSwipe<S extends string> {
    leading: RowStep<S> | null;
    trailing: RowStep<S>[];
    longPress: S | null;
}

/** `?do=` values a page answers, by the page that answers them. */
export const VIEW_STEPS = ["share"] as const;
export const EDITOR_STEPS = ["send", "void", "delete"] as const;
export type ViewStep = (typeof VIEW_STEPS)[number];
export type EditorStep = (typeof EDITOR_STEPS)[number];

/** The `do` parameter of `params` when it is one of `steps`, else null. */
export function requestedStep<S extends string>(params: Pick<URLSearchParams, "get">, steps: readonly S[]): S | null {
    const value = params.get("do");
    return value !== null && (steps as readonly string[]).includes(value) ? (value as S) : null;
}

const invoiceName = (doc: Pick<InvoiceEntry, "number" | "title">): string => (doc.number === null ? doc.title : `invoice ${doc.number}`);

/**
 * An invoice row's swipes, by where it stands:
 * - draft: right = Send… (the editor's Send dialog); left = Edit, Delete draft…;
 * - sent, still owed (open, partly paid, overdue): right = Share… (its PDF, from the
 *   invoice page's Send panel); left = Edit, Void…;
 * - sent and paid: right = open it; left = Edit, Share…, Void…;
 * - void: right = open it; nothing to reveal (a void invoice can't be edited);
 * - anything else (no status): right = open it; left = Edit.
 * A long press edits it, except a void one, which it opens.
 */
export function invoiceSwipe(doc: Pick<InvoiceEntry, "number" | "title" | "status" | "open">): RowSwipe<InvoiceStep> {
    const name = invoiceName(doc);
    const open: RowStep<InvoiceStep> = {step: "open", label: "Open", tone: "neutral", ariaLabel: `Open ${name}`};
    const edit: RowStep<InvoiceStep> = {step: "edit", label: "Edit", tone: "info", ariaLabel: `Edit ${name}`};
    const share: RowStep<InvoiceStep> = {step: "share", label: "Share…", tone: "success", ariaLabel: `Share the PDF of ${name}`};
    const voidIt: RowStep<InvoiceStep> = {step: "void", label: "Void…", tone: "error", ariaLabel: `Void ${name}`, destructive: true};
    switch (doc.status) {
        case "draft":
            return {
                leading: {step: "send", label: "Send…", tone: "success", ariaLabel: `Send ${name}`},
                trailing: [edit, {step: "delete", label: "Delete…", tone: "error", ariaLabel: `Delete draft ${name}`, destructive: true}],
                longPress: "edit",
            };
        case "sent":
            return doc.open
                ? {leading: share, trailing: [edit, voidIt], longPress: "edit"}
                : {leading: open, trailing: [edit, {...share, tone: "info"}, voidIt], longPress: "edit"};
        case "void":
            return {leading: open, trailing: [], longPress: "open"};
        default:
            return {leading: open, trailing: [edit], longPress: "edit"};
    }
}

/** Where a customer step is done: New invoice (`/new?customer=`), its page in edit mode, or its page's Email. */
export type CustomerStep = "new-invoice" | "edit" | "email" | "open";
export const CUSTOMER_STEPS = ["edit", "email"] as const;
export type CustomerPageStep = (typeof CUSTOMER_STEPS)[number];

/**
 * A customer row's swipes: right = New invoice for them; left = Edit, and
 * Email when they have a billing email (the page's Email button sends to the
 * default address). A long press opens them.
 */
export function customerSwipe(row: Pick<CustomerRow, "title" | "billing">): RowSwipe<CustomerStep> {
    const email = (row.billing.email ?? "").trim() !== "";
    return {
        leading: {step: "new-invoice", label: "New invoice", tone: "success", ariaLabel: `New invoice for ${row.title}`},
        trailing: [
            {step: "edit", label: "Edit", tone: "info", ariaLabel: `Edit ${row.title}`},
            ...(email ? [{step: "email" as const, label: "Email", tone: "neutral" as const, ariaLabel: `Email ${row.title}`}] : []),
        ],
        longPress: "open",
    };
}

/** A row's swipes as SwipeCard takes them, each step handed to `run`. */
export function swipeActions<S extends string>(
    swipe: RowSwipe<S>,
    run: (step: S) => void,
    testid: string
): {leading: SwipeAction | null; trailing: SwipeAction[]; onLongPress: (() => void) | undefined} {
    const action = (s: RowStep<S>): SwipeAction => ({
        label: s.label,
        tone: s.tone,
        ariaLabel: s.ariaLabel,
        destructive: s.destructive,
        testid: `${testid}-${s.step}`,
        run: () => run(s.step),
    });
    const press = swipe.longPress;
    return {
        leading: swipe.leading === null ? null : action(swipe.leading),
        trailing: swipe.trailing.map(action),
        onLongPress: press === null ? undefined : () => run(press),
    };
}
