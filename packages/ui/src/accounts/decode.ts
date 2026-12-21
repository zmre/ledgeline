// Decoders for the accounts editor's routes (`account_api.rs`). Each checks
// one response's shape and throws `ApiShapeError` naming where it was wrong.
// Shared, so Ledgeline and Reporter read the same wire the same way.

import {ApiShapeError} from "#ui/api/client.js";
import {arr, num, obj, str, type Raw} from "#ui/api/decode.js";
import type {
    AccountEntry,
    AccountFile,
    AccountInfo,
    AccountListing,
    AccountTag,
    CreatedAccountsFile,
    NameHint,
    RenamePreview,
    TagCount,
    TypeCode,
    TypeSource,
} from "./types";

const TYPE_CODES: readonly TypeCode[] = ["A", "L", "E", "R", "X", "C", "G", "V"];
const TYPE_SOURCES: readonly TypeSource[] = ["own", "inherited", "name", "children", "none"];

function optStr(raw: unknown, context: string): string | null {
    return raw === undefined || raw === null ? null : str(raw, context);
}

function flag(raw: unknown): boolean {
    return raw === true;
}

function frozen<T>(items: T[]): readonly T[] {
    return Object.freeze(items);
}

function decodeTag(raw: unknown, context: string): AccountTag {
    const tag = obj(raw, context);
    return Object.freeze({name: str(tag.name, `${context} name`), value: str(tag.value, `${context} value`)});
}

function decodeEntry(raw: unknown, context: string): AccountEntry {
    const entry = obj(raw, context);
    return Object.freeze({
        journalId: str(entry.journalId, `${context} journalId`),
        index: num(entry.index, `${context} index`),
        line: num(entry.line, `${context} line`),
        name: str(entry.name, `${context} name`),
        tags: frozen(arr(entry.tags ?? [], `${context} tags`).map((tag, i) => decodeTag(tag, `${context} tags[${i}]`))),
        note: str(entry.note, `${context} note`),
        repeat: flag(entry.repeat),
    });
}

/** One file's declarations. */
export function decodeAccountFile(raw: unknown, context = "account file"): AccountFile {
    const file = obj(raw, context);
    return Object.freeze({
        journalId: str(file.journalId, `${context} journalId`),
        label: str(file.label, `${context} label`),
        revision: str(file.revision, `${context} revision`),
        writable: flag(file.writable),
        accounts: frozen(arr(file.accounts ?? [], `${context} accounts`).map((entry, i) => decodeEntry(entry, `${context} accounts[${i}]`))),
    });
}

function decodeTagCount(raw: unknown, context: string): TagCount {
    const count = obj(raw, context);
    return Object.freeze({name: str(count.name, `${context} name`), count: num(count.count, `${context} count`)});
}

function decodeInfo(raw: unknown, context: string): AccountInfo {
    const info: Raw = obj(raw, context);
    // What the engine KNOWS of an account is only shown (a type badge, where
    // it came from); declarations, which a save writes, are the entries'
    // tags. So a type or source from a newer engine reads as unknown, with a
    // warning, rather than failing the whole Accounts screen.
    let type = info.type === null || info.type === undefined ? null : str(info.type, `${context} type`);
    if (type !== null && !TYPE_CODES.includes(type as TypeCode)) {
        console.warn(`[decode] ${context}: unknown type ${JSON.stringify(type)}, shown as untyped`);
        type = null;
    }
    let source = str(info.typeSource ?? "none", `${context} typeSource`);
    if (!TYPE_SOURCES.includes(source as TypeSource)) {
        console.warn(`[decode] ${context}: unknown typeSource ${JSON.stringify(source)}, shown as "none"`);
        source = "none";
    }
    const figure = info.figure === null || info.figure === undefined ? null : obj(info.figure, `${context} figure`);
    const spark = info.spark === null || info.spark === undefined ? null : arr(info.spark, `${context} spark`).map((v, i) => num(v, `${context} spark[${i}]`));
    return Object.freeze({
        name: str(info.name, `${context} name`),
        type: type as TypeCode | null,
        typeSource: source as TypeSource,
        typeFrom: optStr(info.typeFrom, `${context} typeFrom`),
        postings: num(info.postings ?? 0, `${context} postings`),
        first: optStr(info.first, `${context} first`),
        last: optStr(info.last, `${context} last`),
        figure:
            figure === null ? null : Object.freeze({label: str(figure.label, `${context} figure label`), value: str(figure.value, `${context} figure value`)}),
        spark: spark === null ? null : frozen(spark),
        sparkKind: info.sparkKind === "line" ? "line" : "bar",
        virtualOnly: flag(info.virtualOnly),
        allOnes: flag(info.allOnes),
        assertions: flag(info.assertions),
        timeSource: flag(info.timeSource),
        commodities: frozen(arr(info.commodities ?? [], `${context} commodities`).map((c, i) => str(c, `${context} commodities[${i}]`))),
        invoiceTagged: flag(info.invoiceTagged),
        billTagged: flag(info.billTagged),
        netZero: flag(info.netZero),
        closed: optStr(info.closed, `${context} closed`),
        recentTags: frozen(arr(info.recentTags ?? [], `${context} recentTags`).map((t, i) => decodeTagCount(t, `${context} recentTags[${i}]`))),
        goal: optStr(info.goal, `${context} goal`),
        nameHint: decodeNameHint(info.nameHint, `${context} nameHint`),
    });
}

