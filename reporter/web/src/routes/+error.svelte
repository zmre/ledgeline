<!-- What a page that failed to load or render shows instead: the real
     message, the status and the page, with Retry and Copy details. -->
<script lang="ts">
    import {resolve} from "$app/paths";
    import {page} from "$app/state";
    import ErrorPage from "#ui/errors/ErrorPage.svelte";
    import {APP_NAME} from "#lib/app.svelte.js";
</script>

<svelte:head><title>Error — {APP_NAME}</title></svelte:head>

<div class="p-4">
    <ErrorPage status={page.status} message={page.error?.message ?? "Unknown error"} route={page.url.pathname} app={APP_NAME} homeHref={resolve("/")} />
</div>
