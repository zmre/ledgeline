// The made-up protected file of the browser tests, from outside the app: what
// scripts/stage-locked-books.sh staged. Node only, for Playwright.

import {existsSync, readFileSync, renameSync, rmSync, writeFileSync} from "node:fs";
import {join} from "node:path";

export const PASSWORD = "four unrelated words";
const NAME = "Our Books";

export class MadeUpWorld {
    readonly #locked: string;
    readonly #open: string;

    constructor(readonly root: string) {
        this.#locked = join(root, ".locked", NAME, "Books");
        this.#open = join(root, "Volumes", "Books");
    }

    get isLocked(): boolean {
        return existsSync(this.#locked);
    }

    /** A file of the books, wherever they are now. */
    read(path: string): string {
        return readFileSync(join(this.isLocked ? this.#locked : this.#open, path), "utf8");
    }

    /** The drive is disconnected while the books are open. */
    pullOut(): void {
        renameSync(this.#open, this.#locked);
        rmSync(join(this.root, ".unlocked", NAME));
    }

    /** What else the file says about itself: `busy = Microsoft Excel|march.xlsx`. */
    say(facts = ""): void {
        writeFileSync(join(this.root, `${NAME}.dmg`), `password = ${PASSWORD}\nid = made-up-1\n${facts}\n`);
    }
}
