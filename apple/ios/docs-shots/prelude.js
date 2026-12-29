// Scripted touches for the Mobile page's video. simctl can't tap or swipe, so
// each clip's script runs in the app's page (LEDGELINE_DEBUG_JS): a dot shows
// where the finger is. scripts/ios-docs-shots.sh puts this in front of every clip.
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const dot = document.createElement("div");
dot.style.cssText =
    "position:fixed;z-index:99999;width:44px;height:44px;margin:-22px 0 0 -22px;border-radius:50%;background:rgba(255,255,255,.45);" +
    "border:2px solid rgba(255,255,255,.8);pointer-events:none;opacity:0;transform:scale(1.5);transition:opacity .18s,transform .18s,left .05s linear,top .05s linear";
document.body.append(dot);
const press = (x, y) => {
    dot.style.left = `${x}px`;
    dot.style.top = `${y}px`;
    dot.style.opacity = "1";
    dot.style.transform = "scale(1)";
};
const lift = () => {
    dot.style.opacity = "0";
    dot.style.transform = "scale(1.5)";
};
/** The element `find` returns, once it is there. */
const until = async (find) => {
    for (let tries = 0; tries < 60; tries += 1) {
        const found = find();
        if (found) return found;
        await sleep(100);
    }
    throw new Error(`not found: ${find}`);
};
const middle = (node) => {
    const box = node.getBoundingClientRect();
    return [box.left + box.width / 2, box.top + box.height / 2];
};
const tap = async (node) => {
    press(...middle(node));
    await sleep(260);
    node.click();
    lift();
};
/** Scroll `node` into view, and wait for it to settle. */
const bring = async (node, block = "start") => {
    node.scrollIntoView({block, behavior: "smooth"});
    await sleep(900);
};
/** Go to an in-app page the way its own links do. */
const go = (href) => {
    const link = document.createElement("a");
    link.href = href;
    document.body.append(link);
    link.click();
    link.remove();
};
/** A finger dragging `node` sideways by `dx`, then letting go. */
const swipe = async (node, dx) => {
    const [x, y] = middle(node);
    const at = x - dx / 2;
    const send = (type, to) =>
        node.dispatchEvent(
            new PointerEvent(type, {pointerId: 7, pointerType: "touch", isPrimary: true, bubbles: true, cancelable: true, clientX: to, clientY: y, button: 0, buttons: type === "pointerup" ? 0 : 1})
        );
    press(at, y);
    await sleep(220);
    send("pointerdown", at);
    for (let step = 1; step <= 24; step += 1) {
        const to = at + (dx * step) / 24;
        press(to, y);
        send("pointermove", to);
        await sleep(16);
    }
    send("pointerup", at + dx);
    lift();
};
