//! The bottom panel's terminal, which runs Claude Code for the open project. It starts only when
//! the user opens the panel, and stops when the project closes. `terminal_web.rs` stands in for
//! it in the browser.

use std::{ops::Range, path::PathBuf, sync::Arc};

use alacritty_terminal::{
    grid::Scroll,
    selection::{Selection, SelectionType},
    term::TermMode,
    vte::ansi::Rgb,
};
use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    Focusable, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, Role, ScrollEvent, SharedString, Task, UTF16Selection, Window, actions, canvas, div,
    prelude::*,
};
use store::Store;

use crate::{
    ask::{INSTALL_STEPS, NOT_INSTALLED},
    claude,
    saving::Texts,
    session::{Palette, Session, Size},
    system, terminal_grid, terminal_keys,
    theme::Theme,
};

actions!(terminal, [Copy, Paste]);

pub fn bind_keys(cx: &mut App) {
    let terminal = Some("Terminal");
    cx.bind_keys([
        KeyBinding::new("cmd-c", Copy, terminal),
        KeyBinding::new("cmd-v", Paste, terminal),
    ]);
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
    texts: Texts,
    /// Where `claude` is looked for.
    folders: Vec<PathBuf>,
    /// Whether the next start goes on with the last conversation.
    resume: bool,
    status: Status,
    /// Questions to paste once Claude Code is ready for a paste.
    questions: Vec<String>,
    /// The one that is running, or the one that ended last.
    session: Option<Session>,
    /// Starts the session, and then follows it until it ends.
    running: Option<Task<()>>,
    /// Where the grid was last drawn.
    bounds: Bounds<Pixels>,
    /// What an input method hasn't finished yet. The program gets it when it's finished.
    composing: String,
    /// The mouse button went down on the grid.
    selecting: bool,
    /// How far the user has scrolled since the last whole line, in lines.
    scrolled: f32,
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
            texts: Texts::default(),
            folders: claude::search_path(),
            resume,
            status: Status::Idle,
            questions: Vec::new(),
            session: None,
            running: None,
            bounds: Bounds::default(),
            composing: String::new(),
            selecting: false,
            scrolled: 0.,
        }
    }

    pub fn with_texts(mut self, texts: Texts) -> Self {
        self.texts = texts;
        self
    }

    /// Starts Claude Code, unless it has been started before. A question is what it's asked
    /// first. If it's running, the question is pasted, and the user sends it: Return could also
    /// answer one of Claude Code's own questions. If it has ended, a question starts it again.
    pub fn open(&mut self, question: Option<String>, window: &Window, cx: &mut Context<Self>) {
        match self.status {
            // It may have been installed since.
            Status::Idle | Status::NotInstalled => self.start(question, window, cx),
            Status::Exited(_) if question.is_some() => self.start(question, window, cx),
            Status::Exited(_) => {}
            Status::Starting | Status::Ready => {
                self.questions.extend(question);
                self.paste_questions(cx);
            }
        }
    }

    fn paste_questions(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
            self.questions
                .retain(|question| !session.paste_whole(question));
            cx.notify();
        }
    }

    /// Stops Claude Code without waiting for it, because the project closes.
    pub fn stop(&mut self) {
        self.running = None;
        self.session = None;
    }

    fn start(&mut self, prompt: Option<String>, window: &Window, cx: &mut Context<Self>) {
        let palette = palette(Theme::for_window(window));
        self.status = Status::Starting;
        self.session = None;
        let resume = self.resume;
        let (store, project) = (self.store.clone(), self.project.clone());
        let (folders, texts) = (self.folders.clone(), self.texts.clone());
        let start = cx.background_spawn(async move {
            // Without these files, it only knows less.
            if let Err(e) = store.write_instructions(&project).await {
                eprintln!("the instructions for Claude Code weren't written: {e}");
            }
            if let Err(e) = store.write_notes(&project, &texts).await {
                eprintln!("the notes for Claude Code weren't updated: {e}");
            }
            let program = claude::find(&folders)?;
            let folder = store.project_folder(&project);
            let opened = store.read_project(&project).await;
            let first = opened.is_ok_and(|project| !project.info.claude_started);
            let prompt = claude::first_prompt(first, prompt);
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
                    this.paste_questions(cx);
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

    /// ⌘C
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.as_ref();
        if let Some(text) = session.and_then(|session| session.term.lock().selection_to_string()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Starts a selection: of characters, of words (double-click) or of lines (triple-click).
    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        let mut term = session.term.lock();
        let (at, side) = terminal_grid::at(&term, event.position - self.bounds.origin, window);
        let kind = match event.click_count {
            1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        term.selection = Some(Selection::new(kind, at, side));
        self.selecting = true;
        cx.notify();
    }

    fn drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.selecting &= event.pressed_button == Some(MouseButton::Left);
        let Some(session) = self.session.as_ref().filter(|_| self.selecting) else {
            return;
        };
        let mut term = session.term.lock();
        let (at, side) = terminal_grid::at(&term, event.position - self.bounds.origin, window);
        if let Some(selection) = &mut term.selection {
            selection.update(at, side);
            cx.notify();
        }
    }

    /// Scrolls through the earlier output.
    fn scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        let line = terminal_grid::cell(window).height;
        self.scrolled += event.delta.pixel_delta(line).y / line;
        let lines = self.scrolled.trunc();
        self.scrolled -= lines;
        session
            .term
            .lock()
            .scroll_display(Scroll::Delta(lines as i32));
        cx.notify();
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
            Status::NotInstalled => (NOT_INSTALLED.into(), Some("Open the install steps")),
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
            .on_action(cx.listener(Self::copy))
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
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
                    .on_mouse_move(cx.listener(Self::drag))
                    .on_scroll(cx.listener(Self::scroll))
                    .debug_selector(|| "terminal-grid".into())
                    .child(self.grid(cx)),
            )
    }
}

