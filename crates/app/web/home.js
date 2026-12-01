// Draws Home's cards and menu. Names and other text go in as text, never as HTML.

const make = (document, tag, className, text = "") => {
    const element = document.createElement(tag);
    element.className = className;
    element.textContent = text;
    return element;
};

// The fields of each card in what the app sends.
const CARD = 4;

// Renaming turns the name into an input. `rename` is that project's id and the name so far.
const drawCard = (document, [id, broken, name, lines], rename) => {
    const renaming = rename?.id === id;
    const card = make(document, "li", "card");
    card.dataset.id = id;
    const cell = make(document, renaming ? "div" : "button", "cell");
    if (renaming) {
        const input = make(document, "input", "");
        input.id = "rename";
        input.value = rename.name;
        input.setAttribute("aria-label", "Name");
        cell.append(input);
    } else {
        cell.append(make(document, "span", broken ? "name broken" : "name", name));
    }
    if (broken) cell.setAttribute("aria-disabled", "true");
    cell.append(...lines.split("\n").map((line) => make(document, "span", "line", line)));
    const more = make(document, "button", "more", "…");
    more.setAttribute("aria-label", `Actions for ${name}`);
    more.setAttribute("aria-haspopup", "menu");
    card.append(cell, more);
    return card;
};

// The grid's cells: the cards (or their skeletons), and then the "New project" tile.
export const drawCards = (document, state, fields, rename) => {
    const cells = [];
    for (let i = 0; i < fields.length; i += CARD) {
        cells.push(drawCard(document, fields.slice(i, i + CARD), rename));
    }
    for (let i = 0; state === "Loading" && i < 3; i++) {
        const skeleton = make(document, "li", "card cell");
        skeleton.setAttribute("aria-hidden", "true");
        cells.push(skeleton);
    }
    const tile = make(document, "li", "card");
    tile.dataset.id = "";
    tile.append(make(document, "button", "cell new", "New project"));
    return [...cells, tile];
};

// The menu's items, from a name and a label for each.
export const drawMenu = (document, fields) => {
    const items = [];
    for (let i = 0; i < fields.length; i += 2) {
        const item = make(document, "button", "item", fields[i + 1]);
        item.dataset.item = fields[i];
        item.tabIndex = -1;
        item.setAttribute("role", "menuitem");
        items.push(item);
    }
    return items;
};
