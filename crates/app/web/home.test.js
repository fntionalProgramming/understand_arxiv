// Run with: node --test crates/app/web/home.test.js (no packages needed).
import assert from "node:assert/strict";
import { test } from "node:test";

import { drawCards } from "./home.js";

// As much of a document as drawing needs. There's no way to add HTML.
const document = {
    createElement: (tag) => ({
        tag,
        dataset: {},
        children: [],
        append(...children) {
            this.children.push(...children);
        },
        setAttribute() {},
        set innerHTML(_) {
            assert.fail("HTML was added");
        },
    }),
};

const all = (elements) => elements.flatMap((element) => [element, ...all(element.children)]);

test("a name with HTML in it is drawn as text", () => {
    const name = "<img src=x onerror=alert(1)>";
    const elements = all(drawCards(document, "Ready", ["id", "", name, `${name}\n2401.12345v2`]));
    assert.equal(elements.filter((element) => element.textContent === name).length, 2);
    assert.ok(elements.every((element) => ["li", "button", "span"].includes(element.tag)));
});
