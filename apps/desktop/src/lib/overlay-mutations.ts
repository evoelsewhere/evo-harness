/**
 * Watch the page for changes that can move or cover a native view placed over
 * it (the browser page, a plugin's view): attribute changes anywhere (a panel
 * slides, a popup opens), and nodes added or removed outside the app root
 * (popups render in portals) or that are popups themselves. Text streaming into
 * the transcript is neither, so it no longer re-measures every frame.
 * Returns the disconnect.
 */
export function watchOverlayMutations(onChange: () => void, overlays: string, attributeFilter: string[]): () => void {
  const root = document.getElementById("root");
  const isOverlay = (node: Node) => node instanceof Element && (node.matches(overlays) || node.querySelector(overlays) !== null);
  const observer = new MutationObserver((records) => {
    const relevant = records.some(
      (record) =>
        record.type === "attributes" ||
        !root ||
        !root.contains(record.target) ||
        [...record.addedNodes].some(isOverlay) ||
        [...record.removedNodes].some(isOverlay),
    );
    if (relevant) onChange();
  });
  observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter });
  return () => observer.disconnect();
}
