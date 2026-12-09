// An input method (Japanese, Chinese, Korean, dead-key accents…) uses Enter,
// the arrows, Backspace and Tab while it composes: committing the candidate
// is not committing the form. Safari reports the composing Enter with
// `isComposing` false but keyCode 229, hence both checks.

/** True while `event` belongs to an IME composition: leave it alone. */
export function imeComposing(event: KeyboardEvent): boolean {
    return event.isComposing || event.keyCode === 229;
}
