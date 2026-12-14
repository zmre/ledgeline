<!-- Test double: a panel that throws while rendering when told to. -->
<script lang="ts">
    let {fail}: {fail: {message: string | null}} = $props();

    function content(): string {
        if (fail.message !== null) throw new Error(fail.message);
        return "panel content";
    }
</script>

<p data-testid="panel">{content()}</p>
