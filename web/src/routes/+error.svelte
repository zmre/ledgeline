<!-- What a page that failed to load or render shows instead: the real
     message, the status and the page, with Retry and Copy details. -->
<script lang="ts">
    import {resolve} from "$app/paths";
    import {page} from "$app/state";
    import ErrorPage from "#ui/errors/ErrorPage.svelte";
</script>

<svelte:head><title>Ledgeline — Error</title></svelte:head>

<ErrorPage status={page.status} message={page.error?.message ?? "Unknown error"} route={page.url.pathname} app="Ledgeline" homeHref={resolve("/")} />
