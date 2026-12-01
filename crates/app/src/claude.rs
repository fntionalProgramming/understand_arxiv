//! Claude Code: where it is, and how the app starts it. Its questions, such as whether to trust
//! the folder, are always left to the user.

use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use portable_pty::CommandBuilder;
use serde_json::json;

use crate::session::plain;

/// Where `claude` may be: in the PATH, and then where it's usually installed, because an app
/// opened from Finder gets a short PATH.
pub fn search_path() -> Vec<PathBuf> {
    if cfg!(test) {
        return Vec::new(); // Tests must never run the real one.
    }
    let path = env::var_os("PATH").unwrap_or_default();
    let usual = [
        env::home_dir().unwrap_or_default().join(".local/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
    ];
    let folders = env::split_paths(&path).chain(usual);
    // A relative one would be a folder in the project.
    folders.filter(|folder| folder.is_absolute()).collect()
}

pub fn find(folders: &[PathBuf]) -> Option<PathBuf> {
    let programs = folders.iter().map(|folder| folder.join("claude"));
    programs.into_iter().find(|program| {
        fs::metadata(program)
            .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
    })
}

/// The instruction files between the project and the home folder. They're about something else,
/// such as this app's own code, so Claude Code must not read them. Both paths are absolute.
pub fn excludes(project: &Path, home: &Path) -> Vec<String> {
    let parents = project.ancestors().skip(1);
    let parents = parents.take_while(|parent| *parent != home);
    let files = [
        "CLAUDE.md",
        "CLAUDE.local.md",
        ".claude/CLAUDE.md",
        ".claude/rules/**",
    ];
    parents
        .flat_map(|parent| files.map(|file| parent.join(file).to_string_lossy().into()))
        .collect()
}

/// What Claude Code is asked when it starts: first for a summary, if it's the project's first
/// start, because it doesn't speak first. Then the user's question, if there's one.
pub fn first_prompt(first: bool, question: Option<String>) -> Option<String> {
    let summary = "Give a 5-line summary of the paper, with its title, and of my notes and past \
                   questions.";
    let prompts: Vec<_> = first
        .then(|| summary.to_string())
        .into_iter()
        .chain(question)
        .collect();
    (!prompts.is_empty()).then(|| prompts.join("\n\n"))
}

/// How to start a session in a project. `resume` goes on with its last conversation, and `prompt`
/// is what Claude Code is asked first. The program also gets the folders it was looked for in,
/// because it may need other programs from them.
pub fn command(
    program: &Path,
    folders: &[PathBuf],
    project: &Path,
    resume: bool,
    prompt: Option<&str>,
) -> CommandBuilder {
    // Claude Code compares real paths.
    let real = |path: &Path| fs::canonicalize(path).unwrap_or(path.into());
    let home = real(&env::home_dir().unwrap_or_default());
    let excludes = excludes(&real(project), &home);
    let mut command = CommandBuilder::new(program);
    command.arg("--settings");
    command.arg(json!({ "claudeMdExcludes": excludes }).to_string());
    if resume {
        command.arg("--continue");
    }
    if let Some(prompt) = prompt {
        // After "--", it can't be taken for an option. Claude Code shows it in the terminal, so
        // it must be plain text, like a paste.
        command.args(["--", &plain(prompt)]);
    }
    command.cwd(project);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    // Not the terminal that the app may have been started from.
    command.env("TERM_PROGRAM", "aRxiv");
    // Only fails if a folder's name has a colon, and then it keeps the app's PATH.
    if let Ok(path) = env::join_paths(folders) {
        command.env("PATH", path);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_instructions_between_the_project_and_home_are_excluded() {
        let found = excludes(Path::new("/u/me/code/app/p"), Path::new("/u/me"));
        let expected = [
            "/u/me/code/app/CLAUDE.md",
            "/u/me/code/app/CLAUDE.local.md",
            "/u/me/code/app/.claude/CLAUDE.md",
            "/u/me/code/app/.claude/rules/**",
            "/u/me/code/CLAUDE.md",
            "/u/me/code/CLAUDE.local.md",
            "/u/me/code/.claude/CLAUDE.md",
            "/u/me/code/.claude/rules/**",
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn a_prompt_is_one_argument_and_never_an_option() {
        let project = env::temp_dir();
        let arguments = |resume, prompt| {
            let command = command(Path::new("/claude"), &[], &project, resume, prompt);
            let argv = command.get_argv()[3..].iter();
            argv.map(|arg| arg.to_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert!(arguments(false, None).is_empty());
        let prompt = "--x \"$(ls)\"\nline";
        let shown = format!("{prompt}\x1b\u{9b}\0");
        assert_eq!(arguments(true, Some(&shown)), ["--continue", "--", prompt]);
    }
}
