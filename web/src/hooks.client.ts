import type {ClientInit, HandleClientError} from "@sveltejs/kit/hooks";
import {adoptLaunchToken} from "#lib/api/client.js";
import {settings} from "#lib/stores/settings.svelte.js";
import {configureErrorReporting, createHandleError, installGlobalErrorReporting} from "#ui/errors/report.js";

// Runs once, before SvelteKit's router reads the URL or writes its first
// history entry: a headless engine's `#token=…` launch fragment is moved into
// sessionStorage and stripped from the address bar before anything can record
// it. `apiToken` would adopt it lazily anyway; this just does it first.
//
// It also starts reporting uncaught errors to the engine's log
// (`POST /api/client-log`): the configured engine, or none before one is set.
export const init: ClientInit = () => {
    adoptLaunchToken();
    configureErrorReporting(() => settings.serverUrl);
    installGlobalErrorReporting();
};

// An exception in a page's code: the error page shows its real message rather
// than "Internal Error", the console keeps it, and the engine's log gets it.
export const handleError: HandleClientError = createHandleError();
