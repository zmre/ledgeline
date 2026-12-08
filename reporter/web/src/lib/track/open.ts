// Going to a tracker's detail from anywhere (`⌘P`, plan 58 C).
import {goTab} from "#lib/nav.js";

/** Show `account`'s detail (of `journal`) on the Metrics tab. */
export function openTracker(journal: string, account: string): void {
    goTab("metrics", {journal, tracker: account, interval: "W"});
}
