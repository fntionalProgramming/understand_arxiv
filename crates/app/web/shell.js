// Everything on the page but the paper: the navbar, Home, its dialogs and its menu. The app holds
// the state and sends the parts that changed through window.arxivShell. The page draws them, and
// sends what the user does through the app's `shell`. See crates/app/src/web_shell.rs.

import { drawCards, drawMenu } from "./home.js";

const byId = (id) => document.getElementById(id);
const grid = byId("grid");
const menu = byId("menu");
const form = byId("form");
const formDialog = byId("form-dialog");
const unsaved = byId("unsaved");
const inputs = { link: byId("link"), name: byId("name"), description: byId("description") };

// The last fields the app sent for each part.
const parts = {
    bar: ["home", "", "", "", "Idle", ""],
    cards: ["Loading", ""],
    current: [""],
    menu: [],
    form: [],
    notice: ["", ""],
};

// The wasm exports, once the module has started. Trunk's start script may run before or after
// this module, so take them now if they're already there, and listen for the event if not.
let app = window.wasmBindings ?? null;
window.addEventListener("TrunkApplicationStarted", () => {
    app = window.wasmBindings;
});

const send = (action, ...values) => app?.shell(action, values.map(String));

// The save status, and the buttons that go with it. The names come from the app: saving::Status
// and reader::Choice.
const saveStates = {
    Saving: ["Saving…"],
    Saved: ["Saved"],
    Failed: ["Not saved", "Retry", "Retry"],
    Conflict: ["Changed by another program", "KeepMine", "Keep mine", "LoadFromDisk", "Load from disk"],
};

// Fills `parent` with one button for each name and label in `choices`.
const showChoices = (parent, choices) => {
    const buttons = [];
    for (let i = 0; i < choices.length; i += 2) {
        const button = document.createElement("button");
        button.type = "button";
        button.textContent = choices[i + 1];
        button.addEventListener("click", () => {
            unsaved.close();
            send("answer", choices[i]);
        });
        buttons.push(button);
    }
    parent.replaceChildren(...buttons);
};

// gpui reads the keyboard from its own text area.
const focusApp = () => document.querySelector("body > textarea")?.focus();

const togglePanel = () => {
    send("panel");
    focusApp();
};

const markCurrent = () => {
    const [current] = parts.current;
    for (const card of grid.querySelectorAll("[data-id]")) {
        for (const button of card.querySelectorAll("button")) {
            button.tabIndex = card.dataset.id === current ? 0 : -1;
        }
    }
};

const showCards = () => {
    const [state, message, ...cards] = parts.cards;
    const [kind, id, , , name] = parts.form;
    const rename = kind === "Rename" ? { id, name } : null;
    grid.replaceChildren(...drawCards(document, state, cards, rename));
    grid.ariaBusy = state === "Loading";
    byId("help").textContent = message;
    byId("help").classList.toggle("error", state === "Failed");
    markCurrent();
};

