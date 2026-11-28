// The conversation store (plan 49) over a scripted API: sessions open lazily,
// a gone or stale session restarts transparently with a notice, polling runs
// only while someone is watching, and errors land in the transcript.

import {afterEach, describe, expect, it, vi} from "vitest";
import {ConflictError, NotFoundError} from "#lib/api/native.js";
import {ApiUnreachableError} from "#lib/api/client.js";
import type {AssistantApi} from "./api";
import {ATTACHED_ONE, AssistantChat, ENDED_NOTICE, RESTARTED_NOTICE} from "./chatStore.svelte";
import {localProfile} from "./fixtures";
import {pendingApi} from "./testApi";
import type {AiEvent, WireEvents, WireSession} from "./types";

const session = (id: string): WireSession => ({id, profile: localProfile(), capabilities: {tools: true, vision: false, contextWindow: null}, promptVersion: 1});

interface Script {
    api: AssistantApi;
    calls: string[];
    /** Answers for `events`, consumed in order; when empty, a poll waits until `release`. */
    polls: (WireEvents | Error)[];
    release: () => void;
}

function scripted(overrides: Partial<AssistantApi> = {}): Script {
    const calls: string[] = [];
    const polls: (WireEvents | Error)[] = [];
    let wake: (() => void) | null = null;
    let opened = 0;
    const api: AssistantApi = {
        ...pendingApi(),
        status: vi.fn(),
        config: vi.fn(),
        putProfile: vi.fn(),
        deleteProfile: vi.fn(),
        putKey: vi.fn(),
        deleteKey: vi.fn(),
        check: vi.fn(),
        setDefault: vi.fn(),
        dataset: vi.fn(),
        openSession: async (profile) => {
            opened += 1;
            calls.push(profile === undefined ? `open s${opened}` : `open s${opened} on ${profile}`);
            return session(`s${opened}`);
        },
        send: async (id, text) => {
            calls.push(`send ${id} ${text}`);
            return 1;
        },
        events: async (id, after, signal) => {
            calls.push(`events ${id} ${after}`);
            while (polls.length === 0) {
                await new Promise<void>((resolve, reject) => {
                    wake = resolve;
                    signal?.addEventListener("abort", () => reject(new Error("aborted")));
                });
            }
            const next = polls.shift() as WireEvents | Error;
            if (next instanceof Error) throw next;
            return next;
        },
        cancel: async (id) => {
            calls.push(`cancel ${id}`);
            return true;
        },
        close: async (id) => {
            calls.push(`close ${id}`);
        },
        ...overrides,
    };
    return {
        api,
        calls,
        polls,
        release: () => {
            wake?.();
            wake = null;
        },
    };
}

/** An event without its `seq`, per variant (a plain `Omit` over the union would merge them). */
type EventBody = AiEvent extends infer E ? (E extends AiEvent ? Omit<E, "seq"> : never) : never;

const turn = (seq: number, events: EventBody[], busy: boolean): WireEvents => ({
    events: events.map((e, i) => ({...e, seq: seq + i}) as AiEvent),
    next: seq + events.length - 1,
    busy,
});

let stops: (() => void)[] = [];
afterEach(() => {
    for (const stop of stops) stop();
    stops = [];
});

