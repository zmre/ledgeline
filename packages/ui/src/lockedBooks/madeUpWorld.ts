// The made-up protected file of the browser tests, from outside the app: what
// scripts/stage-locked-books.sh staged. And the world of every other server. Node
// only, for Playwright.

import {existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync} from "node:fs";
import {join, resolve} from "node:path";
import {fileURLToPath} from "node:url";

/**
 * In the environment of every server a browser run starts, unless it has a world of
 * its own: no protected files, so none of them asks the Mac for its disk images.
 * scripts/check-stand-ins.ts checks it.
 */
export const NO_PROTECTED_FILES = {
    LEDGELINE_LOCKED_BOOKS_FAKE: fileURLToPath(new URL("../../../../target/no-protected-files", import.meta.url)),
};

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

    /** The file is unlocked in Finder, behind the app's back. */
    openElsewhere(): void {
        mkdirSync(join(this.root, "Volumes"), {recursive: true});
        mkdirSync(join(this.root, ".unlocked"), {recursive: true});
        renameSync(this.#locked, this.#open);
        writeFileSync(join(this.root, ".unlocked", NAME), "in Finder\nBooks");
    }

    /** Another file, new and empty, which the app's folder picker answers with next. */
    pickNew(name: string): void {
        mkdirSync(join(this.root, ".locked", name, name), {recursive: true});
        writeFileSync(join(this.root, `${name}.dmg`), `password = ${PASSWORD}\n`);
        this.pick(name);
    }

    /** The app's folder picker answers with this file next: the books' own, unless told. */
    pick(name = NAME): void {
        writeFileSync(join(this.root, "picks"), resolve(this.root, `${name}.dmg`));
    }

    /** The folder the file called `name` is unlocked as. */
    unlockedAs(name: string): string {
        return join(this.root, "Volumes", name);
    }

    /** What else the file says about itself: `busy = Microsoft Excel|march.xlsx`. */
    say(facts = ""): void {
        writeFileSync(join(this.root, `${NAME}.dmg`), `password = ${PASSWORD}\nid = made-up-1\n${facts}\n`);
    }
}
