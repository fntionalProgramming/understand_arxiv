//! How Home looks on the Mac. In the browser, the page draws it (`web/home.js`).

use gpui::{
    Action, AnyElement, App, Context, ElementId, FontWeight, KeyBinding, MouseButton,
    MouseDownEvent, Role, SharedString, Window, actions, anchored, deferred, div, prelude::*, px,
};

use crate::{
    card::Card,
    home::{Command, Form, HELP, Home, Kind, List, Menu, NEW, Step},
    import_field::State,
    text_field,
    theme::Theme,
};

actions!(
    home,
    [
        Left, Right, Up, Down, Enter, ShowMenu, Dismiss, NextField, LastField
    ]
);

const CARD_WIDTH: f32 = 240.;
const CARD_HEIGHT: f32 = 136.;
const GAP: f32 = 16.;
/// Around the grid.
const MARGIN: f32 = 24.;

pub fn bind_keys(cx: &mut App) {
    let (home, grid) = (Some("Home"), Some("Grid"));
    cx.bind_keys([
        KeyBinding::new("left", Left, grid),
        KeyBinding::new("right", Right, grid),
        KeyBinding::new("up", Up, grid),
        KeyBinding::new("down", Down, grid),
        KeyBinding::new("enter", Enter, grid),
        KeyBinding::new("shift-f10", ShowMenu, grid),
        // What macOS sends for the menu key.
        KeyBinding::new("\u{10}", ShowMenu, grid),
        KeyBinding::new("escape", Dismiss, home),
        KeyBinding::new("tab", NextField, home),
        KeyBinding::new("shift-tab", LastField, home),
    ]);
}

