// A staged proposal as the engine sends it (plan 49 WP6), for the tests.

import type {ProposalItem} from "../transcript";
import type {WireProposal} from "../types";

export const DIFF = `--- a/main.journal
+++ b/main.journal
@@ -1,3 +1,5 @@
 2026-03-01 Apple
-    expenses:apple    $41.97
+    expenses:icloud   $2.99
+    expenses:apps     $38.98
     liabilities:card
`;

export function proposalBody(overrides: Partial<WireProposal> = {}): WireProposal {
    return {
        id: "p1",
        title: "Split the Apple charge",
        rationale: "The receipt lists iCloud and an app.",
        edits: ["Edit #12 2026-03-01 Apple (1 changes)", "Declare account expenses:icloud", "Declare account expenses:apps"],
        selection: [0, 1, 2],
        state: {state: "pending"},
        approvable: true,
        files: [{id: "main.journal", diff: DIFF}],
        checks: [
            {name: "journal parses", ok: true, detail: "", declared: false, note: false},
            {name: "hledger check", ok: null, detail: "hledger isn't available", declared: false, note: false},
            {name: "balance unchanged: liabilities:card", ok: true, detail: "", declared: true, note: false},
        ],
        includeChanges: [],
        ...overrides,
    };
}

export function proposalItem(overrides: Partial<ProposalItem> = {}): ProposalItem {
    return {
        key: "s1-7",
        kind: "proposal",
        sessionId: "s1",
        proposalId: "p1",
        title: "Split the Apple charge",
        approvable: true,
        files: 1,
        failed: [],
        state: {state: "pending"},
        revision: 7,
        ...overrides,
    };
}
