// The Invoices page's "Open Ledgeline Invoicer" (`/api/invoicer`): whether
// this host can open the separate Invoicer app on the open books, and how.
// The desktop app posts and the shell starts it; the iOS app hands over a
// link the page follows; a browser on `--server` can do neither.

import {ApiShapeError} from "#lib/api/client.js";
import {bool, str} from "#lib/api/journalViewDecode.js";

/** The one kind of link the iOS app hands over: `ledgeline-invoicer-app://open?books=<id>`. */
const LINK_PREFIX = "ledgeline-invoicer-app://open?books=";

/** `GET /api/invoicer`. */
export interface InvoicerStatus {
    /** Offer the button. */
    readonly canOpen: boolean;
    /** Follow this instead of posting (iOS); null on the desktop. */
    readonly link: string | null;
}

/** What a page shows before it has asked, or when the engine predates the route. */
export const NO_INVOICER: InvoicerStatus = Object.freeze({canOpen: false, link: null});

/** `GET /api/invoicer`'s body. */
export function decodeInvoicerStatus(raw: unknown): InvoicerStatus {
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw new ApiShapeError("invoicer status: expected an object");
    const body = raw as Record<string, unknown>;
    const link = body.link === null || body.link === undefined ? null : str(body.link, "invoicer link");
    // The page puts it in an href: the Invoicer's own scheme only (the engine checks the same).
    if (link !== null && !link.startsWith(LINK_PREFIX)) throw new ApiShapeError(`invoicer link: not a Ledgeline Invoicer link`);
    return Object.freeze({canOpen: bool(body.canOpen, "invoicer canOpen"), link});
}
