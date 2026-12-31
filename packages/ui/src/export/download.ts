// Saving a file the page built: a browser download (Blob + anchor), or in
// the iOS app — where a web view cannot complete an `<a download>` — the
// native share sheet. Every export goes through here, whatever its format.

import {isNative} from "#ui/native/detect.js";
import {share} from "#ui/native/share.js";

/** A file a server answered with. */
export interface ServedFile {
    readonly name: string;
    readonly mime: string;
    readonly bytes: ArrayBuffer;
}

/** `response`'s body as a file, under the name its `Content-Disposition` gives (`filename*=UTF-8''…`), else `fallback`. */
export async function servedFile(response: Response, fallback: string): Promise<ServedFile> {
    const encoded = /filename\*=UTF-8''([^;\s]+)/i.exec(response.headers.get("Content-Disposition") ?? "")?.[1];
    return {
        name: encoded === undefined ? fallback : decodeURIComponent(encoded),
        mime: response.headers.get("Content-Type") ?? "application/octet-stream",
        bytes: await response.arrayBuffer(),
    };
}

/**
 * Save `data` as `filename`. Text is written as UTF-8. In the app the bytes
 * go to the share sheet (Save to Files, AirDrop, Mail, …); in a browser they
 * download.
 */
export function downloadBlob(filename: string, mime: string, data: ArrayBuffer | Uint8Array | string): void {
    const bytes = typeof data === "string" ? new TextEncoder().encode(data) : data;
    if (isNative()) {
        share(filename, mime, bytes);
        return;
    }
    const blob = new Blob([bytes as BlobPart], {type: mime});
    const url = URL.createObjectURL(blob);
    try {
        const anchor = document.createElement("a");
        anchor.href = url;
        anchor.download = filename;
        document.body.appendChild(anchor);
        anchor.click();
        anchor.remove();
    } finally {
        URL.revokeObjectURL(url);
    }
}
