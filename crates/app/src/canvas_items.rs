//! The text blocks and sticky notes on the canvas: placing, selecting, moving, resizing, editing
//! and deleting them. Selecting, editing and deleting are the same for arrows.

use document::Color;
use gpui::{
    AnyElement, App, Context, Div, Entity, Focusable, MouseButton, MouseDownEvent, Role,
    SharedString, Subscription, TextStyle, Window, div, prelude::*, px, relative,
};
use project::{Content, Item, Object, Point, ProjectDoc, Rect, Shape, Target};

use crate::{
    canvas_view::{BARS_BELOW, Gesture},
    paper_view::{PaperView, Redo, Undo, color_hsla},
    scaled_text::ScaledText,
    text_field::{FieldEvent, Lines, TextField},
    theme::Theme,
};

/// Lengths at 100 %.
const PADDING: f32 = 8.;
const TEXT: f32 = 15.;
const LEAST_SIZE: f32 = 40.;
/// How big the corner is that resizes an item, in px.
const HANDLE: f32 = 12.;

/// What the next click on the canvas places, or the next drag for an arrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Text,
    Sticky,
    Arrow,
}

/// The text being written in an item or an arrow's label. Every key changes it, so autosave
/// keeps it.
pub struct Editor {
    object: Object,
    field: Entity<TextField>,
    _events: Subscription,
}

fn style(theme: Theme, window: &Window) -> TextStyle {
    TextStyle {
        font_size: px(TEXT).into(),
        line_height: relative(1.4),
        color: theme.text,
        ..window.text_style()
    }
}

fn laid_out(text: &str, width: f32, zoom: f32, window: &Window) -> ScaledText {
    let style = style(Theme::for_window(window), window);
    let width = Some(width - 2. * PADDING);
    ScaledText::new(&SharedString::from(text), &[], &style, width, zoom, window)
}

fn text_of(content: &Content) -> Option<&String> {
    match content {
        Content::Text(text) | Content::Sticky(text) => Some(text),
        Content::Image(_) => None,
    }
}

/// How tall an item of this width has to be to show all of its text.
fn least_height(content: &Content, width: f32, window: &Window) -> f32 {
    let text = text_of(content);
    let text = text.map(|text| laid_out(text, width, 1., window).size().1 + 2. * PADDING);
    text.unwrap_or(0.).max(LEAST_SIZE)
}

