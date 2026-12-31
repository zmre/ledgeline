// Settings tab ⇄ URL-query codec. Same shape `imports/params.ts` states for
// its own subnav: `?tab=`, restored once on mount and mirrored back with
// debounced replaceState by the route itself.

export type SettingsTab =
    "accounts" | "aliases" | "hledgerConf" | "auto" | "projections" | "appearance" | "prices" | "sync" | "books" | "assistant" | "journal" | "general";

/** "Accounts" is the first (default) tab. New tabs go LAST (Projections, Appearance, Prices, Sync, Books, Assistant, Journal, General), so the number keys keep their tabs. */
export const TAB_ORDER: SettingsTab[] = [
    "accounts",
    "aliases",
    "hledgerConf",
    "auto",
    "projections",
    "appearance",
    "prices",
    "sync",
    "books",
    "assistant",
    "journal",
    "general",
];

export const TAB_LABELS: Record<SettingsTab, string> = {
    accounts: "Accounts",
    // "Account Aliases" rather than "Aliases", for the reason
    // `imports/params.ts` gives: the word alone means nothing to someone who
    // has not read hledger's manual.
    aliases: "Account Aliases",
    // Lower-case on purpose: it is the name of hledger's own file.
    hledgerConf: "hledger config",
    // hledger's own name for `= QUERY` rules is "auto postings"; spelled out
    // for the same reason as above.
    auto: "Automatic postings",
    // Which scenario the Projections tab opens by default.
    projections: "Projections",
    // Theme and text size.
    appearance: "Appearance",
    // Automatic stock price updates.
    prices: "Prices",
    // Bank sync through SimpleFIN.
    sync: "Sync",
    // Revenue and expense recognition, closed periods, invoice matching.
    // Only with the accrual helpers on, or with protected books open.
    books: "Books",
    // The optional AI assistant. Always present, even with the
    // assistant off: this is the one place that says how to turn it on.
    assistant: "Assistant",
    // Keep journal files in date order after imports, syncs and assistant
    // changes (`autoSortJournal`).
    journal: "Journal",
    // App-wide options: for now, the opt-in update check. Hidden
    // where that can't run (nix installs, the iOS app), which leaves it empty.
    general: "General",
};

export interface SettingsParams {
    tab: SettingsTab;
    /**
     * The `=` rule to focus on the Automatic postings tab — its position in the
     * journal's rule list, as a generated posting names it. Absent otherwise.
     */
    rule?: number;
}

export const isTab = (v: string): v is SettingsTab => (TAB_ORDER as string[]).includes(v);

export function defaultSettingsParams(): SettingsParams {
    return {tab: "accounts"};
}

export function paramsToSearch(p: SettingsParams): string {
    const q = new URLSearchParams();
    q.set("tab", p.tab);
    if (p.tab === "auto" && p.rule !== undefined) q.set("rule", String(p.rule));
    return q.toString();
}

export function searchToParams(search: string, dflt: SettingsParams): SettingsParams {
    const q = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
    const raw = q.get("tab");
    const tab = raw !== null && isTab(raw) ? raw : dflt.tab;
    const rule = q.get("rule");
    if (tab === "auto" && rule !== null && /^\d{1,6}$/.test(rule)) return {tab, rule: Number(rule)};
    return {tab};
}
