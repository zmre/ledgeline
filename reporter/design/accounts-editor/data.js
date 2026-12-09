// An invented book for the accounts-editor mockups. Every name, amount and
// date here is made up; shapes follow the repo's fixtures (sample.journal,
// reporter test fixtures), never a real journal.
//
// own:       the account's own tags, in file order ([name, value])
// inherited: tags it gets from a declared parent ([name, value, from])
// type:      the effective type and where it comes from
// tracker:   the effective tracker kind and where it comes from
"use strict";

window.BOOK = {
    files: ["main.journal", "accounts.journal", "track.journal", "time/2026.timedot"],
    accounts: [
        {name: "assets", decl: ["accounts.journal", 3], own: [["type", "A"]], type: ["A", "own"], stat: {postings: 0}},
        {name: "assets:bank", decl: null, virtualParent: true, type: ["A", "inherited", "assets"], stat: {postings: 0}},
        {
            name: "assets:bank:checking",
            decl: ["accounts.journal", 5],
            own: [["type", "C"], ["bsgroup", "Cash and cash equivalents"]],
            note: "opened 2019",
            type: ["C", "own"],
            stat: {postings: 1284, first: "2019-03-02", last: "2026-12-05", value: "$8,412.37", label: "Balance", spark: [6.1, 7.4, 5.2, 8.8, 7.9, 9.6, 6.7, 7.2, 8.1, 9.4, 7.7, 8.4], sparkKind: "line"},
            sync: {provider: "SimpleFIN", label: "First Harbor Checking ••4821", last: "2 h ago"},
        },
        {
            name: "assets:bank:savings",
            decl: ["accounts.journal", 6],
            own: [["type", "C"], ["bsgroup", "Cash and cash equivalents"]],
            type: ["C", "own"],
            stat: {postings: 61, first: "2019-03-02", last: "2026-11-30", value: "$24,000.00", label: "Balance"},
        },
        {name: "assets:broker", decl: null, virtualParent: true, type: ["A", "inherited", "assets"], stat: {postings: 0}},
        {
            name: "assets:broker:vti",
            decl: ["accounts.journal", 9],
            own: [["type", "A"], ["holdings", "stock"], ["valuation", "market"], ["yahoo", "VTI"], ["lots", "FIFO"], ["qif", "Invst"]],
            note: "bought through work",
            type: ["A", "own"],
            stat: {postings: 96, first: "2021-01-15", last: "2026-11-28", value: "$41,906.12", label: "Market value", spark: [30, 31, 33, 32, 35, 36, 34, 37, 39, 38, 40, 41.9], sparkKind: "line"},
        },
        {
            name: "assets:receivable",
            decl: ["accounts.journal", 12],
            own: [["type", "A"], ["bsterm", "current"]],
            type: ["A", "own"],
            stat: {postings: 0, value: "$6,250.00", label: "Balance (with subaccounts)"},
        },
        {
            name: "assets:receivable:alder-co",
            decl: ["accounts.journal", 13],
            own: [],
            inherited: [["type", "A", "assets:receivable"], ["bsterm", "current", "assets:receivable"]],
            type: ["A", "inherited", "assets:receivable"],
            stat: {postings: 38, first: "2025-02-03", last: "2026-12-01", value: "$3,400.00", label: "Owed to you", spark: [1.2, 2.4, 0.8, 3.1, 2.2, 1.6, 3.8, 2.9, 1.4, 2.6, 4.1, 3.4], sparkKind: "line"},
        },
        {name: "assets:receivable:birchwood", decl: ["accounts.journal", 14], own: [], type: ["A", "inherited", "assets:receivable"], stat: {postings: 22, value: "$1,850.00", label: "Owed to you"}},
        {name: "assets:receivable:cobalt-labs", decl: ["accounts.journal", 15], own: [], type: ["A", "inherited", "assets:receivable"], stat: {postings: 9, value: "$1,000.00", label: "Owed to you"}},
        {name: "liabilities", decl: ["accounts.journal", 18], own: [["type", "L"]], type: ["L", "own"], stat: {postings: 0}},
        {name: "liabilities:cc", decl: null, virtualParent: true, type: ["L", "inherited", "liabilities"], stat: {postings: 0}},
        {name: "liabilities:cc:visa", decl: ["accounts.journal", 19], own: [["type", "L"], ["bsgroup", "Credit cards"]], type: ["L", "own"], stat: {postings: 742, value: "−$1,214.55", label: "Balance"}},
        {name: "equity", decl: null, virtualParent: true, type: ["E", "name"], stat: {postings: 0}},
        {name: "equity:opening", decl: ["accounts.journal", 22], own: [["type", "E"]], type: ["E", "own"], stat: {postings: 4, value: "−$18,000.00", label: "Balance"}},
        {name: "equity:transfers", decl: ["accounts.journal", 23], own: [["type", "E"], ["clearing", ""]], type: ["E", "own"], stat: {postings: 212, value: "$0.00", label: "Balance"}},
        {name: "income", decl: null, virtualParent: true, type: ["R", "name"], stat: {postings: 0}},
        {name: "income:consulting", decl: ["accounts.journal", 26], own: [["type", "R"], ["issection", "revenue"]], type: ["R", "own"], stat: {postings: 140, value: "$96,400.00", label: "This year"}},
        {name: "expenses", decl: null, virtualParent: true, type: ["X", "name"], stat: {postings: 0}},
        {name: "expenses:hosting", decl: ["accounts.journal", 30], own: [["type", "X"], ["issection", "opex"]], type: ["X", "own"], stat: {postings: 48, value: "$1,152.00", label: "This year"}},
        {name: "expenses:office", decl: null, virtualParent: true, type: ["X", "name"], stat: {postings: 0}},
        {name: "expenses:office:supplies", decl: null, own: [], type: ["X", "name"], stat: {postings: 31, value: "$412.80", label: "This year"}},
        {
            name: "expenses:software",
            decl: ["accounts.journal", 31],
            own: [],
            type: ["X", "name"],
            stat: {postings: 148, first: "2023-02-14", last: "2026-11-30", value: "$2,184.00", label: "This year", spark: [140, 182, 182, 160, 198, 182, 214, 182, 182, 230, 182, 150], sparkKind: "bar"},
        },
        {name: "expenses:travel", decl: null, own: [], type: ["X", "name"], stat: {postings: 17, value: "$3,906.40", label: "This year"}},
        {name: "fitness", decl: null, virtualParent: true, type: [null, "none"], stat: {postings: 0}},
        {
            name: "fitness:run",
            decl: ["track.journal", 4],
            own: [["track", "sum"], ["unit", "mi"], ["better", "up"], ["tags", "type route"]],
            type: [null, "none"],
            tracker: ["sum", "tag"],
            stat: {postings: 212, first: "2025-01-04", last: "2026-12-06", value: "42.6 mi", label: "This month", spark: [8.2, 11.4, 0, 9.1, 12.6, 10.2, 6.4, 13.1, 9.8, 12.2, 10.9, 14.3], sparkKind: "bar"},
            goal: "~ weekly  (fitness:run)  20 mi",
        },
        {name: "fitness:bike", decl: ["track.journal", 5], own: [["track", "sum"], ["unit", "mi"]], type: [null, "none"], tracker: ["sum", "tag"], stat: {postings: 40, value: "61.0 mi", label: "This month"}},
        {name: "body", decl: null, virtualParent: true, type: [null, "none"], stat: {postings: 0}},
        {name: "body:weight", decl: ["track.journal", 7], own: [["track", "level"], ["unit", "lb"], ["better", "down"], ["target", "175"]], type: [null, "none"], tracker: ["level", "tag"], stat: {postings: 155, value: "181.4 lb", label: "Level"}},
        {name: "habits", decl: null, virtualParent: true, type: [null, "none"], stat: {postings: 0}},
        {
            name: "habits:meditate",
            decl: null,
            own: [],
            type: [null, "none"],
            tracker: ["check", "inferred", "64 virtual postings, every one of them 1"],
            stat: {postings: 64, first: "2026-08-11", last: "2026-12-06", value: "12 days", label: "Streak", spark: [1, 1, 0, 1, 1, 1, 1, 0, 1, 1, 1, 1, 1, 1], sparkKind: "dots"},
        },
        {name: "habits:read", decl: ["track.journal", 9], own: [["track", "duration"], ["file", "time/2026.timedot"]], type: [null, "none"], tracker: ["duration", "tag"], stat: {postings: 88, value: "9.5 h", label: "This month"}},
        {name: "mood", decl: ["track.journal", 11], own: [["track", "score"], ["unit", "pts"], ["scale", "1-5"]], type: [null, "none"], tracker: ["score", "tag"], stat: {postings: 120, value: "3.8 pts", label: "Mean, this month"}},
    ],
};

