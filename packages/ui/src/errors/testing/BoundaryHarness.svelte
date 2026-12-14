<!-- Test double: a tab strip beside a boundary around a panel, as the
     Settings screen is laid out. -->
<script lang="ts">
    import ErrorBoundary from "../ErrorBoundary.svelte";
    import Thrower from "./Thrower.svelte";

    let {fail, tab}: {fail: {message: string | null}; tab: string} = $props();
</script>

<div role="tablist" data-testid="tabs"><button type="button" role="tab">{tab}</button></div>
<ErrorBoundary label="The {tab} settings" resetKey={tab}>
    <Thrower {fail} />
</ErrorBoundary>
