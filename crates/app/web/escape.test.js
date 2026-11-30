// Run with: node --test crates/app/web/escape.test.js (no packages needed).
import assert from "node:assert/strict";
import { test } from "node:test";

import { closesCard } from "./escape.js";

const key = (over = {}) => ({
    key: "Escape",
    defaultPrevented: false,
    isComposing: false,
    target: { tagName: "INPUT" },
    ...over,
});

test("Esc in the link field closes an open card", () => {
    assert.equal(closesCard(key()), true);
    assert.equal(closesCard(key({ target: { tagName: "BODY" } })), true);
});

test("other keys do nothing", () => {
    assert.equal(closesCard(key({ key: "Enter" })), false);
    assert.equal(closesCard(key({ key: "a" })), false);
});

test("an Esc the page or the app already handled is not handled twice", () => {
    assert.equal(closesCard(key({ defaultPrevented: true })), false);
    // The hidden textarea is where the app hears keys itself.
    assert.equal(closesCard(key({ target: { tagName: "TEXTAREA" } })), false);
});

test("Esc that ends an IME composition is left alone", () => {
    assert.equal(closesCard(key({ isComposing: true })), false);
});

test("an event with no target still works", () => {
    assert.equal(closesCard(key({ target: null })), true);
});
