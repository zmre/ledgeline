// Literal wire JSON for the assistant routes (plan 49), as the engine sends it.
// Shared by the decoder, store and component tests.

import type {WireAiConfig, WireAiStatus, WireProfile} from "./types";

export function localProfile(overrides: Partial<WireProfile> = {}): WireProfile {
    return {
        id: "local",
        name: "Qwen on this Mac",
        kind: "openai-compatible",
        url: "http://127.0.0.1:8080/v1/",
        model: "qwen3-30b",
        access: "propose",
        network: "local",
        markedLocal: false,
        hasKey: false,
        needsKey: false,
        maxToolRounds: 10,
        capabilities: {tools: true, vision: false, contextWindow: 32768},
        ...overrides,
    };
}

export function hostedProfile(overrides: Partial<WireProfile> = {}): WireProfile {
    return {
        id: "claude",
        name: "Claude",
        kind: "anthropic",
        url: "https://api.anthropic.com/v1/",
        model: "claude-sonnet",
        access: "help",
        network: "hosted",
        markedLocal: false,
        hasKey: true,
        needsKey: true,
        maxToolRounds: 10,
        capabilities: null,
        ...overrides,
    };
}

export function statusBody(overrides: Partial<WireAiStatus> = {}): WireAiStatus {
    const profile = localProfile();
    return {built: true, enabled: true, configured: true, disabledForLedger: false, profile, profiles: [profile], ...overrides};
}

export const OFF_STATUS: WireAiStatus = {built: true, enabled: false, configured: false, disabledForLedger: false, profile: null, profiles: []};

export function configBody(overrides: Partial<WireAiConfig> = {}): WireAiConfig {
    return {
        profiles: [localProfile()],
        default: "local",
        active: "local",
        ledgerProfile: null,
        disabledForLedger: false,
        issues: [],
        keychain: true,
        ...overrides,
    };
}