impl PaperView {
    /// Turns a tool on or off.
    pub fn toggle_canvas_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.board.tool = (self.board.tool != Some(tool)).then_some(tool);
        cx.notify();
    }

    /// Places what the tool makes, and starts writing in it.
    pub fn place_item(
        &mut self,
        tool: Tool,
        at: Point,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (content, width, height) = match tool {
            Tool::Text => (Content::Text(String::new()), 240., 0.),
            Tool::Sticky => (Content::Sticky(String::new()), 180., 140.),
            Tool::Arrow => return,
        };
        let height = least_height(&content, width, window).max(height);
        let Point { x, y } = at;
        self.board.tool = None;
        let id = self.add_item(
            content,
            Rect {
                x,
                y,
                width,
                height,
            },
            cx,
        );
        self.edit_text(Object::Item(id), window, cx);
    }

    /// Adds an item and selects it. It's moved inside the canvas's limits.
    pub fn add_item(&mut self, content: Content, bounds: Rect, cx: &mut Context<Self>) -> u64 {
        let bounds = self.board.kept(bounds);
        let item = Item {
            id: 0, // `add_item` sets it.
            bounds,
            content,
        };
        let id = self.edit(cx, |doc| doc.add_item(item));
        self.select_object(Object::Item(id), cx);
        id
    }

    pub fn select_object(&mut self, object: Object, cx: &mut Context<Self>) {
        self.selection = None;
        self.selected = None;
        self.board.selected = Some(object);
        cx.notify();
    }

    /// Selects the item and starts moving or resizing it. The second press of a double-click
    /// edits its text.
    fn press_item(
        &mut self,
        id: u64,
        resize: bool,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        window.focus(&self.focus_handle(cx), cx);
        self.select_object(Object::Item(id), cx);
        if event.click_count == 2 && !resize {
            return self.edit_text(Object::Item(id), window, cx);
        }
        let Some(bounds) = self.doc.read(cx).item(id).map(|item| item.bounds) else {
            return;
        };
        let at = self.board.to_doc(event.position);
        let grabbed = match resize {
            true => Point {
                x: at.x - bounds.right(),
                y: at.y - bounds.bottom(),
            },
            false => Point {
                x: at.x - bounds.x,
                y: at.y - bounds.y,
            },
        };
        self.board.gesture = Some(match resize {
            true => Gesture::Resize {
                id,
                bounds,
                grabbed,
            },
            false => Gesture::Move {
                id,
                bounds,
                grabbed,
            },
        });
    }

    /// The size of an item whose bottom right corner is dragged to a place.
    pub fn resized(&self, id: u64, old: Rect, to: Point, window: &Window, cx: &App) -> Rect {
        let Some(item) = self.doc.read(cx).item(id) else {
            return old;
        };
        let width = (to.x - old.x).max(LEAST_SIZE);
        let height = match &item.content {
            // Images keep their shape.
            Content::Image(_) => width * item.bounds.height / item.bounds.width.max(1.),
            text => least_height(text, width, window).max(to.y - old.y),
        };
        self.board.kept(Rect {
            width,
            height,
            ..old
        })
    }

    /// A drag moved or resized an item: one command.
    pub fn set_bounds(&mut self, id: u64, bounds: Rect, cx: &mut Context<Self>) {
        let bounds = self.board.kept(bounds);
        self.edit(cx, |doc| doc.edit_item(id, |item| item.bounds = bounds));
    }

    /// ⌫: deletes the selected item or arrow, if there is one.
    pub fn delete_object(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(object) = self.board.selected.take() else {
            return false;
        };
        self.edit(cx, |doc| match object {
            Object::Item(id) => doc.delete_item(id),
            Object::Arrow(id) => doc.delete_arrow(id),
            Object::Annotation(id) => doc.delete(id),
        });
        cx.notify();
        true
    }

    /// Starts writing in an item, unless it's an image, or in an arrow's label. Esc, ⌘↩ or a
    /// click somewhere else ends it, and the text is kept.
    pub fn edit_text(&mut self, object: Object, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.doc.read(cx);
        let text = match object {
            Object::Item(id) => doc
                .item(id)
                .and_then(|item| text_of(&item.content).cloned()),
            Object::Arrow(id) => doc.arrow(id).map(|a| a.label.clone().unwrap_or_default()),
            Object::Annotation(_) => None,
        };
        let Some(text) = text else { return };
        let name = match object {
            Object::Arrow(_) => "Arrow label",
            _ => "Text",
        };
        self.edit(cx, ProjectDoc::note_done);
        let field = cx.new(|cx| TextField::new("Write something", cx).named(name));
        field.update(cx, |field, cx| field.set_text(text, cx));
        let _events =
            cx.subscribe_in(
                &field,
                window,
                move |this, field, event, window, cx| match event {
                    FieldEvent::Changed => {
                        let text = field.read(cx).text().to_string();
                        match object {
                            Object::Arrow(id) => {
                                let label = (!text.trim().is_empty()).then_some(text);
                                this.edit(cx, |doc| doc.type_arrow(id, |a| a.label = label));
                            }
                            Object::Item(id) | Object::Annotation(id) => {
                                this.type_in_item(id, text, window, cx);
                            }
                        }
                    }
                    FieldEvent::Submitted | FieldEvent::Cancelled => this.stop_editing(window, cx),
                },
            );
        window.focus(&field.focus_handle(cx), cx);
        self.board.editor = Some(Editor {
            object,
            field,
            _events,
        });
        cx.notify();
    }

    /// The item grows with its text.
    fn type_in_item(&mut self, id: u64, new: String, window: &Window, cx: &mut Context<Self>) {
        let Some(mut item) = self.doc.read(cx).item(id).cloned() else {
            return;
        };
        if let Content::Text(text) | Content::Sticky(text) = &mut item.content {
            *text = new;
        }
        let least = least_height(&item.content, item.bounds.width, window);
        item.bounds.height = item.bounds.height.max(least);
        item.bounds = self.board.kept(item.bounds);
        self.edit(cx, |doc| doc.type_item(id, |old| *old = item));
    }

    /// The keyboard goes back to the paper.
    fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.board.editor.take().is_some() {
            self.edit(cx, ProjectDoc::note_done);
            window.focus(&self.focus_handle(cx), cx);
            cx.notify();
        }
    }

    /// Whether a text on the canvas has the keyboard.
    pub fn is_editing_text(&self, window: &Window, cx: &App) -> bool {
        let editor = self.board.editor.as_ref();
        editor.is_some_and(|editor| editor.field.focus_handle(cx).is_focused(window))
    }

    /// Draws one item. Below 30 %, its text is a bar.
    pub fn draw_item(
        &self,
        id: u64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let item = self.doc.read(cx).item(id)?;
        let (theme, zoom) = (Theme::for_window(window), self.board.scale());
        let z = |length: f32| px(length * zoom);
        let bounds = self.board.bounds(item);
        let snapped = match self.board.snapped_to() {
            Some(Target::Side { item, .. }) => *item == id,
            _ => false,
        };
        let selected = self.board.selected == Some(Object::Item(id));
        let (name, role) = match text_of(&item.content) {
            Some(text) if text.is_empty() => ("Empty text".into(), Role::Note),
            Some(text) => (SharedString::from(text), Role::Note),
            None => ("Image".into(), Role::Image),
        };
        let editor = self.board.editor.as_ref();
        let editing = editor.is_some_and(|editor| editor.object == Object::Item(id));
        let text = text_of(&item.content).filter(|_| !editing);
        let text = text.map(|text| match zoom < BARS_BELOW {
            true => div().size_full().bg(theme.divider).into_any_element(),
            false if text.is_empty() => div().into_any_element(),
            false => laid_out(text, bounds.width, zoom, window)
                .draw()
                .into_any_element(),
        });
        let image = match item.content {
            Content::Image(number) => Some(self.draw_image(number, theme)),
            _ => None,
        };
        let press = |resize| {
            cx.listener(move |this: &mut Self, event: &MouseDownEvent, window, cx| {
                this.press_item(id, resize, event, window, cx);
            })
        };
        // A small item has no room for the handle: there would be nothing left to drag.
        let room = z(bounds.width.min(bounds.height)) > px(3. * HANDLE);
        let handle = (selected && room).then(|| {
            div()
                .id("resize")
                .debug_selector(|| "resize".into())
                .absolute()
                .right_0()
                .bottom_0()
                .size(px(HANDLE))
                .bg(theme.accent)
                .cursor_nwse_resize()
                .on_mouse_down(MouseButton::Left, press(true))
        });
        let item = framed(
            &item.content,
            self.board.place(bounds),
            selected || snapped,
            zoom,
            theme,
        )
        .debug_selector(|| format!("item-{id}"))
        .id(("item", id as usize))
        .role(role)
        .aria_label(name)
        .h(z(bounds.height))
        .overflow_hidden()
        .block_mouse_except_scroll()
        .cursor_move()
        .on_mouse_down(MouseButton::Left, press(false))
        .children(text.map(|text| div().size_full().p(z(PADDING)).child(text)))
        .children(image)
        .children(handle);
        Some(item.into_any_element())
    }

    /// The tools over the top of the canvas. They aren't in the toolbar, because the canvas has to
    /// be as big as the reading view.
    pub fn canvas_tools(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let button = |label: &'static str, on: bool| {
            div()
                .id(label)
                .debug_selector(|| label.into())
                .role(Role::Button)
                .aria_label(label)
                .aria_selected(on)
                .px_2()
                .py(px(3.))
                .rounded_md()
                .border_1()
                .border_color(if on { theme.accent } else { theme.divider })
                .when(on, |button| button.bg(theme.accent.opacity(0.15)))
                .cursor_pointer()
                .hover(|button| button.bg(theme.divider))
                .child(label)
        };
        let tools = [
            ("Text", Tool::Text),
            ("Sticky note", Tool::Sticky),
            ("Arrow", Tool::Arrow),
        ];
        let tools = tools.map(|(label, tool)| {
            let on = self.board.tool == Some(tool);
            button(label, on).on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_canvas_tool(tool, cx);
                window.focus(&this.focus_handle(cx), cx);
            }))
        });
        let image = button("Image", false).on_click(cx.listener(|this, _, window, cx| {
            window.focus(&this.focus_handle(cx), cx);
            this.choose_image(cx);
        }));
        let error = self.board.gallery.error.clone().map(|error| {
            // `status.error`. "Image" is next to it, to choose another one.
            let status = div().id("image-error").role(Role::Alert);
            let status = status.debug_selector(|| "image-error".into());
            status
                .aria_label(error.clone())
                .text_color(theme.error)
                .child(error)
        });
        let selected = self.board.selected;
        let arrow = match selected {
            Some(Object::Arrow(id)) => self.doc.read(cx).arrow(id),
            _ => None,
        };
        let arrow = arrow.map(|arrow| {
            let (id, shape) = (arrow.id, arrow.shape);
            let shapes = [("Straight", Shape::Straight), ("Elbow", Shape::Elbow)];
            let shapes = shapes.map(|(label, new)| {
                button(label, shape == new).on_click(cx.listener(move |this, _, window, cx| {
                    this.edit(cx, |doc| doc.edit_arrow(id, |arrow| arrow.shape = new));
                    window.focus(&this.focus_handle(cx), cx);
                }))
            });
            let label = button("Edit label", false);
            let label = label.on_click(cx.listener(move |this, _, window, cx| {
                this.edit_text(Object::Arrow(id), window, cx);
            }));
            shapes.into_iter().chain([label])
        });
        let delete = selected.map(|object| {
            let label = match object {
                Object::Arrow(_) => "Delete arrow",
                _ => "Delete item",
            };
            button(label, false).on_click(cx.listener(|this, _, window, cx| {
                this.delete_object(cx);
                window.focus(&this.focus_handle(cx), cx);
            }))
        });
        let tools = div()
            .occlude()
            .flex()
            .flex_wrap()
            .gap_1()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .text_color(theme.text)
            .text_xs()
            .shadow_md()
            .items_center()
            .children(tools)
            .child(image)
            .children(arrow.into_iter().flatten())
            .children(delete)
            .children(error);
        let row = div().absolute().top_2().left_0().right_0();
        row.flex().justify_center().child(tools)
    }

    /// The text being written, over its item or in the middle of its arrow. It must not be in the
    /// paper's key context, or the paper would get its keys.
    pub fn text_editor(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let editor = self.board.editor.as_ref()?;
        let (theme, zoom) = (Theme::for_window(window), self.board.scale());
        let place = match editor.object {
            Object::Item(id) => self.doc.read(cx).item(id).map(|item| {
                let (bounds, style) = (item.bounds, style(theme, window));
                let place = framed(&item.content, self.board.place(bounds), true, zoom, theme);
                (place, bounds, PADDING, style)
            }),
            Object::Arrow(id) => self.label_editor(id, theme, window, cx),
            Object::Annotation(_) => None,
        };
        let Some((place, bounds, padding, style)) = place.filter(|_| self.board.is_open()) else {
            cx.defer_in(window, Self::stop_editing);
            return None;
        };
        let lines = Lines {
            style,
            width: bounds.width - 2. * padding,
            zoom,
        };
        editor.field.update(cx, |field, _| field.set_lines(lines));
        let text = place
            .debug_selector(|| "item-editor".into())
            .key_context("CanvasText")
            .min_h(px(bounds.height * zoom))
            .p(px(padding * zoom))
            .block_mouse_except_scroll()
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.stop_editing(window, cx)))
            .on_action(cx.listener(|this, _: &Undo, window, cx| {
                this.stop_editing(window, cx);
                this.edit(cx, ProjectDoc::undo);
            }))
            .on_action(cx.listener(|this, _: &Redo, window, cx| {
                this.stop_editing(window, cx);
                this.edit(cx, ProjectDoc::redo);
            }))
            .child(editor.field.clone());
        Some(div().absolute().inset_0().overflow_hidden().child(text))
    }
}

