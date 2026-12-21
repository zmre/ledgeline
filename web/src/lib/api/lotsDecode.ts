// Decoders for lot tracking's routes: `GET /api/holdings/lots`
// and `GET /api/lots/status`. Strict, like every decoder here: a renamed
// field throws rather than rendering an empty view.

import type {HeldLot, HoldingsLots, LotsStatus, RealisedGain, TrackedCommodity} from "#lib/holdings/lots.js";
import type {Dec} from "#lib/domain/money.js";
import {ApiShapeError} from "./client";
import {arr, bool, obj, str} from "./journalViewDecode";
import {decodeDec} from "./nativeDecode";

type Raw = Record<string, unknown>;

function optDec(raw: unknown, context: string): Dec | null {
    return raw === null || raw === undefined ? null : decodeDec(raw as never, context);
}

function decodeLot(raw: unknown, context: string): HeldLot {
    const lot = obj(raw, context);
    const price = lot.price === null || lot.price === undefined ? null : obj(lot.price, `${context}.price`);
    let decodedPrice: HeldLot["price"] = null;
    if (price !== null) {
        const source = str(price.source, `${context}.price.source`);
        if (source !== "directive" && source !== "cost") throw new ApiShapeError(`${context}.price: unknown source ${JSON.stringify(source)}`);
        decodedPrice = Object.freeze({qty: decodeDec(price.qty as never, `${context}.price.qty`), date: str(price.date, `${context}.price.date`), source});
    }
    return Object.freeze({
        account: str(lot.account, `${context}.account`),
        lotAccount: str(lot.lotAccount, `${context}.lotAccount`),
        commodity: str(lot.commodity, `${context}.commodity`),
        date: str(lot.date, `${context}.date`),
        label: lot.label === undefined || lot.label === null ? null : str(lot.label, `${context}.label`),
        units: decodeDec(lot.units as never, `${context}.units`),
        unitCost: decodeDec(lot.unitCost as never, `${context}.unitCost`),
        costCommodity: str(lot.costCommodity, `${context}.costCommodity`),
        cost: decodeDec(lot.cost as never, `${context}.cost`),
        realised: optDec(lot.realised, `${context}.realised`),
        currency: str(lot.currency, `${context}.currency`),
        price: decodedPrice,
        value: optDec(lot.value, `${context}.value`),
        basis: optDec(lot.basis, `${context}.basis`),
        unrealised: optDec(lot.unrealised, `${context}.unrealised`),
    });
}

/** `GET /api/holdings/lots` → {@link HoldingsLots}. Strict, like every decoder: a renamed field throws. */
export function decodeHoldingsLots(raw: unknown): HoldingsLots {
    const body = obj(raw, "holdings lots");
    return Object.freeze({
        asOf: str(body.asOf, "holdings lots asOf"),
        base: str(body.base, "holdings lots base"),
        lots: Object.freeze(arr(body.lots, "holdings lots").map((lot, i) => decodeLot(lot, `lot #${i}`))) as HeldLot[],
        realised: Object.freeze(
            arr(body.realised, "holdings lots realised").map((rawGain, i) => {
                const gain: Raw = obj(rawGain, `realised #${i}`);
                return Object.freeze({
                    account: str(gain.account, `realised #${i}.account`),
                    commodity: str(gain.commodity, `realised #${i}.commodity`),
                    gain: decodeDec(gain.gain as never, `realised #${i}.gain`),
                    gainCommodity: str(gain.gainCommodity, `realised #${i}.gainCommodity`),
                });
            })
        ) as RealisedGain[],
    });
}

/** `GET /api/lots/status` → {@link LotsStatus}. */
export function decodeLotsStatus(raw: unknown): LotsStatus {
    const body = obj(raw, "lots status");
    const hledger = body.hledger === undefined || body.hledger === null ? null : obj(body.hledger, "lots status hledger");
    return Object.freeze({
        usesLots: bool(body.usesLots, "lots status usesLots"),
        tracked: Object.freeze(
            arr(body.tracked, "lots status tracked").map((rawTracked, i) => {
                const tracked = obj(rawTracked, `tracked #${i}`);
                return Object.freeze({commodity: str(tracked.commodity, `tracked #${i}.commodity`), method: str(tracked.method, `tracked #${i}.method`)});
            })
        ) as TrackedCommodity[],
        hledger:
            hledger === null
                ? null
                : Object.freeze({
                      version: str(hledger.version, "lots status hledger.version"),
                      readsLots: bool(hledger.readsLots, "lots status hledger.readsLots"),
                  }),
        editable: bool(body.editable, "lots status editable"),
        methods: Object.freeze(arr(body.methods, "lots status methods").map((m, i) => str(m, `method #${i}`))) as string[],
    });
}
