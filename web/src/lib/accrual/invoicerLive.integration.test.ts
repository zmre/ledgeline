// INTEGRATION: the Invoices page's "Open Ledgeline Invoicer" wire against a
// live engine (`just test-integration`). That engine is the headless
// `--server`, which has no desktop host: the real bytes decode through the
// SPA's decoder and say "no button", and the open POST is refused without
// starting anything. The desktop and iOS paths are pinned in Rust
// (crates/ledgeline-server/tests/invoicer_endpoints.rs, ledgeline-ffi's
// mobile tests).

import {describe, expect, it} from "vitest";
import {LedgelineApi, NativeApiUnavailableError} from "#lib/api/native.js";
import {decodeInvoicerStatus} from "./invoicer";

const apiUrl = process.env.LEDGELINE_API_URL;

describe.runIf(apiUrl !== undefined && apiUrl !== "")("INTEGRATION live invoicer routes", () => {
    const api = (): LedgelineApi => new LedgelineApi(apiUrl ?? "");

    it("offers nothing from the headless server", async () => {
        expect(decodeInvoicerStatus(await api().invoicerStatus())).toEqual({canOpen: false, link: null});
    });

    it("refuses to open the Invoicer without the desktop app", async () => {
        await expect(api().openInvoicer()).rejects.toBeInstanceOf(NativeApiUnavailableError);
    });
});
