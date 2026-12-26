// Reporter's own messages with its iOS app, beside the shared bridge
// (apple/ios/Reporter: `ReporterShell.receive`, `ReporterDeskView`).
import {postNative} from "#ui/native/detect.js";

/** Open the app's log sheet, on a favourite's digit or not. False outside the app: the caller opens the page's own. */
export const openLogSheet = (slot: number | null): boolean => postNative({type: "app", name: "log", ...(slot === null ? {} : {slot})});

/** The report on screen, for the icon's quick action. */
export const publishReport = (path: string, title: string): boolean => postNative({type: "app", name: "report", path, title});

/** Open the app's Apple Health sheet. */
export const openHealth = (): boolean => postNative({type: "app", name: "health"});

/** The app asks for full entry (`detail.slot`: a template's favourite). */
export const FULL_ENTRY_EVENT = "ledgeline-reporter:full-entry";

/** The favourite a full-entry event names, or null. */
export function fullEntrySlot(detail: unknown): number | null {
    if (typeof detail !== "object" || detail === null || !("slot" in detail)) return null;
    return typeof detail.slot === "number" && Number.isInteger(detail.slot) && detail.slot >= 0 && detail.slot <= 9 ? detail.slot : null;
}
