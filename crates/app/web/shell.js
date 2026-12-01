// The page's HTML bar: a real <input> for the link (native editing, shortcuts and paste) and
// buttons that talk to the app through the calls it exports (open_paper, go_back, save, choose). The
// app reports back through the window.arxiv… functions below. See crates/app/src/web_shell.rs.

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

// The save status, and the buttons that go with it. The names come from the app: saving::Status
// and reader::Choice.
const saveStates = {
    Edited: ["Edited"],
    Saving: ["Saving…"],
    Saved: ["Saved"],
    Failed: ["Not saved", "Retry", "Retry"],
    Conflict: ["Changed by another program", "KeepMine", "Keep mine", "LoadFromDisk", "Load from disk"],
};
const saved = byId("saved");
const saveChoices = byId("save-choices");
const dialog = byId("unsaved");
let saveState = "Idle";

// Fills `parent` with one button for each name and label in `choices`.
const showChoices = (parent, choices) => {
    const buttons = [];
    for (let i = 0; i < choices.length; i += 2) {
        const button = document.createElement("button");
        button.type = "button";
        button.textContent = choices[i + 1];
        button.addEventListener("click", () => {
            dialog.close();
            app.choose(choices[i]);
        });
        buttons.push(button);
    }
    parent.replaceChildren(...buttons);
};

window.arxivSave = (state) => {
    if (state === saveState) return;
    saveState = state;
    const [text, ...choices] = saveStates[state] ?? [""];
    saved.textContent = text;
    saved.dataset.state = state;
    showChoices(saveChoices, choices);
};

window.arxivAsk = (message, reason, choices) => {
    byId("unsaved-message").textContent = message;
    byId("unsaved-reason").textContent = reason;
    showChoices(byId("unsaved-choices"), choices);
    if (!dialog.open) dialog.showModal();
};

// One of the buttons has to be chosen, so Esc doesn't close it.
dialog.addEventListener("cancel", (event) => event.preventDefault());

window.arxivDownload = (name, text) => {
    const file = document.createElement("a");
    file.href = URL.createObjectURL(new Blob([text], { type: "application/json" }));
    file.download = name;
    file.click();
    setTimeout(() => URL.revokeObjectURL(file.href), 60_000);
};

// ⌘S saves the project, not the page, wherever the keyboard is.
window.addEventListener(
    "keydown",
    (event) => {
        if (!event.metaKey || event.shiftKey || event.altKey || event.key !== "s") return;
        event.preventDefault();
        event.stopPropagation();
        if (!dialog.open) app?.save();
    },
    { capture: true },
);

document.addEventListener("visibilitychange", () => {
    if (document.hidden) app?.save();
});

window.addEventListener("beforeunload", (event) => {
    if (saveState !== "Idle" && saveState !== "Saved") event.preventDefault();
});

link.focus();
