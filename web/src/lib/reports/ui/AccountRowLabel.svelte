<!-- A statement row's account label. Plain text on the Reports tab; a button
     where the page offers `onAccount` (the Projections tab, which narrows its
     scenario list to the entries that post to the account). The statements
     keep their own classes and indentation: they pass them through.

     The button says `data-link-account`, not `data-account`: the row around it
     already carries `data-account`, and tests count rows by it. -->
<script lang="ts">
    import type {Snippet} from "svelte";

    let {
        account,
        onAccount,
        class: extra = "",
        style,
        children,
    }: {
        /** The row's full account path: the hover text, and what `onAccount` receives. */
        account: string;
        onAccount?: ((account: string) => void) | undefined;
        class?: string;
        style?: string;
        children: Snippet;
    } = $props();
</script>

{#if onAccount === undefined}
    <span class={extra} {style} title={account}>{@render children()}</span>
{:else}
    <button
        type="button"
        class="cursor-pointer text-left decoration-dotted underline-offset-2 hover:text-primary-text hover:underline {extra}"
        {style}
        title="{account}: show the entries that post to it"
        data-testid="report-account-link"
        data-link-account={account}
        onclick={() => onAccount(account)}
    >
        {@render children()}
    </button>
{/if}
