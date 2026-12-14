<!-- The body of an app's `+error.svelte`: what went wrong (the real message,
     not "Internal Error"), where, and two ways forward — copy the details for
     a bug report, or try again. -->
<script lang="ts">
    import CopyDetailsButton from "./CopyDetailsButton.svelte";
    import {detailsText} from "./report.js";

    let {
        status,
        message,
        route,
        app,
        homeHref,
        onRetry = () => window.location.reload(),
    }: {
        status: number;
        message: string;
        /** The path the error happened on. */
        route: string;
        /** The app's name, for the copied details. */
        app?: string;
        /** A link back to the app's start page, when there is one. */
        homeHref?: string;
        onRetry?: () => void;
    } = $props();

    const notFound = $derived(status === 404);
    const heading = $derived(notFound ? "Page not found" : "Something went wrong");
</script>

<section class="mx-auto flex max-w-2xl flex-col gap-3 py-12" data-testid="error-page" aria-labelledby="error-page-heading">
    <h1 id="error-page-heading" class="text-xl font-semibold">{heading}</h1>
    <p class="text-sm break-words whitespace-pre-wrap" data-testid="error-page-message">{message}</p>
    <dl class="grid grid-cols-[auto_1fr] gap-x-3 text-xs text-muted">
        <dt>Status</dt>
        <dd>{status}</dd>
        <dt>Page</dt>
        <dd class="break-all">{route}</dd>
    </dl>
    {#if !notFound}
        <p class="text-xs text-muted">Retry reloads the page. If it keeps happening, copy the details into a bug report.</p>
    {/if}
    <div class="flex flex-wrap gap-2">
        <button type="button" class="btn btn-primary btn-sm" onclick={onRetry}>Retry</button>
        <CopyDetailsButton text={() => detailsText({app, status, message, route})} />
        {#if homeHref !== undefined}
            <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the app passes an already resolved href -->
            <a class="btn btn-ghost btn-sm" href={homeHref}>Go to the start page</a>
        {/if}
    </div>
</section>
