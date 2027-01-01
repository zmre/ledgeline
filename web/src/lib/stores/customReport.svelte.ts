// The Custom tab's data: `GET /api/custom-report`, the chosen block of a
// Reporter report as the engine draws it for a width. The stale-response and
// payload-tagging behaviour is `createResource`'s (resource.svelte.ts).

import {LedgelineApi} from "#lib/api/native.js";
import {decodeCustomReport, type CustomReport} from "#lib/reports/ui/custom/customReport.js";
import {createResource} from "./resource.svelte";

export interface CustomReportQuery {
    /** How wide to draw the chart, in px. */
    readonly width: number;
}

/** `load(serverUrl, query)`. */
export const customReport = createResource<CustomReportQuery, CustomReport>(async (serverUrl, {width}) =>
    decodeCustomReport(await new LedgelineApi(serverUrl).customReport(width))
);
