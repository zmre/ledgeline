<!-- A posting whose amount looks out of line with the journal's recent
     history: `10× usual`, `8% of usual`, `sign reversed`. Text, never colour
     alone, and the sentence behind it (what the scenario projects a month, and
     what the account averaged) is both the hover text and what a screen reader
     reads. The verdict is the engine's; this only draws it. -->
<script lang="ts">
    import type {AmountStyle} from "#lib/domain/types.js";
    import type {UnusualAmount} from "../../types";
    import {unusualLabel, unusualSentence} from "../../unusual";

    let {verdict, styles}: {verdict: UnusualAmount; styles: ReadonlyMap<string, AmountStyle>} = $props();

    const sentence = $derived(unusualSentence(verdict, styles));
</script>

<span
    class="inline-flex h-[1.125rem] shrink-0 cursor-help items-center gap-1 rounded-full border border-warning/40 bg-warning/10 px-1.5 font-sans text-[0.6875rem] leading-none whitespace-nowrap text-warning"
    title={sentence}
    data-testid="unusual-pill"
    data-kind={verdict.kind}
>
    <span aria-hidden="true">⚠</span>{unusualLabel(verdict)}<span class="sr-only">: {sentence}</span>
</span>
