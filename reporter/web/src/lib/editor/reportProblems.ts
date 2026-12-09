// The open report's problems for the problems drawer (plan 58 U14, B):
// published with `problems.set("reports", …)`, never drawn as a wall over
// the report. A report without a journal is one entry with a chooser; a
// `/x` journal is one entry with "Make relative"; anything else the server
// found (a bad entry, a refused include) is listed as it is.
import type {Problem} from "../problems.svelte.js";
import type {ReportDetail} from "../types.js";

export interface ReportFixes {
    /** Open the journal chooser. */
    chooseJournals: () => void;
    /** Rewrite `/x` entries relative to the report. */
    makeRelative: () => void;
}

export function reportProblems(detail: ReportDetail, fixes: ReportFixes): Problem[] {
    const out: Problem[] = [];
    if (detail.noJournal === true) {
        out.push({
            id: "no-journal",
            severity: "warning",
            title: "This report has no journal",
            detail: "Its blocks wait for one. Choose the journals it reads; they are written relative to the report.",
            path: detail.path,
            fix: {label: "Choose…", run: fixes.chooseJournals},
        });
    }
    const rooted = detail.rootJournals ?? [];
    if (rooted.length > 0) {
        out.push({
            id: "root-journal",
            severity: "warning",
            title: `journal: ${rooted.join(", ")} depends on the folder Reporter opens`,
            detail: "An entry that starts with / is read from the folder opened, so the report breaks when it is opened from another one. Make it relative to the report.",
            path: detail.path,
            fix: {label: "Make relative", run: fixes.makeRelative},
        });
    }
    detail.problems.forEach((problem, i) => {
        const [first = problem] = problem.split("\n");
        out.push({id: `problem-${i}`, severity: "error", title: first.length > 160 ? `${first.slice(0, 157)}…` : first, detail: problem, path: detail.path});
    });
    detail.warnings.forEach((warning, i) => {
        const [first = warning] = warning.split("\n");
        out.push({id: `warning-${i}`, severity: "warning", title: first.length > 160 ? `${first.slice(0, 157)}…` : first, detail: warning, path: detail.path});
    });
    return out;
}
