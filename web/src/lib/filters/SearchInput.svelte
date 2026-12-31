<script lang="ts">
    // The journal's search: any text, or an hledger query. Local text echoes
    // the store, so an outside change (a removed chip, a reset, the URL)
    // refreshes the field. The field, its suggestions and its `/` key are
    // `QueryField`'s.
    import {filters} from "#lib/stores/filters.svelte.js";
    import QueryField from "./QueryField.svelte";

    /**
     * How long a pause means "done typing".
     *
     * 150 ms was shorter than the gap between one keystroke and the next for an
     * ordinary typist, so it fired MID-WORD and every character paid for a full
     * re-derivation of the journal view. That is affordable under the default
     * last-90-days filter and not remotely affordable under "All time": one
     * filter change there measured 279 ms at 150k transactions in node, and the
     * app ships in WKWebView against a journal larger than the fixture.
     *
     * 300 ms clears the inter-keystroke interval of even a fast typist while
     * staying inside the ~400 ms where a deferred result still reads as
     * responsive. Nothing the user is LOOKING at waits on it — `text` is local
     * state, so the field itself echoes every keystroke immediately; only the
     * expensive downstream work is deferred.
     */
    const DEBOUNCE_MS = 300;

    // Writable derived: tracks the store, but user keystrokes override it
    // locally until the debounced setQuery lands.
    let text = $derived(filters.value.query);
    let timer: ReturnType<typeof setTimeout> | null = null;

    function apply(): void {
        if (timer !== null) clearTimeout(timer);
        timer = null;
        if (text !== filters.value.query) filters.setQuery(text);
    }

    function onInput(next: string): void {
        text = next;
        if (timer !== null) clearTimeout(timer);
        timer = setTimeout(apply, DEBOUNCE_MS);
    }
</script>

<QueryField
    value={text}
    place="journal"
    label="Search transactions"
    placeholder="description, amount, account, comment…"
    clearLabel="Clear search"
    keyId="journal-search"
    {onInput}
    onApply={apply}
/>
