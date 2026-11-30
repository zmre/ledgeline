<!-- An invoice as its template renders it, in a frame, always by URL (both
     need the session cookie: invoicer PLAN A2):

     - `page` mode: MBR's own page for the saved file;
     - `preview` mode: the saved file through another template
       (`/.ledgeline-invoicer/preview`, under MBR's CSP).

     Never `srcdoc`: an about:srcdoc document inherits this window's CSP,
     whose `frame-ancestors 'none'` WebKit applies to it, so the window showed
     a blank frame (2026-11-23).

     Sandboxed with `allow-same-origin` and nothing else: no script in the
     page runs, so a template can never reach this window (or its token),
     while the page still loads MBR's assets with the session cookie and stays
     readable for sizing. A template needs no script to show an invoice; MBR's
     export-ready partial only matters inside a PDF export, which has its own
     webview.

     The frame never scrolls itself (plan 51 phase 4: on a phone a frame that
     could scroll a pixel or two panned under a finger in every direction).
     It is as tall as its page, measured again whenever the page or the room
     changes size (web fonts arriving, a narrower window, the UI scale), and a
     page that can't get as narrow as the room (most templates reflow; a
     fixed-width sheet doesn't) is laid out at its own width and shown scaled
     down to fit, whole (`paperFit`). The page around it never scrolls
     sideways because of an invoice.

     Links move only the frame, never the app. Outside links work as in
     NoteFrame: https through the shell's `frame-src` (the desktop window
     opens it in the browser and the frame stays put; a plain browser in
     `--server` mode loads it in the frame), mailto rewritten on each load to
     a same-origin hand-off (`handMailtoLinks`, lib/frameLinks.ts), which the
     desktop window opens in the mail app; in `--server` mode mailto links do
     nothing. -->
<script lang="ts">
    import {handMailtoLinks} from "../frameLinks";
    import {paperFit, scaledHeight} from "../paperFit";

    let {src, title, mode = "page"}: {src?: string; title: string; mode?: "page" | "preview"} = $props();

    let box = $state<HTMLDivElement | null>(null);
    let frame = $state<HTMLIFrameElement | null>(null);
    /** The frame's layout width in px; null until measured (then it is the box's full width). */
    let width = $state<number | null>(null);
    let scale = $state(1);
    /** The page's height at that width, unscaled. */
    let height = $state(1100);

    /**
     * Measure the page and fit it to the box. Synchronous: the frame is laid
     * out at the box's width to read how wide its page needs to be, then at
     * the fitted width with no height to read how tall the page is; the
     * browser paints only the result. A same-origin frame's layout is read
     * from here (`allow-same-origin`), no script runs inside it.
     */
    function fit(): void {
        const doc = frame?.contentDocument;
        const root = doc?.documentElement;
        if (frame === null || box === null || !root) return;
        const room = box.clientWidth;
        if (room <= 0) return;
        const style = frame.style;
        const previousHeight = style.height;
        style.width = `${room}px`;
        const next = paperFit(room, root.scrollWidth);
        style.width = `${next.width}px`;
        // At no height the page's scroll height is its own, not the frame's.
        style.height = "0px";
        const measured = root.scrollHeight;
        style.height = previousHeight;
        width = next.width;
        scale = next.scale;
        if (measured > 0) height = measured;
    }

    function loaded(): void {
        fit();
        if (frame === null) return;
        handMailtoLinks(frame);
        const doc = frame.contentDocument;
        // Web fonts change the page's height after load.
        void doc?.fonts?.ready.then(fit);
    }

    // The room: a resized window, the sidebar, the UI scale (the app's
    // padding is in rem). The page: whatever changes its size after load.
    $effect(() => {
        if (box === null || typeof ResizeObserver === "undefined") return;
        const observer = new ResizeObserver(() => fit());
        observer.observe(box);
        return () => observer.disconnect();
    });

    const boxHeight = $derived(scaledHeight(height, scale));
    const frameStyle = $derived(
        `width: ${width === null ? "100%" : `${width}px`}; height: ${height}px;` + (scale === 1 ? "" : ` transform: scale(${scale}); transform-origin: 0 0;`)
    );
</script>

{#if src !== undefined}
    <div
        bind:this={box}
        class="w-full overflow-hidden rounded-box border border-base-300 bg-white"
        style="height: {boxHeight}px"
        data-testid="invoice-paper"
        data-scale={scale}
    >
        <iframe
            bind:this={frame}
            {title}
            {src}
            sandbox="allow-same-origin"
            scrolling="no"
            class="block border-0 bg-white"
            style={frameStyle}
            onload={loaded}
            data-testid="invoice-frame"
            data-mode={mode}
        ></iframe>
    </div>
{/if}
