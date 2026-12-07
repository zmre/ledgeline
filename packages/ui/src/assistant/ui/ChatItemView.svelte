<!-- One transcript entry (plan 49): a message, or one of the lines that show
     what the assistant did. Every tool result is a "Sent to <profile>" line
     whose expander shows exactly what went to the model (§4.2); with a
     third-party service it carries a marker saying so. Tool calls and the
     model's thinking are collapsed. Native <details>, so each expander is a
     keyboard stop that Enter or Space opens. -->
<script lang="ts">
    import {TURN_END_TEXT, type ChatItem} from "../transcript";
    import type {WireProfile} from "../types";
    import type {AssistantChat} from "../chatStore.svelte";
    import ProposalCard from "../proposals/ProposalCard.svelte";
    import Markdown from "./Markdown.svelte";

    let {
        item,
        profile,
        onShow,
        onTable,
        chat,
    }: {
        item: ChatItem;
        profile: WireProfile | null;
        /** Open a dataset or view line in the results pane. */
        onShow?: (item: Extract<ChatItem, {kind: "dataset" | "view"}>) => void;
        /** Open a table typed in an answer in the results pane. */
        onTable?: (header: string[], rows: string[][]) => void;
        /** The conversation, for a proposal card's actions. */
        chat?: AssistantChat;
    } = $props();

    const VIEW_KINDS: Record<string, string> = {
        table: "table",
        bar: "bar chart",
        stacked_bar: "stacked bar chart",
        line: "line chart",
        area: "area chart",
        pie: "pie chart",
        waterfall: "waterfall chart",
    };

    const hosted = $derived(profile?.network === "hosted");
    const profileName = $derived(profile?.name ?? "the assistant");
</script>

{#if item.kind === "user"}
    <div class="ml-8 flex flex-col items-end gap-1 self-end">
        <div class="rounded-box bg-base-200 px-3 py-2 whitespace-pre-wrap" data-testid="chat-user">{item.text}</div>
        {#if item.attachments !== undefined && item.attachments.length > 0}
            <ul class="flex flex-wrap justify-end gap-1" aria-label="Attached">
                {#each item.attachments as file, i (i)}
                    <li class="flex items-center gap-1 rounded-box border border-base-content/15 px-2 py-0.5 text-xs" data-testid="chat-user-attachment">
                        <span class="badge badge-ghost badge-xs">{file.image ? "Image" : "File"}</span>
                        <span class="max-w-48 truncate" title={file.name}>{file.name}</span>
                    </li>
                {/each}
            </ul>
        {/if}
    </div>
{:else if item.kind === "assistant"}
    <div class="mr-4" data-testid="chat-assistant"><Markdown source={item.text} unverified={item.unverified ?? []} {onTable} /></div>
{:else if item.kind === "reasoning"}
    <details class="text-sm text-muted opacity-80" data-testid="chat-reasoning">
        <summary class="cursor-pointer select-none">Thinking</summary>
        <p class="mt-1 border-l-2 border-base-content/15 pl-2 whitespace-pre-wrap">{item.text}</p>
    </details>
{:else if item.kind === "toolCall"}
    <details class="text-sm text-muted" data-testid="chat-tool-call">
        <summary class="cursor-pointer select-none">Used <span class="font-mono">{item.name}</span></summary>
        <pre class="mt-1 max-h-64 overflow-auto rounded-box bg-base-200 p-2 text-xs">{item.arguments}</pre>
    </details>
{:else if item.kind === "toolResult"}
    <details class="text-sm {hosted ? '' : 'text-muted'}" data-testid="chat-tool-result" data-hosted={hosted ? "" : undefined}>
        <summary class="cursor-pointer select-none">
            {#if hosted}<span class="badge badge-outline badge-xs badge-warning" title="A third-party service">third party</span>{/if}
            Sent to {profileName}: {item.summary}
            {#if !item.ok}<span class="text-error-text">(failed)</span>{/if}
        </summary>
        <pre class="mt-1 max-h-80 overflow-auto rounded-box bg-base-200 p-2 text-xs whitespace-pre-wrap" data-testid="chat-sent">{item.sent}</pre>
    </details>
{:else if item.kind === "proposal"}
    {#if chat !== undefined}<ProposalCard {item} {chat} />{/if}
{:else if item.kind === "dataset"}
    <p class="flex flex-wrap items-center gap-2 text-sm text-muted" data-testid="chat-dataset">
        <span>Dataset {item.datasetId}: {item.title} ({item.rows.toLocaleString()} {item.rows === 1 ? "row" : "rows"})</span>
        {#if onShow !== undefined}<button type="button" class="btn btn-ghost btn-xs" onclick={() => onShow(item)} data-testid="chat-dataset-show">
                Show
            </button>{/if}
    </p>
{:else if item.kind === "view"}
    <p class="flex flex-wrap items-center gap-2 text-sm" data-testid="chat-view">
        <span>Showing {item.title} as a {VIEW_KINDS[item.spec.kind] ?? item.spec.kind}.</span>
        {#if onShow !== undefined}<button type="button" class="btn btn-ghost btn-xs" onclick={() => onShow(item)} data-testid="chat-view-open">
                Open
            </button>{/if}
    </p>
{:else if item.kind === "notice"}
    <p class="text-sm text-muted" data-testid="chat-notice">{item.text}</p>
{:else if item.kind === "error"}
    <p class="rounded-box border border-error/40 px-3 py-2 text-sm text-error-text" role="alert" data-testid="chat-error">{item.message}</p>
{:else if item.kind === "ended"}
    <p class="text-sm text-muted" data-testid="chat-ended">{TURN_END_TEXT[item.reason]}</p>
{/if}
