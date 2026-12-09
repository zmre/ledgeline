// packages/ui's theme files, rewritten for report pages (plan 57 N3, MD5).
//
// The SPA compiles `@plugin "daisyui/theme" { name: "x"; … }` blocks with
// Tailwind; a report page has no Tailwind and must not get daisyUI's base
// styles (they would restyle MBR's page). So the widget's build reads the same
// files and turns each theme into plain custom properties:
//
//   - a daisyUI theme block → `:where([data-lr-theme="x"]) { color-scheme; --color-… }`
//   - a `[data-theme="x"]` chart block → the same selector, `--chart-N` etc.
//
// Zero specificity (`:where`): nothing on the page defines these names, so
// they apply, and a folder's `.mbr/user.css` can still override any of them.
// Pico's own variables are mapped onto them in widget.css.

const PLUGIN_BLOCK = /@plugin\s+"daisyui\/theme"\s*\{([^}]*)\}/g;
const CHART_BLOCK = /((?:[^{};/]|\/(?!\*))+)\{([^}]*)\}/g;

/** The declarations of a daisyUI theme block: name, color-scheme and its custom properties. */
export function pluginTheme(body: string): {name: string; scheme: string | null; vars: string[]} | null {
    let name: string | null = null;
    let scheme: string | null = null;
    const vars: string[] = [];
    for (const raw of body.split(";")) {
        const decl = raw.trim();
        if (decl === "") continue;
        const colon = decl.indexOf(":");
        if (colon < 0) continue;
        const key = decl.slice(0, colon).trim();
        const value = decl.slice(colon + 1).trim();
        if (key === "name") name = value.replace(/^"|"$/g, "");
        else if (key === "color-scheme") scheme = value;
        else if (key.startsWith("--") && /^[-a-z0-9]+$/i.test(key) && !/[{};<>]/.test(value)) vars.push(`${key}: ${value}`);
    }
    return name !== null && /^[a-z0-9-]+$/.test(name) ? {name, scheme, vars} : null;
}

function stripComments(css: string): string {
    return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

/** One theme file as report-page CSS. */
export function themeFileCss(source: string): string {
    const css = stripComments(source);
    const out: string[] = [];
    for (const match of css.matchAll(PLUGIN_BLOCK)) {
        const theme = pluginTheme(match[1]);
        if (theme === null) continue;
        const decls = [...(theme.scheme === null ? [] : [`color-scheme: ${theme.scheme}`]), ...theme.vars];
        out.push(`:where([data-lr-theme="${theme.name}"]) {\n${decls.map((d) => `    ${d};`).join("\n")}\n}`);
        // Pico sets `color-scheme` on `:root:not([data-theme=dark])`; this
        // beats it, so form controls and scrollbars follow the theme.
        if (theme.scheme !== null && /^(light|dark)$/.test(theme.scheme))
            out.push(`html[data-lr-theme="${theme.name}"]:root {\n    color-scheme: ${theme.scheme};\n}`);
    }
    const rest = css.replace(PLUGIN_BLOCK, "");
    for (const match of rest.matchAll(CHART_BLOCK)) {
        const names = [...match[1].matchAll(/\[data-theme="([a-z0-9-]+)"\]/g)].map((m) => m[1]);
        if (names.length === 0) continue;
        const decls = match[2]
            .split(";")
            .map((d) => d.trim())
            .filter((d) => /^--[-a-z0-9]+\s*:[^{};<>]+$/i.test(d));
        const selector = names.map((n) => `[data-lr-theme="${n}"]`).join(", ");
        out.push(`:where(${selector}) {\n${decls.map((d) => `    ${d};`).join("\n")}\n}`);
    }
    return out.join("\n\n");
}