impl Home {
    fn on_step<A: Action>(
        step: Step,
        cx: &Context<Self>,
    ) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, window, cx| {
            let width = f32::from(window.viewport_size().width) - 2. * MARGIN;
            let columns = ((width + GAP) / (CARD_WIDTH + GAP)).floor().max(1.);
            this.run(Command::Step(step, columns as usize), window, cx);
        })
    }

    /// Return: what the keyboard is on.
    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return cx.propagate(); // A card's "…" button.
        }
        let command = match self.menu() {
            Some(menu) => Command::Choose(menu.items[menu.current]),
            None => Command::Open(self.current().into()),
        };
        self.run(command, window, cx);
    }

    fn grid(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.contains_focused(window, cx);
        let message = match self.list() {
            List::Failed(reason) => Some((reason.clone(), theme.error)),
            List::Ready(projects) if projects.is_empty() => Some((HELP.into(), theme.muted)),
            _ => None,
        };
        let skeletons: usize = match self.list() {
            List::Loading => 3,
            _ => 0,
        };
        let cells: Vec<_> = (self.cards().iter())
            .map(|card| self.card(card, focused, theme, window, cx))
            .collect();
        div()
            .id("grid")
            .key_context("Grid")
            .role(Role::List)
            .aria_label("Projects")
            // Behind a dialog, the keyboard can't get here.
            .when(!self.has_dialog(), |grid| grid.track_focus(&self.focus))
            .track_scroll(&self.scroll)
            .size_full()
            .overflow_y_scroll()
            .p(px(MARGIN))
            .flex()
            .flex_wrap()
            .content_start()
            .gap(px(GAP))
            .on_action(Self::on_step::<Left>(Step::Left, cx))
            .on_action(Self::on_step::<Right>(Step::Right, cx))
            .on_action(Self::on_step::<Up>(Step::Up, cx))
            .on_action(Self::on_step::<Down>(Step::Down, cx))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                this.run(Command::Menu(this.current().into(), None), window, cx);
            }))
            .children((0..skeletons).map(|ix| cell(("skeleton", ix), false, theme)))
            .children(cells)
            .child(self.new_tile(focused, theme, cx))
            .children(message.map(|(text, color)| {
                div()
                    .id("help")
                    .debug_selector(|| "help".into())
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .w_full()
                    .text_sm()
                    .text_color(color)
                    .child(text)
            }))
    }

    fn new_tile(&self, focused: bool, theme: Theme, cx: &Context<Self>) -> impl IntoElement {
        let current = self.current() == NEW;
        cell("new-project", focused && current, theme)
            .role(Role::Button)
            .aria_label("New project")
            .when(current, |tile| tile.aria_active_descendant())
            .debug_selector(|| "new-project".into())
            .cursor_pointer()
            .hover(|style| style.bg(theme.divider))
            .items_center()
            .justify_center()
            .text_color(theme.accent)
            .on_click(cx.listener(|this, _, window, cx| {
                this.run(Command::Open(NEW.into()), window, cx);
            }))
            .child("New project")
    }

    fn card(
        &self,
        card: &Card,
        focused: bool,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = self.current() == card.id;
        let id = card.id.clone();
        let menu = self.menu().filter(|menu| menu.id == id);
        let renamed = self.form().filter(|form| match &form.kind {
            Kind::Rename(renaming) => *renaming == id,
            _ => false,
        });
        let renaming = renamed.is_some();
        let name = match renamed {
            Some(Form { name, .. }) => div()
                .debug_selector(|| "rename".into())
                // A click in the name isn't a click on the card.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(text_field::boxed(name, false, window, cx))
                .into_any_element(),
            None => div()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(card.name.clone())
                .into_any_element(),
        };
        let lines = card.lines.iter().map(|line| {
            let line = div().truncate().child(line.clone());
            line.text_sm().text_color(theme.muted)
        });
        let group = SharedString::from(format!("card-{id}"));
        let on_menu = |id: String| {
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                let at = Some(event.position);
                // The card doesn't take the keyboard back from the menu.
                window.prevent_default();
                this.run(Command::Menu(id.clone(), at), window, cx);
            })
        };
        cell(SharedString::from(id.clone()), focused && current, theme)
            .role(Role::Button)
            .aria_label(card.label())
            .when(current, |cell| cell.aria_active_descendant())
            .debug_selector(|| format!("card-{id}"))
            .group(group.clone())
            .relative()
            .flex_col()
            .gap_1()
            .when(card.broken, |cell| cell.text_color(theme.error))
            .when(!card.broken, |cell| cell.cursor_pointer())
            .on_mouse_down(MouseButton::Right, on_menu(id.clone()))
            // While it's renamed, a click next to the name leaves the keyboard there.
            .when(renaming, |cell| {
                cell.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            })
            .when(!renaming, |cell| {
                let id = id.clone();
                cell.on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Command::Open(id.clone()), window, cx);
                }))
            })
            .child(div().pr(px(24.)).child(name))
            .children(lines)
            .child(self.more_button(card, group, focused && current, theme, cx))
            .children(menu.map(|menu| self.menu_view(menu, theme, cx)))
            .into_any_element()
    }

    /// The "…" button, shown while the pointer or the keyboard is on the card.
    fn more_button(
        &self,
        card: &Card,
        group: SharedString,
        shown: bool,
        theme: Theme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = card.id.clone();
        div()
            .id("more")
            .role(Role::Button)
            .aria_label(format!("Actions for {}", card.name))
            .absolute()
            .top_1()
            .right_1()
            .px_2()
            .rounded_sm()
            .border_1()
            .border_color(theme.surface)
            .text_color(theme.accent)
            .when(!shown, |button| {
                button
                    .invisible()
                    .group_hover(group, |style| style.visible())
            })
            .when(shown && !self.has_dialog(), |button| {
                button
                    .track_focus(&self.more)
                    .focus(|style| style.border_color(theme.accent))
            })
            .hover(|style| style.bg(theme.divider))
            // A click here isn't a click on the card.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let at = Some(event.position());
                    this.run(Command::Menu(id.clone(), at), window, cx);
                }),
            )
            .child("…")
    }

    fn menu_view(&self, menu: &Menu, theme: Theme, cx: &Context<Self>) -> impl IntoElement {
        let items = menu.items.iter().enumerate().map(|(ix, &item)| {
            let current = ix == menu.current;
            div()
                .id(item.label())
                .debug_selector(|| item.label().into())
                .role(Role::MenuItem)
                .aria_label(item.label())
                .when(current, |row| {
                    row.aria_active_descendant().bg(theme.divider)
                })
                .px_3()
                .py_1()
                .rounded_sm()
                .hover(|style| style.bg(theme.divider))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Command::Choose(item), window, cx);
                }))
                .child(item.label())
        });
        let list = div()
            .id("menu")
            .role(Role::Menu)
            .aria_label("Actions")
            .occlude()
            .w(px(180.))
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .shadow_md()
            .text_sm()
            .text_color(theme.text)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            // A click elsewhere only closes the menu.
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.run(Command::Cancel, window, cx);
            }))
            .children(items);
        let place = anchored().snap_to_window_with_margin(px(8.)).child(list);
        deferred(match menu.at {
            Some(at) => place.position(at),
            None => place,
        })
    }
}

