// Where the tracker's panel (LampPanel) is open: at the sidebar's lamp
// (TimeLamp) or at the round timer button (TimerButton). There is one panel
// at a time, so opening it at one closes it at the other. The root layout
// makes one of these and hands it to both, and New → Start timer… opens the
// panel through it. A lamp or button mounted on its own (a component test)
// makes its own.

/** The two places the panel opens from. */
export type PanelHost = "lamp" | "button";

export class TrackerPanel {
    /** Where the panel is open; null while it is closed. */
    at = $state<PanelHost | null>(null);
    /**
     * Open on the account search (New → Start timer…). The panel clears it
     * once the search is up, so a request made while the panel is already
     * open still lands.
     */
    search = $state(false);

    /** Open the panel at `host`, closing it wherever else it was. */
    open(host: PanelHost, options: {search?: boolean} = {}): void {
        this.at = host;
        this.search = options.search === true;
    }

    /** Close the panel, if it is open at `host`. */
    close(host: PanelHost): void {
        if (this.at !== host) return;
        this.at = null;
        this.search = false;
    }
}
