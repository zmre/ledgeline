<!-- "Copy details": puts a bug-report-ready description of an error on the
     clipboard, and says whether that worked. -->
<script lang="ts">
    let {text, class: className = "btn btn-sm"}: {text: () => string; class?: string} = $props();

    let state = $state<"idle" | "copied" | "failed">("idle");

    async function copy(): Promise<void> {
        try {
            await navigator.clipboard.writeText(text());
            state = "copied";
        } catch {
            state = "failed";
        }
    }
</script>

<button type="button" class={className} onclick={() => void copy()}>
    {state === "copied" ? "Copied" : state === "failed" ? "Couldn't copy" : "Copy details"}
</button>
