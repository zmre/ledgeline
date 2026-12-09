// The profile editor's predictions (plan 49 §4.1, §4.2, A7): where a server
// is, what id a name makes, and when the third-party warnings are due.

import {describe, expect, it} from "vitest";
import {hostedProfile, localProfile} from "./fixtures";
import {
    acknowledgement,
    classifyUrl,
    defaultTier,
    discoverInput,
    draftFrom,
    draftNetwork,
    emptyDraft,
    isProfileId,
    profileInput,
    providerName,
    slugify,
    uniqueId,
    urlPlaceholder,
    validToolRounds,
    warningNeeded,
    type ProfileDraft,
} from "./profiles";

const draft = (overrides: Partial<ProfileDraft> = {}): ProfileDraft => ({...emptyDraft(), name: "x", id: "x", model: "m", ...overrides});

describe("UNIT assistant profiles", () => {
    describe("classifyUrl (mirrors config.rs classify)", () => {
        it.each([
            "http://127.0.0.1:8080/v1",
            "http://localhost:11434",
            "http://10.0.0.5",
            "http://172.16.1.1",
            "http://172.31.255.255",
            "http://192.168.1.20:8000",
            "http://169.254.0.1",
            "http://100.101.102.103",
            "http://[::1]:8080",
            "http://[fd12::1]",
            "http://[fe80::1]",
            "http://gpu.local",
            "http://box.lan",
            "http://box.home.arpa",
            "http://llm.tail1234.ts.net",
            "http://svc.internal",
            "http://app.localhost",
        ])("%s is local", (url) => {
            expect(classifyUrl(url, false)).toBe("local");
        });

        it.each([
            "https://api.example.com/v1",
            "http://8.8.8.8",
            "http://172.32.0.1",
            "http://100.128.0.1",
            "http://[2001:db8::1]",
            "https://local.example.com",
        ])("%s is hosted", (url) => {
            expect(classifyUrl(url, false)).toBe("hosted");
        });

        it("lets the user mark a public name as their own, but never a public address's meaning for others", () => {
            expect(classifyUrl("https://llm.example.com", true)).toBe("local");
        });

        it("says nothing for something that isn't a URL", () => {
            expect(classifyUrl("", false)).toBeNull();
            expect(classifyUrl("not a url", false)).toBeNull();
        });
    });

    describe("ids", () => {
        it("slugifies names to the engine's id rule", () => {
            expect(slugify("Qwen on this Mac")).toBe("qwen-on-this-mac");
            expect(slugify("  Café — Llama 3.1!  ")).toBe("cafe-llama-3-1");
            expect(slugify("!!!")).toBe("assistant");
            expect(slugify("a".repeat(50))).toHaveLength(32);
            expect(slugify(`${"a".repeat(31)} b`)).toBe("a".repeat(31));
            expect(isProfileId(slugify("Anything at all, really — 123"))).toBe(true);
        });

        it("makes an id unique with a suffix", () => {
            expect(uniqueId("Local", ["local"])).toBe("local-2");
            expect(uniqueId("Local", ["local", "local-2"])).toBe("local-3");
            expect(uniqueId("a".repeat(40), ["a".repeat(32)])).toBe(`${"a".repeat(30)}-2`);
        });

        it("checks ids", () => {
            expect(isProfileId("local-1")).toBe(true);
            expect(isProfileId("-x")).toBe(false);
            expect(isProfileId("Has Caps")).toBe(false);
            expect(isProfileId("a".repeat(33))).toBe(false);
        });
    });

    describe("drafts", () => {
        it("predicts the network: hosted kinds always, URL kinds from the URL", () => {
            expect(draftNetwork(draft({kind: "anthropic"}))).toBe("hosted");
            expect(draftNetwork(draft({kind: "ollama", url: "http://127.0.0.1:11434"}))).toBe("local");
            expect(draftNetwork(draft({kind: "openai-compatible", url: "https://x.example.com", markedLocal: true}))).toBe("local");
        });

        it("starts local at propose and hosted at help", () => {
            expect(defaultTier("local")).toBe("propose");
            expect(defaultTier("hosted")).toBe("help");
            expect(defaultTier(null)).toBe("propose");
        });

        it("sends a URL and the local mark only for kinds that take a URL", () => {
            expect(profileInput(draft({kind: "anthropic", url: "https://leftover", markedLocal: true, access: "help"}))).toEqual({
                name: "x",
                kind: "anthropic",
                model: "m",
                access: "help",
            });
            expect(profileInput(draft({kind: "openai-compatible", url: " https://mine.example.com/v1 ", markedLocal: true, access: "read"}))).toEqual({
                name: "x",
                kind: "openai-compatible",
                model: "m",
                access: "read",
                url: "https://mine.example.com/v1",
                network: "local",
            });
        });

        it("round-trips a saved profile, without the fixed URL of a hosted kind", () => {
            expect(draftFrom(hostedProfile()).url).toBe("");
            expect(draftFrom(localProfile()).url).toBe("http://127.0.0.1:8080/v1/");
        });

        it("names the provider for the disclaimer", () => {
            expect(providerName(draft({kind: "gemini"}))).toBe("Google Gemini");
            expect(providerName(draft({kind: "openai-compatible", url: "https://llm.example.com:8443/v1"}))).toBe("llm.example.com:8443");
        });
    });

    describe("warnings (A7)", () => {
        it("asks for nothing on a local server or at help", () => {
            expect(warningNeeded(draft({access: "propose"}), null, "local")).toBeNull();
            expect(warningNeeded(draft({access: "help"}), null, "hosted")).toBeNull();
        });

        it("warns when a hosted profile is raised above help", () => {
            expect(warningNeeded(draft({access: "read"}), null, "hosted")).toBe("read");
            expect(warningNeeded(draft({access: "propose"}), hostedProfile({access: "help"}), "hosted")).toBe("propose");
            expect(warningNeeded(draft({access: "propose"}), hostedProfile({access: "read"}), "hosted")).toBe("propose");
        });

        it("doesn't warn again for a tier already accepted", () => {
            expect(warningNeeded(draft({access: "read"}), hostedProfile({access: "read"}), "hosted")).toBeNull();
            expect(warningNeeded(draft({access: "read"}), hostedProfile({access: "propose"}), "hosted")).toBeNull();
        });

        it("warns when a local profile becomes hosted above help", () => {
            expect(warningNeeded(draft({access: "propose"}), localProfile(), "hosted")).toBe("propose");
        });

        it("repeats the tier as the acknowledgement for a hosted profile only", () => {
            expect(acknowledgement(draft({access: "read"}), "hosted")).toBe("read");
            expect(acknowledgement(draft({access: "help"}), "hosted")).toBeUndefined();
            expect(acknowledgement(draft({access: "propose"}), "local")).toBeUndefined();
        });
    });

    describe("tool rounds", () => {
        it("takes whole numbers from 0 to 50", () => {
            for (const ok of [0, 1, 10, 50]) expect(validToolRounds(ok)).toBe(true);
            for (const bad of [null, -1, 51, 2.5, Number.NaN]) expect(validToolRounds(bad)).toBe(false);
        });

        it("starts a new profile at the default and keeps a saved profile's", () => {
            expect(emptyDraft().maxToolRounds).toBe(10);
            expect(draftFrom(localProfile({maxToolRounds: 3})).maxToolRounds).toBe(3);
        });

        it("sends the rounds only when they differ from the default", () => {
            expect(profileInput(draft()).maxToolRounds).toBeUndefined();
            expect(profileInput(draft({maxToolRounds: 0})).maxToolRounds).toBe(0);
            expect(profileInput(draft({maxToolRounds: 25})).maxToolRounds).toBe(25);
        });
    });

    describe("discoverInput (asking for models while editing)", () => {
        const local = (url: string, markedLocal = false): ProfileDraft => draft({kind: "openai-compatible", url, markedLocal});

        it("asks a local server once its address parses, key or not", () => {
            expect(discoverInput(local("http://127.0.0.1:8080/v1"), "", null)).toEqual({kind: "openai-compatible", url: "http://127.0.0.1:8080/v1"});
            expect(discoverInput(draft({kind: "ollama", url: " http://localhost:11434 "}), "", null)).toEqual({kind: "ollama", url: "http://localhost:11434"});
            expect(discoverInput(local("http://127.0.0.1:8080/v1"), " sk ", null)).toEqual({
                kind: "openai-compatible",
                url: "http://127.0.0.1:8080/v1",
                key: "sk",
            });
        });

        it("waits for an address that parses as http or https", () => {
            for (const url of ["", "127.0.0.1:8080", "http://", "ftp://127.0.0.1/", "not a url"]) expect(discoverInput(local(url), "", null)).toBeNull();
        });

        it("asks a server off this network only over https, and only with a key", () => {
            expect(discoverInput(local("http://llm.example.com/v1"), "sk", null)).toBeNull();
            expect(discoverInput(local("https://llm.example.com/v1"), "", null)).toBeNull();
            expect(discoverInput(local("https://llm.example.com/v1"), "sk", null)).toEqual({
                kind: "openai-compatible",
                url: "https://llm.example.com/v1",
                key: "sk",
            });
            // Marked as the user's own: a local server, so plain http and no key.
            expect(discoverInput(local("http://llm.example.com/v1", true), "", null)).toEqual({
                kind: "openai-compatible",
                url: "http://llm.example.com/v1",
                network: "local",
            });
        });

        it("asks a hosted service with a typed key, or names the saved profile whose key is stored", () => {
            expect(discoverInput(draft({kind: "anthropic"}), "", null)).toBeNull();
            expect(discoverInput(draft({kind: "anthropic"}), "", hostedProfile({hasKey: false}))).toBeNull();
            expect(discoverInput(draft({kind: "anthropic"}), "", hostedProfile())).toEqual({kind: "anthropic", profile: "claude"});
            expect(discoverInput(draft({kind: "anthropic", url: "https://leftover"}), "sk", hostedProfile())).toEqual({kind: "anthropic", key: "sk"});
        });

        it("names a saved local profile too, for a key its server may want", () => {
            expect(discoverInput(local("http://127.0.0.1:8080/v1"), "", localProfile())).toEqual({
                kind: "openai-compatible",
                url: "http://127.0.0.1:8080/v1",
                profile: "local",
            });
        });
    });
});

describe("urlPlaceholder", () => {
    it("suggests this machine on a desktop and a computer on the network in the iOS app", () => {
        expect(urlPlaceholder("ollama", false)).toBe("http://127.0.0.1:11434");
        expect(urlPlaceholder("ollama", true)).toBe("http://192.168.1.20:11434");
        expect(urlPlaceholder("openai-compatible", true)).toBe("http://192.168.1.20:8080/v1");
    });
});
