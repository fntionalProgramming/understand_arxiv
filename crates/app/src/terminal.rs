//! The bottom panel's terminal, which runs Claude Code for the open project. It starts only when
//! the user opens the panel, and stops when the project closes. `terminal_web.rs` stands in for
//! it in the browser.

use std::{path::PathBuf, sync::Arc};

use gpui::{Context, FocusHandle, SharedString, Task, prelude::*};
use store::Store;

use crate::{
    claude,
    session::{Session, Size},
};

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
        }
    }

    /// Starts Claude Code, unless it has been started before. `prompt` is what it's asked first.
    pub fn open(&mut self, prompt: Option<String>, cx: &mut Context<Self>) {
        // It may have been installed since.
        if matches!(self.status, Status::Idle | Status::NotInstalled) {
            self.start(prompt, cx);
        }
    }

    fn start(&mut self, prompt: Option<String>, cx: &mut Context<Self>) {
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
            let started = Session::start(command, Size { columns, lines });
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
}

#[cfg(test)]
pub mod tests {
    use gpui::{Entity, TestAppContext};

    use super::*;
    use crate::session::tests::{fake, text};

    /// A terminal that runs this script instead of Claude Code.
    fn running(script: &str, name: &str, cx: &mut TestAppContext) -> (Entity<Terminal>, PathBuf) {
        cx.executor().allow_parking();
        let (store, project) = crate::saving::tests::new_project(name);
        let folder = fake(name, script);
        let terminal = cx.new(|cx| Terminal {
            folders: vec![folder.clone(), "/bin".into(), "/usr/bin".into()],
            ..Terminal::new(store, project.id, true, cx)
        });
        terminal.update(cx, |terminal, cx| terminal.open(None, cx));
        (terminal, folder)
    }

    /// Lets the program and the threads run until `done`.
    pub fn wait_until(
        terminal: &Entity<Terminal>,
        cx: &mut TestAppContext,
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

    #[gpui::test]
    fn the_exit_code_comes_with_a_restart_without_the_old_conversation(cx: &mut TestAppContext) {
        let script = "case \"$*\" in *--continue) exit 7;; esac; printf hello; exit 3";
        let (terminal, folder) = running(script, "terminal-exit", cx);
        let exited = |terminal: &Terminal, code| {
            let expected = format!("Claude Code exited with code {code}");
            matches!(&terminal.status, Status::Exited(reason) if **reason == expected)
        };
        wait_until(&terminal, cx, |terminal| exited(terminal, 7));
        terminal.update(cx, |terminal, cx| terminal.start(None, cx));
        wait_until(&terminal, cx, |terminal| exited(terminal, 3));
        terminal.read_with(cx, |terminal, _| {
            let shown = text(&terminal.session.as_ref().unwrap().term);
            assert!(shown.starts_with("hello "), "{shown}");
            let read = terminal.store.read_project(&terminal.project);
            let project = crate::tokio_bridge::block_on(read).unwrap();
            assert!(project.info.claude_started);
            std::fs::remove_dir_all(terminal.store.cache().root()).unwrap();
        });
        std::fs::remove_dir_all(folder).unwrap();
    }
}
