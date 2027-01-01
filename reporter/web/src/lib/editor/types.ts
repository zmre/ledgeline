// The editor API's shapes (ledgeline-reporter `/api/editor/*`).
// The server's validator is the one judge of a source: these are only its
// answers, decoded.

export interface OptionInfo {
    name: string;
    kind: "bool" | "count" | "number" | "text" | "choice" | "bool-or";
    choices: string[];
    describe: string;
    /** What it does, in a line. */
    help?: string | null;
}

export interface KindInfo {
    name: string;
    options: OptionInfo[];
    openOptions: boolean;
    /** The common options it reads; all when null. */
    common?: string[] | null;
}

export interface CommandInfo {
    name: string;
    alias: string | null;
    native: boolean;
    flags: string[];
    label: string;
}

export interface Schema {
    commands: CommandInfo[];
    kinds: KindInfo[];
    commonOptions: OptionInfo[];
    periods: string[];
    begins: string[];
    intervals: string[];
}

/** A block source as the builder's fields (reporter_core::edit::source::SourceForm). */
export interface SourceForm {
    command: string;
    accounts: string[];
    filters: string[];
    begin: string | null;
    end: string | null;
    period: string | null;
    interval: string | null;
    pivot: string | null;
    depth: string | null;
    valuation: string | null;
    valuationArg: string | null;
    budget: boolean;
    budgetArg: string | null;
    count: boolean;
    historical: boolean;
    by: string | null;
    buckets: string | null;
    detail: boolean;
    other: string[];
    argsFiles: string[];
}

export interface DisplayOption {
    key: string;
    value: string;
}

/** One display block: a type and its options, in order. */
export interface DisplaySpec {
    type: string;
    options: DisplayOption[];
}

export interface Inspected {
    source: string;
    displays: (DisplaySpec & {known: boolean; line: number})[];
    warnings: string[];
    form: SourceForm | null;
    error: string | null;
    id: string;
}

export interface Built {
    source: string;
    error: string | null;
}

export interface EditorBlock {
    id: string;
    ordinal: number;
    section: number;
    line: number;
    body: string;
    nested: boolean;
    snapshot: boolean;
}

export interface ReportSource {
    path: string;
    text: string;
    revision: string;
    blocks: EditorBlock[];
    sections: number;
    gridTemplate: string | null;
    style: string | null;
}

export interface Saved {
    path: string;
    id: string | null;
    revision: string | null;
    snapshotsRemoved: string[];
    /** Args files the write stopped using that nothing else in the folder names. Never deleted by the write. */
    unused: string[];
    snapshot: string | null;
}

export interface Thumbnail {
    kind: string;
    svg: string | null;
    html: string | null;
    warnings: string[];
}

export interface Thumbnails {
    error: string | null;
    kinds: Thumbnail[];
}

export interface TrackerBlock {
    account: string;
    kind: string;
    body: string;
}

/** Blocks of the books' spending, ready to add. */
export interface ReadyBlocks {
    /** `body` is null for the one that asks for a tag first. */
    blocks: {id: string; label: string; note: string; body: string | null}[];
    /** The tags to group spending by, most used first, each with its block. */
    tags: {name: string; body: string}[];
}

export interface Sample {
    id: string;
    /** The sample folder it comes from. */
    folder: string;
    group: string;
    title: string;
    description: string;
}

export interface Starter {
    id: string;
    title: string;
    description: string;
}

export interface NewOptions {
    presets: {id: string; label: string; grid: string | null}[];
    gallery: Sample[];
    starters: Starter[];
    trackers: TrackerBlock[];
    journal: string | null;
}

export interface Pivots {
    fields: string[];
    tags: string[];
}

// ---- authoring ----

/** `GET /api/editor/journals`: the checklist's choices. */
export interface JournalChoices {
    /** The folder's standalone journals, root-relative. */
    journals: string[];
    /** Ticked for a new report: `[reporter] journal`, an all/main journal, or the only one. */
    main: string[];
    /** The report's journals as resolved (root-relative). */
    current: string[];
    /** The report's `journal:` entries as written. */
    entries: string[];
    /** Its entries that start with `/`. */
    rootBased: string[];
}

export interface BookAccount {
    name: string;
    /** `expense`, `asset`, … by declaration. */
    kind: string | null;
    postings: number;
}

/** `GET /api/editor/books`: what the guided builder offers. */
export interface Books {
    accounts: BookAccount[];
    commodities: string[];
    tags: string[];
    trackers: TrackerBlock[];
}

export interface Moved {
    path: string;
    revision: string;
    snapshotsRemoved: string[];
    /** Paths rewritten so they still name the same files (`old → new`). */
    rewritten?: string[];
    note: string | null;
}

/** `POST /api/blocks/entries`. */
export interface Entries {
    source: string;
    command: string | null;
    /** What the list can't say by itself (a historical report's start date), or null. */
    note?: string | null;
    grid: {header: string[]; rows: {cells: {text: string}[]; strong: boolean; depth: number | null}[]};
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const isString = (v: unknown): v is string => typeof v === "string";

export const isSchema = (v: unknown): v is Schema => isObject(v) && Array.isArray(v.commands) && Array.isArray(v.kinds);
export const isInspected = (v: unknown): v is Inspected => isObject(v) && isString(v.source) && Array.isArray(v.displays) && Array.isArray(v.warnings);
export const isBuilt = (v: unknown): v is Built => isObject(v) && isString(v.source);
export const isReportSource = (v: unknown): v is ReportSource => isObject(v) && isString(v.text) && isString(v.revision) && Array.isArray(v.blocks);
export const isSaved = (v: unknown): v is Saved => isObject(v) && isString(v.path) && Array.isArray(v.unused) && v.unused.every(isString);
export const isThumbnails = (v: unknown): v is Thumbnails => isObject(v) && Array.isArray(v.kinds);
export const isNewOptions = (v: unknown): v is NewOptions => isObject(v) && Array.isArray(v.presets) && Array.isArray(v.gallery);
export const isCreated = (v: unknown): v is {path: string; revision: string} => isObject(v) && isString(v.path);
export const isTrackerBlocks = (v: unknown): v is TrackerBlock[] => Array.isArray(v) && v.every((t) => isObject(t) && isString(t.body));
export const isReadyBlocks = (v: unknown): v is ReadyBlocks =>
    isObject(v) &&
    Array.isArray(v.blocks) &&
    v.blocks.every((b) => isObject(b) && isString(b.id) && isString(b.label) && isString(b.note) && (b.body === null || isString(b.body))) &&
    Array.isArray(v.tags) &&
    v.tags.every((t) => isObject(t) && isString(t.name) && isString(t.body));
export const isPivots = (v: unknown): v is Pivots => isObject(v) && Array.isArray(v.fields) && Array.isArray(v.tags);
export const isJournalChoices = (v: unknown): v is JournalChoices => isObject(v) && Array.isArray(v.journals) && Array.isArray(v.main);
export const isBooks = (v: unknown): v is Books => isObject(v) && Array.isArray(v.accounts) && Array.isArray(v.commodities);
export const isMoved = (v: unknown): v is Moved => isObject(v) && isString(v.path);
export const isFolders = (v: unknown): v is {folders: string[]} => isObject(v) && Array.isArray(v.folders);
export const isEntries = (v: unknown): v is Entries => isObject(v) && isString(v.source) && isObject(v.grid);
