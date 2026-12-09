// The widget's own build (plan 57 §4.2): one IIFE script and one stylesheet,
// written into the SPA's build folder, where the server embeds them and serves
// them as /.ledgeline-reporter/widget.{js,css}. Runs after the SvelteKit build,
// which empties build/ first.
import {readFileSync, readdirSync} from "node:fs";
import {join, resolve} from "node:path";
import {defineConfig, type Plugin} from "vite";
import {themeFileCss} from "./themeCss.ts";

const THEMES = resolve(import.meta.dirname, "../../../packages/ui/src/themes");
const VIRTUAL = "virtual:lr-themes.css";

/** `virtual:lr-themes.css`: every packages/ui theme as report-page CSS. */
function themes(): Plugin {
    return {
        name: "lr-themes",
        resolveId: (id) => (id === VIRTUAL ? `\0${VIRTUAL}` : null),
        load(id) {
            if (id !== `\0${VIRTUAL}`) return null;
            const files = readdirSync(THEMES)
                .filter((f) => f.endsWith(".css"))
                .sort();
            for (const f of files) this.addWatchFile(join(THEMES, f));
            return files.map((f) => `/* ${f} */\n${themeFileCss(readFileSync(join(THEMES, f), "utf8"))}`).join("\n\n");
        },
    };
}

export default defineConfig({
    plugins: [themes()],
    build: {
        outDir: resolve(import.meta.dirname, "../build/reporter-widget"),
        emptyOutDir: true,
        copyPublicDir: false,
        sourcemap: false,
        lib: {
            entry: resolve(import.meta.dirname, "entry.ts"),
            formats: ["iife"],
            name: "LedgelineReporterWidget",
            fileName: () => "widget.js",
            cssFileName: "widget",
        },
    },
});
