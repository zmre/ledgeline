// The iOS app draws the page under the notch, the rounded corners and the
// home indicator. A report is in a frame, which can't see any of them: the
// root layout measures them and posts them to the frame (`insets`).

export interface Insets {
    top: number;
    right: number;
    bottom: number;
    left: number;
}

/**
 * What the report must keep clear, CSS px. Under the native bar the shell
 * already starts the frame below it and beside the notch, so only the home
 * indicator is left.
 */
export function frameInsets(screen: Insets, immersive: boolean): Insets {
    return immersive ? screen : {top: 0, right: 0, bottom: screen.bottom, left: 0};
}
