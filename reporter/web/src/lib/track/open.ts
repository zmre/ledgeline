// Going to a tracker's detail from anywhere (`⌘P`, plan 58 C).
import {goto} from "$app/navigation";
import {resolve} from "$app/paths";

/** Show `account`'s detail (of `journal`) in Metrics. */
export function openTracker(journal: string, account: string): void {
    const query = new URLSearchParams({journal, tracker: account, interval: "W"}).toString();
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- the path is resolve()d; only the query is added
    void goto(`${resolve("/track")}?${query}`);
}
