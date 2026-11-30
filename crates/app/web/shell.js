// The page's HTML bar: a real <input> for the link (native editing, shortcuts and paste) and
// buttons that talk to the app through the two calls it exports (open_paper, go_back). The app
// reports back through window.arxivStatus. See crates/app/src/web_shell.rs.

import { closesCard } from "./escape.js";

const byId = (id) => document.getElementById(id);
const form = byId("open");
const link = byId("link");
const submit = byId("submit");
const back = byId("back");
const title = byId("title");
const status = byId("status");
const hint = byId("hint");

// The wasm exports, once the module has started. Trunk's start script may run before or after
// this module, so take them now if they're already there, and listen for the event if not.
let app = window.wasmBindings ?? null;
let pending = null; // a link submitted before that

window.addEventListener("TrunkApplicationStarted", () => {
    app = window.wasmBindings;
    if (pending !== null) {
        app.open_paper(pending);
        pending = null;
    }
});

// "Open paper" appears only once there is something to open.
const updateSubmit = () => {
    submit.hidden = link.value.trim() === "";
};
link.addEventListener("input", updateSubmit);

form.addEventListener("submit", (event) => {
    event.preventDefault();
    const value = link.value.trim();
    if (value === "") return;
    if (app) app.open_paper(value);
    else pending = value;
});

back.addEventListener("click", () => app?.go_back());

// Esc with the link field focused never reaches the app (it hears only its own hidden textarea),
// so ask it to close an open citation card. It does nothing when none is open, and the field
// keeps its own Esc behaviour: this listener only watches, on the bubbling phase.
document.addEventListener("keydown", (event) => {
    if (closesCard(event)) app?.close_card();
});

window.arxivStatus = (state, message, paperTitle) => {
    document.body.dataset.state = state;
    status.textContent = state === "loading" || state === "error" ? message : "";
    hint.hidden = state !== "empty";
    back.hidden = state === "empty";
    title.textContent = paperTitle || "aRxiv";
    document.title = paperTitle ? `${paperTitle} · aRxiv` : "aRxiv";
    if (state === "empty") {
        link.value = "";
        updateSubmit();
        link.focus();
    }
};

link.focus();
