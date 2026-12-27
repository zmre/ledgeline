// The tracker detail over slow and failed reads.
import {render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {deferred} from "#ui/testing/deferred.js";
import {resetActions} from "#lib/keys/registry.svelte.js";
import * as api from "../api.js";
import {track} from "../store.svelte.js";
import type {Detail, Interval} from "../types.js";
import TrackerDetail from "./TrackerDetail.svelte";

vi.mock("../api.js", () => ({fetchDetail: vi.fn(), fetchTrackers: vi.fn(), setGoal: vi.fn()}));

const detail = (title: string): Detail =>
    ({
        name: "run",
        tracker: {journal: "main.journal", account: "habits:run", leaf: "run", kind: "check", unit: null, source: "declared", chips: [], goals: [], entries: 3},
        blocks: [{id: title, title, error: null, svg: null, html: null}],
        entries: [],
        notice: null,
    }) as unknown as Detail;

const props = (interval: Interval) => ({journal: "main.journal", account: "habits:run", interval, onInterval: vi.fn(), onBack: vi.fn()});
const titles = () => screen.queryAllByTestId("detail-block").map((b) => b.dataset.title);

beforeEach(() => {
    vi.mocked(api.fetchDetail).mockReset();
    track.today = () => "2026-12-08";
});
afterEach(() => resetActions());

describe("tracker detail", () => {
    it("draws the interval asked for last, however late an older answer lands", async () => {
        const year = deferred<Detail>();
        const week = deferred<Detail>();
        vi.mocked(api.fetchDetail).mockReturnValueOnce(year.promise).mockReturnValueOnce(week.promise);
        const {rerender} = render(TrackerDetail, props("Y"));
        await rerender({interval: "W"});
        week.resolve(detail("By week"));
        await week.promise;
        year.resolve(detail("By year"));
        await year.promise;
        await tick();
        expect(titles()).toEqual(["By week"]);
    });
});
