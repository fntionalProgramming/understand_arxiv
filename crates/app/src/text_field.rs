//! A text field with a cursor, selection, the usual shortcuts and input methods. It has one
//! line, or several (see [`Lines`]).
//!
//! Adapted from gpui's `examples/input.rs` (Zed, Apache-2.0) at the pinned commit: the editing
//! logic is unchanged; colors come from the theme, Return submits, and changes are announced.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, HighlightStyle,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, Role, ShapedLine, SharedString, Style, TextRun, TextStyle, UTF16Selection,
    UnderlineStyle, Window, actions, canvas, div, fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::*;

use crate::{scaled_text::ScaledText, theme::Theme};

actions!(
    text_field,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Submit,
        Cancel,
        Up,
        Down,
        Newline,
    ]
);

/// The field's editing keys; they apply only while a field has focus ("TextField" context).
pub fn bind_keys(cx: &mut App) {
    let field = Some("TextField");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, field),
        KeyBinding::new("delete", Delete, field),
        KeyBinding::new("left", Left, field),
        KeyBinding::new("right", Right, field),
        KeyBinding::new("shift-left", SelectLeft, field),
        KeyBinding::new("shift-right", SelectRight, field),
        KeyBinding::new("cmd-a", SelectAll, field),
        KeyBinding::new("cmd-v", Paste, field),
        KeyBinding::new("cmd-c", Copy, field),
        KeyBinding::new("cmd-x", Cut, field),
        KeyBinding::new("home", Home, field),
        KeyBinding::new("end", End, field),
        KeyBinding::new("cmd-left", Home, field),
        KeyBinding::new("cmd-right", End, field),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, field),
        KeyBinding::new("enter", Submit, field),
        KeyBinding::new("cmd-enter", Submit, field),
        KeyBinding::new("escape", Cancel, field),
    ]);
    // Later bindings win, so here Return doesn't submit.
    let lines = Some("TextLines");
    cx.bind_keys([
        KeyBinding::new("up", Up, lines),
        KeyBinding::new("down", Down, lines),
        KeyBinding::new("enter", Newline, lines),
        KeyBinding::new("shift-enter", Newline, lines),
    ]);
}

/// What the field tells its owner.
pub enum FieldEvent {
    /// The text changed (typing, paste, cut, delete).
    Changed,
    /// Return (or ⌘↩) was pressed.
    Submitted,
    /// Esc was pressed.
    Cancelled,
}

impl EventEmitter<FieldEvent> for TextField {}

/// How a field with several lines is drawn. `style` and `width`, where its lines break, are for
/// 100 %.
#[derive(Clone)]
pub struct Lines {
    pub style: TextStyle,
    pub width: f32,
    pub zoom: f32,
}

impl TextField {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            content: SharedString::default(),
            name: SharedString::default(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            lines: None,
            placed: None,
        }
    }

    /// Makes it a field with several lines, or changes how it's drawn.
    pub fn set_lines(&mut self, lines: Lines) {
        self.lines = Some(lines);
    }

    /// Names the field for screen readers.
    pub fn named(mut self, name: impl Into<SharedString>) -> Self {
        self.name = name.into();
        self
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// Replaces the text, cursor at the end.
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placed = None;
        self.content = text.into();
        self.selected_range = self.content.len()..self.content.len();
        self.marked_range = None;
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }
}

pub struct TextField {
    focus_handle: FocusHandle,
    content: SharedString,
    name: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    lines: Option<Lines>,
    /// Its several lines, as they were last drawn, until the text changes.
    placed: Option<ScaledText>,
}

impl TextField {
    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let before = &self.content[..self.cursor_offset()];
        self.move_to(before.rfind('\n').map_or(0, |at| at + 1), window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.cursor_offset();
        let after = self.content[cursor..].find('\n');
        let end = after.map_or(self.content.len(), |length| cursor + length);
        self.move_to(end, window, cx);
    }

