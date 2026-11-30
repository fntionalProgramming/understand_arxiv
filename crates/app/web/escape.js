// Which key events ask the app to close an open citation card. Kept apart from shell.js, which
// touches the page as soon as it loads, so `node --test` can run it.

// Esc closes the card when the page's own HTML (the link field) has the keyboard: the app only
// hears keys from its hidden textarea. Events the app has already handled (`defaultPrevented`),
// events from that textarea, and the Esc that ends an IME composition are left out, so one Esc
// is never handled twice.
export const closesCard = (event) =>
    event.key === "Escape" &&
    !event.defaultPrevented &&
    !event.isComposing &&
    event.target?.tagName !== "TEXTAREA";
