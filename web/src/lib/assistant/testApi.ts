// A fake `AssistantApi` for tests: every route pending forever, so a test
// spreads in only the routes it is about and an unexpected call hangs
// visibly in that test rather than answering something plausible.

import type {AssistantApi} from "./api";

export function pendingApi(): AssistantApi {
    const never = (): Promise<never> => new Promise<never>(() => {});
    return {
        status: never,
        config: never,
        putProfile: never,
        deleteProfile: never,
        putKey: never,
        deleteKey: never,
        check: never,
        discover: never,
        setDefault: never,
        openSession: never,
        send: never,
        events: never,
        cancel: never,
        close: never,
        dataset: never,
        proposal: never,
        approve: never,
        discard: never,
        sendBack: never,
        changesets: never,
        undo: never,
        attach: never,
        recipes: never,
        saveRecipe: never,
        renameRecipe: never,
        deleteRecipe: never,
        runRecipe: never,
    };
}
