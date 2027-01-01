// Fail if a test run could ask the Mac for its real disk images.
//
//     bun scripts/check-stand-ins.ts      (part of `just lint` and CI's SPA job)
//
// A server looks for protected books when it starts, through the system's own tool
// unless LEDGELINE_LOCKED_BOOKS_FAKE names a made-up world. So every server that a
// Playwright config, a recipe, a script or CI starts has to set it. Rust tests need
// no check: a build with the stand-ins has no other tool (`system_unlocker`).
// Starting nothing, it takes a moment.

import {$} from "bun";
import {join} from "node:path";

const VARIABLE = "LEDGELINE_LOCKED_BOOKS_FAKE";
const root = join(import.meta.dir, "..");
const tracked = async (...globs: string[]): Promise<string[]> => {
    // New files too, but none that is ignored.
    const listed = await $`git ls-files --cached --others --exclude-standard -- ${globs}`.cwd(root).text();
    return listed.split("\n").filter(Boolean);
};

interface Server {
    command: string;
    env?: Record<string, string>;
}

/** The servers a Playwright config starts, as Playwright would read them. */
async function inConfig(file: string): Promise<Server[]> {
    const config = ((await import(join(root, file))) as {default: {webServer?: Server | Server[]}}).default;
    return [config.webServer ?? []].flat().filter((server) => server.command.includes("--server"));
}

/** What sets its environment in one place: a recipe, a CI step, or else the whole file. */
function places(file: string, text: string): string[] {
    if (file === "justfile") return text.split(/^(?=\S)/m);
    if (file.endsWith(".yml")) return text.split(/^(?= {6}- )/m);
    return [text];
}

const uncommented = (text: string): string => text.replace(/^\s*(#|\/\/).*$/gm, "").replace(/\\\n\s*/g, " ");
// `cargo run` is how a person starts one, on books of their own.
const STARTS = /^(?!.*cargo run).*\bledgeline[\w-]*"?\s+--server\b.*$/gm;
// Cargo takes these for features of the dev-dependency a crate has on itself, and
// says nothing: the program is built without.
const LOSES_THEM = /^.*cargo build\b.*ledgeline[\w-]*\/test-fakes.*$/gm;

const wrong: string[] = [];
let servers = 0;

const configs = await tracked("*playwright*.config.ts");
for (const file of configs) {
    const found = await inConfig(file);
    if (found.length === 0) wrong.push(`${file}: no server found, so this check no longer understands it`);
    servers += found.length;
    for (const {command, env} of found) if (!env?.[VARIABLE]) wrong.push(`${file}: no ${VARIABLE} for: ${command.slice(-110)}`);
}
for (const file of await tracked("justfile", "*.sh", ".github/workflows/*.yml")) {
    for (const place of places(file, uncommented(await Bun.file(join(root, file)).text()))) {
        const started = place.match(STARTS) ?? [];
        servers += started.length;
        if (!place.includes(VARIABLE)) for (const line of started) wrong.push(`${file}: no ${VARIABLE} for: ${line.trim()}`);
        for (const line of place.match(LOSES_THEM) ?? []) wrong.push(`${file}: builds without the stand-ins, use one app and plain test-fakes: ${line.trim()}`);
    }
}

if (wrong.length > 0) {
    console.error(`A test run could use this Mac's real disk images:\n  ${wrong.join("\n  ")}`);
    process.exit(1);
}
console.log(`check-stand-ins: ${servers} servers in ${configs.length} Playwright configs, recipes, scripts and CI are kept off real disk images`);
