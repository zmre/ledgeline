// `createResource` as the browser runs it. `resource.test.ts` runs in the
// `unit` project, which compiles for the server, where `$state` makes no
// proxies; what is checked here only exists in the client build.

import {describe, expect, it} from "vitest";
import {createResource} from "./resource.svelte";

describe("UNIT createResource — client build", () => {
    it("hands back the very query and payload it was given, so a caller can compare them", async () => {
        const payload = {rows: [{amount: 1}]};
        const query = {stageId: "s1"};
        const resource = createResource<{stageId: string}, typeof payload>(() => Promise.resolve(payload));

        await resource.load("http://engine.test", query);

        expect(resource.query === query).toBe(true);
        expect(resource.value === payload).toBe(true);
        expect(resource.value?.rows[0] === payload.rows[0]).toBe(true);
    });
});
