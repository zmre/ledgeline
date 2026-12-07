// What the Settings › Assistant tab says about profiles, and the editor's
// pure logic (plan 49 §4.1, §4.2, A7). The engine decides; this only predicts,
// so the form can say "on your network" before anything is saved and know when
// the third-party disclaimer is due.

import {
    MAX_TOOL_ROUNDS_DEFAULT,
    MAX_TOOL_ROUNDS_LIMIT,
    type DiscoverInput,
    type Network,
    type ProfileInput,
    type ProviderKind,
    type Tier,
    type WireProfile,
} from "./types";

export const KIND_LABELS: Record<ProviderKind, string> = {
    "openai-compatible": "OpenAI-compatible server",
    ollama: "Ollama",
    openai: "OpenAI",
    anthropic: "Anthropic",
    gemini: "Google Gemini",
    openrouter: "OpenRouter",
};

/** The kinds whose URL the user gives; every other kind is a hosted service at its own fixed address. */
export const URL_KINDS: readonly ProviderKind[] = ["openai-compatible", "ollama"];
export const takesUrl = (kind: ProviderKind): boolean => URL_KINDS.includes(kind);

export const URL_PLACEHOLDER: Partial<Record<ProviderKind, string>> = {
    "openai-compatible": "http://127.0.0.1:8080/v1",
    ollama: "http://127.0.0.1:11434",
};

/** The same, for the iOS app: a phone runs no model server, so the example is a computer on the network. */
const NETWORK_URL_PLACEHOLDER: Partial<Record<ProviderKind, string>> = {
    "openai-compatible": "http://192.168.1.20:8080/v1",
    ollama: "http://192.168.1.20:11434",
};

/** An example address for `kind`'s URL field; `onDevice` is the iOS app, where localhost serves nothing. */
export function urlPlaceholder(kind: ProviderKind, onDevice: boolean): string {
    return (onDevice ? NETWORK_URL_PLACEHOLDER : URL_PLACEHOLDER)[kind] ?? (onDevice ? "http://192.168.1.20:8080/v1" : "http://127.0.0.1:8080/v1");
}

export const TIER_LABELS: Record<Tier, string> = {help: "Help", read: "Read", propose: "Propose"};

export const TIER_HELP: Record<Tier, string> = {
    help: "Answers questions about Ledgeline and hledger. Sees the docs and your question, not your books.",
    read: "Also reads your books to answer: transactions, payees, amounts and account names.",
    propose: "Also proposes changes to your books. Nothing is written until you approve it.",
};

const TIER_RANK: Record<Tier, number> = {help: 0, read: 1, propose: 2};
export const tierAbove = (a: Tier, b: Tier): boolean => TIER_RANK[a] > TIER_RANK[b];

/** What the disclaimer says leaves the machine when a hosted model can read the books. */
export const LEAVES_MACHINE = "transactions, payees, amounts and account names that the assistant reads to answer you";

/** A profile id from a name: lowercase letters, digits and dashes, at most 32 (the engine's rule). */
export function slugify(name: string): string {
    const slug = name
        .normalize("NFKD")
        .replace(/[\u0300-\u036f]/g, "")
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/^-+/, "")
        .slice(0, 32)
        .replace(/-+$/, "");
    return slug === "" ? "assistant" : slug;
}

export const isProfileId = (id: string): boolean => /^[a-z0-9][a-z0-9-]{0,31}$/.test(id);

/** `slugify(name)`, made unique among `taken` with a numeric suffix. */
export function uniqueId(name: string, taken: readonly string[]): string {
    const base = slugify(name);
    if (!taken.includes(base)) return base;
    for (let n = 2; ; n += 1) {
        const suffix = `-${n}`;
        const candidate = `${base.slice(0, 32 - suffix.length).replace(/-+$/, "")}${suffix}`;
        if (!taken.includes(candidate)) return candidate;
    }
}

function isLocalV4(parts: readonly number[]): boolean {
    const [a, b] = parts;
    return (
        a === 127 ||
        a === 10 ||
        a === 0 ||
        (a === 172 && b >= 16 && b <= 31) ||
        (a === 192 && b === 168) ||
        (a === 169 && b === 254) ||
        // 100.64.0.0/10, carrier-grade NAT, where Tailscale addresses live.
        (a === 100 && (b & 0xc0) === 64)
    );
}

/**
 * Where `url`'s server is, as the engine classifies it (`config.rs
 * classify`): loopback, private and link-local addresses, Tailscale's range,
 * and `localhost`/`.local`/`.lan`/`.home.arpa`/`.internal`/`.ts.net` names are
 * local; everything else is hosted unless the user marks it local. A URL that
 * doesn't parse is `null` (the form says nothing until it does).
 */
