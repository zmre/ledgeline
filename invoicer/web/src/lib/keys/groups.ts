// The invoicer's help-sheet sections, in the order the `?` sheet shows them:
// the app-wide keys, then the sidebar's order of pages, each
// page's editor after its list. The keymap engine is packages/ui's
// (`#ui/keys/`), shared with Ledgeline; the sections are the app's own.

export const INVOICER_KEY_GROUPS = [
    "Global",
    "Go to",
    "Time",
    "Home",
    "Invoices",
    "Invoice",
    "Invoice editor",
    "Bill table",
    "To bill",
    "Customers",
    "Customer",
    // Any other note (a contract, a meeting note), in the app.
    "Note",
    "Catalog",
    "Snippets",
    "Templates",
    "Template",
    "Track",
    "Settings",
    // Time tracking.
    "Time entries",
    "Time accounts",
] as const;

export type InvoicerKeyGroup = (typeof INVOICER_KEY_GROUPS)[number];
