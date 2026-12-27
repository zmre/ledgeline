import {beforeEach, describe, expect, it, vi} from "vitest";
import {deferred} from "#ui/testing/deferred.js";
import {fetchBooks} from "#lib/editor/api.js";
import type {Books} from "#lib/editor/types.js";
import {builderNav} from "./nav.svelte.js";

vi.mock("#lib/editor/api.js", () => ({fetchBooks: vi.fn()}));

const books = (account: string): Books => ({accounts: [account]}) as unknown as Books;

beforeEach(() => vi.mocked(fetchBooks).mockReset());

describe("the builder's books", () => {
    it("are the open report's, however late another's land", async () => {
        const first = deferred<Books>();
        const second = deferred<Books>();
        vi.mocked(fetchBooks).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
        const a = builderNav.loadBooks("a.md");
        const b = builderNav.loadBooks("b.md");
        second.resolve(books("b:one"));
        await b;
        first.resolve(books("a:one"));
        await a;
        expect(builderNav.books).toEqual(books("b:one"));
    });

    it("are not another report's while they load", async () => {
        vi.mocked(fetchBooks).mockResolvedValueOnce(books("a:one"));
        await builderNav.loadBooks("c.md");
        vi.mocked(fetchBooks).mockReturnValueOnce(new Promise(() => {}));
        void builderNav.loadBooks("d.md");
        expect(builderNav.books).toBeNull();
    });
});