describe("UNIT AssistantChat", () => {
    it("opens a session on the first message, polls once after sending, and shows the answer", async () => {
        const s = scripted();
        s.polls.push(
            turn(
                1,
                [
                    {type: "turnStart", turn: 1, text: "hi"},
                    {type: "text", text: "Hello"},
                    {type: "turnEnd", reason: "done"},
                ],
                false
            )
        );
        const chat = new AssistantChat(() => s.api);
        expect(await chat.send("  hi  ")).toBe(true);
        await vi.waitFor(() => expect(chat.busy).toBe(false));
        expect(s.calls).toEqual(["open s1", "send s1 hi", "events s1 0"]);
        expect(chat.items.map((i) => [i.kind, "text" in i ? i.text : ""])).toEqual([
            ["user", "hi"],
            ["assistant", "Hello"],
        ]);
    });

    it("keeps polling a busy turn while watched, from the last next", async () => {
        const s = scripted();
        const chat = new AssistantChat(() => s.api);
        stops.push(chat.watch());
        s.polls.push(
            turn(1, [{type: "text", text: "a"}], true),
            turn(
                2,
                [
                    {type: "text", text: "b"},
                    {type: "turnEnd", reason: "done"},
                ],
                false
            )
        );
        await chat.send("q");
        await vi.waitFor(() => expect(chat.busy).toBe(false));
        expect(s.calls.filter((c) => c.startsWith("events"))).toEqual(["events s1 0", "events s1 1"]);
        expect(chat.items.at(-1)).toMatchObject({kind: "assistant", text: "ab"});
    });

    it("stops polling when nobody watches and resumes when someone does", async () => {
        const s = scripted();
        const chat = new AssistantChat(() => s.api);
        const stop = chat.watch();
        s.polls.push(turn(1, [{type: "text", text: "a"}], true));
        await chat.send("q");
        await vi.waitFor(() => expect(s.calls.filter((c) => c.startsWith("events"))).toHaveLength(2));
        stop(); // the second poll is waiting; closing the panel aborts it
        await new Promise((r) => setTimeout(r, 10));
        expect(chat.busy).toBe(true);
        s.polls.push(turn(2, [{type: "turnEnd", reason: "done"}], false));
        stops.push(chat.watch());
        await vi.waitFor(() => expect(chat.busy).toBe(false));
        expect(s.calls.filter((c) => c.startsWith("events")).at(-1)).toBe("events s1 1");
    });

    it("restarts on a session the engine dropped, says so, and sends again", async () => {
        let sends = 0;
        const s = scripted({
            send: async (id, text) => {
                sends += 1;
                s.calls.push(`send ${id} ${text}`);
                if (sends === 2) throw new ConflictError("the assistant's settings changed; start a new conversation");
                return sends;
            },
        });
        const changed = vi.fn();
        const chat = new AssistantChat(() => s.api, changed);
        s.polls.push(turn(1, [{type: "turnEnd", reason: "done"}], false));
        await chat.send("one");
        await vi.waitFor(() => expect(chat.busy).toBe(false));
        s.polls.push(turn(1, [{type: "turnEnd", reason: "done"}], false));
        await chat.send("two");
        await vi.waitFor(() => expect(chat.busy).toBe(false));
        expect(s.calls.filter((c) => !c.startsWith("events"))).toEqual(["open s1", "send s1 one", "send s1 two", "open s2", "send s2 two"]);
        expect(chat.items.filter((i) => i.kind === "notice").map((i) => ("text" in i ? i.text : ""))).toEqual([RESTARTED_NOTICE]);
        expect(changed).toHaveBeenCalledOnce();
    });

    it("restarts on a 404 the same way", async () => {
        let first = true;
        const s = scripted({
            send: async (id) => {
                if (first && id === "s1") {
                    first = false;
                    throw new NotFoundError("no such conversation; start a new one");
                }
                return 1;
            },
        });
        const chat = new AssistantChat(() => s.api);
        s.polls.push(turn(1, [{type: "turnEnd", reason: "done"}], false));
        expect(await chat.send("x")).toBe(true);
        expect(chat.session?.id).toBe("s2");
    });

    it("shows a refusal to open a session in the chat, as a sentence", async () => {
        const s = scripted({
            openSession: async () => {
                throw new ConflictError("no assistant profile is set up");
            },
        });
        const chat = new AssistantChat(() => s.api);
        expect(await chat.send("x")).toBe(false);
        expect(chat.busy).toBe(false);
        expect(chat.items.at(-1)).toEqual({key: expect.any(String), kind: "error", message: "No assistant profile is set up."});
    });

    it("doesn't send while a turn runs, or an empty message", async () => {
        const s = scripted();
        const chat = new AssistantChat(() => s.api);
        expect(await chat.send("   ")).toBe(false);
        await chat.send("first");
        expect(await chat.send("second")).toBe(false);
        expect(s.calls.filter((c) => c.startsWith("send"))).toEqual(["send s1 first"]);
        chat.newChat();
    });

    it("cancels the running turn", async () => {
        const s = scripted();
        const chat = new AssistantChat(() => s.api);
        stops.push(chat.watch());
        await chat.send("q");
        await chat.cancel();
        s.polls.push(turn(1, [{type: "turnEnd", reason: "cancelled"}], false));
        s.release();
        await vi.waitFor(() => expect(chat.busy).toBe(false));
        expect(s.calls).toContain("cancel s1");
        expect(chat.items.at(-1)).toMatchObject({kind: "ended", reason: "cancelled"});
    });

    it("ends the conversation when a poll finds it gone", async () => {
        const s = scripted();
        const chat = new AssistantChat(() => s.api);
        s.polls.push(new NotFoundError("no such conversation"));
        await chat.send("q");
        await vi.waitFor(() => expect(chat.busy).toBe(false));
        expect(chat.session).toBeNull();
        expect(chat.items.at(-1)).toMatchObject({kind: "notice", text: ENDED_NOTICE});
    });

    it("gives up after repeated poll failures and says so", async () => {
        vi.useFakeTimers();
        try {
            const s = scripted();
            const chat = new AssistantChat(() => s.api);
            stops.push(chat.watch());
            s.polls.push(new ApiUnreachableError("down"), new ApiUnreachableError("down"), new ApiUnreachableError("down"));
            await chat.send("q");
            await vi.advanceTimersByTimeAsync(5_000);
            expect(chat.busy).toBe(false);
            expect(chat.items.at(-1)).toMatchObject({kind: "error", message: "Lost touch with the assistant: Down."});
        } finally {
            vi.useRealTimers();
        }
    });

    it("New chat forgets the transcript and closes the engine's session", async () => {
        const s = scripted();
        const chat = new AssistantChat(() => s.api);
        s.polls.push(
            turn(
                1,
                [
                    {type: "text", text: "x"},
                    {type: "turnEnd", reason: "done"},
                ],
                false
            )
        );
        await chat.send("q");
        await vi.waitFor(() => expect(chat.busy).toBe(false));
        chat.draft = "half typed";
        chat.newChat();
        expect(chat.items).toEqual([]);
        expect(chat.session).toBeNull();
        expect(chat.draft).toBe("");
        await vi.waitFor(() => expect(s.calls).toContain("close s1"));
    });

    it("says so when there's no engine", async () => {
        const chat = new AssistantChat(() => null);
        expect(await chat.send("q")).toBe(false);
        expect(chat.items).toEqual([{key: expect.any(String), kind: "error", message: "Ledgeline isn't connected to its engine."}]);
    });

    it("toggles the panel and asks for focus when opening it", () => {
        const chat = new AssistantChat(() => null);
        const before = chat.focusRequests;
        chat.togglePanel();
        expect(chat.panelOpen).toBe(true);
        expect(chat.focusRequests).toBe(before + 1);
        chat.togglePanel();
        expect(chat.panelOpen).toBe(false);
    });

    it("shuts down: closes the panel and drops the chat", async () => {
        const s = scripted();
        const chat = new AssistantChat(() => s.api);
        s.polls.push(turn(1, [{type: "turnEnd", reason: "done"}], false));
        await chat.send("q");
        await vi.waitFor(() => expect(chat.busy).toBe(false));
        chat.openPanel();
        chat.shutDown();
        expect(chat.panelOpen).toBe(false);
        expect(chat.items).toEqual([]);
    });

    describe("choosing the profile", () => {
        /** A chat with one answered message, `text`. */
        async function answered(s: Script, text: string): Promise<AssistantChat> {
            const chat = new AssistantChat(() => s.api);
            s.polls.push(turn(1, [{type: "turnEnd", reason: "done"}], false));
            await chat.send(text);
            await vi.waitFor(() => expect(chat.busy).toBe(false));
            return chat;
        }

        it("opens the first session on the picked profile, and the default when none is picked", async () => {
            const s = scripted();
            const chat = new AssistantChat(() => s.api);
            expect(chat.switchPlan()).toEqual({confirm: false, prefill: null, attachments: false});
            chat.switchProfile("helper");
            s.polls.push(turn(1, [{type: "turnEnd", reason: "done"}], false));
            await chat.send("q");
            await vi.waitFor(() => expect(chat.busy).toBe(false));
            expect(s.calls[0]).toBe("open s1 on helper");
        });

        it("switching starts a new chat on the profile, with the last message back in the input and nothing sent", async () => {
            const s = scripted();
            const chat = await answered(s, "what did I spend on food?");
            expect(chat.switchPlan()).toEqual({confirm: true, prefill: "what did I spend on food?", attachments: false});
            const sentBefore = s.calls.filter((c) => c.startsWith("send")).length;
            chat.switchProfile("helper");
            expect(chat.items).toEqual([]);
            expect(chat.session).toBeNull();
            expect(chat.profileId).toBe("helper");
            expect(chat.draft).toBe("what did I spend on food?");
            await vi.waitFor(() => expect(s.calls).toContain("close s1"));
            // Nothing of the old chat went anywhere: no send, no new session until the user sends.
            expect(s.calls.filter((c) => c.startsWith("send"))).toHaveLength(sentBefore);
            expect(s.calls.filter((c) => c.startsWith("open"))).toEqual(["open s1"]);

            s.polls.push(turn(1, [{type: "turnEnd", reason: "done"}], false));
            await chat.send(chat.draft);
            await vi.waitFor(() => expect(chat.busy).toBe(false));
            expect(s.calls.slice(-3)).toEqual(["open s2 on helper", "send s2 what did I spend on food?", "events s2 0"]);
            // Only the new message is sent: the new session's first send is its only one.
            expect(s.calls.filter((c) => c.startsWith("send s2"))).toHaveLength(1);
        });

        it("keeps an unsent draft over the last message, and keeps the pick for the next New chat", async () => {
            const s = scripted();
            const chat = await answered(s, "first");
            chat.draft = "half typed";
            expect(chat.switchPlan().prefill).toBe("half typed");
            chat.switchProfile("helper");
            expect(chat.draft).toBe("half typed");
            chat.newChat();
            expect(chat.profileId).toBe("helper");
        });

        it("says attachments aren't carried, and doesn't put back the attachments-only stand-in", async () => {
            const s = scripted();
            const chat = new AssistantChat(() => s.api);
            chat.items = [{key: "u", kind: "user", text: ATTACHED_ONE, turn: 1, attachments: [{name: "bill.pdf", image: false}]}];
            expect(chat.switchPlan()).toEqual({confirm: true, prefill: null, attachments: true});
            chat.switchProfile("helper");
            expect(chat.draft).toBe("");
        });

        it("forgets a pick whose profile is gone", () => {
            const chat = new AssistantChat(() => null);
            chat.switchProfile("helper");
            chat.keepChoiceWithin(["helper", "local"]);
            expect(chat.profileId).toBe("helper");
            chat.keepChoiceWithin(["local"]);
            expect(chat.profileId).toBeNull();
        });
    });
});
