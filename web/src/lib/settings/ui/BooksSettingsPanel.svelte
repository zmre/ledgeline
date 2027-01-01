<!-- Settings → Books: the accrual settings, and, while protected books are
     open, erasing what was left outside them. With neither (a restored
     ?tab=books) the accrual panel says when it has something to show. -->
<script lang="ts">
    import AccrualSettingsPanel from "#lib/accrual/settings/AccrualSettingsPanel.svelte";
    import {accrual} from "#lib/accrual/store.svelte.js";
    import {lockedBooks} from "#lib/lockedBooks.js";
    import EraseLeftovers from "./EraseLeftovers.svelte";
</script>

<div class="flex flex-col gap-5">
    {#if accrual.enabled || !lockedBooks.canLock}
        <AccrualSettingsPanel />
    {/if}
    {#if lockedBooks.canLock}
        <EraseLeftovers />
    {/if}
</div>
