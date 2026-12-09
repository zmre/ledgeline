// The CodeMirror view in jsdom: a CRLF report stays CRLF through an edit.
import {EditorView} from "@codemirror/view";
import {afterEach, describe, expect, it} from "vitest";
import {createCodeView, type CodeView} from "./codeView";

let made: CodeView | null = null;
afterEach(() => {
    made?.destroy();
    made = null;
    document.body.replaceChildren();
});

function open(doc: string): {changes: string[]} {
    const parent = document.createElement("div");
    document.body.append(parent);
    const changes: string[] = [];
    made = createCodeView(parent, {doc, label: "Report", testid: "t", onChange: (text) => changes.push(text)});
    return {changes};
}

/** An edit at the end of the document, as typing would make. */
function typeAtEnd(text: string): void {
    const view = EditorView.findFromDOM(document.querySelector<HTMLElement>(".cm-editor")!)!;
    view.dispatch({changes: {from: view.state.doc.length, insert: text}});
}

describe("source editor line endings", () => {
    it("hands back CRLF for a CRLF report", () => {
        const {changes} = open("---\r\ntype: report\r\n---\r\n# A\r\n");
        typeAtEnd("more");
        expect(changes.at(-1)).toBe("---\r\ntype: report\r\n---\r\n# A\r\nmore");
    });

    it("keeps LF for an LF report", () => {
        const {changes} = open("# A\n");
        typeAtEnd("b");
        expect(changes.at(-1)).toBe("# A\nb");
    });

    it("follows a new value's ending", () => {
        const {changes} = open("# A\n");
        made!.setValue("# B\r\nx\r\n");
        typeAtEnd("y");
        expect(changes.at(-1)).toBe("# B\r\nx\r\ny");
        made!.setValue("# C\n");
        typeAtEnd("z");
        expect(changes.at(-1)).toBe("# C\nz");
    });
});