// Suggestions as the engine would compute them for this book. Each names
// the rule it comes from (README "Suggestion rules").
window.SUGGESTIONS = {
    "expenses:software": [
        {
            rule: "S1",
            tag: "type",
            value: "X",
            title: "Set the type to Expense",
            reason: "Right now reports guess Expense from the name “expenses”. Nothing declares it, so renaming the root, or a non-English chart (“gastos”), would drop this account from the P&L without a word.",
            apply: "a",
        },
        {
            rule: "S8",
            tag: "issection",
            value: "opex",
            title: "Put it under Operating expenses",
            reason: "expenses:hosting, your other declared expense, uses issection: opex. Match it so both land in the same box of the income statement.",
            apply: "a",
        },
    ],
    "assets:receivable:alder-co": [
        {
            rule: "S4",
            tag: "kpi",
            value: "receivable",
            target: "assets:receivable",
            title: "Mark assets:receivable as a receivable",
            reason: "Aging and customer balances look for kpi: receivable, or a last segment named “receivable”. This account ends in “alder-co”, so its invoices are missing from Who owes you. Setting it on the parent covers all three customer accounts.",
            apply: "a",
        },
    ],
    "assets:bank:checking": [],
    "habits:meditate": [
        {
            rule: "T1",
            tag: "track",
            value: "check",
            title: "Save as a tracker",
            reason: "Writes track: check, so Track shows it with streaks and a calendar. Today it's only a guess from 64 postings that are all 1; one entry of 2 would change the guess to sum.",
            apply: "T",
            primary: true,
        },
    ],
    "fitness:run": [
        {
            rule: "T4",
            tag: "tags",
            value: "type route shoes",
            title: "Also show “shoes” when logging",
            reason: "31 of your recent runs carry a shoes: tag. Adding it to tags: puts it beside type and route as a chip in quick log.",
            apply: "a",
        },
    ],
    "assets:broker:vti": [],
};

