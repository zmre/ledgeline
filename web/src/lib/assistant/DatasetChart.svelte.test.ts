// Ledgeline's chart for the shared results view: it mounts for each kind
// `chartData` hands it (the shared results tests use a stand-in chart).

import {render, screen} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import DatasetChart from "./DatasetChart.svelte";

const rows = [
    {x: "Groceries", values: {total: 120}},
    {x: "Rent", values: {total: 900}},
];
const series = [{key: "total", commodity: "$"}];

describe("COMPONENT DatasetChart", () => {
    it.each(["bar", "stacked_bar", "line", "area", "pie", "waterfall"] as const)("draws a %s chart", (kind) => {
        render(DatasetChart, {kind, rows, series});
        expect(screen.getByTestId("dataset-chart").getAttribute("data-kind")).toBe(kind);
    });
});
