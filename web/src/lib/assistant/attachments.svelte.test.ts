// Attachments (plan 49 §8): uploaded on pick with their name in the query,
// shown as chips, removable, sent by id; for a third-party model nothing goes
// until each has been seen (or sending confirmed); an image for a model that
// can't read images is refused before upload.

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {ValidationError} from "#lib/api/native.js";
import {FAKE_ENGINE} from "#lib/testing/fakeEngine.js";
import type {AssistantApi} from "#ui/assistant/api.js";
import {liveAssistantApi} from "./live";
import {AssistantChat, ATTACHED_ONE, ATTACHMENTS_LOST, NO_VISION} from "#ui/assistant/chatStore.svelte.js";
import {decodeAttachment} from "#ui/assistant/decode.js";
import {hostedProfile, localProfile} from "#ui/assistant/fixtures.js";
import {pendingApi} from "#ui/assistant/testApi.js";
import type {WireAttachment, WireProfile, WireSession} from "#ui/assistant/types.js";
import AssistantChatView from "#ui/assistant/ui/AssistantChat.svelte";

const session = (profile: WireProfile, vision = false): WireSession => ({
    id: "s1",
    profile,
    capabilities: {tools: true, vision, contextWindow: null},
    promptVersion: 1,
});

const wire = (id: string, name: string, overrides: Partial<WireAttachment> = {}): WireAttachment => ({
    id,
    name,
    kind: "pdf",
    text: `| Item | Qty | Amount |\n| iCloud | 1 | $2.99 |`,
    notes: ["Read the text layer."],
    image: false,
    ...overrides,
});

const pdf = (name = "invoice.pdf") => new File(["%PDF-1.7 fake"], name, {type: "application/pdf"});
const png = (name = "receipt.png") => new File([new Uint8Array([137, 80, 78, 71])], name, {type: "image/png"});

function fake(profile: WireProfile = localProfile(), vision = false, overrides: Partial<AssistantApi> = {}) {
    let n = 0;
    const api = {
        ...pendingApi(),
        openSession: vi.fn(async () => session(profile, vision)),
        attach: vi.fn(async (_sid: string, name: string) => {
            n += 1;
            return wire(`a${n}`, name, name.endsWith(".png") ? {kind: "image", text: "", image: true} : {});
        }),
        send: vi.fn(async () => 1),
        ...overrides,
    } satisfies AssistantApi;
    return api;
}

afterEach(() => {
    vi.unstubAllGlobals();
});

