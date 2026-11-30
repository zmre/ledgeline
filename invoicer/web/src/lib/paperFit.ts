// Fitting an invoice's page to the room it has (plan 51 phase 4).
//
// The invoice frame lays the page out at the width it is given, and most
// templates reflow to fit it (the stock ones narrow below 640 px). A page that
// can't get narrower (a fixed-width sheet, a wide table) would otherwise spill
// sideways and the frame, or the page around it, would scroll in every
// direction. So the frame is laid out at the narrowest width its page fits in
// and shown scaled down, whole, to the room there is: proportions kept, every
// line still there, the box as tall as the scaled page so the app's own scroll
// shows all of it. A page that fits is shown exactly as before, unscaled.

/** How InvoiceFrame lays out and shows its page. */
export interface PaperFit {
    /** The frame's layout width in CSS px: the room, or the page's own width when that is wider. */
    width: number;
    /** What the frame is scaled by to fit the room: 1 when the page fits as laid out. */
    scale: number;
}

/**
 * The fit for a page that needs `content` px of width, shown in `room` px.
 * `content` is the page's scroll width when laid out at `room` (no wider than
 * `room` when it reflows to fit). Nothing to measure yet (zero or less, or
 * not a number) leaves the frame as it is: room wide, unscaled.
 */
export function paperFit(room: number, content: number): PaperFit {
    if (!(room > 0)) return {width: Math.max(0, Number.isFinite(room) ? room : 0), scale: 1};
    // Sub-pixel rounding leaves a page that fits a fraction of a pixel over.
    if (!(content > room + 0.5)) return {width: room, scale: 1};
    const width = Math.ceil(content);
    return {width, scale: room / width};
}

/** The box's height for a page `height` px tall at its layout width, scaled: whole pixels, never cutting the last line. */
export function scaledHeight(height: number, scale: number): number {
    if (!(height > 0)) return 0;
    return Math.ceil(height * (scale > 0 ? scale : 1));
}