fn framed(content: &Content, place: Div, selected: bool, zoom: f32, theme: Theme) -> Div {
    let place = place.border_1().rounded(px(4. * zoom));
    let place = match selected {
        true => place.border_color(theme.accent),
        false => place.border_color(gpui::transparent_black()),
    };
    match content {
        Content::Sticky(_) => {
            let tint = color_hsla(Color::Yellow).opacity(0.35);
            place.bg(theme.background.blend(tint))
        }
        Content::Text(_) | Content::Image(_) => place,
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext, point};
    use project::{Camera, Mode};

    use super::*;
    use crate::canvas_view::tests::{frame, open_canvas};

    fn click(name: &'static str, cx: &mut VisualTestContext) {
        let button = cx.debug_bounds(name).expect(name);
        cx.simulate_click(button.center(), Modifiers::none());
        frame(cx);
    }

    fn items(view: &Entity<PaperView>, cx: &mut VisualTestContext) -> Vec<Item> {
        view.read_with(cx, |v, cx| v.doc.read(cx).items().to_vec())
    }

    fn drag(from: gpui::Point<Pixels>, by: (f32, f32), cx: &mut VisualTestContext) {
        let (left, none) = (MouseButton::Left, Modifiers::none());
        let to = from + point(px(by.0), px(by.1));
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(from + (to - from) / 2., left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_up(to, left, none);
        frame(cx);
    }

    #[gpui::test]
    fn items_are_placed_typed_moved_resized_and_deleted(cx: &mut TestAppContext) {
        let (view, cx) = open_canvas(cx);
        click("Sticky note", cx);
        let at = view.read_with(cx, |v, _| v.board.view.get().center());
        cx.simulate_click(at, Modifiers::none());
        // These are all keys of the paper too.
        cx.simulate_input("huanc! ");
        cx.simulate_keystrokes("enter tab");
        cx.simulate_input("<b>x");
        frame(cx);
        assert_eq!(view.read_with(cx, |v, _| v.mode()), Mode::Canvas);
        let placed = items(&view, cx);
        // Here Tab only types a tab.
        let text = Content::Sticky("huanc! \n\t<b>x".into());
        assert_eq!((placed.len(), &placed[0].content), (1, &text));
        let (id, start) = (placed[0].id, placed[0].bounds);
        assert!(!view.read_with(cx, |v, _| v.board.space));
        cx.simulate_keystrokes("escape");
        frame(cx);
        assert!(cx.debug_bounds("item-editor").is_none());
        let drawn = |cx: &mut VisualTestContext| -> Bounds<Pixels> {
            cx.debug_bounds(format!("item-{id}").leak())
                .expect("it's drawn")
        };
        assert!((drawn(cx).origin - at).magnitude() < 2.);

        // One command for each drag, even at another zoom level.
        view.update(cx, |v, cx| v.zoom_canvas(0.5, Some(at), cx));
        frame(cx);
        let version =
            |cx: &mut VisualTestContext| view.read_with(cx, |v, cx| v.doc.read(cx).version());
        let before = version(cx);
        drag(drawn(cx).center(), (30., -20.), cx);
        let moved = items(&view, cx)[0].bounds;
        assert!((moved.x - start.x - 60.).abs() < 0.1 && (moved.y - start.y + 40.).abs() < 0.1);
        assert_eq!(version(cx), before + 1);
        let corner = cx.debug_bounds("resize").unwrap().center();
        drag(corner, (50., -500.), cx);
        let resized = items(&view, cx)[0].bounds;
        assert!((resized.width - start.width - 100.).abs() < 0.1);
        // It stays high enough for its two lines.
        assert!((resized.height - 58.).abs() < 1., "{resized:?}");
        // Never outside the limits.
        drag(drawn(cx).center(), (0., -90_000.), cx);
        let limits = view.read_with(cx, |v, _| v.board.kept(Rect { y: -1e6, ..resized }));
        assert_eq!(items(&view, cx)[0].bounds.y, limits.y);

        cx.simulate_keystrokes("cmd-z cmd-z cmd-z");
        assert_eq!(items(&view, cx)[0].bounds, start);
        frame(cx);
        cx.simulate_keystrokes("backspace");
        assert!(items(&view, cx).is_empty());
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(items(&view, cx), placed);
        frame(cx);

        // Moving it back from far out makes the area smaller, but the view stays still until then.
        let far = Rect { x: 8000., ..start };
        view.update(cx, |v, cx| v.set_bounds(id, far, cx));
        frame(cx);
        let name = format!("item-{id}").leak();
        assert!(cx.debug_bounds(name).is_none(), "it isn't near the view");
        let camera = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.board.camera_now());
        // As far right as it goes.
        let edge = Camera {
            offset: Point {
                x: 9e4,
                y: far.y - 500.,
            },
            scale: 0.5,
        };
        view.update(cx, |v, cx| {
            v.board.look(edge);
            cx.notify();
        });
        frame(cx);
        let (shown, from, none) = (camera(cx), drawn(cx).center(), Modifiers::none());
        let to = from - point(px(100.), px(0.));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        frame(cx);
        assert_eq!(camera(cx), shown);
        assert!((drawn(cx).center() - to).magnitude() < 2.);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        frame(cx);
        assert!(
            camera(cx).offset.x < shown.offset.x,
            "now it's kept in the smaller area"
        );
        cx.simulate_keystrokes("cmd-z cmd-z @");
        frame(cx);
        assert_eq!(items(&view, cx), placed);

        // A double-click edits it. ⌘Z there takes back what was typed, and ends the edit.
        let center = drawn(cx).center();
        let (button, modifiers, click_count) = (MouseButton::Left, Modifiers::none(), 2);
        cx.simulate_event(MouseDownEvent {
            position: center,
            button,
            modifiers,
            click_count,
            first_mouse: false,
        });
        cx.simulate_input("y");
        assert_ne!(items(&view, cx), placed);
        cx.simulate_keystrokes("cmd-z");
        frame(cx);
        assert_eq!(items(&view, cx), placed);
        assert!(cx.debug_bounds("item-editor").is_none());
        // Below 30 %, it's still there, but its text isn't laid out.
        view.update(cx, |v, cx| v.zoom_canvas(0.2, Some(center), cx));
        frame(cx);
        assert!(drawn(cx).size.width > px(30.));
    }
    #[gpui::test]
    fn deleting_a_mark_never_deletes_the_item_selected_before_it(cx: &mut TestAppContext) {
        let (view, cx) = open_canvas(cx);
        cx.simulate_keystrokes("shift-cmd-n"); // The Notes panel.
        let counts = |cx: &mut VisualTestContext| {
            view.read_with(cx, |v, cx| {
                let doc = v.doc.read(cx);
                (doc.annotations().len(), doc.items().len())
            })
        };
        let start = view.read_with(cx, |v, _| v.board.center());
        let bounds = Rect {
            x: start.x,
            y: start.y,
            width: 80.,
            height: 60.,
        };
        // From its card, and after editing its note.
        for (click_first, delete) in [("note", "tool-delete"), ("edit-note", "backspace")] {
            let item = view.update(cx, |v, cx| {
                let item = v.add_item(Content::Sticky("Keep me".into()), bounds, cx);
                v.selection = Some(((29, 0), (29, 4)));
                item
            });
            cx.simulate_keystrokes("h");
            let mark = view.read_with(cx, |v, cx| v.doc.read(cx).annotations()[0].id);
            view.update(cx, |v, cx| v.select_object(Object::Item(item), cx));
            frame(cx);
            let before = counts(cx);
            click(format!("{click_first}-{mark}").leak(), cx);
            match delete {
                "backspace" => cx.simulate_keystrokes("enter backspace"),
                button => click(button, cx),
            }
            assert_eq!(counts(cx), (0, before.1), "{click_first}");
        }
    }
}
