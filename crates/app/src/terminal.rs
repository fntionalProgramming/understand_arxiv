//! The bottom panel's terminal, which runs Claude Code for the open project. It starts only when
//! the user opens the panel, and stops when the project closes. `terminal_web.rs` stands in for
//! it in the browser.

use std::{ops::Range, path::PathBuf, sync::Arc};

use alacritty_terminal::{grid::Scroll, term::TermMode, vte::ansi::Rgb};
use gpui::{
    App, Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, Focusable,
    KeyBinding, KeyDownEvent, Pixels, Point, Role, SharedString, Task, UTF16Selection, Window,
    actions, canvas, div, prelude::*,
};
use store::Store;

use crate::{
    claude,
    session::{Palette, Session, Size},
    system, terminal_grid, terminal_keys,
    theme::Theme,
};

const INSTALL_STEPS: &str = "https://code.claude.com/docs/en/setup";

actions!(terminal, [Paste]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("cmd-v", Paste, Some("Terminal"))]);
}

enum Status {
    /// The panel hasn't been opened yet.
    Idle,
    Starting,
    Ready,
    NotInstalled,
    /// It ended, or couldn't start, for this reason.
    Exited(SharedString),
}

pub struct Terminal {
    focus: FocusHandle,
    store: Arc<Store>,
    /// The project's id.
    project: String,
    /// Where `claude` is looked for.
    folders: Vec<PathBuf>,
    /// Whether the next start goes on with the last conversation.
    resume: bool,
    status: Status,
    /// The one that is running, or the one that ended last.
    session: Option<Session>,
    /// Starts the session, and then follows it until it ends.
    running: Option<Task<()>>,
    /// Where the grid was last drawn.
    bounds: Bounds<Pixels>,
    /// What an input method hasn't finished yet. The program gets it when it's finished.
    composing: String,
}

fn palette(theme: Theme) -> Palette {
    let rgb = |color: gpui::Hsla| {
        let [r, g, b, _] = u32::from(gpui::Rgba::from(color)).to_be_bytes();
        Rgb { r, g, b }
    };
    Palette {
        text: rgb(theme.text),
        background: rgb(theme.surface),
    }
}