/// A cell of the grid; `current` is while the keyboard is on it.
fn cell(id: impl Into<ElementId>, current: bool, theme: Theme) -> gpui::Stateful<gpui::Div> {
    let border = if current { theme.accent } else { theme.divider };
    div()
        .id(id)
        .flex_none()
        .w(px(CARD_WIDTH))
        .h(px(CARD_HEIGHT))
        .p_3()
        .flex()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(theme.surface)
}

impl Home {
    fn button(
        id: &'static str,
        label: &'static str,
        command: fn() -> Command,
        theme: Theme,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(|| id.into())
            .role(Role::Button)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.divider)
            .focus(|style| style.border_color(theme.accent))
            .text_color(theme.accent)
            .cursor_pointer()
            .hover(|style| style.bg(theme.divider))
            .on_click(cx.listener(move |this, _, window, cx| this.run(command(), window, cx)))
            .child(label)
    }

    /// The create dialog, or the one for a project's details.
    fn dialog(
        &self,
        form: &Form,
        theme: Theme,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (title, submit, message) = match &form.kind {
            Kind::Rename(_) => return None,
            Kind::Details(_) => {
                let failed = self.failed().map(|reason| (reason.clone(), theme.error));
                ("Edit details", "Save changes", failed)
            }
            Kind::Create(link) => match link.read(cx).state() {
                State::Fetching => {
                    let busy = ("Fetching paper…".into(), theme.muted);
                    ("New project", "Import paper", Some(busy))
                }
                State::Error(reason) => {
                    let error = (reason.clone(), theme.error);
                    ("New project", "Try again", Some(error))
                }
                _ => ("New project", "Import paper", None),
            },
        };
        let busy =
            matches!(&form.kind, Kind::Create(link) if *link.read(cx).state() == State::Fetching);
        let link = match &form.kind {
            Kind::Create(link) => Some(link.clone()),
            _ => None,
        };
        let buttons = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(Self::button(
                "cancel",
                "Cancel",
                || Command::Cancel,
                theme,
                cx,
            ))
            .child(
                Self::button("submit", submit, || Command::Submit, theme, cx)
                    .when(busy, |button| button.opacity(0.5)),
            );
        let dialog = div()
            .id("dialog")
            .debug_selector(|| "dialog".into())
            .role(Role::Dialog)
            .aria_label(title)
            .w(px(440.))
            .max_w_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .shadow_lg()
            .text_sm()
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .children(link)
            .child(text_field::labelled(&form.name, None, window, cx))
            .child(text_field::labelled(&form.description, None, window, cx))
            .children(message.map(|(text, color)| alert("dialog-message", text, color)))
            .child(buttons);
        let backdrop = div()
            .absolute()
            .inset_0()
            .occlude()
            // A click outside keeps the dialog open and the keyboard in it.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .bg(gpui::black().opacity(0.4));
        Some(backdrop.child(dialog))
    }

    /// Why something failed, and Undo after a move to the Trash.
    fn toast(&self, theme: Theme, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let failed = self.failed().filter(|_| !self.has_dialog());
        if failed.is_none() && self.trashed().is_none() {
            return None;
        }
        let failed = failed.map(|reason| alert("failed", reason.clone(), theme.error));
        let trashed = self.trashed().map(|name| {
            let text = SharedString::from(format!("Moved “{name}” to the Trash"));
            let undo = Self::button("undo", "Undo", || Command::Undo, theme, cx)
                .when(!self.has_dialog(), |button| {
                    button.track_focus(&self.undo_focus)
                });
            let row = div().flex().items_center().gap_3();
            row.child(alert("trashed", text, theme.text)).child(undo)
        });
        let toast = div()
            .occlude()
            .max_w(px(520.))
            .px_4()
            .py_2()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(theme.divider)
            .bg(theme.surface)
            .shadow_md()
            .text_sm()
            .children(failed)
            .children(trashed);
        let row = div().absolute().bottom_4().left_0().right_0();
        Some(row.flex().justify_center().child(toast))
    }
}

/// Text that is announced when it appears.
fn alert(id: &'static str, text: SharedString, color: gpui::Hsla) -> impl IntoElement {
    let alert = div().id(id).role(Role::Alert).aria_label(text.clone());
    alert.min_w_0().text_color(color).child(text)
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let dialog = self
            .form()
            .and_then(|form| self.dialog(form, theme, window, cx));
        div()
            .key_context("Home")
            .relative()
            .size_full()
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                this.run(Command::Cancel, window, cx);
            }))
            .on_action(cx.listener(|_, _: &NextField, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &LastField, window, cx| window.focus_prev(cx)))
            .child(self.grid(theme, window, cx))
            .children(self.toast(theme, cx))
            .children(dialog)
    }
}
