<!-- The exact `account` line a save will write, with added tags in green and
     removed or changed ones in red. Always visible along the sheet's foot. -->
<script lang="ts">
    import type {DiffPiece} from "../model";

    let {name, pieces, removing = false}: {name: string; pieces: readonly DiffPiece[]; removing?: boolean} = $props();
</script>

<code class="block font-mono text-xs break-all {removing ? 'text-error-text line-through' : ''}" data-testid="accounts-directive">
    <span class="text-muted">account</span>
    {name}{#if pieces.length > 0}<span class="text-muted">&nbsp;&nbsp;;</span>
        {#each pieces as piece, i (i)}{#if i > 0}<span class="text-muted">, </span>{/if}{#if piece.kind === "ins"}<ins
                    class="rounded-sm bg-success/25 no-underline"
                    data-diff="ins"
                >
                    {piece.text}
                </ins>{:else if piece.kind === "del"}<del class="rounded-sm bg-error/15 text-error-text" data-diff="del">
                    {piece.text}
                </del>{:else if piece.kind === "note"}<span class="italic">{piece.text}</span>{:else}<span>{piece.text}</span>{/if}{/each}{/if}
</code>
