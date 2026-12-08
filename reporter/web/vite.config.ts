// Ledgeline Reporter's SPA: invoicer/web's build, served under `/app` because
// MBR's router owns the rest of the one server (plan 57 §4). The widget that
// runs inside report pages has its own build (widget/vite.config.ts).
import adapter from "@sveltejs/adapter-static";
import {vitePreprocess} from "@sveltejs/vite-plugin-svelte";
import tailwindcss from "@tailwindcss/vite";
import {sveltekit} from "@sveltejs/kit/vite";
import {defineConfig} from "vitest/config";

/**
 * `vite dev` on 4373 proxies everything outside `/app` to
 * `ledgeline-reporter --server` on 5180 (the API, MBR's pages, the widget),
 * so the SPA, the API and the report pages are one origin. Start the server
 * with `--allow-origin http://127.0.0.1:4373` so the report pages' CSP lets
 * this origin frame them. e2e does not use this: it loads the SPA the server
 * embeds (playwright.config.ts).
 */
const SERVER = "http://127.0.0.1:5180";
const proxy = {"^/(?!app(?:/|$))": {target: SERVER, changeOrigin: true, ws: true}};

export default defineConfig({
    plugins: [
        tailwindcss(),
        sveltekit({
            preprocess: vitePreprocess(),
            dynamicCompileOptions({filename}) {
                return filename.split(/[/\\]/).includes("node_modules") ? undefined : {runes: true};
            },
            adapter: adapter({fallback: "index.html"}),
            paths: {base: "/app"},
            version: {pollInterval: 0},
        }),
    ],
    // exceljs (Excel export) is one lazy chunk of ~930 kB, fetched only when a
    // workbook is exported; the limit sits just above it.
    build: {chunkSizeWarningLimit: 950},
    server: {port: 4373, strictPort: true, proxy},
    preview: {port: 4373, strictPort: true, proxy},
    test: {
        expect: {requireAssertions: true},
        env: {TZ: "America/Denver"},
        projects: [
            {
                extends: "./vite.config.ts",
                test: {
                    name: "unit",
                    environment: "node",
                    include: ["src/**/*.{test,spec}.{js,ts}", "widget/**/*.{test,spec}.{js,ts}"],
                    exclude: ["src/**/*.svelte.{test,spec}.{js,ts}", "widget/**/*.dom.{test,spec}.ts"],
                },
            },
            {
                extends: "./vite.config.ts",
                resolve: {conditions: ["browser"]},
                test: {
                    name: "components",
                    environment: "jsdom",
                    include: ["src/**/*.svelte.{test,spec}.{js,ts}", "widget/**/*.dom.{test,spec}.ts"],
                    setupFiles: ["../../packages/ui/src/testing/componentSetup.ts"],
                },
            },
        ],
    },
});