#[cfg(test)]
pub mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px};

    use super::*;
    use crate::session::tests::{fake, text};

    /// A terminal that runs the `claude` in this folder.
    pub fn fake_terminal(
        store: Arc<Store>,
        project: String,
        folder: &std::path::Path,
        cx: &mut Context<Terminal>,
    ) -> Terminal {
        Terminal {
            folders: vec![folder.into(), "/bin".into(), "/usr/bin".into()],
            ..Terminal::new(store, project, true, cx)
        }
    }

    /// An open terminal that runs this script instead of Claude Code.
    fn running<'a>(
        script: &str,
        name: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Terminal>, PathBuf, &'a mut VisualTestContext) {
        cx.executor().allow_parking();
        let (store, project) = crate::saving::tests::new_project(name);
        let folder = fake(name, script);
        let (terminal, cx) =
            cx.add_window_view(|_, cx| fake_terminal(store, project.id, &folder, cx));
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
        let script = "case \"$*\" in *--continue*) exit 7;; esac; printf hello; exit 3";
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

    #[gpui::test]
    fn only_the_first_start_asks_for_a_summary(cx: &mut TestAppContext) {
        // It needs the files as soon as it starts.
        let script = "cat CLAUDE.md notes.md qa-history.md >&2 || exit 9; echo; echo \"[$5]\"";
        let (terminal, folder, cx) = running(script, "terminal-first", cx);
        let ended = |terminal: &Terminal| matches!(&terminal.status, Status::Exited(_));
        wait_until(&terminal, cx, ended);
        let first = terminal.read_with(cx, |terminal, _| shown(terminal));
        assert!(first.contains("- Title: `Saved`"), "{first}");
        assert!(first.contains("- The paper's text: `papers/2402.99999v1.md`"));
        assert!(first.contains("# Notes and highlights") && first.contains("# Questions"));
        assert!(first.contains("[Give a 5-line summary of the paper, with its title,"));
        click("Restart", cx);
        wait_until(&terminal, cx, |terminal| {
            ended(terminal) && shown(terminal).contains("[]")
        });
        let cache = terminal.read_with(cx, |terminal, _| terminal.store.cache().root().to_owned());
        std::fs::remove_dir_all(cache).unwrap();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_question_waits_until_it_can_be_pasted_and_isnt_sent(cx: &mut TestAppContext) {
        // It shows its first prompt, and after an "x", it.s ready for a paste and shows every
        // byte it gets.
        let script = "stty raw -echo; printf \"[$5] starting\"
            [ \"$(head -c 1)\" = x ]; printf ' \\033[?2004hready:'; exec cat -vtu";
        let (terminal, folder, cx) = running(script, "terminal-question", cx);
        let ask = |text: &str, cx: &mut VisualTestContext| {
            let question = Some(text.to_string());
            terminal.update_in(cx, |terminal, window, cx| {
                terminal.open(question, window, cx)
            });
        };
        ask("a\x1b[201~\rb", cx);
        wait_until(&terminal, cx, |terminal| {
            shown(terminal).contains("starting")
        });
        ask("second", cx);
        terminal.read_with(cx, |terminal, _| assert_eq!(terminal.questions.len(), 2));
        terminal.update(cx, |terminal, cx| terminal.type_text("x", cx));
        let pasted = "ready:^[[200~a[201~b^[[201~^[[200~second^[[201~";
        wait_until(&terminal, cx, |terminal| {
            shown(terminal).trim_end().ends_with(pasted)
        });
        terminal.read_with(cx, |terminal, _| assert!(terminal.questions.is_empty()));

        // Once it has ended, the next question starts it.
        terminal.update(cx, |terminal, _| {
            terminal.status = Status::Exited("".into())
        });
        ask("third", cx);
        wait_until(&terminal, cx, |terminal| {
            shown(terminal).starts_with("[third]")
        });
        let cache = terminal.read_with(cx, |terminal, _| terminal.store.cache().root().to_owned());
        std::fs::remove_dir_all(cache).unwrap();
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
    fn output_can_be_copied_and_scrolled(cx: &mut TestAppContext) {
        let script = "seq 200; printf 'first second'; exec cat";
        let (terminal, folder, cx) = running(script, "terminal-select", cx);
        cx.update(|_, cx| bind_keys(cx));
        wait_until(&terminal, cx, |terminal| shown(terminal).contains("second"));
        let grid = cx.debug_bounds("terminal-grid").unwrap();
        let cursor = terminal.update_in(cx, |terminal, window, _| {
            let term = &terminal.session.as_ref().unwrap().term;
            terminal_grid::cursor(&term.lock(), terminal.bounds.origin, window)
        });
        // From the last letter to the one before the last three.
        let back = |cells| cursor.center() - point(cursor.size.width * cells, px(0.));
        let (button, none) = (MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_down(back(1.), button, none);
        cx.simulate_mouse_move(back(3.6), button, none);
        cx.simulate_mouse_up(back(3.6), button, none);
        // The click gave it the keyboard.
        cx.simulate_keystrokes("cmd-c");
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("ond"));

        let delta = gpui::ScrollDelta::Lines(point(0., 300.));
        let position = grid.center();
        cx.simulate_event(ScrollEvent {
            position,
            delta,
            ..Default::default()
        });
        terminal.read_with(cx, |terminal, _| {
            let shown = shown(terminal);
            assert!(shown.starts_with("1 ") && !shown.contains("second"));
            std::fs::remove_dir_all(terminal.store.cache().root()).unwrap();
        });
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
