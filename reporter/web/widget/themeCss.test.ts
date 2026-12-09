import {readFileSync, readdirSync} from "node:fs";
import {join} from "node:path";
import {describe, expect, it} from "vitest";
import {pluginTheme, themeFileCss} from "./themeCss";

const THEMES = join(import.meta.dirname, "../../../packages/ui/src/themes");

describe("theme CSS for report pages", () => {
    it("reads a daisyUI theme block", () => {
        const theme = pluginTheme(' name: "x-dark"; default: true; color-scheme: dark; --color-base-100: #000; --radius-box: 0.5rem; ');
        expect(theme).toEqual({name: "x-dark", scheme: "dark", vars: ["--color-base-100: #000", "--radius-box: 0.5rem"]});
        expect(pluginTheme('name: "bad name"; --color-base-100: #000')).toBeNull();
    });

    it("turns every packaged theme into zero-specificity blocks", () => {
        for (const file of readdirSync(THEMES).filter((f) => f.endsWith(".css"))) {
            const css = themeFileCss(readFileSync(join(THEMES, file), "utf8"));
            expect(css, file).toContain(":where([data-lr-theme=");
            expect(css, file).toContain("--color-base-100");
            expect(css, file).toContain("--chart-1");
            expect(css, file).not.toMatch(/@plugin|data-theme=|\{[^}]*\{/);
        }
    });

    it("drops anything that could leave its declaration", () => {
        const css = themeFileCss('@plugin "daisyui/theme" { name: "t"; --a: 1; } [data-theme="t"] { --chart-1: red; --evil: x</style>; }');
        expect(css).toContain("--chart-1: red");
        expect(css).not.toContain("</style>");
    });
});