impl Terminal {
    /// `resume` is whether the project had a session before.
    pub fn new(store: Arc<Store>, project: String, resume: bool, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            store,
            project,
            folders: claude::search_path(),
            resume,
            status: Status::Idle,
            session: None,
            running: None,
            bounds: Bounds::default(),
            composing: String::new(),
        }
    }

    /// Starts Claude Code, unless it has been started before. `prompt` is what it's asked first.
    pub fn open(&mut self, prompt: Option<String>, window: &Window, cx: &mut Context<Self>) {
        // It may have been installed since.
        if matches!(self.status, Status::Idle | Status::NotInstalled) {
            self.start(prompt, window, cx);
        }
    }

    fn start(&mut self, prompt: Option<String>, window: &Window, cx: &mut Context<Self>) {
        let palette = palette(Theme::for_window(window));
        self.status = Status::Starting;
        self.session = None;
        let resume = self.resume;
        let (store, project) = (self.store.clone(), self.project.clone());
        let folders = self.folders.clone();
        let start = cx.background_spawn(async move {
            let program = claude::find(&folders)?;
            let folder = store.project_folder(&project);
            let prompt = prompt.as_deref();
            let command = claude::command(&program, &folders, &folder, resume, prompt);
            // Drawing it gives it its real size.
            let (columns, lines) = (80, 24);
            let started = Session::start(command, Size { columns, lines }, palette);
            if started.is_ok() {
                let noted = store.update_project(&project, |info| info.claude_started = true);
                if let Err(e) = noted.await {
                    eprintln!("the next session won't go on with this one: {e}");
                }
            }
            Some(started)
        });
        self.running = Some(cx.spawn(async move |this, cx| {
            let started = start.await;
            let events = this.update(cx, |this, cx| {
                cx.notify();
                match started {
                    Some(Ok((session, events))) => {
                        this.session = Some(session);
                        return Some(events);
                    }
                    Some(Err(e)) => {
                        this.status =
                            Status::Exited(format!("Couldn't start Claude Code: {e}").into());
                    }
                    None => this.status = Status::NotInstalled,
                }
                None
            });
            let Ok(Some(events)) = events else { return };
            while events.changed.recv().await.is_ok() {
                let shown = this.update(cx, |this, cx| {
                    this.status = Status::Ready;
                    cx.notify();
                });
                if shown.is_err() {
                    return; // The project is closed.
                }
            }
            let code = events.exited.recv().await.unwrap_or(1);
            this.update(cx, |this, cx| {
                // There may be no conversation to go on with.
                this.resume = !resume || code == 0;
                this.status = Status::Exited(format!("Claude Code exited with code {code}").into());
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Does what the button next to the message says.
    fn act(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.status {
            Status::NotInstalled => {
                system::open_url(INSTALL_STEPS, cx);
            }
            Status::Exited(_) => {
                // The button goes away.
                window.focus(&self.focus, cx);
                self.start(None, window, cx);
            }
            Status::Idle | Status::Starting | Status::Ready => {}
        }
    }

    /// Sends the keys to the program, except for ⌘ shortcuts.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.platform {
            return;
        }
        // None of them go to the paper.
        cx.stop_propagation();
        if let (Status::Starting | Status::Ready, Some(session)) = (&self.status, &self.session) {
            let application = session.term.lock().mode().contains(TermMode::APP_CURSOR);
            if let Some(text) = terminal_keys::text(key, application) {
                self.type_text(&text, cx);
            }
        } else if key.key == "tab" {
            window.focus_next(cx); // To the button.
        }
    }

    /// Goes back to the newest output, like any terminal when the user types.
    fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
            session.term.lock().scroll_display(Scroll::Bottom);
            session.write(text);
            cx.notify();
        }
    }

    /// Pastes into the running session, if there is one.
    pub fn paste(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
            session.term.lock().scroll_display(Scroll::Bottom);
            session.paste(text);
            cx.notify();
        }
    }

    /// ⌘V
    fn paste_clipboard(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste(&text, cx);
        }
    }

    /// Makes the grid as big as the place it's drawn in.
    fn fit(&mut self, bounds: Bounds<Pixels>, window: &Window) {
        self.bounds = bounds;
        let cell = terminal_grid::cell(window);
        let size = Size {
            columns: ((bounds.size.width / cell.width) as usize).clamp(2, 1000),
            lines: ((bounds.size.height / cell.height) as usize).clamp(1, 1000),
        };
        if let Some(session) = &mut self.session {
            session.resize(size);
        }
    }

    fn grid(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (fitted, drawn) = (cx.entity(), cx.entity());
        canvas(
            move |bounds, window, cx| fitted.update(cx, |this, _| this.fit(bounds, window)),
            move |bounds, (), window, cx| {
                let this = drawn.read(cx);
                let Some(session) = &this.session else { return };
                let (term, focused) = (session.term.clone(), this.focus.is_focused(window));
                let (composing, focus) = (this.composing.clone(), this.focus.clone());
                let input = ElementInputHandler::new(bounds, drawn.clone());
                window.handle_input(&focus, input, cx);
                let palette = palette(Theme::for_window(window));
                let term = term.lock();
                terminal_grid::paint(&term, palette, &composing, focused, bounds, window, cx);
            },
        )
        .size_full()
    }

    /// `terminal.starting`, `terminal.notInstalled` or `terminal.exited`.
    fn message(&self, theme: Theme, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let (text, button): (SharedString, _) = match &self.status {
            Status::Idle | Status::Ready => return None,
            Status::Starting => ("Starting Claude Code…".into(), None),
            Status::NotInstalled => (
                "Claude Code isn't installed".into(),
                Some("Open the install steps"),
            ),
            Status::Exited(reason) => (reason.clone(), Some("Restart")),
        };
        let button = button.map(|label| {
            div()
                .id(label)
                .debug_selector(|| label.into())
                .role(Role::Button)
                .aria_label(label)
                .focusable()
                .tab_stop(true)
                .px_2()
                .rounded_sm()
                .border_1()
                .border_color(theme.divider)
                .focus(|style| style.border_color(theme.accent))
                .text_color(theme.accent)
                .cursor_pointer()
                .hover(|style| style.bg(theme.divider))
                .on_click(cx.listener(|this, _, window, cx| this.act(window, cx)))
                .child(label)
        });
        let status = div()
            .id("terminal-status")
            .role(Role::Status)
            .aria_label(text.clone())
            .child(text);
        let row = div().flex_none().px_2().pb_1().flex().items_center();
        Some(row.gap_3().text_sm().child(status).children(button))
    }
}

