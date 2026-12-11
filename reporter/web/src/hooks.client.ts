import type {ClientInit, HandleClientError} from "@sveltejs/kit/hooks";
import {adoptInjectedToken} from "#ui/api/client.js";
import {createHandleError, installGlobalErrorReporting} from "#ui/errors/report.js";

// Runs once, before anything renders: the desktop window's injected access
// token is moved off `window` (security finding 2, defence in depth), so a
// script in a same-origin report frame can't read `window.parent`'s copy
// later. `apiToken` keeps answering with it.
//
// Uncaught errors then go to the server's log (`POST /api/client-log`).
export const init: ClientInit = () => {
    adoptInjectedToken();
    installGlobalErrorReporting();
};

// An exception in a page's code reaches the error page with its real message
// rather than "Internal Error", and the server's log.
export const handleError: HandleClientError = createHandleError();