const show = {
    bar([view, message, title, zoom, save, mode], [oldView, , , , oldSave]) {
        document.body.dataset.view = view;
        byId("status").textContent = message;
        byId("home-button").hidden = view === "home";
        byId("title").textContent = title || "aRxiv";
        document.title = title ? `${title} · aRxiv` : "aRxiv";
        byId("zoom").textContent = zoom;
        byId("zoom").ariaLabel = `${zoom}, reset zoom`;
        byId("zoom").hidden = !zoom;
        byId("modes").hidden = !mode;
        for (const button of byId("modes").children) {
            button.ariaPressed = button.dataset.mode === mode;
        }
        byId("edited").hidden = save !== "Edited";
        if (save !== oldSave) {
            const [text, ...choices] = saveStates[save] ?? [""];
            byId("saved").textContent = text;
            byId("saved").dataset.state = save;
            showChoices(byId("save-choices"), choices);
        }
        byId("panel-button").hidden = view !== "paper";
        if (view === "paper" && view !== oldView) focusApp();
    },
    cards: showCards,
    current: markCurrent,
    menu([x, y, current, ...items]) {
        menu.replaceChildren(...drawMenu(document, items));
        byId("menu-layer").hidden = items.length === 0;
        if (items.length === 0) return;
        menu.children[current].classList.add("current");
        menu.style.left = `${Math.max(8, Math.min(x, innerWidth - menu.offsetWidth - 8))}px`;
        menu.style.top = `${Math.max(8, Math.min(y, innerHeight - menu.offsetHeight - 8))}px`;
    },
    form([kind, id, state, message, name, description], [oldKind, oldId]) {
        const opened = kind !== oldKind || id !== oldId;
        // The name being edited is part of a card.
        if (opened && [kind, oldKind].includes("Rename")) showCards();
        if (kind !== "Create" && kind !== "Details") return formDialog.close();
        const create = kind === "Create";
        if (opened) {
            byId("form-title").textContent = create ? "New project" : "Edit details";
            byId("link-field").hidden = !create;
            inputs.link.value = "";
            inputs.name.value = name;
            inputs.description.value = description;
            formDialog.showModal();
            (create ? inputs.link : inputs.name).focus();
        }
        const invalid = state === "Invalid";
        const busy = state === "Fetching";
        inputs.link.readOnly = busy;
        inputs.link.ariaInvalid = invalid;
        byId("link-error").textContent = invalid ? message : "";
        byId("form-message").textContent = invalid ? "" : message;
        byId("form-message").classList.toggle("error", state === "Error");
        const retry = create && state === "Error";
        byId("submit").textContent = retry ? "Try again" : create ? "Import paper" : "Save changes";
        byId("submit").ariaDisabled = busy;
    },
    notice([failed, trashed]) {
        byId("toast").hidden = !failed && !trashed;
        byId("failed").textContent = failed;
        byId("trashed").textContent = trashed && `Moved “${trashed}” to the Trash`;
        byId("undo").hidden = !trashed;
    },
    ask([message, reason, ...choices]) {
        byId("unsaved-message").textContent = message;
        byId("unsaved-reason").textContent = reason;
        showChoices(byId("unsaved-choices"), choices);
        if (!unsaved.open) unsaved.showModal();
    },
    choose() {
        byId("image").click();
    },
    download([name, text]) {
        const file = document.createElement("a");
        file.href = URL.createObjectURL(new Blob([text], { type: "application/json" }));
        file.download = name;
        file.click();
        setTimeout(() => URL.revokeObjectURL(file.href), 60_000);
    },
};

// Puts the keyboard where the app says it is on Home: the menu, the name being edited, or the
// current cell. A dialog looks after itself.
const moveFocus = () => {
    if (parts.bar[0] !== "home" || document.querySelector("dialog[open]")) return;
    const special = menu.querySelector(".current") ?? byId("rename");
    if (!special && document.activeElement?.matches(".more, #undo:not([hidden])")) return;
    (special ?? grid.querySelector(".cell[tabindex='0']"))?.focus();
};

window.arxivShell = (part, fields) => {
    const old = parts[part] ?? [];
    parts[part] = fields;
    show[part](fields, old);
    moveFocus();
};

byId("home-button").addEventListener("click", () => send("home"));
byId("modes").addEventListener("click", ({ target }) => {
    if (!target.dataset.mode) return;
    send("mode", target.dataset.mode);
    focusApp();
});
byId("panel-button").addEventListener("click", togglePanel);
byId("zoom").addEventListener("click", () => {
    send("zoom", "Reset");
    focusApp();
});

// Safari sends a pinch as these events. Other browsers send Ctrl + scroll, which the app gets
// itself. Away from the paper, the browser zooms the page.
let pinched = 1;
for (const type of ["gesturestart", "gesturechange", "gestureend"]) {
    window.addEventListener(
        type,
        (event) => {
            if (event.target.tagName !== "CANVAS") return;
            event.preventDefault();
            if (type === "gesturestart") pinched = 1;
            const { left, top } = event.target.getBoundingClientRect();
            const change = event.scale / pinched - 1;
            pinched = event.scale;
            send("pinch", event.clientX - left, event.clientY - top, change);
        },
        { passive: false },
    );
}

// The app says why if an image is too big, so it gets one byte more than it allows.
const addImage = async (file, at) => {
    const bytes = await file.slice(0, 20_000_001).arrayBuffer();
    app?.add_image(new Uint8Array(bytes), new Float32Array(at));
};

byId("image").addEventListener("change", async ({ target }) => {
    const [file] = target.files;
    focusApp();
    if (file) await addImage(file, []);
    target.value = ""; // So that the same file can be chosen again.
});

window.addEventListener("drop", async (event) => {
    if (event.target.tagName !== "CANVAS" || parts.bar[5] !== "Canvas") return;
    event.preventDefault();
    const { left, top } = event.target.getBoundingClientRect();
    let [x, y] = [event.clientX - left, event.clientY - top];
    for (const file of [...event.dataTransfer.files]) {
        await addImage(file, [x, y]);
        x += 24;
        y += 24;
    }
});

