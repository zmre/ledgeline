// Settings › Assistant (plan 49): says it's off and how to turn it on, or that
// the build lacks it; adds a local profile; and puts the third-party warnings
// in front of raising a hosted profile's access (§4.2, A7).

import {fireEvent, render, screen, within} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {NativeApiUnavailableError, ValidationError} from "#lib/api/native.js";
import type {AssistantApi} from "../api";
import {configBody, hostedProfile, localProfile, OFF_STATUS, statusBody} from "../fixtures";
import {AssistantStatus} from "../statusStore.svelte";
import {pendingApi} from "../testApi";
import type {WireAiConfig, WireAiStatus, WireDiscovery} from "../types";
import AssistantSettingsPanel from "./AssistantSettingsPanel.svelte";

function fake(initial: WireAiConfig, status: WireAiStatus = statusBody()) {
    let config = initial;
    let current = status;
    const api = {
        ...pendingApi(),
        status: vi.fn(async () => current),
        config: vi.fn(async () => config),
        putProfile: vi.fn<AssistantApi["putProfile"]>(async () => config),
        deleteProfile: vi.fn(async (id: string) => (config = {...config, profiles: config.profiles.filter((p) => p.id !== id)})),
        putKey: vi.fn(async () => config),
        deleteKey: vi.fn(async () => config),
        check: vi.fn(async () => ({
            reachable: true,
            checked: true,
            models: ["qwen3-30b", "llama"],
            modelFound: true,
            capabilities: {tools: true, vision: false, contextWindow: 32768},
            message: null,
        })),
        setDefault: vi.fn(async (id: string | null) => (config = {...config, default: id})),
        discover: vi.fn<AssistantApi["discover"]>(() => new Promise<never>(() => {})),
        openSession: vi.fn(),
        send: vi.fn(),
        events: vi.fn(),
        cancel: vi.fn(),
        dataset: vi.fn(),
        close: vi.fn(),
    } satisfies AssistantApi;
    return {
        api,
        setConfig: (next: WireAiConfig) => (config = next),
        setStatus: (next: WireAiStatus) => (current = next),
    };
}

async function mount(api: AssistantApi): Promise<AssistantStatus> {
    const status = new AssistantStatus();
    await status.connect("http://engine.test", api);
    render(AssistantSettingsPanel, {status});
    return status;
}

const served = (models: string[]): WireDiscovery => ({
    reachable: true,
    checked: true,
    models,
    modelFound: null,
    capabilities: {tools: true, vision: false, contextWindow: null},
    message: null,
});

/** The model field's suggestions. */
const suggested = (): string[] => [...document.querySelectorAll("datalist option")].map((o) => (o as HTMLOptionElement).value);

afterEach(() => {
    vi.useRealTimers();
});