// What the user has changed in the form so far, per scenario (the "unsaved"
// state the directive preview diffs against).
window.SCENARIOS = {
    software: {
        label: "Money account, type missing",
        account: "expenses:software",
        open: ["basics"],
        edits: {},
    },
    receivable: {
        label: "Customer receivable",
        account: "assets:receivable:alder-co",
        open: ["basics", "money"],
        edits: {set: {name: "Alder & Co."}},
    },
    checking: {
        label: "Bank account (cash)",
        account: "assets:bank:checking",
        open: ["basics", "money"],
        edits: {set: {bsterm: "current"}},
    },
    run: {
        label: "Tracker: fitness:run",
        account: "fitness:run",
        open: ["basics", "tracking"],
        edits: {},
    },
    meditate: {
        label: "Inferred tracker, untagged",
        account: "habits:meditate",
        open: ["basics", "tracking"],
        edits: {},
    },
    advanced: {
        label: "Advanced: raw tags, directive",
        account: "assets:broker:vti",
        open: ["basics", "advanced"],
        edits: {set: {valuation: "cost"}},
    },
    bulk: {
        label: "Bulk: tag four accounts",
        bulk: ["expenses:hosting", "expenses:office:supplies", "expenses:software", "expenses:travel"],
        set: ["issection", "opex"],
    },
};
