// The run-time half of the action registry: which component handles which
// action right now. A component calls `provideActions` during init; its
// handlers go when it unmounts.
import {untrack} from "svelte";
import {SvelteMap} from "svelte/reactivity";
import type {ActionHandler, ActionId} from "./actions.js";

const handlers = new SvelteMap<ActionId, ActionHandler>();

/** The handler for `id`, if one is mounted. Reactive. */
export function handlerFor(id: ActionId): ActionHandler | undefined {
    return handlers.get(id);
}

/** Run `id` if it is mounted and enabled. */
export function runAction(id: ActionId): void {
    const handler = handlers.get(id);
    if (handler !== undefined && (handler.enabled?.() ?? true)) handler.run();
}

/** Supply handlers for the lifetime of the calling component (call during init). */
export function provideActions(provided: Partial<Record<ActionId, ActionHandler>>): void {
    $effect(() => {
        const entries = Object.entries(provided) as [ActionId, ActionHandler][];
        untrack(() => {
            for (const [id, handler] of entries) handlers.set(id, handler);
        });
        return () => {
            untrack(() => {
                for (const [id, handler] of entries) if (handlers.get(id) === handler) handlers.delete(id);
            });
        };
    });
}

/** Tests only. */
export function resetActions(): void {
    handlers.clear();
}