describe("COMPONENT AssistantSettingsPanel", () => {
    it("says the assistant is off and how to turn it on", async () => {
        const {api} = fake(configBody({profiles: [], default: null, active: null}), OFF_STATUS);
        await mount(api);
        await vi.waitFor(() => expect(screen.getByText("No profiles yet.")).toBeTruthy());
        expect(screen.getByTestId("ai-state").textContent).toContain("The assistant is off.");
        expect(screen.getByTestId("ai-state").textContent).toContain("To turn it on, add a profile");
    });

    it("says when this build doesn't include the assistant", async () => {
        const {api} = fake(configBody());
        api.status.mockRejectedValue(new NativeApiUnavailableError("no"));
        api.config.mockRejectedValue(new NativeApiUnavailableError("no"));
        await mount(api);
        await vi.waitFor(() => expect(screen.getByTestId("ai-not-built").textContent).toBe("This build of Ledgeline doesn't include the assistant."));
        expect(screen.queryByTestId("ai-add")).toBeNull();
    });

    it("shows a ledger's own choice and how to change it", async () => {
        const {api} = fake(configBody({disabledForLedger: true, active: null}), {...OFF_STATUS, configured: true, disabledForLedger: true});
        await mount(api);
        await vi.waitFor(() => expect(screen.getByTestId("ai-ledger-override").textContent).toContain("enabled = false"));
        expect(screen.getByTestId("ai-state").textContent).toContain("off for these books");
    });

    it("adds a local profile with an id from its name, then re-reads the status", async () => {
        const {api, setStatus} = fake(configBody({profiles: [], default: null, active: null}), OFF_STATUS);
        const status = await mount(api);
        await fireEvent.click(await screen.findByTestId("ai-add"));
        await fireEvent.input(screen.getByTestId("ai-name"), {target: {value: "Qwen on this Mac"}});
        expect((screen.getByTestId("ai-id") as HTMLInputElement).value).toBe("qwen-on-this-mac");
        await fireEvent.input(screen.getByTestId("ai-url"), {target: {value: "http://127.0.0.1:8080/v1"}});
        expect(screen.getByTestId("ai-network").textContent).toBe("This server is on your network.");
        await fireEvent.input(screen.getByTestId("ai-model"), {target: {value: "qwen3"}});
        setStatus(statusBody());
        await fireEvent.click(screen.getByTestId("ai-save"));
        await vi.waitFor(() => expect(api.putProfile).toHaveBeenCalled());
        expect(api.putProfile).toHaveBeenCalledWith(
            "qwen-on-this-mac",
            {name: "Qwen on this Mac", kind: "openai-compatible", model: "qwen3", access: "propose", url: "http://127.0.0.1:8080/v1"},
            undefined
        );
        await vi.waitFor(() => expect(status.enabled).toBe(true));
        expect(screen.queryByTestId("ai-profile-editor")).toBeNull();
    });

    it("shows the engine's refusal next to the form", async () => {
        const {api} = fake(configBody());
        api.putProfile.mockRejectedValue(new ValidationError("url must be an http or https URL"));
        await mount(api);
        await fireEvent.click(await screen.findByRole("button", {name: "Edit"}));
        await fireEvent.click(screen.getByTestId("ai-save"));
        await vi.waitFor(() => expect(screen.getByTestId("ai-editor-error").textContent).toBe("Url must be an http or https URL."));
    });

    it("warns before a hosted profile reads the books, and sends the acknowledgement only after", async () => {
        const {api} = fake(configBody({profiles: [hostedProfile()], default: "claude", active: "claude"}));
        await mount(api);
        await fireEvent.click(await screen.findByRole("button", {name: "Edit"}));
        expect(screen.getByTestId("ai-network").textContent).toContain("This is a third-party service: your messages leave this machine.");
        await fireEvent.click(screen.getByTestId("ai-access-read"));
        await fireEvent.click(screen.getByTestId("ai-save"));
        const warning = screen.getByTestId("ai-warning-read");
        expect(warning.textContent).toContain("Anthropic is a third-party service.");
        expect(warning.textContent).toContain("transactions, payees, amounts and account names that the assistant reads to answer you");
        expect(api.putProfile).not.toHaveBeenCalled();
        await fireEvent.click(within(warning).getByTestId("ai-accept-read"));
        await vi.waitFor(() => expect(api.putProfile).toHaveBeenCalledWith("claude", expect.objectContaining({access: "read"}), "read"));
    });

    it("adds the stronger warning for proposals, with a way back to Read", async () => {
        const {api} = fake(configBody({profiles: [hostedProfile()], default: "claude", active: "claude"}));
        await mount(api);
        await fireEvent.click(await screen.findByRole("button", {name: "Edit"}));
        await fireEvent.click(screen.getByTestId("ai-access-propose"));
        await fireEvent.click(screen.getByTestId("ai-save"));
        await fireEvent.click(within(screen.getByTestId("ai-warning-read")).getByTestId("ai-accept-read"));
        const strong = screen.getByTestId("ai-warning-propose");
        expect(strong.textContent).toContain("A third party's model would choose edits to your books.");
        expect(strong.textContent?.replace(/\s+/g, " ")).toContain("a model on this computer or your network is the safer choice");
        expect(api.putProfile).not.toHaveBeenCalled();
        await fireEvent.click(within(strong).getByTestId("ai-accept-propose"));
        await vi.waitFor(() => expect(api.putProfile).toHaveBeenCalledWith("claude", expect.objectContaining({access: "propose"}), "propose"));
    });

    it("doesn't warn again for a tier already accepted, but still acknowledges it", async () => {
        const {api} = fake(configBody({profiles: [hostedProfile({access: "read"})], default: "claude", active: "claude"}));
        await mount(api);
        await fireEvent.click(await screen.findByRole("button", {name: "Edit"}));
        await fireEvent.click(screen.getByTestId("ai-save"));
        expect(screen.queryByTestId("ai-warning-read")).toBeNull();
        await vi.waitFor(() => expect(api.putProfile).toHaveBeenCalledWith("claude", expect.objectContaining({access: "read"}), "read"));
    });

    it("brings up the warning when the engine sees a third party we didn't predict", async () => {
        const {api} = fake(configBody());
        api.putProfile.mockRejectedValueOnce(new ValidationError('giving a third-party service "propose" access needs acknowledgeAccess'));
        await mount(api);
        await fireEvent.click(await screen.findByRole("button", {name: "Edit"}));
        await fireEvent.click(screen.getByTestId("ai-save"));
        await vi.waitFor(() => expect(screen.getByTestId("ai-warning-read")).toBeTruthy());
        await fireEvent.click(screen.getByTestId("ai-accept-read"));
        await fireEvent.click(screen.getByTestId("ai-accept-propose"));
        await vi.waitFor(() => expect(api.putProfile).toHaveBeenLastCalledWith("local", expect.objectContaining({access: "propose"}), "propose"));
    });

    it("offers the local mark only for a public address, with its explanation", async () => {
        const {api} = fake(configBody());
        await mount(api);
        await fireEvent.click(await screen.findByRole("button", {name: "Edit"}));
        expect(screen.queryByTestId("ai-marked-local")).toBeNull();
        await fireEvent.input(screen.getByTestId("ai-url"), {target: {value: "https://llm.example.com/v1"}});
        expect(screen.getByTestId("ai-network").textContent).toContain("third-party service");
        await fireEvent.click(screen.getByTestId("ai-marked-local"));
        expect(screen.getByTestId("ai-network").textContent).toBe("This server is on your network.");
    });

    it("saves a key separately and never shows it", async () => {
        const {api} = fake(configBody({profiles: [hostedProfile({hasKey: false})], default: "claude", active: "claude"}));
        await mount(api);
        await fireEvent.click(await screen.findByRole("button", {name: "Edit"}));
        const key = screen.getByTestId("ai-key") as HTMLInputElement;
        expect(key.type).toBe("password");
        await fireEvent.input(key, {target: {value: " sk-secret "}});
        await fireEvent.click(screen.getByTestId("ai-save"));
        await vi.waitFor(() => expect(api.putKey).toHaveBeenCalledWith("claude", "sk-secret"));
    });

    it("says keys can't be kept without a keychain", async () => {
        const {api} = fake(configBody({keychain: false}));
        await mount(api);
        await vi.waitFor(() => expect(screen.getAllByText(/API keys can't be stored on this computer/).length).toBeGreaterThan(0));
    });

    it("checks a profile and shows what it found", async () => {
        const {api} = fake(configBody());
        await mount(api);
        await fireEvent.click(await screen.findByTestId("ai-check"));
        const found = await screen.findByTestId("ai-check-result");
        expect(found.textContent?.replace(/\s+/g, " ")).toContain("The server answered with 2 models.");
        expect(found.textContent).toContain("can use tools, doesn't read images, 32,768-token context");
    });

    it("deletes after confirming", async () => {
        const {api} = fake(configBody({profiles: [localProfile(), hostedProfile()]}));
        await mount(api);
        const rows = await screen.findAllByTestId("ai-profile");
        await fireEvent.click(within(rows[1]).getByTestId("ai-delete"));
        expect(api.deleteProfile).not.toHaveBeenCalled();
        expect(within(rows[1]).getByTestId("ai-delete-confirm").textContent).toContain("Delete Claude and its saved key?");
        await fireEvent.click(within(rows[1]).getByTestId("ai-delete-yes"));
        await vi.waitFor(() => expect(screen.getAllByTestId("ai-profile")).toHaveLength(1));
        expect(api.status).toHaveBeenCalledTimes(3);
    });

    it("makes a profile the default", async () => {
        const {api} = fake(configBody({profiles: [localProfile(), hostedProfile()]}));
        await mount(api);
        const rows = await screen.findAllByTestId("ai-profile");
        await fireEvent.click(within(rows[1]).getByTestId("ai-make-default"));
        await vi.waitFor(() => expect(api.setDefault).toHaveBeenCalledWith("claude"));
        await vi.waitFor(() => expect(within(screen.getAllByTestId("ai-profile")[1]).getByText("default")).toBeTruthy());
    });

    describe("asking the server for models while editing", () => {
        async function newProfile(api: AssistantApi): Promise<void> {
            await mount(api);
            await fireEvent.click(await screen.findByTestId("ai-add"));
            vi.useFakeTimers();
        }

        it("asks once, half a second after the address stops changing, and offers what it found", async () => {
            const {api} = fake(configBody({profiles: [], default: null, active: null}), OFF_STATUS);
            api.discover.mockResolvedValue(served(["qwen3-30b", "gemma"]));
            await newProfile(api);
            const url = screen.getByTestId("ai-url");
            await fireEvent.input(url, {target: {value: "http://127.0.0.1:8080"}});
            await vi.advanceTimersByTimeAsync(300);
            await fireEvent.input(url, {target: {value: "http://127.0.0.1:8080/v1"}});
            await vi.advanceTimersByTimeAsync(499);
            expect(api.discover).not.toHaveBeenCalled();
            await vi.advanceTimersByTimeAsync(1);
            expect(api.discover).toHaveBeenCalledTimes(1);
            expect(api.discover).toHaveBeenCalledWith({kind: "openai-compatible", url: "http://127.0.0.1:8080/v1"});
            await vi.waitFor(() => expect(screen.getByTestId("ai-discovered").textContent).toBe("Found 2 models."));
            expect(suggested()).toEqual(["qwen3-30b", "gemma"]);
        });

        it("doesn't ask for an address that doesn't parse, or a third party's plain http", async () => {
            const {api} = fake(configBody({profiles: [], default: null, active: null}), OFF_STATUS);
            await newProfile(api);
            const url = screen.getByTestId("ai-url");
            for (const value of ["127.0.0.1:8080", "http://", "http://llm.example.com/v1"]) {
                await fireEvent.input(url, {target: {value}});
                await vi.advanceTimersByTimeAsync(600);
            }
            expect(api.discover).not.toHaveBeenCalled();
        });

        it("says nothing when the server can't be reached", async () => {
            const {api} = fake(configBody({profiles: [], default: null, active: null}), OFF_STATUS);
            api.discover.mockRejectedValue(new Error("connection refused"));
            await newProfile(api);
            await fireEvent.input(screen.getByTestId("ai-url"), {target: {value: "http://127.0.0.1:8080/v1"}});
            await vi.advanceTimersByTimeAsync(500);
            expect(api.discover).toHaveBeenCalledTimes(1);
            await vi.advanceTimersByTimeAsync(0);
            expect(screen.queryByTestId("ai-discovered")).toBeNull();
            expect(screen.queryByRole("alert")).toBeNull();
        });

        it("ignores an answer to an address that has since changed", async () => {
            const {api} = fake(configBody({profiles: [], default: null, active: null}), OFF_STATUS);
            const answers: Array<(found: WireDiscovery) => void> = [];
            api.discover.mockImplementation(() => new Promise<WireDiscovery>((resolve) => answers.push(resolve)));
            await newProfile(api);
            const url = screen.getByTestId("ai-url");
            await fireEvent.input(url, {target: {value: "http://127.0.0.1:8080/v1"}});
            await vi.advanceTimersByTimeAsync(500);
            await fireEvent.input(url, {target: {value: "http://127.0.0.1:11434/v1"}});
            await vi.advanceTimersByTimeAsync(500);
            expect(answers).toHaveLength(2);
            answers[1](served(["new"]));
            await vi.advanceTimersByTimeAsync(0);
            answers[0](served(["old", "older"]));
            await vi.advanceTimersByTimeAsync(0);
            expect(screen.getByTestId("ai-discovered").textContent).toBe("Found 1 model.");
            expect(suggested()).toEqual(["new"]);
        });

        it("asks a hosted service with the stored key, then with a typed one", async () => {
            const {api} = fake(configBody({profiles: [hostedProfile()], default: "claude", active: "claude"}));
            api.discover.mockResolvedValue(served(["claude-sonnet", "claude-opus"]));
            await mount(api);
            const edit = await screen.findByRole("button", {name: "Edit"});
            vi.useFakeTimers();
            await fireEvent.click(edit);
            await vi.advanceTimersByTimeAsync(500);
            expect(api.discover).toHaveBeenLastCalledWith({kind: "anthropic", profile: "claude"});
            await fireEvent.input(screen.getByTestId("ai-key"), {target: {value: "sk-new"}});
            await vi.advanceTimersByTimeAsync(500);
            expect(api.discover).toHaveBeenLastCalledWith({kind: "anthropic", key: "sk-new"});
        });

        it("doesn't ask a hosted service with no key", async () => {
            const {api} = fake(configBody({profiles: [hostedProfile({hasKey: false})], default: "claude", active: "claude"}));
            await mount(api);
            const edit = await screen.findByRole("button", {name: "Edit"});
            vi.useFakeTimers();
            await fireEvent.click(edit);
            await vi.advanceTimersByTimeAsync(1000);
            expect(api.discover).not.toHaveBeenCalled();
        });
    });

    describe("tool rounds", () => {
        it("starts at 10, sends 0 for plain chat, and refuses 51", async () => {
            const {api} = fake(configBody());
            await mount(api);
            await fireEvent.click(await screen.findByRole("button", {name: "Edit"}));
            const rounds = screen.getByTestId("ai-tool-rounds") as HTMLInputElement;
            expect(rounds.value).toBe("10");
            expect(rounds.closest("label")?.textContent).toContain("0 is plain chat from the model's own knowledge.");
            await fireEvent.input(rounds, {target: {value: "51"}});
            await fireEvent.click(screen.getByTestId("ai-save"));
            expect(screen.getByTestId("ai-editor-error").textContent).toBe("Tool rounds is a whole number from 0 to 50.");
            expect(api.putProfile).not.toHaveBeenCalled();
            await fireEvent.input(rounds, {target: {value: "0"}});
            await fireEvent.click(screen.getByTestId("ai-save"));
            await vi.waitFor(() => expect(api.putProfile).toHaveBeenCalledWith("local", expect.objectContaining({maxToolRounds: 0}), undefined));
        });
    });
});