/// For input methods, dead keys and dictation. Everything else comes as key presses.
impl EntityInputHandler for Terminal {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let length = self.composing.encode_utf16().count();
        (length > 0).then_some(0..length)
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing.clear();
        self.type_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = text.into();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let session = self.session.as_ref()?;
        let origin = self.bounds.origin;
        Some(terminal_grid::cursor(&session.term.lock(), origin, window))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Focusable for Terminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Terminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("Terminal")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(Self::paste_clipboard))
            .size_full()
            .flex()
            .flex_col()
            .children(self.message(Theme::for_window(window), cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .overflow_hidden()
                    .child(self.grid(cx)),
            )
    }
}

#[cfg(test)]
pub mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::session::tests::{fake, text};

    /// A terminal that runs this script instead of Claude Code.
    fn running<'a>(
        script: &str,
        name: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Terminal>, PathBuf, &'a mut VisualTestContext) {
        cx.executor().allow_parking();
        let (store, project) = crate::saving::tests::new_project(name);
        let folder = fake(name, script);
        let (terminal, cx) = cx.add_window_view(|_, cx| Terminal {
            folders: vec![folder.clone(), "/bin".into(), "/usr/bin".into()],
            ..Terminal::new(store, project.id, true, cx)
        });
        terminal.update_in(cx, |terminal, window, cx| terminal.open(None, window, cx));
        (terminal, folder, cx)
    }

    /// Lets the program and the threads run until `done`.
    pub fn wait_until(
        terminal: &Entity<Terminal>,
        cx: &mut VisualTestContext,
        done: impl Fn(&Terminal) -> bool,
    ) {
        for _ in 0..500 {
            cx.run_until_parked();
            if terminal.read_with(cx, |terminal, _| done(terminal)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("it took too long");
    }

    fn click(button: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(button).expect(button).center();
        cx.simulate_click(at, gpui::Modifiers::none());
    }

    #[gpui::test]
    fn the_exit_code_comes_with_a_restart_without_the_old_conversation(cx: &mut TestAppContext) {
        let script = "case \"$*\" in *--continue) exit 7;; esac; printf hello; exit 3";
        let (terminal, folder, cx) = running(script, "terminal-exit", cx);
        let exited = |terminal: &Terminal, code| {
            let expected = format!("Claude Code exited with code {code}");
            matches!(&terminal.status, Status::Exited(reason) if **reason == expected)
        };
        wait_until(&terminal, cx, |terminal| exited(terminal, 7));
        click("Restart", cx);
        wait_until(&terminal, cx, |terminal| exited(terminal, 3));
        terminal.read_with(cx, |terminal, _| {
            assert!(shown(terminal).starts_with("hello "));
            let read = terminal.store.read_project(&terminal.project);
            let project = crate::tokio_bridge::block_on(read).unwrap();
            assert!(project.info.claude_started);
            std::fs::remove_dir_all(terminal.store.cache().root()).unwrap();
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// What the terminal shows.
    pub fn shown(terminal: &Terminal) -> String {
        let session = terminal.session.as_ref();
        session.map_or(String::new(), |session| text(&session.term))
    }

    #[gpui::test]
    fn an_input_method_sends_only_finished_text(cx: &mut TestAppContext) {
        let (terminal, folder, cx) = running("cat", "terminal-ime", cx);
        wait_until(&terminal, cx, |terminal| terminal.session.is_some());
        terminal.update_in(cx, |terminal, window, cx| {
            terminal.replace_and_mark_text_in_range(None, "ni", None, window, cx);
            terminal.replace_text_in_range(None, "に", window, cx);
        });
        wait_until(&terminal, cx, |terminal| shown(terminal).starts_with("に"));
        let cache = terminal.read_with(cx, |terminal, _| terminal.store.cache().root().to_owned());
        std::fs::remove_dir_all(cache).unwrap();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn without_claude_code_the_panel_links_to_the_install_steps(cx: &mut TestAppContext) {
        let store = Arc::new(Store::at(std::env::temp_dir().join("arxiv-reader-test")));
        let (terminal, cx) =
            cx.add_window_view(|_, cx| Terminal::new(store, "none".into(), false, cx));
        terminal.update_in(cx, |terminal, window, cx| terminal.open(None, window, cx));
        cx.run_until_parked();
        terminal.read_with(cx, |terminal, _| {
            assert!(matches!(terminal.status, Status::NotInstalled));
        });
        click("Open the install steps", cx);
        let opened = crate::citations::tests::opens(cx);
        assert_eq!(opened, [INSTALL_STEPS]);
    }
}