/** A hint is advice, so one this editor can't read (an unknown type from a newer engine) is dropped with a warning. */
function decodeNameHint(raw: unknown, context: string): NameHint | null {
    if (raw === null || raw === undefined) return null;
    const hint = obj(raw, context);
    const type = str(hint.type, `${context} type`);
    if (!TYPE_CODES.includes(type as TypeCode)) {
        console.warn(`[decode] ${context}: unknown type ${JSON.stringify(type)}, hint dropped`);
        return null;
    }
    return Object.freeze({
        account: str(hint.account, `${context} account`),
        type: type as TypeCode,
        word: str(hint.word, `${context} word`),
        languages: frozen(arr(hint.languages ?? [], `${context} languages`).map((l, i) => str(l, `${context} languages[${i}]`))),
    });
}

/** `GET /api/accounts` → every declaration, plus what the engine knows of every account. */
export function decodeAccountListing(raw: unknown): AccountListing {
    const listing = raw as Raw | null;
    if (typeof listing !== "object" || listing === null || !Array.isArray(listing.files)) {
        throw new ApiShapeError("account listing: expected a files array");
    }
    return Object.freeze({
        editable: flag(listing.editable),
        canCreateFile: flag(listing.canCreateFile),
        createFileName: str(listing.createFileName, "account listing createFileName"),
        files: frozen(listing.files.map((file, i) => decodeAccountFile(file, `account listing files[${i}]`))),
        accounts: frozen(arr(listing.accounts ?? [], "account listing accounts").map((info, i) => decodeInfo(info, `account listing accounts[${i}]`))),
    });
}

/** `PUT /api/accounts/{*id}` → the file it just wrote, at its new revision. */
export function decodeAccountFileResponse(raw: unknown): AccountFile {
    return decodeAccountFile(raw, "account save");
}

/** `PUT /api/accounts` → every file the save wrote (or left alone), at its revision. */
export function decodeAccountFilesResponse(raw: unknown): readonly AccountFile[] {
    const body = obj(raw, "account save");
    return frozen(arr(body.files, "account save files").map((file, i) => decodeAccountFile(file, `account save files[${i}]`)));
}

/** `POST /api/accounts/file` → the file it created and the include it wrote. */
export function decodeCreatedAccountsFile(raw: unknown): CreatedAccountsFile {
    const created = obj(raw, "accounts file");
    return Object.freeze({
        journalId: str(created.journalId, "accounts file journalId"),
        label: str(created.label, "accounts file label"),
        includedAs: str(created.includedAs, "accounts file includedAs"),
        mainJournalId: str(created.mainJournalId, "accounts file mainJournalId"),
    });
}

/** `POST /api/accounts/rename` → what the rename would do, or did. */
export function decodeRenamePreview(raw: unknown): RenamePreview {
    const body = obj(raw, "rename");
    return Object.freeze({
        from: str(body.from, "rename from"),
        to: str(body.to, "rename to"),
        transactions: num(body.transactions, "rename transactions"),
        postings: num(body.postings, "rename postings"),
        declarations: num(body.declarations, "rename declarations"),
        added: num(body.added ?? 0, "rename added"),
        files: frozen(
            arr(body.files, "rename files").map((raw, i) => {
                const file = obj(raw, `rename files[${i}]`);
                return Object.freeze({
                    journalId: str(file.journalId, `rename files[${i}] journalId`),
                    label: str(file.label, `rename files[${i}] label`),
                    changes: num(file.changes, `rename files[${i}] changes`),
                });
            })
        ),
        leftBehind: num(body.leftBehind ?? 0, "rename leftBehind"),
        merge: flag(body.merge),
        carriedTags: frozen(arr(body.carriedTags ?? [], "rename carriedTags").map((t, i) => str(t, `rename carriedTags[${i}]`))),
        droppedComments: frozen(arr(body.droppedComments ?? [], "rename droppedComments").map((t, i) => str(t, `rename droppedComments[${i}]`))),
        warnings: frozen(arr(body.warnings ?? [], "rename warnings").map((t, i) => str(t, `rename warnings[${i}]`))),
        outsideFiles: frozen(arr(body.outsideFiles ?? [], "rename outsideFiles").map((f, i) => str(f, `rename outsideFiles[${i}]`))),
        base: str(body.base, "rename base"),
    });
}
