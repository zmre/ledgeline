// What the demo draws over the app: a chip for each key pressed (so a viewer
// sees it is all keyboard) and a caption naming the shot. Injected by the
// spec only; the app has no such feature.
import type {Page} from "@playwright/test";

/** Installs the key-chip listener before any page script runs. */
export async function installKeyChips(page: Page): Promise<void> {
    await page.addInitScript(() => {
        const SYMBOLS: Record<string, string> = {
            Meta: "⌘",
            Control: "⌃",
            Shift: "⇧",
            Alt: "⌥",
            Enter: "↵",
            Escape: "esc",
            Tab: "⇥",
            ArrowLeft: "←",
            ArrowRight: "→",
            ArrowUp: "↑",
            ArrowDown: "↓",
            Backspace: "⌫",
            " ": "space",
        };
        const MODIFIERS = new Set(["Meta", "Control", "Shift", "Alt"]);
        const typing = (target: EventTarget | null) =>
            target instanceof HTMLElement && (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName));
        const label = (event: KeyboardEvent): string | null => {
            if (MODIFIERS.has(event.key)) return null;
            const combo = (event.metaKey || event.ctrlKey || event.altKey) as boolean;
            // In a field, only shortcuts and Escape are commands; the rest is typing.
            if (typing(event.target) && !combo && event.key !== "Escape") return null;
            const parts = [event.ctrlKey && "⌃", event.altKey && "⌥", event.shiftKey && event.key.length > 1 && "⇧", event.metaKey && "⌘"].filter(Boolean);
            const key = SYMBOLS[event.key] ?? event.key;
            return [...parts, key].join("");
        };
        const tray = (): HTMLElement => {
            let el = document.getElementById("demo-keys");
            if (el) return el;
            el = document.createElement("div");
            el.id = "demo-keys";
            el.setAttribute("style", "position:fixed;right:28px;bottom:28px;z-index:2147483647;display:flex;gap:8px;pointer-events:none;");
            document.documentElement.appendChild(el);
            return el;
        };
        window.addEventListener(
            "keydown",
            (event) => {
                const text = label(event);
                if (!text) return;
                const chip = document.createElement("kbd");
                chip.textContent = text;
                chip.setAttribute(
                    "style",
                    [
                        "font:600 22px/1 ui-monospace,SFMono-Regular,Menlo,monospace",
                        "color:#fff",
                        "background:rgba(232,89,12,.92)",
                        "border-radius:10px",
                        "padding:10px 14px",
                        "box-shadow:0 6px 24px rgba(0,0,0,.45)",
                        "transition:opacity .35s ease,transform .35s ease",
                    ].join(";")
                );
                const host = tray();
                host.appendChild(chip);
                while (host.childElementCount > 4) host.firstElementChild?.remove();
                setTimeout(() => {
                    chip.style.opacity = "0";
                    chip.style.transform = "translateY(8px)";
                    setTimeout(() => chip.remove(), 400);
                }, 1100);
            },
            true
        );
    });
}

/**
 * Shows `text` as the shot's caption (bottom centre), replacing any earlier one,
 * and fades it out after `ms` so it never sits over what the viewer should
 * watch. Empty hides it.
 */
export async function caption(page: Page, text: string, ms = 2400): Promise<void> {
    await page.evaluate(
        ([value, duration]) => {
            document.getElementById("demo-caption")?.remove();
            if (!value) return;
            const el = document.createElement("div");
            el.id = "demo-caption";
            el.textContent = value;
            el.setAttribute(
                "style",
                [
                    "position:fixed",
                    "left:50%",
                    "bottom:28px",
                    "transform:translateX(-50%)",
                    "z-index:2147483646",
                    "pointer-events:none",
                    "font:600 22px/1.2 ui-sans-serif,system-ui,-apple-system,sans-serif",
                    "color:#fff",
                    "background:rgba(17,24,39,.88)",
                    "border:1px solid rgba(255,255,255,.18)",
                    "border-radius:999px",
                    "padding:12px 24px",
                    "box-shadow:0 8px 30px rgba(0,0,0,.5)",
                    "white-space:nowrap",
                    "transition:opacity .4s ease",
                ].join(";")
            );
            document.documentElement.appendChild(el);
            setTimeout(() => {
                el.style.opacity = "0";
                setTimeout(() => el.remove(), 450);
            }, duration as number);
        },
        [text, ms] as const
    );
}

/** One box around everything `selector` matches, drawn for `ms` then removed. */
export async function highlight(page: Page, selector: string, ms = 1600): Promise<void> {
    await page.evaluate(
        ([sel, duration]) => {
            const rects = [...document.querySelectorAll(sel as string)].map((match) => match.getBoundingClientRect());
            if (rects.length === 0) return;
            const left = Math.min(...rects.map((r) => r.left));
            const top = Math.min(...rects.map((r) => r.top));
            const width = Math.max(...rects.map((r) => r.right)) - left;
            const height = Math.max(...rects.map((r) => r.bottom)) - top;
            const el = document.createElement("div");
            el.setAttribute(
                "style",
                `position:fixed;left:${left - 4}px;top:${top - 3}px;width:${width + 8}px;height:${height + 6}px;` +
                    "border:3px solid #e8590c;border-radius:8px;z-index:2147483645;pointer-events:none;box-shadow:0 0 0 4px rgba(232,89,12,.25);"
            );
            document.documentElement.appendChild(el);
            setTimeout(() => el.remove(), duration as number);
        },
        [selector, ms] as const
    );
}
