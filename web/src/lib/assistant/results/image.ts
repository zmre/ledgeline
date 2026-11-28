// A chart as a file (plan 49 §6.3): the rendered SVG node, made standalone,
// as .svg, or drawn onto a canvas as .png.
//
// The chart's look comes from the app's stylesheet (axis ink, fonts, the
// series colours set as attributes), which a saved file doesn't have, so the
// presentation properties that matter are copied from the live node's
// computed style onto the copy.

import {isNative} from "#ui/native/detect.js";
import {share} from "#ui/native/share.js";

/** The computed properties copied onto every element of the saved SVG. */
const INLINED = [
    "fill",
    "fill-opacity",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-dasharray",
    "opacity",
    "font-family",
    "font-size",
    "font-weight",
    "text-anchor",
    "dominant-baseline",
    "visibility",
    "display",
] as const;

/** `svg` as standalone SVG text, with the styles it needs inlined and its size fixed. */
export function serializeSvg(svg: SVGSVGElement): string {
    const copy = svg.cloneNode(true) as SVGSVGElement;
    const live = [svg, ...svg.querySelectorAll("*")];
    const cloned = [copy, ...copy.querySelectorAll("*")];
    live.forEach((element, i) => {
        const target = cloned[i] as SVGElement | undefined;
        if (target === undefined) return;
        const style = getComputedStyle(element);
        const inline = INLINED.map((name) => [name, style.getPropertyValue(name)] as const)
            .filter(([, value]) => value !== "")
            .map(([name, value]) => `${name}:${value}`)
            .join(";");
        if (inline !== "") target.setAttribute("style", `${inline};${target.getAttribute("style") ?? ""}`);
        target.removeAttribute("class");
    });
    const box = svg.getBoundingClientRect();
    const width = Math.round(box.width) || Number(svg.getAttribute("width")) || 800;
    const height = Math.round(box.height) || Number(svg.getAttribute("height")) || 400;
    copy.setAttribute("xmlns", "http://www.w3.org/2000/svg");
    copy.setAttribute("width", String(width));
    copy.setAttribute("height", String(height));
    if (!copy.hasAttribute("viewBox")) copy.setAttribute("viewBox", `0 0 ${width} ${height}`);
    return new XMLSerializer().serializeToString(copy);
}

/** SVG text drawn onto a canvas over `background`, at `scale`× for a sharp image: a PNG blob. */
export async function svgToPng(svgText: string, width: number, height: number, background: string, scale = 2): Promise<Blob> {
    const url = URL.createObjectURL(new Blob([svgText], {type: "image/svg+xml"}));
    try {
        const image = new Image();
        image.decoding = "async";
        await new Promise<void>((resolve, reject) => {
            image.onload = () => resolve();
            image.onerror = () => reject(new Error("The chart couldn't be drawn as an image."));
            image.src = url;
        });
        const canvas = document.createElement("canvas");
        canvas.width = Math.round(width * scale);
        canvas.height = Math.round(height * scale);
        const context = canvas.getContext("2d");
        if (context === null) throw new Error("This window can't draw images.");
        context.fillStyle = background;
        context.fillRect(0, 0, canvas.width, canvas.height);
        context.drawImage(image, 0, 0, canvas.width, canvas.height);
        return await new Promise<Blob>((resolve, reject) =>
            canvas.toBlob((blob) => (blob === null ? reject(new Error("The image couldn't be made.")) : resolve(blob)), "image/png")
        );
    } finally {
        URL.revokeObjectURL(url);
    }
}

/** Save a file: a download in a browser, the share sheet in the iOS app (as `downloadWorkbook` does). */
export async function downloadBlob(filename: string, blob: Blob): Promise<void> {
    if (isNative()) {
        share(filename, blob.type, await blob.arrayBuffer());
        return;
    }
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

/** The chart's SVG inside `container` (the plot layer, not a legend swatch), or null before it renders. */
export function chartSvg(container: HTMLElement | null): SVGSVGElement | null {
    if (container === null) return null;
    const all = [...container.querySelectorAll("svg")];
    return (
        all.sort(
            (a, b) => b.getBoundingClientRect().width * b.getBoundingClientRect().height - a.getBoundingClientRect().width * a.getBoundingClientRect().height
        )[0] ?? null
    );
}