export function classifyUrl(url: string, markedLocal: boolean): Network | null {
    let host: string;
    try {
        host = new URL(url.trim()).hostname.toLowerCase();
    } catch {
        return null;
    }
    if (host === "") return null;
    const bare = host.replace(/^\[|\]$/g, "").replace(/\.$/, "");
    const v4 = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(bare);
    if (v4 !== null) return isLocalV4(v4.slice(1).map(Number)) ? "local" : "hosted";
    if (bare.includes(":")) {
        const first = Number.parseInt(bare.split(":")[0] || "0", 16);
        const local = bare === "::1" || bare === "::" || (first & 0xfe00) === 0xfc00 || (first & 0xffc0) === 0xfe80;
        const mapped = /^::ffff:(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(bare);
        return local || (mapped !== null && isLocalV4(mapped.slice(1).map(Number))) ? "local" : "hosted";
    }
    const privateName = bare === "localhost" || [".localhost", ".local", ".lan", ".home.arpa", ".internal", ".ts.net"].some((suffix) => bare.endsWith(suffix));
    return privateName || markedLocal ? "local" : "hosted";
}

/** The editor's fields. `access` is always explicit in the form. */
export interface ProfileDraft {
    id: string;
    name: string;
    kind: ProviderKind;
    url: string;
    model: string;
    access: Tier;
    markedLocal: boolean;
    /** As the number field holds it: null while empty or not a number. */
    maxToolRounds: number | null;
}

export function draftFrom(profile: WireProfile): ProfileDraft {
    return {
        id: profile.id,
        name: profile.name,
        kind: profile.kind,
        url: takesUrl(profile.kind) ? profile.url : "",
        model: profile.model,
        access: profile.access,
        markedLocal: profile.markedLocal,
        maxToolRounds: profile.maxToolRounds,
    };
}

export function emptyDraft(): ProfileDraft {
    return {id: "", name: "", kind: "openai-compatible", url: "", model: "", access: "propose", markedLocal: false, maxToolRounds: MAX_TOOL_ROUNDS_DEFAULT};
}

/** The network the draft will be, as far as can be told before saving. */
export function draftNetwork(draft: ProfileDraft): Network | null {
    if (!takesUrl(draft.kind)) return "hosted";
    return classifyUrl(draft.url, draft.markedLocal);
}

/** The tier a new profile starts at on this network (the engine's default). */
export const defaultTier = (network: Network | null): Tier => (network === "hosted" ? "help" : "propose");

/** The request body for a draft. */
export function profileInput(draft: ProfileDraft): ProfileInput {
    const input: ProfileInput = {name: draft.name.trim(), kind: draft.kind, model: draft.model.trim(), access: draft.access};
    if (takesUrl(draft.kind)) {
        input.url = draft.url.trim();
        if (draft.markedLocal) input.network = "local";
    }
    if (draft.maxToolRounds !== null && draft.maxToolRounds !== MAX_TOOL_ROUNDS_DEFAULT) input.maxToolRounds = draft.maxToolRounds;
    return input;
}

/** Whether `rounds` is a tool-round limit the engine takes: a whole number, 0 to 50. */
export const validToolRounds = (rounds: number | null): rounds is number =>
    rounds !== null && Number.isInteger(rounds) && rounds >= 0 && rounds <= MAX_TOOL_ROUNDS_LIMIT;

/** How long typing must pause before a profile's server is asked what it serves. */
export const DISCOVER_DEBOUNCE_MS = 500;

/**
 * The `POST /api/ai/discover` body for a draft, or null while asking would be
 * pointless: a URL that doesn't parse as http(s), a server off this network
 * that isn't https (the engine refuses those, `config.rs`), or a third-party
 * service with no key typed and none stored. A saved profile is named whenever
 * no key is typed, so the engine can use the one in the keychain.
 */
export function discoverInput(draft: ProfileDraft, key: string, saved: WireProfile | null): DiscoverInput | null {
    const input: DiscoverInput = {kind: draft.kind};
    let network: Network = "hosted";
    if (takesUrl(draft.kind)) {
        const url = draft.url.trim();
        let parsed: URL;
        try {
            parsed = new URL(url);
        } catch {
            return null;
        }
        if ((parsed.protocol !== "http:" && parsed.protocol !== "https:") || parsed.hostname === "") return null;
        network = classifyUrl(url, draft.markedLocal) ?? "hosted";
        if (network === "hosted" && parsed.protocol !== "https:") return null;
        input.url = url;
        if (draft.markedLocal) input.network = "local";
    }
    const typed = key.trim();
    if (network === "hosted" && typed === "" && saved?.hasKey !== true) return null;
    if (typed !== "") input.key = typed;
    else if (saved !== null) input.profile = saved.id;
    return input;
}

/**
 * Which warning a save must show first, if any (§4.2, A7): a hosted profile
 * RAISED above help needs the data disclaimer, and to propose also the
 * stronger one. A tier the user already accepted on this profile (an edit to
 * its name, say) needs nothing new; the engine still wants it repeated, which
 * `acknowledgement` sends.
 */
export function warningNeeded(draft: ProfileDraft, saved: WireProfile | null, network: Network | null): "read" | "propose" | null {
    if (network !== "hosted" || draft.access === "help") return null;
    const accepted = saved !== null && saved.network === "hosted" ? saved.access : "help";
    if (!tierAbove(draft.access, accepted)) return null;
    return draft.access;
}

/** The `acknowledgeAccess` to send for a hosted profile above help, once any warning has been accepted. */
export function acknowledgement(draft: ProfileDraft, network: Network | null): "read" | "propose" | undefined {
    if (network === "local" || draft.access === "help") return undefined;
    return draft.access;
}

/** Who the third party is, for the disclaimer: the service's name, or the server's host. */
export function providerName(draft: ProfileDraft): string {
    if (!takesUrl(draft.kind)) return KIND_LABELS[draft.kind];
    try {
        return new URL(draft.url.trim()).host || draft.url;
    } catch {
        return draft.url.trim() || "this server";
    }
}
