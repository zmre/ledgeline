<!-- The assistant's answer as Markdown (plan 49 §4.4). Renders the token tree
     from `../markdown.ts` with text interpolation only: no `{@html}`, so raw
     HTML in the model's text is shown as text, images are the words
     "[image: alt]" and never load, and a link is its text followed by its full
     URL, not something to click (the SPA has no external-link prompt to send
     a click through). -->
<script lang="ts">
    import {markNumbers, parseMarkdown, plainText, type Block, type Inline} from "../markdown";

    let {
        source,
        unverified = [],
        onTable,
    }: {
        source: string;
        /** Numbers in this answer that no tool result contained (§6.4): marked "not from your books". Never in code. */
        unverified?: readonly string[];
        /** Offers "Open in results" under each table, to chart what the model typed. */
        onTable?: (header: string[], rows: string[][]) => void;
    } = $props();

    const UNVERIFIED_TITLE = "Not from your books: no tool result in this conversation contains this number";

    const blocks = $derived(parseMarkdown(source));

    const ALIGN: Record<string, string> = {left: "text-left", center: "text-center", right: "text-right"};
    const HEADING_SIZE = ["", "text-lg", "text-base", "text-base", "text-sm", "text-sm", "text-sm"];
</script>

{#snippet inlines(list: Inline[])}
    <!-- Svelte trims whitespace at the edges of each branch, so text runs stay
         joined exactly as parsed; the only space added is the `{" "}` before a
         link's URL, written as an expression so it can't be trimmed or leak
         out when there is no URL to show. -->
    {#each list as node, at (at)}
        {#if node.type === "text"}
            {#if unverified.length === 0}
                {node.text}
            {:else}
                {#each markNumbers(node.text, unverified) as segment, i (i)}
                    {#if segment.unverified}
                        <span class="ll-unverified" title={UNVERIFIED_TITLE} data-md-unverified>{segment.text}</span>
                    {:else}
                        {segment.text}
                    {/if}
                {/each}
            {/if}
        {:else if node.type === "code"}
            <code class="ll-md-code">{node.text}</code>
        {:else if node.type === "strong"}
            <strong>{@render inlines(node.children)}</strong>
        {:else if node.type === "em"}
            <em>{@render inlines(node.children)}</em>
        {:else if node.type === "link"}
            <!-- eslint-disable-next-line svelte/no-useless-mustaches -- an expression, so the space before the URL is never trimmed -->
            <span class="ll-md-link">{@render inlines(node.children)}</span>{#if plainText(node.children) !== node.url}{" "}<span
                    class="text-xs break-all text-muted"
                    data-md-url
                >
                    ({node.url})
                </span>{/if}
        {:else if node.type === "image"}
            <span class="text-muted" data-md-image>[image: {node.alt}]</span>
        {:else if node.type === "break"}
            <br />
        {/if}
    {/each}
{/snippet}

{#snippet render(list: Block[])}
    {#each list as block, at (at)}
        {#if block.type === "paragraph"}
            <p>{@render inlines(block.children)}</p>
        {:else if block.type === "heading"}
            <p class="font-semibold {HEADING_SIZE[block.level]}" role="heading" aria-level={block.level + 2}>{@render inlines(block.children)}</p>
        {:else if block.type === "list"}
            {#if block.ordered}
                <ol class="list-decimal pl-6" start={block.start}>
                    {#each block.items as item, i (i)}<li>{@render render(item)}</li>{/each}
                </ol>
            {:else}
                <ul class="list-disc pl-6">
                    {#each block.items as item, i (i)}<li>{@render render(item)}</li>{/each}
                </ul>
            {/if}
        {:else if block.type === "code"}
            <pre class="overflow-x-auto rounded-box bg-base-200 p-2 text-xs"><code data-lang={block.lang || undefined}>{block.text}</code></pre>
        {:else if block.type === "blockquote"}
            <blockquote class="border-l-4 border-base-content/20 pl-3 text-muted">{@render render(block.children)}</blockquote>
        {:else if block.type === "table"}
            <div class="overflow-x-auto">
                <table class="table w-auto table-xs">
                    <thead>
                        <tr>
                            {#each block.header as cell, c (c)}<th class={ALIGN[block.align[c] ?? ""] ?? ""}>{@render inlines(cell)}</th>{/each}
                        </tr>
                    </thead>
                    <tbody>
                        {#each block.rows as row, r (r)}
                            <tr>
                                {#each row as cell, c (c)}<td class={ALIGN[block.align[c] ?? ""] ?? ""}>{@render inlines(cell)}</td>{/each}
                            </tr>
                        {/each}
                    </tbody>
                </table>
            </div>
            {#if onTable !== undefined}
                <div>
                    <button
                        type="button"
                        class="btn btn-ghost btn-xs"
                        onclick={() =>
                            onTable(
                                block.header.map(plainText),
                                block.rows.map((row) => row.map(plainText))
                            )}
                        data-testid="md-table-open"
                    >
                        Open in results
                    </button>
                </div>
            {/if}
        {:else if block.type === "rule"}
            <hr class="border-base-content/20" />
        {/if}
    {/each}
{/snippet}

<div class="ll-markdown flex flex-col gap-2 break-words">
    {@render render(blocks)}
</div>

<style>
    .ll-markdown :global(li > p) {
        margin: 0;
    }
    .ll-markdown :global(li + li) {
        margin-top: 0.125rem;
    }
    .ll-markdown :global(.ll-md-code) {
        font-family: var(--font-mono, ui-monospace, monospace);
        font-size: 0.875em;
        padding: 0 0.25em;
        border-radius: 0.25rem;
        background: color-mix(in oklab, var(--color-base-content) 8%, transparent);
    }
    .ll-markdown :global(.ll-unverified) {
        text-decoration: underline dotted;
        text-decoration-thickness: 1px;
        text-underline-offset: 0.2em;
        cursor: help;
    }
    .ll-markdown :global(.ll-md-link) {
        text-decoration: underline;
        text-decoration-style: dotted;
    }
</style>
