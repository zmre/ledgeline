// The accounts editor's domain and wire types, shared by
// Ledgeline (Settings → Accounts) and Ledgeline Reporter (its Accounts area).
// Decoded from the engine's `/api/accounts` routes by `./decode.ts`.
//
// Every field mirrors `ledgeline-server/src/account_api.rs`'s wire types.
// There is no codegen across that seam, the same trade `nativeDecode.ts`'s
// header makes for its own routes.

/** One tag: `type: A`, `bsgroup: Cash`, or any tag of the user's own. */
export interface AccountTag {
    readonly name: string;
    readonly value: string;
}

/** One `account NAME  ; tags...` declaration. */
export interface AccountEntry {
    /** The file it is declared in, relative to the include root. */
    readonly journalId: string;
    /** 0-based position among that FILE's account lines: the handle a save names. */
    readonly index: number;
    /** 1-based line number in that file. */
    readonly line: number;
    readonly name: string;
    /** In the order the comment writes them. */
    readonly tags: readonly AccountTag[];
    /** The comment's free-text note, or empty. */
    readonly note: string;
    /**
     * A later declaration of an account declared earlier, in this file or
     * another. hledger merges them; the editor shows and writes the first
     * ({@link declarations}). Absent from an older engine and from a save's
     * answer.
     */
    readonly repeat?: boolean;
}

/** One journal file's account declarations, and the revision a save must echo. */
export interface AccountFile {
    readonly journalId: string;
    readonly label: string;
    /** Echo this back in a save to prove the edit is against these bytes. */
    readonly revision: string;
    readonly writable: boolean;
    readonly accounts: readonly AccountEntry[];
}

/** hledger's account type codes, as `type:` writes them. */
export type TypeCode = "A" | "L" | "E" | "R" | "X" | "C" | "G" | "V";

/** The five main types; Cash, Gain and Conversion are subtypes of A, R and E. */
export type MainType = "A" | "L" | "E" | "R" | "X";

/** Where an account's effective type comes from. */
export type TypeSource = "own" | "inherited" | "name" | "children" | "none";

/** The one figure the summary shows: a balance, a year's total, a level. */
export interface AccountFigure {
    readonly label: string;
    readonly value: string;
}

/** A tag name and how many of an account's recent postings carry it. */
export interface TagCount {
    readonly name: string;
    readonly count: number;
}

/**
 * What the engine knows about one account beyond its declaration: its
 * effective type, how it is used, and the evidence the suggestions read.
 */
export interface AccountInfo {
    readonly name: string;
    /** The effective type, or null when nothing gives it one. */
    readonly type: TypeCode | null;
    readonly typeSource: TypeSource;
    /** The ancestor that declares the type, when it is inherited. */
    readonly typeFrom: string | null;
    /** Written postings to exactly this account (forecasts left out). */
    readonly postings: number;
    readonly first: string | null;
    readonly last: string | null;
    readonly figure: AccountFigure | null;
    /** Twelve monthly values ending this month, or null (several commodities, no postings). */
    readonly spark: readonly number[] | null;
    readonly sparkKind: "line" | "bar";
    /** Every posting is an unbalanced virtual one, `(acct)`. */
    readonly virtualOnly: boolean;
    /** Every posting's quantity is exactly 1. */
    readonly allOnes: boolean;
    /** A posting carries a balance assertion or assignment. */
    readonly assertions: boolean;
    /** A posting came from a timedot or timeclock file. */
    readonly timeSource: boolean;
    readonly commodities: readonly string[];
    readonly invoiceTagged: boolean;
    readonly billTagged: boolean;
    /** Two or more postings that sum to zero in every commodity. */
    readonly netZero: boolean;
    /** The effective `closed:` date (own or a parent's), or null. */
    readonly closed: string | null;
    /** Tag names on the last 50 postings, most common first. */
    readonly recentTags: readonly TagCount[];
    /** The first budget line (`~ weekly  (fitness:run)  20 mi`) posting to it, or null. */
    readonly goal: string | null;
    /** The type the name points to in another language, whatever the journal declares, or null. */
    readonly nameHint: NameHint | null;
}

