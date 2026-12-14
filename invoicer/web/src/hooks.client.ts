import type {HandleClientError} from "@sveltejs/kit/hooks";
import {createHandleError, installGlobalErrorReporting} from "#ui/errors/report.js";

// Uncaught errors go to the server's log (`POST /api/client-log`, same
// origin), and an exception in a page's code reaches the error page with its
// real message rather than "Internal Error".
export const init = (): void => {
    installGlobalErrorReporting();
};

export const handleError: HandleClientError = createHandleError();
