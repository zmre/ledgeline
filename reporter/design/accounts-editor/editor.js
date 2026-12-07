// Renders the accounts-editor mockups from data.js. Plain functions that
// return HTML strings, so the same pieces build layout A (list + side panel)
// and layout B (table with inline sheets). Mockup code: no framework, no
// build, not production.
"use strict";

(function () {
    const BOOK = window.BOOK;
    const SUGGESTIONS = window.SUGGESTIONS;
    const SCENARIOS = window.SCENARIOS;

    // ---------- vocab (mirrors web/src/lib/accounts/model.ts SPECIAL_TAGS) ----------

    const TYPES = {
        A: "Asset", L: "Liability", E: "Equity", R: "Revenue", X: "Expense",
        C: "Cash", G: "Gain", V: "Conversion",
    };
    const MAIN_OF = {C: "A", G: "R", V: "E"};
    const SUBTYPE_OF = {A: ["C", "Cash", "Counts as cash on the cash flow statement and in Insights."],
        R: ["G", "Gain", "Investment gains, kept apart from operating revenue."],
        E: ["V", "Conversion", "Holds the other side of currency or commodity conversions."]};

    const KPI_BY_MAIN = {
        R: [["recurring", "Recurring revenue"], ["usage", "Usage revenue"]],
        X: [["sales-marketing", "Sales & marketing"], ["rnd", "Research & development"], ["ga", "General & administrative"]],
        A: [["receivable", "Receivable"], ["prepaid", "Prepaid expense"]],
        L: [["payable", "Payable"], ["deferred-revenue", "Deferred revenue"]],
        E: [],
    };
    const IS_SECTIONS = [["revenue", "Revenue"], ["cogs", "Cost of revenue (COGS)"], ["opex", "Operating expenses"],
        ["depreciation", "Depreciation & amortization"], ["interest", "Interest"], ["tax", "Taxes"], ["other", "Other (non-operating)"]];
    const CF_SECTIONS = [["operating", "Operating"], ["investing", "Investing"], ["financing", "Financing"], ["cash", "Cash (counts as cash)"]];
    const HOLDINGS = [["stock", "Stocks"], ["other", "Other"], ["none", "None (exclude)"]];
    const VALUATION = [["cost", "Cost (money paid in)"], ["unrealized", "Unrealized gain/loss"], ["depreciation", "Depreciation"],
        ["adjustment", "Adjustment"], ["mark", "Mark"]];

    const TRACK_KINDS = [
        ["sum", "Sum", "Adds up per day, week or month.", "(fitness:run)  3.1 mi"],
        ["level", "Level", "A reading; the latest one is the value.", "(body:weight)  = 181.0 lb"],
        ["check", "Check", "Done or not done, once a day.", "(habits:meditate)  1"],
        ["duration", "Duration", "Time spent, from timedot or timeclock.", "projects:writing  0.75"],
        ["score", "Score", "A rating, averaged per period.", "(mood)  4 pts"],
        ["money", "Money", "Spending, as a normal two-leg transaction.", "expenses:coffee  $4.50"],
    ];

    // The order a save writes tags in: today's special tags (model.ts), then
    // clearing, then the Track tags (plan 57 §6), then the rest in file order.
    const WRITE_ORDER = ["type", "name", "issection", "isgroup", "bsgroup", "bsterm", "cfsection", "cfgroup", "holdings",
        "valuation", "kpi", "clearing", "track", "unit", "better", "target", "scale", "from", "file", "tags"];

    // Which report or feature reads each tag (Advanced → "Read by").
    const READ_BY = {
        type: "every report", name: "statements, Holdings", issection: "income statement", isgroup: "income statement",
        bsgroup: "balance sheet", bsterm: "balance sheet, cash flow", cfsection: "cash flow", cfgroup: "cash flow",
        holdings: "Holdings", valuation: "Holdings, cash flow", kpi: "Insights, recognition, aging", clearing: "Find matches",
        track: "Track", unit: "Track", better: "Track", target: "Track", scale: "Track", from: "Track", file: "Track", tags: "Track",
        yahoo: "price fetch", lots: "lots (hledger 2)", qif: "QIF export",
    };
    const CLOSED = {
        type: Object.keys(TYPES), issection: IS_SECTIONS.map((o) => o[0]), bsterm: ["current", "noncurrent"],
        cfsection: CF_SECTIONS.map((o) => o[0]), holdings: HOLDINGS.map((o) => o[0]), valuation: VALUATION.map((o) => o[0]),
        kpi: Object.values(KPI_BY_MAIN).flat().map((o) => o[0]),
        track: TRACK_KINDS.map((o) => o[0]), better: ["up", "down"],
    };

    // ---------- state ----------

    function readState() {
        const p = new URLSearchParams(location.hash.slice(1));
        return {
            layout: document.body.dataset.layout,
            s: SCENARIOS[p.get("s")] ? p.get("s") : "software",
            app: p.get("app") === "ledgeline" ? "ledgeline" : "reporter",
            t: ["light", "dark"].includes(p.get("t")) ? p.get("t") : "system",
            w: p.get("w") === "narrow" ? "narrow" : "wide",
        };
    }
    function hashFor(state, patch) {
        const next = Object.assign({}, state, patch);
        return "#s=" + next.s + "&app=" + next.app + "&t=" + next.t + "&w=" + next.w;
    }

    // ---------- small helpers ----------

    function esc(s) {
        return String(s ?? "").replace(/[&<>"]/g, (c) => ({"&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;"})[c]);
    }
    const MAC = {mod: "⌘", shift: "⇧", alt: "⌥", ctrl: "⌃", backspace: "⌫", enter: "↩", escape: "Esc", space: "Space"};
    function kbd(keys) {
        // "mod+s" → ⌘S; "g a" → g a (a chord)
        return keys.split(" ").map((step) => {
            const parts = step.split("+");
            const label = parts.map((p) => MAC[p.toLowerCase()] ?? (parts.length > 1 && p.length === 1 ? p.toUpperCase() : p)).join("");
            return `<kbd>${esc(label)}</kbd>`;
        }).join('<span class="kbd-then"></span>');
    }
    function account(acctName, {leafOnly = false} = {}) {
        const cut = acctName.lastIndexOf(":");
        if (leafOnly || cut === -1) return `<span class="acct"><span class="acct-leaf">${esc(acctName.slice(cut + 1))}</span></span>`;
        return `<span class="acct"><span class="acct-parent">${esc(acctName.slice(0, cut + 1))}</span><span class="acct-leaf">${esc(acctName.slice(cut + 1))}</span></span>`;
    }
    function find(name) {
        return BOOK.accounts.find((a) => a.name === name);
    }
    function tagText([k, v]) {
        return v === "" ? `${k}:` : `${k}: ${v}`;
    }
    function ownAfter(acct, edits) {
        const own = (acct.own || []).map((t) => t.slice());
        const set = (edits && edits.set) || {};
        for (const [k, v] of Object.entries(set)) {
            const hit = own.find((t) => t[0] === k);
            if (hit) hit[1] = v; else own.push([k, v]);
        }
        const removed = new Set((edits && edits.remove) || []);
        const kept = own.filter((t) => !removed.has(t[0]));
        const rank = (k) => (WRITE_ORDER.includes(k) ? WRITE_ORDER.indexOf(k) : 100);
        return kept.map((t, i) => [t, i]).sort((a, b) => rank(a[0][0]) - rank(b[0][0]) || a[1] - b[1]).map((x) => x[0]);
    }
    function valueOf(acct, edits, key) {
        const own = ownAfter(acct, edits).find((t) => t[0] === key);
        if (own) return {value: own[1], source: "own"};
        const inh = (acct.inherited || []).find((t) => t[0] === key);
        if (inh) return {value: inh[1], source: "inherited", from: inh[2]};
        return {value: "", source: "none"};
    }
    function dirty(acct, edits) {
        const before = (acct.own || []).map(tagText).join(", ");
        const after = ownAfter(acct, edits).map(tagText).join(", ");
        return before !== after || (edits && edits.note !== undefined && edits.note !== acct.note);
    }

    // ---------- sparkline (12 months; quiet, no axes) ----------

    function spark(values, kind) {
        if (!values || values.length === 0) return "";
        const w = 112, h = 28, pad = 2;
        const max = Math.max(...values), min = kind === "line" ? Math.min(...values) : 0;
        const span = max - min || 1;
        if (kind === "dots") {
            const r = 3.5, gap = (w - 2 * r) / (values.length - 1);
            return `<svg class="spark" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}" role="img" aria-label="Last ${values.length} days: ${values.filter(Boolean).length} done">` +
                values.map((v, i) => `<circle cx="${(r + i * gap).toFixed(1)}" cy="${h / 2}" r="${r}" class="${v ? "dot-on" : "dot-off"}"/>`).join("") + "</svg>";
        }
        if (kind === "bar") {
            const bw = (w - pad * 2) / values.length;
            return `<svg class="spark" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}" role="img" aria-label="Last 12 months">` +
                values.map((v, i) => {
                    const bh = Math.max(1, ((v - min) / span) * (h - pad * 2));
                    const last = i === values.length - 1 ? " bar-last" : "";
                    return `<rect class="bar${last}" x="${(pad + i * bw + 1).toFixed(1)}" y="${(h - pad - bh).toFixed(1)}" width="${(bw - 2).toFixed(1)}" height="${bh.toFixed(1)}" rx="1"/>`;
                }).join("") + "</svg>";
        }
        const step = (w - pad * 2) / (values.length - 1);
        const pts = values.map((v, i) => [pad + i * step, h - pad - ((v - min) / span) * (h - pad * 2)]);
        const d = pts.map((p, i) => (i ? "L" : "M") + p[0].toFixed(1) + " " + p[1].toFixed(1)).join(" ");
        const last = pts[pts.length - 1];
        return `<svg class="spark" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}" role="img" aria-label="Last 12 months">` +
            `<path class="line" d="${d}"/><circle class="line-end" cx="${last[0].toFixed(1)}" cy="${last[1].toFixed(1)}" r="2.5"/></svg>`;
    }

    // ---------- summary header ----------

    function typeChip(acct) {
        const [code, source, from] = acct.type;
        if (code === null) {
            return acct.tracker ? `<span class="chip chip-quiet" title="No type: kept out of the balance sheet and P&amp;L">No money type</span>` : "";
        }
        const label = TYPES[code] + (MAIN_OF[code] ? ` <span class="chip-sub">${TYPES[MAIN_OF[code]]}</span>` : "");
        if (source === "own") return `<span class="chip">${label}</span>`;
        if (source === "inherited") return `<span class="chip">${label}<span class="chip-sub">from ${esc(from)}</span></span>`;
        return `<span class="chip chip-warn">${label}<span class="chip-sub">guessed from the name</span></span>`;
    }
    function trackerChip(acct) {
        if (!acct.tracker) return "";
        const [kind, source] = acct.tracker;
        const name = TRACK_KINDS.find((k) => k[0] === kind)[1];
        if (source === "tag") return `<span class="chip chip-track"><span class="ring" aria-hidden="true"></span>Tracker · ${name}</span>`;
        return `<span class="chip chip-track chip-dashed"><span class="ring" aria-hidden="true"></span>Looks like a ${name.toLowerCase()} tracker<span class="chip-sub">inferred</span></span>`;
    }
    function summary(acct, edits, {compact = false} = {}) {
        const s = acct.stat || {};
        const display = valueOf(acct, edits, "name").value;
        const decl = acct.decl
            ? `<span class="fact"><span class="fact-k">Declared in</span> <a class="file" href="#" title="Open in Journal (o)">${esc(acct.decl[0])}:${acct.decl[1]}</a></span>`
            : `<span class="fact"><span class="fact-k">Not declared</span> <span class="muted">only used in postings</span></span>`;
        return `
<header class="summary${compact ? " summary-compact" : ""}">
  <div class="summary-main">
    <div class="summary-name">
      <h2 class="summary-title">${display ? esc(display) : account(acct.name)}</h2>
      ${display ? `<div class="summary-sub">${account(acct.name)}</div>` : ""}
      <div class="chips">${typeChip(acct)}${trackerChip(acct)}${acct.decl ? "" : `<span class="chip chip-hollow">Not declared</span>`}</div>
    </div>
    ${s.value ? `<div class="figure">
      <div class="figure-label">${esc(s.label)}</div>
      <div class="figure-value">${esc(s.value)}</div>
      ${spark(s.spark, s.sparkKind)}
    </div>` : ""}
  </div>
  <div class="facts">
    <span class="fact"><span class="fact-k">Postings</span> ${s.postings.toLocaleString("en-US")}</span>
    ${s.first ? `<span class="fact"><span class="fact-k">First</span> ${esc(s.first)}</span><span class="fact"><span class="fact-k">Last</span> ${esc(s.last)}</span>` : ""}
    ${decl}
  </div>
</header>`;
    }

    // ---------- suggestions ----------

    function suggestions(acct, state) {
        // Tracker rules (T*) are Reporter-only; Ledgeline shows the money rules (S*).
        const list = (SUGGESTIONS[acct.name] || []).filter((sg) => state.app === "reporter" || sg.rule[0] !== "T");
        if (list.length === 0) return "";
        return `<section class="suggestions" aria-label="Suggestions">
  ${list.map((sg, i) => `
  <div class="suggestion${sg.primary ? " suggestion-primary" : ""}">
    <div class="suggestion-body">
      <div class="suggestion-title">${esc(sg.title)} <code class="tag-code">${esc(tagText([sg.tag, sg.value]))}</code></div>
      <p class="suggestion-reason">${esc(sg.reason)}</p>
      ${sg.target ? `<p class="suggestion-target">Writes to ${account(sg.target)}, inherited here.</p>` : ""}
    </div>
    <div class="suggestion-actions">
      <button type="button" class="btn btn-sm ${sg.primary || i === 0 ? "btn-primary" : ""}">${sg.primary ? esc(sg.title) : "Apply"}${i === 0 || sg.primary ? " " + kbd(sg.apply) : ""}</button>
      <button type="button" class="btn btn-sm btn-ghost">Not now</button>
    </div>
  </div>`).join("")}
</section>`;
    }

    // ---------- fields ----------

    function field({label, tag, help, control, note, wide = false, proposed = false}) {
        return `<div class="field${wide ? " field-wide" : ""}${proposed ? " field-proposed" : ""}">
  <div class="field-head"><span class="field-label">${esc(label)}</span>${tag ? `<code class="field-tag">${esc(tag)}</code>` : ""}${proposed ? `<span class="proposed">proposed</span>` : ""}</div>
  ${control}
  ${help ? `<p class="field-help">${help}</p>` : ""}
  ${note ? `<p class="field-note">${note}</p>` : ""}
</div>`;
    }
    function select(options, v, {ghost = null, none = "Not set"} = {}) {
        const opts = [`<option value="">${esc(ghost ? ghost : none)}</option>`]
            .concat(options.map(([value, label]) => `<option value="${esc(value)}"${value === v.value && v.source === "own" ? " selected" : ""}>${esc(label)}</option>`));
        return `<select class="input${v.source === "inherited" || ghost ? " is-ghost" : ""}">${opts.join("")}</select>`;
    }
    function inheritedNote(v, labelFor) {
        if (v.source !== "inherited") return "";
        return `Inherited from ${account(v.from)}${labelFor ? `: ${esc(labelFor(v.value))}` : ""}. Set it here to override.`;
    }
    function segmented(options, selected, {inferred = null, keys = true, label = ""} = {}) {
        return `<div class="seg" role="radiogroup" aria-label="${esc(label)}">${options.map(([v, text, key]) => {
            const on = v === selected;
            const guess = !on && v === inferred;
            return `<button type="button" role="radio" aria-checked="${on}" class="seg-item${on ? " is-on" : ""}${guess ? " is-guess" : ""}">${esc(text)}${keys && key ? `<span class="seg-key">${esc(key)}</span>` : ""}</button>`;
        }).join("")}</div>`;
    }
    function text(v, {placeholder = "", mono = false, list = null} = {}) {
        const val = v.source === "own" ? v.value : "";
        const ph = v.source === "inherited" ? v.value : placeholder;
        return `<input class="input${mono ? " mono" : ""}${v.source === "inherited" ? " is-ghost" : ""}" value="${esc(val)}" placeholder="${esc(ph)}"${list ? ` list="${list}"` : ""}>`;
    }

    // ---------- sections ----------

    function mainType(acct, edits) {
        const own = valueOf(acct, edits, "type");
        const code = own.value || acct.type[0];
        return code ? MAIN_OF[code] || code : null;
    }

    function basics(acct, edits, state) {
        const t = valueOf(acct, edits, "type");
        const effective = t.value || acct.type[0];
        const main = effective ? MAIN_OF[effective] || effective : null;
        const declared = t.source === "own";
        const segs = [["A", "Asset", "A"], ["L", "Liability", "L"], ["E", "Equity", "E"], ["R", "Revenue", "R"], ["X", "Expense", "X"]];
        let typeHelp;
        if (acct.tracker && !effective) typeHelp = "Leave it unset for a tracker. Without a type it stays out of the balance sheet and P&amp;L.";
        else if (acct.type[1] === "name" && !declared) typeHelp = `Guessed from the name <code>${esc(acct.name.split(":")[0])}</code>, shown dashed. Nothing is written until you pick one.`;
        else if (t.source === "inherited" || acct.type[1] === "inherited") typeHelp = `Inherited from ${account(acct.type[2] || t.from)}. Pick one to override it for this account only.`;
        else typeHelp = "What the account fundamentally is. Every report sorts by it.";
        const sub = main && SUBTYPE_OF[main];
        const subOn = effective && MAIN_OF[effective];
        const subRow = sub ? `<label class="check"><input type="checkbox"${subOn ? " checked" : ""}><span><b>${esc(sub[1])}</b> <span class="seg-key">${esc(sub[0])}</span> <span class="muted">${esc(sub[2])}</span></span></label>` : "";
        const name = valueOf(acct, edits, "name");
        return `
<div class="fields">
  ${field({
        label: "Type", tag: "type:", wide: true,
        control: segmented(segs, declared ? main : null, {inferred: declared ? null : main, label: "Type"}) + subRow,
        help: typeHelp,
    })}
  ${field({label: "Display name", tag: "name:", control: text(name, {placeholder: titleCase(acct.name)}),
        help: "Shown in reports instead of the account name. Not passed down to subaccounts."})}
  ${field({label: "Note", control: `<input class="input" value="${esc(edits.note ?? acct.note ?? "")}" placeholder="Free text after the tags">`,
        help: "Kept in the same comment. A colon in it would read back as a tag."})}
</div>`;
    }
    function titleCase(name) {
        const leaf = name.slice(name.lastIndexOf(":") + 1).replace(/-/g, " ");
        return leaf.charAt(0).toUpperCase() + leaf.slice(1);
    }

    function money(acct, edits, state) {
        const main = mainType(acct, edits);
        if (!main) {
            return `<p class="empty">No money type, so no statement places this account. Set a type in Basics to place it on the balance sheet or the income statement.</p>`;
        }
        const groups = [];
        const v = (k) => valueOf(acct, edits, k);
        if (main === "R" || main === "X") {
            groups.push(group("Income statement", "Which box and line of the P&amp;L this account lands in.", [
                field({label: "Section", tag: "issection:", control: select(IS_SECTIONS, v("issection")), note: inheritedNote(v("issection"))}),
                field({label: "Line", tag: "isgroup:", control: text(v("isgroup"), {placeholder: "Your own label"}), help: "Accounts with the same label share a line."}),
            ]));
        } else {
            const term = v("bsterm");
            groups.push(group("Balance sheet", "The line this balance prints under, and whether it is short or long term.", [
                field({label: "Line", tag: "bsgroup:", control: text(v("bsgroup"), {placeholder: "e.g. Accounts receivable", list: "bsgroup-list"}) +
                    `<datalist id="bsgroup-list"><option value="Cash and cash equivalents"><option value="Accounts receivable"><option value="Investments"><option value="Credit cards"><option value="Accounts payable"></datalist>`,
                    note: inheritedNote(v("bsgroup"))}),
                field({label: "Term", tag: "bsterm:", control: segmented([["current", "Current"], ["noncurrent", "Non-current"]], term.source === "own" ? term.value : null, {inferred: term.source === "inherited" ? term.value : null, keys: false, label: "Term"}),
                    note: inheritedNote(term, (x) => (x === "current" ? "Current" : "Non-current"))}),
            ]));
            groups.push(group("Cash flow", "Unset, it follows the account's type and term.", [
                field({label: "Section", tag: "cfsection:", control: select(CF_SECTIONS, v("cfsection"), {ghost: acct.type[0] === "C" ? "Cash (from type: C)" : null})}),
                field({label: "Line", tag: "cfgroup:", control: text(v("cfgroup"), {placeholder: "Your own label"})}),
            ]));
        }
        if (main === "A" && acct.type[0] !== "C") {
            groups.push(group("Holdings", "Where the balance shows in Holdings, and what it represents.", [
                field({label: "Tab", tag: "holdings:", control: select(HOLDINGS, v("holdings"))}),
                field({label: "Valuation role", tag: "valuation:", control: select(VALUATION, v("valuation"))}),
            ]));
        }
        const kpis = KPI_BY_MAIN[main] || [];
        const extra = [];
        if (kpis.length) {
            extra.push(field({label: "Role", tag: "kpi:", control: select(kpis, v("kpi")),
                help: main === "A" || main === "L"
                    ? "Receivable and payable feed aging, customer balances and the recognition helpers."
                    : "Feeds startup metrics on Insights. Changes no statement."}));
        }
        const clearingOwn = ownAfter(acct, edits).some((t) => t[0] === "clearing");
        extra.push(field({label: "Clearing account", tag: "clearing:", control: `<label class="check"><input type="checkbox"${clearingOwn ? " checked" : ""}><span>Transfers between my own accounts pass through it</span></label>`,
            help: "Find Matches pairs the two halves here. Subaccounts inherit it."}));
        extra.push(field({label: "Closed", tag: "closed:", proposed: true,
            control: `<input class="input mono" placeholder="YYYY-MM-DD">`,
            help: "Hide it from account pickers after this date. Not a tag anything reads today."}));
        groups.push(group("Roles", "", extra));
        if (acct.sync && state.app === "ledgeline") {
            groups.push(`<div class="linked">
  <div><span class="linked-k">Bank link</span> ${esc(acct.sync.provider)} · ${esc(acct.sync.label)} · synced ${esc(acct.sync.last)}</div>
  <a href="#" class="muted">Set up in Imports → Bank sync. Stored in ledgeline.toml, not in this line.</a>
</div>`);
        }
        return groups.join("");
    }
    function group(title, help, fields) {
        return `<fieldset class="group"><legend class="group-title">${esc(title)}</legend>${help ? `<p class="group-help">${help}</p>` : ""}<div class="fields">${fields.join("")}</div></fieldset>`;
    }

    function tracking(acct, edits, state) {
        const own = valueOf(acct, edits, "track");
        const inferred = acct.tracker && acct.tracker[1] === "inferred" ? acct.tracker[0] : null;
        const kind = own.value || inferred;
        if (!kind) {
            return `<p class="empty">Not a tracker. ${acct.type[0] ? "To log it from Track, pick Money: quick log then writes a normal two-leg transaction, and no report changes." : "Pick a kind to show it in Track."}</p>` +
                segmented(TRACK_KINDS.map(([k, n], i) => [k, n, String(i + 1)]), null, {keys: false, label: "Tracker kind"});
        }
        const k = TRACK_KINDS.find((x) => x[0] === kind);
        const v = (key) => valueOf(acct, edits, key);
        const fields = [];
        fields.push(field({
            label: "Kind", tag: "track:", wide: true,
            control: segmented(TRACK_KINDS.map(([x, n]) => [x, n]), own.value || null, {inferred, keys: false, label: "Tracker kind"}),
            help: `${esc(k[2])} An entry looks like <code>${esc(k[3])}</code>.` + (inferred ? ` <b>Inferred</b> from ${esc(acct.tracker[2])}.` : ""),
        }));
        if (kind !== "check" && kind !== "duration") {
            fields.push(field({label: "Unit", tag: "unit:", control: text(v("unit"), {placeholder: "mi, lb, pts…", mono: true}),
                help: kind === "sum" ? "Every entry so far uses <code>mi</code>." : "The commodity entries are written in."}));
            fields.push(field({label: "Better when it goes", tag: "better:", control: segmented([["up", "Up"], ["down", "Down"], ["", "Either"]], v("better").value || "", {keys: false, label: "Better"}),
                help: "Colours a change green or red in charts and cards."}));
        }
        if (kind === "level") fields.push(field({label: "Target", tag: "target:", control: text(v("target"), {mono: true}), help: "hledger can't express a level target as a budget; Reporter reads it itself."}));
        if (kind === "score") fields.push(field({label: "Scale", tag: "scale:", control: text(v("scale"), {placeholder: "1-5", mono: true})}));
        if (kind === "money") fields.push(field({label: "Paid from", tag: "from:", control: text(v("from"), {placeholder: "assets:cash", mono: true}), help: "The other leg quick log writes."}));
        const chips = (v("tags").value || "").split(" ").filter(Boolean);
        if (kind !== "check") {
            fields.push(field({label: "Chips when logging", tag: "tags:", wide: true,
                control: `<div class="tokens">${chips.map((c) => `<span class="token">${esc(c)}<button type="button" aria-label="Remove ${esc(c)}">×</button></span>`).join("")}<input class="token-input" placeholder="${chips.length ? "add" : "type, route…"}"></div>`,
                help: "Tags offered as chips in quick log, most recent first. Space-separated in the file."}));
        }
        fields.push(field({label: "Entries go to", tag: "file:", control: `<select class="input"><option>${inferred ? "Automatic: main.journal (holds the latest entry)" : kind === "duration" ? "time/2026.timedot" : "Automatic: track.journal (holds the latest entry)"}</option><option>main.journal</option><option>track.journal</option><option>time/2026.timedot</option></select>`,
            help: "Automatic follows: this tag, then the file with the latest entry, then the file declaring the account, then the main journal."}));
        if (kind === "sum" || kind === "check") {
            const goal = acct.goal;
            fields.push(field({label: "Goal", wide: true,
                control: `<div class="goal"><input class="input mono goal-n" value="${goal ? "20" : ""}" placeholder="${kind === "check" ? "5" : "20"}"><span class="muted">${kind === "check" ? "days" : esc(v("unit").value || "")}</span><select class="input goal-p"><option>per week</option><option>per month</option><option>every weekday</option></select></div>`,
                help: goal ? `Saved as an hledger budget: <code>${esc(goal)}</code>` : `Saved as an hledger budget, e.g. <code>~ weekly  (${esc(acct.name)})  5</code>. Optional.`}));
        }
        let note = "";
        if (state.app === "ledgeline") note = `<p class="app-note">Ledgeline keeps these tags but doesn't use them. Ledgeline Reporter shows this account in Track.</p>`;
        const preview = state.app === "reporter" ? trackCard(acct, kind) : "";
        return note + `<div class="track-wrap"><div class="fields">${fields.join("")}</div>${preview}</div>`;
    }
    function trackCard(acct, kind) {
        const pct = kind === "check" ? 0.86 : 0.62;
        const r = 18, c = 2 * Math.PI * r;
        const big = kind === "check" ? "12" : "12.4";
        const small = kind === "check" ? "day streak" : "of 20 mi this week";
        const dots = (kind === "check" ? [1, 1, 1, 0, 1, 1, 1] : [1, 0, 1, 1, 0, 1, 0]).map((d) => `<i class="${d ? "on" : ""}"></i>`).join("");
        return `<aside class="track-card" aria-label="Preview in Track">
  <div class="track-card-k">In Track</div>
  <div class="track-card-row">
    <svg width="44" height="44" viewBox="0 0 44 44" aria-hidden="true"><circle cx="22" cy="22" r="${r}" class="ring-bg"/><circle cx="22" cy="22" r="${r}" class="ring-fg" stroke-dasharray="${(c * pct).toFixed(1)} ${c.toFixed(1)}" transform="rotate(-90 22 22)"/></svg>
    <div><div class="track-card-name">${esc(titleCase(acct.name))}</div><div class="track-card-v"><b>${big}</b> ${small}</div></div>
  </div>
  <div class="track-dots">${dots}</div>
  <div class="track-card-hint">${kind === "check" ? kbd("space") + " check off" : kbd("enter") + " log a value"}</div>
</aside>`;
    }

    function advanced(acct, edits, state) {
        const own = ownAfter(acct, edits);
        const rows = [];
        for (const [k, val] of own) {
            const closed = CLOSED[k];
            const bad = closed && val !== "" && !closed.includes(val.toLowerCase());
            rows.push(`<tr${bad ? ' class="row-warn"' : ""}>
  <td><input class="input mono" value="${esc(k)}"></td>
  <td><input class="input mono" value="${esc(val)}"></td>
  <td class="muted">${bad ? `<span class="warn-text">Not a ${esc(k)} value: ${esc(closed.join(", "))}. Kept as written.</span>` : esc(READ_BY[k] || "nothing in the app")}</td>
  <td><button type="button" class="btn btn-ghost btn-xs" aria-label="Remove ${esc(k)}">Remove</button></td>
</tr>`);
        }
        for (const [k, val, from] of acct.inherited || []) {
            if (own.some((t) => t[0] === k)) continue;
            rows.push(`<tr class="row-inherited">
  <td class="mono">${esc(k)}</td><td class="mono">${esc(val)}</td>
  <td class="muted">inherited from ${account(from)}</td>
  <td><button type="button" class="btn btn-ghost btn-xs">Override</button></td>
</tr>`);
        }
        const removed = ((edits && edits.remove) || []).map((k) => (acct.own || []).find((t) => t[0] === k)).filter(Boolean);
        for (const [k, val] of removed) {
            rows.push(`<tr class="row-removed"><td class="mono">${esc(k)}</td><td class="mono">${esc(val)}</td><td class="muted">removed on save</td><td><button type="button" class="btn btn-ghost btn-xs">Undo</button></td></tr>`);
        }
        const line = directiveText(acct.name, own, edits.note ?? acct.note);
        const where = acct.decl
            ? `Declared in <a class="file" href="#">${esc(acct.decl[0])}</a>, line ${acct.decl[1]}. ${kbd("o")} opens it in the Journal.`
            : `Not declared yet. Saving adds the line to <select class="input input-inline"><option>accounts.journal</option><option>track.journal</option><option>main.journal</option></select>`;
        return `
<div class="adv">
  <table class="tags-table">
    <thead><tr><th>Tag</th><th>Value</th><th>Read by</th><th><span class="sr">Actions</span></th></tr></thead>
    <tbody>${rows.join("") || `<tr><td colspan="4" class="muted">No tags yet.</td></tr>`}</tbody>
  </table>
  <button type="button" class="btn btn-sm">Add a tag ${kbd("t")}</button>

  <div class="field field-wide">
    <div class="field-head"><span class="field-label">Directive</span><span class="muted">${kbd("E")} to edit</span></div>
    <textarea class="input mono directive-edit" rows="2" spellcheck="false">${esc(line)}</textarea>
    <p class="field-help">Edit the line itself; the fields follow it. Tags are separated by commas, so no value can hold one. Hand spacing inside the comment is normalised on save.</p>
  </div>
  <p class="adv-where">${where}</p>
  ${acct.decl ? `<div class="danger">
    <button type="button" class="btn btn-sm btn-danger">Remove declaration ${kbd("mod+backspace")}</button>
    <span class="muted">Deletes this line on save. Postings that use the account are untouched; it goes back to undeclared.</span>
  </div>` : ""}
</div>`;
    }

    function directiveText(name, tags, note) {
        const parts = tags.map(tagText);
        if (note) parts.push(note);
        return `account ${name}` + (parts.length ? `  ; ${parts.join(", ")}` : "");
    }

    // ---------- directive preview (diff) ----------

    function directiveDiff(acct, edits) {
        const before = acct.own || [];
        const after = ownAfter(acct, edits);
        const beforeMap = new Map(before);
        const afterMap = new Map(after);
        const pieces = [];
        for (const [k, v] of after) {
            if (!beforeMap.has(k)) pieces.push(`<ins>${esc(tagText([k, v]))}</ins>`);
            else if (beforeMap.get(k) !== v) pieces.push(`<del>${esc(tagText([k, beforeMap.get(k)]))}</del><ins>${esc(tagText([k, v]))}</ins>`);
            else pieces.push(`<span>${esc(tagText([k, v]))}</span>`);
        }
        for (const [k, v] of before) if (!afterMap.has(k)) pieces.push(`<del>${esc(tagText([k, v]))}</del>`);
        const note = edits.note ?? acct.note;
        if (note) pieces.push(`<span class="d-note">${esc(note)}</span>`);
        const body = pieces.length ? `  <span class="d-semi">;</span> ${pieces.join('<span class="d-comma">, </span>')}` : "";
        return `<code class="directive"><span class="d-kw">account</span> ${esc(acct.name)}${body}</code>`;
    }

    function footer(acct, edits) {
        const isDirty = dirty(acct, edits) || !acct.decl && Object.keys(edits.set || {}).length > 0;
        const where = acct.decl ? `${acct.decl[0]}:${acct.decl[1]}` : "new line in accounts.journal";
        return `<footer class="editor-foot">
  <div class="preview">
    <div class="preview-k">${isDirty ? "Will write" : "Directive"} <span class="muted">· ${esc(where)}</span> <span class="preview-copy">${kbd("y")} copy</span></div>
    ${directiveDiff(acct, edits)}
  </div>
  <div class="foot-actions">
    ${isDirty ? `<span class="badge badge-warn">Unsaved</span>` : `<span class="muted small">No changes</span>`}
    <button type="button" class="btn btn-sm btn-ghost"${isDirty ? "" : " disabled"}>Revert ${kbd("z")}</button>
    <button type="button" class="btn btn-sm btn-primary"${isDirty ? "" : " disabled"}>Save ${kbd("mod+s")}</button>
  </div>
</footer>`;
    }

    // ---------- sections, assembled ----------

    function sectionList(acct, edits, state) {
        const main = mainType(acct, edits);
        const own = ownAfter(acct, edits);
        const has = (keys) => own.some((t) => keys.includes(t[0])) || (acct.inherited || []).some((t) => keys.includes(t[0]));
        const moneyKeys = ["issection", "isgroup", "bsgroup", "bsterm", "cfsection", "cfgroup", "holdings", "valuation", "kpi", "clearing"];
        const trackKeys = ["track", "unit", "better", "target", "scale", "from", "file", "tags"];
        const list = [
            {id: "basics", n: "1", title: "Basics", sum: basicsSummary(acct, edits), body: basics(acct, edits, state)},
            {id: "money", n: "2", title: "Money", sum: moneySummary(acct, edits, main, own), body: money(acct, edits, state), relevant: !!main},
            {id: "tracking", n: "3", title: "Tracking", sum: trackingSummary(acct, own), body: tracking(acct, edits, state),
                relevant: !!acct.tracker || has(trackKeys)},
            {id: "advanced", n: "4", title: "Advanced", sum: `${own.length} own tag${own.length === 1 ? "" : "s"}${(acct.inherited || []).length ? `, ${acct.inherited.length} inherited` : ""} · directive text`, body: advanced(acct, edits, state), relevant: true},
        ];
        // Ledgeline: Tracking only when the account already is (or looks like) a tracker.
        return list.filter((s) => !(state.app === "ledgeline" && s.id === "tracking" && !s.relevant));
    }
    function basicsSummary(acct, edits) {
        const t = valueOf(acct, edits, "type");
        const code = t.value || acct.type[0];
        return code ? `${TYPES[code]}${t.source === "own" ? "" : acct.type[1] === "name" ? " (guessed)" : " (inherited)"}` : "No type";
    }
    function moneySummary(acct, edits, main, own) {
        if (!main) return "Not a money account";
        const bits = [];
        for (const [k, v] of own) {
            if (["issection", "bsgroup", "bsterm", "cfsection", "holdings", "kpi", "valuation"].includes(k)) bits.push(`${k}: ${v}`);
            if (k === "clearing") bits.push("clearing");
        }
        for (const [k, v] of acct.inherited || []) if (k !== "type") bits.push(`${k}: ${v} (inherited)`);
        return bits.length ? bits.join(" · ") : "Statement defaults";
    }
    function trackingSummary(acct, own) {
        const tr = own.find((t) => t[0] === "track");
        if (tr) {
            const unit = own.find((t) => t[0] === "unit");
            return `${tr[1]}${unit ? ` in ${unit[1]}` : ""}`;
        }
        if (acct.tracker && acct.tracker[1] === "inferred") return `Looks like ${acct.tracker[0]} (inferred, not saved)`;
        return "Not a tracker";
    }

    // ---------- the editor, in each layout's shape ----------

    function editorStacked(acct, scenario, state) {
        const edits = scenario.edits || {};
        const open = new Set(scenario.open);
        const sections = sectionList(acct, edits, state).map((s) => `
<details class="section"${open.has(s.id) ? " open" : ""} data-section="${s.id}">
  <summary class="section-head">
    <span class="section-title">${s.title}</span>
    <span class="section-sum">${esc(s.sum)}</span>
    <span class="section-key">${kbd(s.n)}</span>
  </summary>
  <div class="section-body">${s.body}</div>
</details>`).join("");
        return `<div class="editor" data-testid="account-editor">
  <div class="editor-scroll">
    ${summary(acct, edits)}
    ${suggestions(acct, state)}
    ${sections}
  </div>
  ${footer(acct, edits)}
</div>`;
    }

    function editorTabbed(acct, scenario, state) {
        const edits = scenario.edits || {};
        const sections = sectionList(acct, edits, state);
        const active = scenario.open.find((id) => id !== "basics" && sections.some((s) => s.id === id)) || "basics";
        const tabs = sections.map((s) => `<button type="button" role="tab" class="tab${s.id === active ? " is-on" : ""}" aria-selected="${s.id === active}" data-tab="${s.id}">${s.title}<span class="tab-sum">${esc(s.sum)}</span>${kbd(s.n)}</button>`).join("");
        const panels = sections.map((s) => `<div role="tabpanel" class="tabpanel" data-panel="${s.id}"${s.id === active ? "" : " hidden"}>${s.body}</div>`).join("");
        return `<div class="sheet">
  <div class="sheet-side">
    ${summary(acct, edits, {compact: true})}
    ${suggestions(acct, state)}
  </div>
  <div class="sheet-main">
    <div class="tabs" role="tablist">${tabs}</div>
    ${panels}
  </div>
  <div class="sheet-foot">${footer(acct, edits)}</div>
</div>`;
    }

    // ---------- bulk ----------

    function bulkPanel(scenario, state) {
        const names = scenario.bulk;
        const accts = names.map(find);
        const [k, v] = scenario.set;
        const typeRow = accts.map((a) => (a.own || []).some((t) => t[0] === "type") ? "declared" : "guessed");
        const declared = typeRow.filter((x) => x === "declared").length;
        const undeclared = accts.filter((a) => !a.decl).length;
        const lines = accts.map((a) => {
            const edits = {set: {[k]: v}};
            const already = (a.own || []).some((t) => t[0] === k && t[1] === v);
            return `<li class="bulk-line${already ? " is-same" : ""}">
  <div class="bulk-line-k">${a.decl ? `${esc(a.decl[0])}:${a.decl[1]}` : `<span class="new">new</span> accounts.journal`}${already ? ` <span class="muted">· already set</span>` : ""}</div>
  ${directiveDiff(a, already ? {} : edits)}
</li>`;
        }).join("");
        return `<div class="editor bulk" data-testid="account-bulk">
  <div class="editor-scroll">
    <header class="summary">
      <div class="summary-main"><div class="summary-name">
        <h2 class="summary-title">${names.length} accounts selected</h2>
        <div class="chips">${names.map((n) => `<span class="chip chip-acct">${account(n)}<button type="button" aria-label="Deselect">×</button></span>`).join("")}</div>
      </div></div>
      <div class="facts"><span class="fact">${kbd("space")} toggles a row · ${kbd("mod+a")} selects all shown · ${kbd("escape")} clears</span></div>
    </header>

    <section class="bulk-set">
      <h3 class="group-title">Set a tag on all ${names.length}</h3>
      <div class="bulk-form">
        <label class="bulk-tag"><span class="field-label">Tag</span>
          <select class="input"><option>Income statement section (issection:)</option><option>Type (type:)</option><option>Display name (name:)</option><option>Startup metric role (kpi:)</option><option>Balance sheet line (bsgroup:)</option><option>Other tag…</option></select></label>
        <label class="bulk-val"><span class="field-label">Value</span>
          <select class="input"><option>Operating expenses (opex)</option><option>Cost of revenue (cogs)</option><option>Other (non-operating)</option></select></label>
        <button type="button" class="btn btn-sm">Remove this tag instead</button>
      </div>
      <p class="field-help">Each account keeps its other tags. ${undeclared ? `${undeclared} of them aren't declared yet, so saving adds their <code>account</code> lines to accounts.journal.` : ""}</p>
    </section>

    <section class="bulk-common">
      <h3 class="group-title">What they share</h3>
      <table class="tags-table">
        <thead><tr><th>Tag</th><th>Across the selection</th><th></th></tr></thead>
        <tbody>
          <tr><td class="mono">type</td><td>Expense on all 4 · declared on ${declared}, guessed on ${names.length - declared}</td><td><button type="button" class="btn btn-xs">Declare on all</button></td></tr>
          <tr><td class="mono">issection</td><td>opex on 1 · not set on 3</td><td><span class="muted">being set</span></td></tr>
          <tr><td class="mono">kpi</td><td>not set on any</td><td><button type="button" class="btn btn-xs">Set…</button></td></tr>
        </tbody>
      </table>
    </section>

    <section class="bulk-preview">
      <h3 class="group-title">Will write</h3>
      <ul class="bulk-lines">${lines}</ul>
    </section>
  </div>
  <footer class="editor-foot">
    <div class="preview"><div class="preview-k">${names.length - 1} lines change, ${undeclared} of them new. One save, checked against each file's revision.</div></div>
    <div class="foot-actions">
      <span class="badge badge-warn">Unsaved</span>
      <button type="button" class="btn btn-sm btn-ghost">Revert ${kbd("z")}</button>
      <button type="button" class="btn btn-sm btn-primary">Save ${names.length - 1} accounts ${kbd("mod+s")}</button>
    </div>
  </footer>
</div>`;
    }

    // ---------- list / tree (layout A) and table (layout B) ----------

    function attention(a) {
        if (!a.decl && !a.virtualParent && !a.tracker) return 1;
        return (SUGGESTIONS[a.name] || []).length;
    }
    function rowBadges(a) {
        const out = [];
        if (a.type[0]) out.push(`<span class="tbadge${a.type[1] === "name" ? " tbadge-guess" : a.type[1] === "inherited" ? " tbadge-inh" : ""}" title="${TYPES[a.type[0]]}${a.type[1] === "name" ? ", guessed" : a.type[1] === "inherited" ? ", inherited" : ""}">${a.type[0]}</span>`);
        if (a.tracker) out.push(`<span class="trk${a.tracker[1] === "inferred" ? " trk-guess" : ""}" title="Tracker: ${a.tracker[0]}${a.tracker[1] === "inferred" ? " (inferred)" : ""}"></span>`);
        return out.join("");
    }
    function scenarioFor(name) {
        return Object.keys(SCENARIOS).find((k) => SCENARIOS[k].account === name);
    }
    function visibleAccounts(state, view) {
        return BOOK.accounts.filter((a) => {
            if (view === "trackers") return !!a.tracker;
            return true;
        });
    }
    function counts() {
        const all = BOOK.accounts.filter((a) => !a.virtualParent);
        return {
            all: all.length,
            money: all.filter((a) => a.type[0]).length,
            trackers: all.filter((a) => a.tracker).length,
            attention: all.filter((a) => attention(a) > 0).length,
        };
    }
    function viewChips() {
        const c = counts();
        return `<div class="views" role="tablist" aria-label="Show">
  <button type="button" role="tab" class="view is-on" aria-selected="true">All <span class="n">${c.all}</span></button>
  <button type="button" role="tab" class="view">Money <span class="n">${c.money}</span></button>
  <button type="button" role="tab" class="view">Trackers <span class="n">${c.trackers}</span></button>
  <button type="button" role="tab" class="view">Needs a look <span class="n n-warn">${c.attention}</span></button>
</div>`;
    }

    function tree(state, scenario) {
        const selected = scenario.account;
        const checked = new Set(scenario.bulk || []);
        const rows = visibleAccounts(state).map((a) => {
            const depth = a.name.split(":").length - 1;
            const sid = scenarioFor(a.name);
            const isSel = a.name === selected;
            const isChk = checked.has(a.name);
            const att = attention(a);
            const parent = BOOK.accounts.some((b) => b.name.startsWith(a.name + ":"));
            const tag = sid ? "a" : "div";
            const href = sid ? ` href="${hashFor(state, {s: sid})}"` : "";
            return `<li role="treeitem" aria-level="${depth + 1}" aria-selected="${isSel || isChk}"${parent ? ' aria-expanded="true"' : ""} class="trow${isSel ? " is-sel" : ""}${isChk ? " is-chk" : ""}${a.virtualParent ? " is-virtual" : ""}" style="--depth:${depth}">
  <${tag} class="trow-in"${href}>
    ${checked.size ? `<span class="cb${isChk ? " on" : ""}" aria-hidden="true"></span>` : ""}
    <span class="caret${parent ? "" : " leaf"}" aria-hidden="true"></span>
    <span class="trow-name${a.decl || a.virtualParent ? "" : " undeclared"}" title="${esc(a.name)}${a.decl || a.virtualParent ? "" : " (not declared)"}">${account(a.name, {leafOnly: true})}</span>
    <span class="trow-badges">${rowBadges(a)}${att ? `<span class="att" title="${att} suggestion${att > 1 ? "s" : ""}"></span>` : ""}</span>
    <span class="trow-v">${a.stat && a.stat.value ? esc(a.stat.value) : ""}</span>
  </${tag}>
</li>`;
        }).join("");
        return `<aside class="list-pane" aria-label="Accounts">
  <div class="list-head">
    <label class="search"><svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="5" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M11 11l3.5 3.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg><input placeholder="Filter accounts or tags (type:X, track:)">${kbd("/")}</label>
    <button type="button" class="btn btn-sm" title="New account (n)">New ${kbd("n")}</button>
  </div>
  ${viewChips()}
  <ul class="tree" role="tree" aria-multiselectable="true">${rows}</ul>
  <div class="list-foot">${kbd("j")}${kbd("k")} move · ${kbd("enter")} edit · ${kbd("space")} select · ${kbd("?")} all keys</div>
</aside>`;
    }

    function table(state, scenario) {
        const selected = scenario.account;
        const checked = new Set(scenario.bulk || []);
        const bulkSet = scenario.set;
        const rows = BOOK.accounts.filter((a) => !a.virtualParent).map((a) => {
            const sid = scenarioFor(a.name);
            const isSel = a.name === selected;
            const isChk = checked.has(a.name);
            const own = a.own || [];
            const tags = own.filter((t) => t[0] !== "type").map((t) => `<span class="tchip">${esc(tagText(t))}</span>`);
            if (isChk && bulkSet && !own.some((t) => t[0] === bulkSet[0])) tags.push(`<span class="tchip tchip-add">+ ${esc(tagText(bulkSet))}</span>`);
            const typeCell = a.type[0]
                ? `<span class="${a.type[1] === "name" ? "guess" : a.type[1] === "inherited" ? "inh" : ""}">${TYPES[a.type[0]]}</span>${isChk && a.type[1] === "name" ? "" : ""}`
                : `<span class="muted">—</span>`;
            const trackCell = a.tracker
                ? `<span class="${a.tracker[1] === "inferred" ? "guess" : ""}">${a.tracker[0]}${a.tracker[1] === "inferred" ? " ?" : ""}</span>`
                : `<span class="muted">—</span>`;
            const href = sid ? hashFor(state, {s: sid}) : null;
            const att = attention(a);
            const tr = `<tr class="arow${isSel ? " is-open" : ""}${isChk ? " is-chk" : ""}"${isSel ? ' aria-expanded="true"' : ""}>
  <td class="c-sel"><span class="cb${isChk ? " on" : ""}" aria-hidden="true"></span></td>
  <td class="c-name">${href ? `<a href="${href}">` : ""}<span class="${a.decl ? "" : "undeclared"}">${account(a.name)}</span>${href ? "</a>" : ""}${att ? `<span class="att" title="${att} suggestion${att > 1 ? "s" : ""}"></span>` : ""}</td>
  <td class="c-type">${typeCell}</td>
  <td class="c-track">${trackCell}</td>
  <td class="c-num">${a.stat && a.stat.value ? esc(a.stat.value) : ""}</td>
  <td class="c-last">${a.stat && a.stat.last ? esc(a.stat.last) : ""}</td>
  <td class="c-tags">${tags.join("")}</td>
</tr>`;
            const sheet = isSel ? `<tr class="sheet-row"><td colspan="7">${editorTabbed(a, scenario, state)}</td></tr>` : "";
            return tr + sheet;
        }).join("");
        return `<div class="b-wrap">
  <div class="b-toolbar">
    <label class="search"><svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="5" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M11 11l3.5 3.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg><input placeholder="Filter accounts or tags (type:X, track:)">${kbd("/")}</label>
    ${viewChips()}
    <button type="button" class="btn btn-sm">New account ${kbd("n")}</button>
  </div>
  <table class="acct-table">
    <thead><tr><th class="c-sel"><span class="sr">Select</span></th><th>Account</th><th>Type</th><th>Tracker</th><th class="c-num">Balance or level</th><th>Last used</th><th>Tags</th></tr></thead>
    <tbody>${rows}</tbody>
  </table>
  ${checked.size ? `<div class="bulkbar" role="toolbar" aria-label="Selection">
    <span class="bulkbar-n">${checked.size} selected</span>
    <span class="bulkbar-sep"></span>
    <span class="field-label">Set</span>
    <select class="input"><option>issection:</option><option>type:</option><option>kpi:</option><option>other tag…</option></select>
    <select class="input"><option>opex</option><option>cogs</option><option>other</option></select>
    <button type="button" class="btn btn-sm">Remove tag</button>
    <span class="bulkbar-grow"></span>
    <span class="muted small">3 lines change, 2 new</span>
    <button type="button" class="btn btn-sm btn-ghost">Clear ${kbd("escape")}</button>
    <button type="button" class="btn btn-sm btn-primary">Save ${kbd("mod+s")}</button>
  </div>` : ""}
</div>`;
    }

    // ---------- chrome ----------

    function appBar(state) {
        if (state.app === "ledgeline") {
            return `<div class="appbar"><span class="appname">Ledgeline</span>
  <nav class="appnav"><a>Journal</a><a>Reports</a><a>Budget</a><a>Holdings</a><a>Imports</a><a class="is-on">Settings</a></nav></div>
  <div class="subnav"><a>General</a><a>Appearance</a><a class="is-on">Accounts</a><a>Aliases</a><a>Journal</a></div>`;
        }
        return `<div class="appbar"><span class="appname">Reporter</span>
  <nav class="appnav"><a>Reports</a><a>Track</a><a class="is-on">Accounts</a></nav>
  <span class="appbar-grow"></span><span class="muted small">${kbd("g a")} accounts · ${kbd("mod+shift+p")} commands</span></div>`;
    }

    function mockBar(state) {
        const other = state.layout === "A" ? "B" : "A";
        const opt = (k, v, label) => `<a href="${hashFor(state, {[k]: v})}" class="${state[k] === v ? "is-on" : ""}">${label}</a>`;
        return `<div class="mock-bar" role="navigation" aria-label="Mockup controls">
  <a class="mock-home" href="index.html">Accounts editor mockups</a>
  <span class="mock-grp"><span class="mock-k">Layout</span><a class="${state.layout === "A" ? "is-on" : ""}" href="layout-a.html${hashFor(state, {})}">A · list + panel</a><a class="${state.layout === "B" ? "is-on" : ""}" href="layout-b.html${hashFor(state, {})}">B · table + sheet</a></span>
  <span class="mock-grp"><span class="mock-k">Case</span><select onchange="location.hash=this.value">${Object.entries(SCENARIOS).map(([k, s]) => `<option value="${hashFor(state, {s: k}).slice(1)}"${k === state.s ? " selected" : ""}>${esc(s.label)}</option>`).join("")}</select></span>
  <span class="mock-grp"><span class="mock-k">App</span>${opt("app", "reporter", "Reporter")}${opt("app", "ledgeline", "Ledgeline")}</span>
  <span class="mock-grp"><span class="mock-k">Theme</span>${opt("t", "system", "System")}${opt("t", "light", "Light")}${opt("t", "dark", "Dark")}</span>
  <span class="mock-grp"><span class="mock-k">Width</span>${opt("w", "wide", "Wide")}${opt("w", "narrow", "Narrow")}</span>
</div>`;
    }

    // ---------- help sheet (?), the editor's keymap ----------

    const KEYMAP = [
        ["Accounts list", [["j k / ↓ ↑", "Next / previous account"], ["g g / G", "First / last account"], ["h l / ← →", "Collapse / expand"], ["enter / e", "Edit the account (focus moves to the editor)"],
            ["/", "Filter (accepts type:X, track:, undeclared)"], ["n", "New account"], ["space", "Select or deselect (bulk)"], ["mod+a", "Select all shown"], ["v", "Next view: All, Money, Trackers, Needs a look"]]],
        ["Editor", [["1 2 3 4", "Open and jump to Basics, Money, Tracking, Advanced"], ["a", "Apply the first suggestion"], ["T", "Save as tracker (inferred trackers)"], ["t", "Add a tag"],
            ["E", "Edit the directive text"], ["y", "Copy the directive"], ["o", "Open the declaring file in the Journal"], ["[ ]", "Previous / next account, editor stays open"],
            ["mod+s", "Save"], ["z", "Revert unsaved changes"], ["mod+backspace", "Remove the declaration (asks first)"], ["escape", "Leave the field, then back to the list"]]],
        ["In a field", [["tab / shift+tab", "Next / previous field"], ["A L E R X", "Pick the type (Type field focused)"], ["C G V", "Toggle the subtype"], ["← →", "Move within a segmented control"]]],
    ];
    function helpSheet() {
        return `<div class="help" role="dialog" aria-label="Keyboard shortcuts" hidden>
  <div class="help-card">
    <div class="help-head"><h2>Keyboard shortcuts</h2><button type="button" class="btn btn-sm btn-ghost" data-close>Close ${kbd("escape")}</button></div>
    <div class="help-cols">${KEYMAP.map(([g, rows]) => `<section><h3>${g}</h3><dl>${rows.map(([k, l]) => `<dt>${k.split(" / ").map((x) => x.split(" ").map((s) => kbd(s)).join(" ")).join(" / ")}</dt><dd>${l}</dd>`).join("")}</dl></section>`).join("")}</div>
  </div>
</div>`;
    }

    // ---------- page ----------

    function render() {
        const state = readState();
        const scenario = SCENARIOS[state.s];
        if (state.t === "system") document.documentElement.removeAttribute("data-theme");
        else document.documentElement.setAttribute("data-theme", "default-" + state.t);
        document.title = `Accounts editor · ${state.layout} · ${scenario.label}`;

        let body;
        if (state.layout === "A") {
            const right = scenario.bulk ? bulkPanel(scenario, state) : editorStacked(find(scenario.account), scenario, state);
            body = `<div class="a-body">${tree(state, scenario)}<main class="editor-pane">${right}</main></div>`;
        } else {
            body = table(state, scenario);
        }
        document.getElementById("root").innerHTML = mockBar(state) +
            `<div class="stage stage-${state.w}"><div class="app app-${state.app}">${appBar(state)}${body}</div></div>` + helpSheet();
        wire();
    }

    function wire() {
        for (const tab of document.querySelectorAll(".tab")) {
            tab.addEventListener("click", () => selectTab(tab.dataset.tab));
        }
        const help = document.querySelector(".help");
        help.querySelector("[data-close]").addEventListener("click", () => (help.hidden = true));
        help.addEventListener("click", (e) => { if (e.target === help) help.hidden = true; });
    }
    function selectTab(id) {
        for (const t of document.querySelectorAll(".tab")) {
            const on = t.dataset.tab === id;
            t.classList.toggle("is-on", on);
            t.setAttribute("aria-selected", String(on));
        }
        for (const p of document.querySelectorAll(".tabpanel")) p.hidden = p.dataset.panel !== id;
    }

    // A few keys work in the mockup, enough to feel the model: ? 1–4 [ ] Esc.
    document.addEventListener("keydown", (e) => {
        const typing = e.target.closest && e.target.closest("input, textarea, select");
        const help = document.querySelector(".help");
        if (e.key === "Escape") {
            if (help && !help.hidden) { help.hidden = true; return; }
            if (typing) e.target.blur();
            return;
        }
        if (typing || e.metaKey || e.ctrlKey || e.altKey) return;
        if (e.key === "?") { help.hidden = !help.hidden; return; }
        const idx = ["1", "2", "3", "4"].indexOf(e.key);
        if (idx !== -1) {
            const ids = ["basics", "money", "tracking", "advanced"];
            const det = document.querySelector(`details[data-section="${ids[idx]}"]`);
            if (det) { det.open = true; det.scrollIntoView({block: "nearest", behavior: "smooth"}); det.querySelector("summary").focus(); }
            if (document.querySelector(`.tab[data-tab="${ids[idx]}"]`)) selectTab(ids[idx]);
            return;
        }
        if (e.key === "[" || e.key === "]") {
            const keys = Object.keys(SCENARIOS);
            const state = readState();
            const next = keys[(keys.indexOf(state.s) + (e.key === "]" ? 1 : keys.length - 1)) % keys.length];
            location.hash = hashFor(state, {s: next});
        }
    });

    window.addEventListener("hashchange", render);
    window.AccountsMock = {render, _test: {ownAfter, directiveText, directiveDiff, summary, editorStacked, editorTabbed, bulkPanel, tree, table, find}};
    if (document.getElementById("root")) render();
})();