/**
 * A type's word in another language, from GnuCash's translated account
 * charts: `Ingresos` is Spanish for revenue. The engine only names it; the
 * suggestions offer to declare it.
 */
export interface NameHint {
    /** The account the word names: the root (`Ingresos`), or a bank or cash subaccount (`Activo:Caja`). */
    readonly account: string;
    readonly type: TypeCode;
    /** That account's last segment, as written. */
    readonly word: string;
    /** English names of the languages that use the word (`Spanish`, `Portuguese`). */
    readonly languages: readonly string[];
}

/** `GET /api/accounts`: every account the open journal declares, and what it knows of every other. */
export interface AccountListing {
    readonly editable: boolean;
    /** Whether `POST /api/accounts/file` would succeed. */
    readonly canCreateFile: boolean;
    /** The name that button would create. */
    readonly createFileName: string;
    readonly files: readonly AccountFile[];
    /** Empty from an engine older than the redesigned editor. */
    readonly accounts: readonly AccountInfo[];
}

/** `POST /api/accounts/file`: what was created. */
export interface CreatedAccountsFile {
    readonly journalId: string;
    readonly label: string;
    readonly includedAs: string;
    readonly mainJournalId: string;
}

/** One tag, as a save request carries it: `account_api::WireTag`. */
export interface SaveAccountTag {
    name: string;
    value: string;
}

/**
 * One change to one `account` line, tagged by `kind`.
 *
 * `delete` only removes the chart-of-accounts entry. It does not touch any
 * posting that still names the account.
 */
export type SaveAccountEdit =
    | {kind: "replace"; index: number; tags: SaveAccountTag[]; note: string}
    | {kind: "declare"; name: string; tags: SaveAccountTag[]; note: string}
    | {kind: "delete"; index: number};

/**
 * `PUT /api/accounts/{*journalId}`. Omission is not a delete: naming one
 * line changes one line, and an empty `edits` writes nothing.
 */
export interface SaveAccountsBody {
    revision: string;
    edits: SaveAccountEdit[];
}

/** One file's part of a save that spans several. */
export interface SaveFileEdits extends SaveAccountsBody {
    journalId: string;
}

/** `PUT /api/accounts`: one save across several files, all or nothing. */
export interface SaveManyBody {
    files: SaveFileEdits[];
}

/** `POST /api/accounts/rename`'s request. */
export interface RenameRequest {
    from: string;
    to: string;
    /** False: preview only. True: write, if the journal is still at `base`. */
    apply: boolean;
    base?: string;
}

/** One file a rename changes. */
export interface RenameFile {
    readonly journalId: string;
    readonly label: string;
    readonly changes: number;
}

/** What a rename would do (a preview), or did. */
export interface RenamePreview {
    readonly from: string;
    readonly to: string;
    readonly transactions: number;
    readonly postings: number;
    /** Declarations renamed in place or removed. */
    readonly declarations: number;
    /** Declarations added for the new name. */
    readonly added: number;
    readonly files: readonly RenameFile[];
    /** Budget (`~`) and automatic (`=`) rule postings that still name the old account. */
    readonly leftBehind: number;
    /** The new name, or something under it, already exists. */
    readonly merge: boolean;
    /** Tags a merge carries onto the target's declaration (`account: name: value`). */
    readonly carriedTags: readonly string[];
    /** Comment text of a merged declaration too long to carry, and indented comments hledger ignored under it: they go with it. */
    readonly droppedComments: readonly string[];
    /** Said, not refused: e.g. a merged declaration kept because it has `alias` lines under it. One sentence each. */
    readonly warnings: readonly string[];
    /** Files outside the journal's folder the rename writes through to. */
    readonly outsideFiles: readonly string[];
    /** Echo it back to apply: the journal as the preview read it. */
    readonly base: string;
}