const idOf = (element) => element.closest("[data-id]")?.dataset.id;

grid.addEventListener("click", ({ target }) => {
    const id = idOf(target);
    if (target.closest(".more")) {
        const { left, bottom } = target.getBoundingClientRect();
        send("menu", id, left, bottom);
    } else if (target.closest("button.cell")) {
        send("open", id);
    }
});

grid.addEventListener("focusin", ({ target }) => {
    const id = idOf(target);
    // Not when the app put it there: that could be an older cell by now.
    if (id !== undefined && id !== parts.current[0]) send("focus", id);
});

grid.addEventListener("contextmenu", (event) => {
    const id = idOf(event.target);
    if (!id || event.target.id === "rename") return;
    event.preventDefault();
    send("menu", id, event.clientX, event.clientY);
});

grid.addEventListener("input", ({ target }) => send("type", "name", target.value));

grid.addEventListener("keydown", (event) => {
    if (event.target.id === "rename") {
        if (event.isComposing) return;
        if (event.key === "Enter") send("submit");
        if (event.key === "Escape") send("cancel");
    } else if (event.key.startsWith("Arrow")) {
        event.preventDefault();
        event.target.closest(".card").querySelector(".cell").focus();
        send("step", event.key, getComputedStyle(grid).gridTemplateColumns.split(" ").length);
    } else if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
        event.preventDefault();
        const { left, top } = event.target.getBoundingClientRect();
        send("menu", idOf(event.target), left, top);
    }
});

byId("menu-layer").addEventListener("click", ({ target }) => {
    const item = target.closest(".item");
    if (item) send("choose", item.dataset.item);
    else send("cancel");
});

byId("menu-layer").addEventListener("contextmenu", (event) => {
    event.preventDefault();
    send("cancel");
});

menu.addEventListener("keydown", (event) => {
    if (event.key.startsWith("Arrow")) send("step", event.key, 1);
    else if (event.key === "Escape" || event.key === "Tab") send("cancel");
    else return; // Return clicks the item.
    event.preventDefault();
});

for (const [name, input] of Object.entries(inputs)) {
    input.addEventListener("input", () => send("type", name, input.value));
}
inputs.link.addEventListener("blur", () => send("blur"));

form.addEventListener("submit", (event) => {
    event.preventDefault();
    send("submit");
});
byId("cancel").addEventListener("click", () => send("cancel"));
// Esc closes the dialog before the app knows.
formDialog.addEventListener("close", () => {
    if (["Create", "Details"].includes(parts.form[0])) send("cancel");
});

byId("undo").addEventListener("click", () => send("undo"));

// One of the buttons has to be chosen, so Esc doesn't close it.
unsaved.addEventListener("cancel", (event) => event.preventDefault());

const zoomKeys = { "=": "In", "+": "In", "-": "Out", 0: "Reset" };

// ⌘S saves the project, not the page, and ⌃` toggles the panel, wherever the keyboard is. The
// zoom keys zoom the paper, except on Home and in dialogs. Some browsers keep ⌘N.
window.addEventListener(
    "keydown",
    (event) => {
        // A second Esc could otherwise close it, even though its `cancel` is prevented.
        if (unsaved.open && event.key === "Escape") event.preventDefault();
        if (event.altKey || event.ctrlKey === event.metaKey) return;
        const home = parts.bar[0] === "home";
        const zoom = zoomKeys[event.key];
        if (zoom) {
            if (parts.bar[0] !== "paper" || document.querySelector("dialog[open]")) return;
            send("zoom", zoom);
        } else if (event.shiftKey) {
            return; // ⌘+ needs Shift on some keyboards.
        } else if (event.ctrlKey) {
            if (event.key !== "`" || parts.bar[0] !== "paper" || unsaved.open) return;
            if (!event.repeat) togglePanel();
        } else if (event.key === "s") {
            if (!unsaved.open) send("save");
        } else if (event.key === "n" && home) {
            send("open", "");
        } else {
            return;
        }
        event.preventDefault();
        event.stopPropagation();
    },
    { capture: true },
);

document.addEventListener("visibilitychange", () => {
    if (document.hidden) send("save");
});

window.addEventListener("beforeunload", (event) => {
    if (!["Idle", "Saved"].includes(parts.bar[4])) event.preventDefault();
});

showCards();
