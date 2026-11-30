// Which key events ask the app to close an open citation card. Kept apart from shell.js, which
// touches the page as soon as it loads, so `node --test` can run it.

// Esc closes the card when the page's own HTML (the link field) has the keyboard: the app only
// hears keys from its hidden textarea. Left out, so one Esc is never handled twice or wrongly:
// events the app has already handled (`defaultPrevented`), events from that textarea, the Esc that
// ends an IME composition (`isComposing`, or in Safari `keyCode` 229 with `isComposing` already
// false), and Esc with Shift, Control, Option or Command, which the app ignores too.
export const closesCard = (event) =>
    event.key === "Escape" &&
    !event.defaultPrevented &&
    !event.isComposing &&
    event.keyCode !== 229 &&
    !(event.shiftKey || event.ctrlKey || event.altKey || event.metaKey) &&
    event.target?.tagName !== "TEXTAREA";
