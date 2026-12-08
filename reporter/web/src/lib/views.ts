// The report views (plan 57 §1): the view switcher cycles them in memory.
import {VIEWS, type View} from "./types.js";

export function nextView(view: View): View {
    return VIEWS[(VIEWS.indexOf(view) + 1) % VIEWS.length];
}

export const VIEW_LABELS: Record<View, string> = {document: "Document", dashboard: "Dashboard", slides: "Slides"};