describe("UNIT attachments", () => {
    it("decodes what an upload answers", () => {
        expect(decodeAttachment(wire("a1", "invoice.pdf"))).toEqual(wire("a1", "invoice.pdf"));
        expect(() => decodeAttachment({...wire("a1", "x"), kind: "zip"})).toThrow(/kind/);
    });

    it("posts the raw bytes with the name in the query", async () => {
        const calls: {url: string; init: RequestInit}[] = [];
        vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
            calls.push({url, init});
            return new Response(JSON.stringify(wire("a1", "Ünïcode & co.pdf")), {status: 200});
        });
        const file = pdf("Ünïcode & co.pdf");
        const answer = await liveAssistantApi(FAKE_ENGINE).attach("s1", file.name, file);
        expect(answer.id).toBe("a1");
        expect(calls[0].url).toBe(`${FAKE_ENGINE}/api/ai/sessions/s1/attachments?name=%C3%9Cn%C3%AFcode+%26+co.pdf`);
        expect(calls[0].init.method).toBe("POST");
        expect(calls[0].init.body).toBe(file);
        expect((calls[0].init.headers as Record<string, string>)["Content-Type"]).toBe("application/octet-stream");
    });

    it("passes the engine's refusal through verbatim", async () => {
        vi.stubGlobal("fetch", async () => new Response("this PDF has no text layer (a scan?); attach a picture of it instead", {status: 400}));
        await expect(liveAssistantApi(FAKE_ENGINE).attach("s1", "scan.pdf", pdf())).rejects.toThrow(
            "this PDF has no text layer (a scan?); attach a picture of it instead"
        );
    });

    it("opens the conversation, uploads on pick, and sends the ids, clearing the chips", async () => {
        const api = fake();
        const chat = new AssistantChat(() => api);
        await chat.attach([pdf("a.pdf"), pdf("b.pdf")]);
        expect(api.openSession).toHaveBeenCalledOnce();
        expect(api.attach).toHaveBeenCalledWith("s1", "a.pdf", expect.any(File));
        expect(chat.attachments.map((a) => [a.name, a.wire?.id])).toEqual([
            ["a.pdf", "a1"],
            ["b.pdf", "a2"],
        ]);
        expect(await chat.send("what is this?")).toBe(true);
        expect(api.send).toHaveBeenCalledWith("s1", "what is this?", ["a1", "a2"]);
        expect(chat.attachments).toEqual([]);
        expect(chat.items[0]).toMatchObject({
            kind: "user",
            text: "what is this?",
            attachments: [
                {name: "a.pdf", image: false},
                {name: "b.pdf", image: false},
            ],
        });
        chat.newChat();
    });

    it("sends an attachment with no words as a short note", async () => {
        const api = fake();
        const chat = new AssistantChat(() => api);
        await chat.attach([pdf()]);
        expect(await chat.send("  ")).toBe(true);
        expect(api.send).toHaveBeenCalledWith("s1", ATTACHED_ONE, ["a1"]);
        chat.newChat();
    });

    it("removes a chip from the next message only", async () => {
        const api = fake();
        const chat = new AssistantChat(() => api);
        await chat.attach([pdf("keep.pdf"), pdf("drop.pdf")]);
        chat.removeAttachment(chat.attachments[1].key);
        await chat.send("go");
        expect(api.send).toHaveBeenCalledWith("s1", "go", ["a1"]);
        chat.newChat();
    });

    it("shows an upload refusal verbatim and drops that chip", async () => {
        const api = fake(localProfile(), false, {
            attach: vi.fn(async () => {
                throw new ValidationError("this PDF has no text layer (a scan?); attach a picture of it instead");
            }),
        });
        const chat = new AssistantChat(() => api);
        await chat.attach([pdf("scan.pdf")]);
        expect(chat.attachments).toEqual([]);
        expect(chat.attachError).toBe("this PDF has no text layer (a scan?); attach a picture of it instead");
    });

    it("refuses an image before upload when the model can't read images", async () => {
        const api = fake(localProfile(), false);
        const chat = new AssistantChat(() => api);
        await chat.attach([png()]);
        expect(api.attach).not.toHaveBeenCalled();
        expect(chat.attachError).toBe(NO_VISION);
        const seeing = fake(localProfile(), true);
        const chat2 = new AssistantChat(() => seeing);
        await chat2.attach([png()]);
        expect(chat2.attachments[0]).toMatchObject({image: true, wire: {kind: "image"}});
    });

    it("holds a hosted send until every chip has been seen or confirmed", async () => {
        const api = fake(hostedProfile());
        const chat = new AssistantChat(() => api);
        await chat.attach([pdf("a.pdf"), pdf("b.pdf")]);
        expect(chat.unseen).toHaveLength(2);
        expect(await chat.send("go")).toBe(false);
        expect(api.send).not.toHaveBeenCalled();
        chat.markSeen(chat.attachments[0].key);
        expect(await chat.send("go")).toBe(false);
        chat.confirmAll();
        expect(await chat.send("go")).toBe(true);
        expect(api.send).toHaveBeenCalledOnce();
        chat.newChat();
    });

    it("doesn't hold a local send", async () => {
        const chat = new AssistantChat(() => fake(localProfile()));
        await chat.attach([pdf()]);
        expect(chat.attachmentsReady).toBe(true);
    });

    it("says attachments are gone when the conversation had to restart", async () => {
        const {ConflictError} = await import("#lib/api/native.js");
        let first = true;
        const api = fake(localProfile(), false, {
            send: vi.fn(async () => {
                if (first) {
                    first = false;
                    throw new ConflictError("the assistant's settings changed; start a new conversation");
                }
                return 1;
            }),
        });
        const chat = new AssistantChat(() => api);
        await chat.attach([pdf()]);
        expect(await chat.send("go")).toBe(false);
        expect(chat.attachments).toEqual([]);
        expect(chat.attachError).toBe(ATTACHMENTS_LOST);
        expect(api.send).toHaveBeenCalledOnce();
    });
});

