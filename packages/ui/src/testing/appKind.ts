// What macOS takes a server of the browser tests for. Node only, for Playwright.

import {execFileSync} from "node:child_process";

/**
 * "BackgroundOnly" is an app that never comes to the front. `null` for no app at all,
 * and on other systems.
 */
export function appKind(serverUrl: string): string | null {
    if (process.platform !== "darwin") return null;
    const ask = (program: string, args: string[]): string => execFileSync(program, args, {encoding: "utf8"}).trim();
    const pid = ask("/usr/sbin/lsof", ["-nP", "-t", `-iTCP:${new URL(serverUrl).port}`, "-sTCP:LISTEN"]);
    const app = ask("/usr/bin/lsappinfo", ["find", `pid=${pid}`]).split('-"')[0];
    return app ? (/type="(\w+)"/.exec(ask("/usr/bin/lsappinfo", ["info", app]))?.[1] ?? "unknown") : null;
}
