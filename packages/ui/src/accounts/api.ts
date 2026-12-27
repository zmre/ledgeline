// What the accounts editor needs from its host app: the writes, already
// decoded, and the few things that differ between Ledgeline and Reporter.
// Each app supplies its own (Ledgeline's is `web/src/lib/accounts/accountsStore.svelte.ts`);
// tests hand in a fake, so nothing in this folder knows which engine client
// it is talking to. The same split `#ui/assistant/api.ts` makes.

import type {KeyGroup} from "#ui/keys/types.js";
import type {AccountFile, CreatedAccountsFile, RenamePreview, RenameRequest, SaveAccountsBody, SaveManyBody} from "./types";

/** Why a write did not land. `conflict`: a file moved under the editor (409). */
export interface AccountsFailure {
    readonly message: string;
    readonly conflict: boolean;
}

export type Outcome<T> = {readonly ok: true; readonly value: T} | {readonly ok: false; readonly failure: AccountsFailure};

/** The engine routes the editor writes through. */
export interface AccountsApi {
    /** `PUT /api/accounts/{*journalId}`: one file. */
    saveFile(journalId: string, body: SaveAccountsBody): Promise<Outcome<AccountFile>>;
    /** `PUT /api/accounts`: several files, all or nothing. */
    saveFiles(body: SaveManyBody): Promise<Outcome<readonly AccountFile[]>>;
    /** `POST /api/accounts/rename`: preview, or apply against a preview's base. */
    rename(request: RenameRequest): Promise<Outcome<RenamePreview>>;
    /** `POST /api/accounts/file`: create the accounts file and include it. */
    createFile(): Promise<Outcome<CreatedAccountsFile>>;
}

/** A bank link on an account (Ledgeline's bank sync). Read-only here. */
export interface BankLink {
    readonly provider: string;
    readonly label: string;
    /** "2 h ago", or empty. */
    readonly last: string;
}

/** Which app hosts the editor. Decides the Tracking section and the tracker suggestions. */
export type AccountsApp = "ledgeline" | "reporter";

/** Everything host-specific, in one prop. */
export interface AccountsEditorConfig {
    readonly app: AccountsApp;
    /** The `?` sheet section the editor's keys are listed under. */
    readonly keyGroup: KeyGroup;
    /** The client's local date, YYYY-MM-DD. */
    readonly today: string;
    /** Dismissed suggestion keys (`S4 assets:receivable:alder-co`), kept per ledger by the host. */
    readonly dismissed: readonly string[];
    onDismiss(key: string): void;
    /** Ledgeline only: the account's bank link, if it has one. */
    bankLink?(account: string): BankLink | null;
    /** Where bank links are set up, for the line under one ("Imports → Bank sync"). */
    readonly bankLinkWhere?: string;
    /** Open a file at a line in the host's journal view (`o`). Absent: the key is off. */
    openFile?(journalId: string, line: number): void;
    /** Where a tracker's goal is edited, and how to go there (Reporter: Track; Ledgeline: Budget). */
    readonly goalLink?: {readonly label: string; run(account: string): void};
    /** Told whenever the editor starts or stops holding unsaved edits. */
    onDirtyChange?(dirty: boolean): void;
    /** Re-read the listing (after a conflict, a create, or a save). */
    reload(): void;
    /** Copy text to the clipboard. Defaults to `navigator.clipboard`. */
    copy?(text: string): Promise<void>;
}
