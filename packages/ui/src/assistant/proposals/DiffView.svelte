<!-- One file of a proposal as a unified diff (plan 49 §7.2): the file's name,
     how many lines it adds and removes, and the diff itself with added and
     removed lines tinted. Every line is a text node, so whatever a line holds
     (`+<img src=x onerror=…>`) is shown as text. The +/- sign stays in the
     text, so the colour is never the only mark. Long diffs scroll. -->
<script lang="ts">
    import type {ProposalFile} from "../types";
    import {diffLines, diffStats, type DiffLineKind} from "./diff";

    let {file, open = false}: {file: ProposalFile; open?: boolean} = $props();

    const lines = $derived(diffLines(file.diff));
    const stats = $derived(diffStats(lines));

    const LINE_CLASS: Record<DiffLineKind, string> = {
        add: "bg-success/15",
        del: "bg-error/15",
        hunk: "text-info",
        meta: "text-muted",
        context: "",
    };
</script>

<details class="rounded-box border border-base-content/10" {open} data-testid="proposal-diff">
    <summary class="flex cursor-pointer items-center gap-2 px-2 py-1 text-xs select-none">
        <span class="font-mono">{file.id}</span>
        <span class="text-muted">+{stats.added} −{stats.removed}</span>
    </summary>
    <pre class="max-h-96 overflow-auto border-t border-base-content/10 p-0 text-xs leading-5"><code class="block min-w-max"
            >{#each lines as line, i (i)}<span class="block px-2 whitespace-pre {LINE_CLASS[line.kind]}" data-kind={line.kind}
                    >{line.text === "" ? " " : line.text}</span
                >{/each}</code
        ></pre>
</details>
