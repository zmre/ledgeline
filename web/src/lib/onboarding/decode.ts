// File → New wizard: decoders for the `/api/new-ledger*`
// bodies. Kept beside the wizard rather than in `nativeDecode.ts` because no
// other screen reads them; same conventions (throw `ApiShapeError`, freeze).

import {ApiShapeError} from "#lib/api/client.js";
import {bool, str} from "#lib/api/journalViewDecode.js";
import {decodeAnswer, decodeStatus, type Answer} from "#ui/lockedBooks/lockedBooks.js";
import type {AccountTag, CreatedLedger, NewLedgerStatus, Picked, PickedFolder, TemplateAccount} from "./types";

function object(raw: unknown, context: string): Record<string, unknown> {
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an object`);
    return raw as Record<string, unknown>;
}

function array(raw: unknown, context: string): unknown[] {
    if (!Array.isArray(raw)) throw new ApiShapeError(`${context}: expected an array`);
    return raw;
}

/** `GET /api/new-ledger`. */
export function decodeNewLedgerStatus(raw: unknown): NewLedgerStatus {
    const body = object(raw, "new-ledger status");
    return Object.freeze({
        desktop: bool(body.desktop, "new-ledger desktop"),
        journalOpen: bool(body.journalOpen, "new-ledger journalOpen"),
        protectedFiles: body.protectedFiles === true,
    });
}

function decodeTag(raw: unknown, context: string): AccountTag {
    const tag = object(raw, context);
    return Object.freeze({name: str(tag.name, `${context} name`), value: str(tag.value, `${context} value`)});
}

function decodeAccount(raw: unknown, context: string): TemplateAccount {
    const account = object(raw, context);
    return Object.freeze({
        name: str(account.name, `${context} name`),
        tags: Object.freeze(array(account.tags, `${context} tags`).map((tag, i) => decodeTag(tag, `${context} tags[${i}]`))),
    });
}

/** `GET /api/new-ledger/template` → the chart's accounts, in file order. */
export function decodeTemplate(raw: unknown): readonly TemplateAccount[] {
    const body = object(raw, "new-ledger template");
    return Object.freeze(array(body.accounts, "new-ledger template accounts").map((account, i) => decodeAccount(account, `template accounts[${i}]`)));
}

function decodeFolder(raw: unknown): PickedFolder | null {
    if (raw === null || raw === undefined) return null;
    const folder = object(raw, "new-ledger folder");
    const file = folder.protected === null || folder.protected === undefined ? null : object(folder.protected, "new-ledger protected");
    return Object.freeze({
        id: str(folder.id, "new-ledger folder id"),
        name: str(folder.name, "new-ledger folder name"),
        empty: bool(folder.empty, "new-ledger folder empty"),
        protected:
            file === null
                ? null
                : Object.freeze({
                      name: str(file.name, "new-ledger protected name"),
                      hasPassword: bool(file.hasPassword, "new-ledger protected hasPassword"),
                      top: bool(file.top, "new-ledger protected top"),
                  }),
        problem: typeof folder.problem === "string" ? folder.problem : null,
    });
}

/** `POST /api/new-ledger/folder` → what was picked; neither when cancelled. */
export function decodePicked(raw: unknown): Picked {
    const body = object(raw, "new-ledger folder");
    return Object.freeze({folder: decodeFolder(body.folder), locked: decodeStatus(body.locked)});
}

/** `POST /api/new-ledger/unlock` → how it went, and the folder once it is unlocked. */
export function decodeUnlockedPlace(raw: unknown): Readonly<{answer: Answer; folder: PickedFolder | null}> {
    const answer = decodeAnswer(raw);
    if (answer === null) throw new ApiShapeError("new-ledger unlock: expected an outcome and a status");
    return Object.freeze({answer, folder: decodeFolder(object(raw, "new-ledger unlock").folder)});
}

/** `POST /api/new-ledger` and `/sample` → what was written. */
export function decodeCreatedLedger(raw: unknown): CreatedLedger {
    const body = object(raw, "new ledger");
    return Object.freeze({
        folder: str(body.folder, "new ledger folder"),
        files: Object.freeze(array(body.files, "new ledger files").map((file, i) => str(file, `new ledger files[${i}]`))),
    });
}
