// A stand-in for `$app/state` and `$app/navigation`, so a page that keeps its
// place in the address can be mounted and moved about:
//
//     vi.mock("$app/state", async () => ({page: (await import("#lib/testing/fakeRoute.svelte.js")).fakePage}));
//     vi.mock("$app/navigation", async () => ({goto: (await import("#lib/testing/fakeRoute.svelte.js")).fakeGoto}));

const HERE = "http://localhost";
let url = $state.raw(new URL(HERE));

export const fakePage = {
    get url(): URL {
        return url;
    },
};

export function fakeGoto(href: string): Promise<void> {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- replaced whole, never changed in place
    url = new URL(href, HERE);
    return Promise.resolve();
}