    /// Moves the cursor this many lines down.
    fn move_lines(&mut self, lines: f32, window: &mut Window, cx: &mut Context<Self>) {
        let placed = self.placed.as_ref();
        let cursor = placed.and_then(|text| {
            let position = text.position_for_index(self.cursor_offset())?;
            Some(position + point(px(0.), text.line_height() * (lines + 0.5)))
        });
        if let Some(cursor) = cursor {
            self.move_to(self.index_for_mouse_position(cursor), window, cx);
        }
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, "\n", window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                window.play_system_bell();
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                window.play_system_bell();
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        window.request_virtual_keyboard();

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = match self.lines {
                Some(_) => text.replace("\r\n", "\n").replace('\r', "\n"),
                None => text.replace("\n", " "),
            };
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        if let Some(text) = &self.placed {
            return if position.y >= text.bounds().bottom() {
                self.content.len()
            } else {
                text.index_for_position(position).unwrap_or_else(|ix| ix)
            };
        }

        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        line.closest_index_for_x(position.x - bounds.left())
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.placed = None;
        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.placed = None;
        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;

        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if let Some(text) = &self.placed {
            let range = self.range_from_utf16(&range_utf16);
            let end = text.position_for_index(range.end)?;
            return Some(Bounds::from_corners(
                text.position_for_index(range.start)?,
                end + point(px(0.), text.line_height()),
            ));
        }
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(range.start),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(range.end),
                bounds.bottom(),
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.placed.is_some() {
            return Some(self.offset_to_utf16(self.index_for_mouse_position(point)));
        }
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;

        if last_layout.text != self.content {
            return None;
        }
        let utf8_index = last_layout.closest_index_for_x(line_point.x);
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextField>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let style = window.text_style();

        let (display_text, text_color) = if content.is_empty() {
            (input.placeholder.clone(), Theme::for_window(window).muted)
        } else {
            (content, style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = input.marked_range.as_ref() {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        let cursor_pos = line.x_for_index(cursor);
        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    Theme::for_window(window).accent,
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    Theme::for_window(window).accent.opacity(0.25),
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            cursor,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection)
        }
        let line = prepaint.line.take().unwrap();
        line.paint(
            bounds.origin,
            window.line_height(),
            gpui::TextAlign::Left,
            None,
            window,
            cx,
        )
        .unwrap();

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl TextField {
    /// Draws a field with several lines.
    fn draw_lines(
        &mut self,
        lines: Lines,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let Lines { style, width, zoom } = lines;
        let theme = Theme::for_window(window);
        let marked = self.marked_range.clone().map(|range| {
            let underline = UnderlineStyle {
                thickness: px(1.),
                ..Default::default()
            };
            let underline = Some(underline);
            let style = HighlightStyle {
                underline,
                ..Default::default()
            };
            (range, style)
        });
        let marked: Vec<_> = marked.into_iter().collect();
        let text = if self.content.is_empty() {
            let style = TextStyle {
                color: theme.muted,
                ..style
            };
            ScaledText::new(&self.placeholder, &[], &style, Some(width), zoom, window)
        } else {
            ScaledText::new(&self.content, &marked, &style, Some(width), zoom, window)
        };
        self.placed = Some(text.clone());
        let (selected, cursor) = (self.selected_range.clone(), self.cursor_offset());
        let (focus, input) = (self.focus_handle.clone(), cx.entity());
        let drawn = text.draw();
        let below = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, input), cx);
                for row in selected_rows(&text, &selected, bounds) {
                    window.paint_quad(fill(row, theme.accent.opacity(0.25)));
                }
                let place = text.position_for_index(cursor);
                if let Some(place) =
                    place.filter(|_| selected.is_empty() && focus.is_focused(window))
                {
                    let cursor = Bounds::new(place, size(px(2.), text.line_height()));
                    window.paint_quad(fill(cursor, theme.accent));
                }
            },
        );
        let below = below.absolute().inset_0();
        div().relative().size_full().child(below).child(drawn)
    }
}

/// The boxes behind the selected text, one for each line it's on.
fn selected_rows(
    text: &ScaledText,
    selected: &Range<usize>,
    area: Bounds<Pixels>,
) -> Vec<Bounds<Pixels>> {
    let from = text.position_for_index(selected.start);
    let Some((from, to)) = from.zip(text.position_for_index(selected.end)) else {
        return Vec::new();
    };
    let height = text.line_height();
    let last = ((to.y - from.y) / height).round() as usize;
    let rows = (0..=last).map(|row| {
        let left = if row == 0 { from.x } else { area.left() };
        let right = if row == last { to.x } else { area.right() };
        let top = from.y + height * row as f32;
        Bounds::from_corners(point(left, top), point(right, top + height))
    });
    rows.collect()
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let context = match self.lines {
            Some(_) => "TextField TextLines",
            None => "TextField",
        };
        let text = match self.lines.clone() {
            Some(lines) => self.draw_lines(lines, window, cx).into_any_element(),
            None => TextElement { input: cx.entity() }.into_any_element(),
        };
        let name = match self.name.is_empty() {
            true => self.placeholder.clone(),
            false => self.name.clone(),
        };
        div()
            .id("text-field")
            .role(Role::TextInput)
            .aria_label(name)
            .aria_value(self.content.clone())
            .flex()
            .key_context(context)
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_action(cx.listener(|this, _: &Up, window, cx| this.move_lines(-1., window, cx)))
            .on_action(cx.listener(|this, _: &Down, window, cx| this.move_lines(1., window, cx)))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(|_, _: &Submit, _, cx| cx.emit(FieldEvent::Submitted)))
            .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(FieldEvent::Cancelled)))
            .w_full()
            .line_height(px(20.))
            .text_size(px(14.))
            .child(text)
    }
}

