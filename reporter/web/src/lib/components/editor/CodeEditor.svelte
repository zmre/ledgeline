<!-- The report source in CodeMirror 6 (plan 57 §7), loaded on first use
     (./codeView.ts is its own chunk). Undo, search (mod+f), Tab indents;
     Escape then Tab moves focus on. mod+s and Escape are the page's. A plain
     textarea stands in if CodeMirror fails to load. -->
<script lang="ts">
    import {onMount} from "svelte";
    import type {CodeView} from "./codeView";
    import {lineEndingOf, withLineEnding} from "./lineEnding";

    let {value = $bindable(""), label, testid = "source-editor"}: {value?: string; label: string; testid?: string} = $props();

    let host = $state<HTMLDivElement | null>(null);
    let view = $state<CodeView | null>(null);
    let failed = $state(false);

    onMount(() => {
        let gone = false;
        let made: CodeView | null = null;
        import("./codeView")
            .then(({createCodeView}) => {
                if (gone || host === null) return;
                made = createCodeView(host, {doc: value, label, testid, onChange: (text) => (value = text)});
                view = made;
                made.focusAt(0);
            })
            .catch((error: unknown) => {
                console.error("The code editor didn't load", error);
                failed = true;
            });
        return () => {
            gone = true;
            made?.destroy();
        };
    });

    $effect(() => {
        const text = value;
        view?.setValue(text);
    });

    // The fallback textarea hands back "\n"-only text (the browser normalises
    // its value); a CRLF report keeps CRLF on save. The ending follows the
    // current value, so a report swapped in from outside brings its own.
    const setFallback = (text: string): void => {
        value = lineEndingOf(value) === "\r\n" ? withLineEnding(text, "\r\n") : text;
    };
</script>

{#if failed}
    <textarea class="textarea h-full w-full font-mono text-sm" aria-label={label} data-testid="{testid}-text" bind:value={() => value, setFallback}></textarea>
{:else}
    <div class="h-full min-h-0 overflow-hidden rounded border border-base-300 font-mono text-sm" bind:this={host} data-testid={testid}></div>
{/if}