describe("COMPONENT chat attachments", () => {
    it("attaches from the picker, previews exactly what is sent, and gates a hosted send on it", async () => {
        const api = fake(hostedProfile());
        const chat = new AssistantChat(() => api);
        render(AssistantChatView, {chat, profile: hostedProfile()});
        expect(screen.getByTestId("chat-attach")).toBeTruthy();
        const input = screen.getByTestId("chat-file-input") as HTMLInputElement;
        await fireEvent.change(input, {target: {files: [pdf("invoice.pdf")]}});
        const chip = await screen.findByTestId("attachment-chip");
        expect(chip.textContent).toContain("invoice.pdf");
        await fireEvent.input(screen.getByTestId("chat-input"), {target: {value: "split this"}});
        expect((screen.getByTestId("chat-send") as HTMLButtonElement).disabled).toBe(true);
        expect(screen.getByTestId("attachment-gate").textContent).toContain("Send to Anthropic");

        await fireEvent.click(within(chip).getAllByRole("button")[0]);
        const preview = screen.getByTestId("attachment-preview");
        expect(preview.textContent).toContain("This is exactly what will be sent to Anthropic, a third-party service.");
        expect(within(preview).getByTestId("attachment-text").textContent).toBe("| Item | Qty | Amount |\n| iCloud | 1 | $2.99 |");
        expect(within(preview).getByTestId("attachment-notes").textContent).toContain("Read the text layer.");
        await fireEvent.click(within(preview).getAllByRole("button", {name: "Close"})[0]);

        expect((screen.getByTestId("chat-send") as HTMLButtonElement).disabled).toBe(false);
        await fireEvent.click(screen.getByTestId("chat-send"));
        await vi.waitFor(() => expect(api.send).toHaveBeenCalledWith("s1", "split this", ["a1"]));
        expect(screen.getByTestId("chat-user-attachment").textContent).toContain("invoice.pdf");
        chat.newChat();
    });

    it("lets the user confirm sending to the hosted service without opening each", async () => {
        const api = fake(hostedProfile());
        const chat = new AssistantChat(() => api);
        render(AssistantChatView, {chat, profile: hostedProfile()});
        await chat.attach([pdf()]);
        await fireEvent.click(await screen.findByTestId("attachment-confirm"));
        expect(screen.queryByTestId("attachment-gate")).toBeNull();
        expect(chat.attachmentsReady).toBe(true);
    });

    it("attaches pasted files and removes a chip", async () => {
        const api = fake();
        const chat = new AssistantChat(() => api);
        render(AssistantChatView, {chat, profile: localProfile()});
        const pasted = new Event("paste", {bubbles: true, cancelable: true});
        Object.assign(pasted, {clipboardData: {files: [pdf("pasted.pdf")]}});
        screen.getByTestId("chat-input").dispatchEvent(pasted);
        expect(pasted.defaultPrevented).toBe(true);
        const chip = await screen.findByTestId("attachment-chip");
        await vi.waitFor(() => expect(chip.textContent).toContain("PDF"));
        await fireEvent.click(within(chip).getByTestId("attachment-remove"));
        expect(screen.queryByTestId("attachment-chip")).toBeNull();
    });

    it("shows an upload error next to the chips, verbatim", async () => {
        const chat = new AssistantChat(() =>
            fake(localProfile(), false, {
                attach: vi.fn(async () => {
                    throw new ValidationError("a conversation takes at most 20 attachments");
                }),
            })
        );
        render(AssistantChatView, {chat, profile: localProfile()});
        await chat.attach([pdf()]);
        expect((await screen.findByTestId("attachment-error")).textContent).toContain("a conversation takes at most 20 attachments");
    });

    it("shows an image from the local file in the preview, as a data URL", async () => {
        const chat = new AssistantChat(() => fake(localProfile(), true));
        render(AssistantChatView, {chat, profile: localProfile()});
        await chat.attach([png()]);
        await fireEvent.click(within(await screen.findByTestId("attachment-chip")).getAllByRole("button")[0]);
        const image = (await screen.findByTestId("attachment-image")) as HTMLImageElement;
        expect(image.getAttribute("src")?.startsWith("data:image/png;base64,")).toBe(true);
    });
});