/// A field in a box: `field.focus` or `field.invalid`.
pub fn boxed(
    field: &Entity<TextField>,
    invalid: bool,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let theme = Theme::for_window(window);
    let border = match field.focus_handle(cx).is_focused(window) {
        _ if invalid => theme.error,
        true => theme.accent,
        false => theme.divider,
    };
    div()
        .px_2()
        .py_1()
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(theme.background)
        .text_color(theme.text)
        .child(field.clone())
}

/// A field in a box, with its name above it and its error below.
pub fn labelled(
    field: &Entity<TextField>,
    error: Option<&'static str>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let error_color = Theme::for_window(window).error;
    let column = div().flex().flex_col().gap_1().text_sm();
    column
        .child(field.read(cx).name.clone())
        .child(boxed(field, error.is_some(), window, cx))
        .children(error.map(|error| {
            let message = div().id("invalid").role(Role::Alert).aria_label(error);
            message.text_color(error_color).child(error)
        }))
}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ClipboardItem, TestAppContext, VisualTestContext};

    fn field(cx: &mut TestAppContext) -> (Entity<TextField>, &mut VisualTestContext) {
        cx.update(bind_keys);
        let (field, cx) = cx.add_window_view(|_, cx| TextField::new("", cx));
        cx.update(|window, cx| window.focus(&field.focus_handle(cx), cx));
        cx.run_until_parked();
        (field, cx)
    }

    fn text(field: &Entity<TextField>, cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| field.read(cx).text().to_string())
    }

    #[gpui::test]
    fn typing_and_deleting(cx: &mut TestAppContext) {
        let (field, cx) = field(cx);
        cx.simulate_input("2402.089544");
        cx.simulate_keystrokes("backspace left left delete");
        assert_eq!(text(&field, cx), "2402.0894");
        cx.simulate_keystrokes("home");
        cx.simulate_input("x");
        assert_eq!(text(&field, cx), "x2402.0894");
    }

    #[gpui::test]
    fn several_lines_are_typed_pasted_and_clicked(cx: &mut TestAppContext) {
        let (field, cx) = field(cx);
        field.update_in(cx, |field, window, cx| {
            let style = window.text_style();
            let (width, zoom) = (400., 2.);
            field.set_lines(Lines { style, width, zoom });
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_input("one");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("two");
        cx.write_to_clipboard(ClipboardItem::new_string("\r\n\nfour".into()));
        cx.simulate_keystrokes("cmd-v");
        assert_eq!(text(&field, cx), "one\ntwo\n\nfour");
        // To the second line's end, and to its start.
        cx.simulate_keystrokes("up up end backspace");
        assert_eq!(text(&field, cx), "one\ntw\n\nfour");
        cx.simulate_keystrokes("home");
        cx.simulate_input("x");
        cx.simulate_keystrokes("up up");
        cx.simulate_input("y");
        assert_eq!(text(&field, cx), "yone\nxtw\n\nfour");

        // Clicks on the last line and below it, and the selection on two lines.
        let placed = field.read_with(cx, |f, _| f.placed.clone().unwrap());
        let last = placed.position_for_index(11).unwrap();
        cx.simulate_click(last + point(px(1.), px(1.)), gpui::Modifiers::none());
        assert_eq!(field.read_with(cx, |f, _| f.cursor_offset()), 11);
        let below = point(last.x, placed.bounds().bottom() + px(1.));
        assert_eq!(
            field.read_with(cx, |f, _| f.index_for_mouse_position(below)),
            14
        );
        let rows = selected_rows(&placed, &(1..7), placed.bounds());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].top(), rows[0].bottom());
    }

    #[gpui::test]
    fn select_all_copy_cut_and_paste(cx: &mut TestAppContext) {
        let (field, cx) = field(cx);
        cx.simulate_input("old text");
        cx.simulate_keystrokes("cmd-a cmd-c");
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
            Some("old text")
        );

        cx.write_to_clipboard(ClipboardItem::new_string(
            "https://arxiv.org/abs/1706.03762".into(),
        ));
        cx.simulate_keystrokes("cmd-a cmd-v");
        assert_eq!(text(&field, cx), "https://arxiv.org/abs/1706.03762");

        cx.simulate_keystrokes("cmd-a cmd-x");
        assert_eq!(text(&field, cx), "");
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
            Some("https://arxiv.org/abs/1706.03762")
        );
    }

    #[gpui::test]
    fn return_submits_and_edits_announce_changes(cx: &mut TestAppContext) {
        let (field, cx) = field(cx);
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&field, move |_, event, _| {
                seen.borrow_mut().push(match event {
                    FieldEvent::Changed => "changed",
                    FieldEvent::Submitted => "submitted",
                    FieldEvent::Cancelled => "cancelled",
                })
            })
            .detach()
        });
        cx.simulate_input("a");
        cx.simulate_keystrokes("enter");
        assert_eq!(*events.borrow(), ["changed", "submitted"]);
    }
}
