<!-- The assistant's side panel (plan 49, `mod+j`): pinned to the right edge
     under the app header, over the page on a narrow window and beside it on a
     wide one (the layout makes room). Not a modal: the page stays usable, and
     Tab moves between them. Escape closes it from anywhere (`dismissible`,
     the app's shared overlay rule, so a dialog opened over it takes Escape
     first) and focus goes back to where it was.

     Rendered only while the engine says the assistant is on (A1); the root
     layout mounts it and supplies the way to its full view. -->
<script lang="ts">
    import {dismissible} from "#ui/keys/dismissible.js";
    import type {AssistantChat as Chat} from "../chatStore.svelte";
    import type {WireProfile} from "../types";
    import AssistantChat from "./AssistantChat.svelte";

    let {
        chat,
        profile,
        profiles = [],
        top = 0,
        onOpenFullView,
    }: {
        chat: Chat;
        profile: WireProfile | null;
        profiles?: readonly WireProfile[];
        top?: number;
        /** Go to the app's full assistant view (Ledgeline: `/assistant`), where results show. */
        onOpenFullView: () => void;
    } = $props();
    let root: HTMLElement | undefined = $state();

    // Poll a running turn only while the panel is open.
    $effect(() => chat.watch());

    // The panel isn't modal, so the page's own bindings stay live under it, and
    // several pages bind plain Enter (the journal's "Edit transaction", reports,
    // holdings). The window keymap would take Enter on a focused panel button
    // (Approve, Undo, a tool call's summary) and prevent its click. Pressing a
    // control is the control's: click it here and claim the key, the same rule
    // the review and match overlays follow with their `activateFocused`.
    const ACTIVATABLE = "button:not([disabled]), summary, a[href], [role='button']";
    function onkeydown(event: KeyboardEvent): void {
        if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        if (event.key !== "Enter" && event.key !== " ") return;
        const target = event.target;
        if (!(target instanceof HTMLElement) || !target.matches(ACTIVATABLE)) return;
        event.preventDefault();
        target.click();
    }
    // Attached here rather than as an attribute: an <aside> with a key handler reads as an
    // interactive landmark to the a11y lint, and it isn't one; it only routes its buttons' keys.
    $effect(() => {
        if (root === undefined) return;
        const el = root;
        el.addEventListener("keydown", onkeydown);
        return () => el.removeEventListener("keydown", onkeydown);
    });
</script>

<aside
    class="fixed right-0 bottom-0 z-20 flex w-full flex-col border-l border-base-content/10 bg-base-100 shadow-xl md:w-[28rem]"
    style:top="{top}px"
    data-testid="assistant-panel"
    bind:this={root}
    use:dismissible={{onDismiss: () => chat.closePanel()}}
>
    <AssistantChat
        {chat}
        {profile}
        {profiles}
        onClose={() => chat.closePanel()}
        onOpenResults={() => {
            chat.closePanel();
            onOpenFullView();
        }}
    />
</aside>
