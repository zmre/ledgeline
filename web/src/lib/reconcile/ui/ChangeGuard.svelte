<script lang="ts">
    // Shows the question `guard.svelte.ts` has to ask, and opens the reconcile
    // page once a change is saved whose statement is to be done again. Mounted
    // once, in the root layout: any page can change an entry.
    import {goto} from "$app/navigation";
    import {guard} from "../guard.svelte";
    import {reconcileHref} from "../href";
    import GuardDialog from "./GuardDialog.svelte";

    $effect(() => {
        if (guard.reopening === null) return;
        const target = guard.takeReopening();
        if (target === null) return;
        const {account, commodity, date} = target;
        // eslint-disable-next-line svelte/no-navigation-without-resolve -- reconcileHref resolves the route and appends its query
        void goto(reconcileHref({account, commodity, date, reopen: true}));
    });
</script>

{#if guard.question !== null}
    <GuardDialog question={guard.question} />
{/if}
