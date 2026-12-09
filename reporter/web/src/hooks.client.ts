import type {ClientInit} from "@sveltejs/kit/hooks";
import {adoptInjectedToken} from "#ui/api/client.js";

// Runs once, before anything renders: the desktop window's injected access
// token is moved off `window` (security finding 2, defence in depth), so a
// script in a same-origin report frame can't read `window.parent`'s copy
// later. `apiToken` keeps answering with it.
export const init: ClientInit = () => {
    adoptInjectedToken();
};
