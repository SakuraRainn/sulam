//! The operator's terminal: questions, yes-or-no confirmations, and the one
//! place a secret may be shown (the recovery words, step 4).
//!
//! Secrets go to `/dev/tty` only, never to stdout or stderr, so a run piped
//! into a log file (`sulam install … | tee install.log`) does not copy them
//! there. With no terminal, a step that needs one stops and says so.

use std::fs::OpenOptions;
use std::io::{self, BufRead, IsTerminal, Write};

pub trait Term {
    /// True if someone can answer questions and see secrets.
    fn interactive(&self) -> bool;

    /// Prints `prompt` and reads one line, trimmed. `None` with no terminal
    /// or at end of input.
    fn ask(&mut self, prompt: &str) -> Option<String>;

    /// Shows `text` on the terminal only. Fails when there is none.
    fn show_secret(&mut self, text: &str) -> Result<(), String>;

    /// Clears the terminal and its scrollback after a secret was shown.
    fn clear(&mut self);

    /// Asks a yes-or-no question; only "y" or "yes" is a yes.
    fn yes(&mut self, prompt: &str) -> bool {
        self.ask(&format!("{prompt} [y/N] "))
            .is_some_and(|a| matches!(a.to_ascii_lowercase().as_str(), "y" | "yes"))
    }
}

/// The real terminal: questions on stdout/stdin, secrets on `/dev/tty`.
pub struct Tty;

impl Term for Tty {
    fn interactive(&self) -> bool {
        io::stdin().is_terminal() && OpenOptions::new().write(true).open("/dev/tty").is_ok()
    }

    fn ask(&mut self, prompt: &str) -> Option<String> {
        // No one waits on the Eravon data root while the operator types.
        debug_assert!(
            !crate::eravon::writer_held(),
            "asked with the Eravon writer lock held: {prompt}"
        );
        if !io::stdin().is_terminal() {
            return None;
        }
        sulam_core::out!("  {prompt}");
        let mut line = String::new();
        match io::stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line.trim().to_string()),
        }
    }

    fn show_secret(&mut self, text: &str) -> Result<(), String> {
        let mut tty = OpenOptions::new()
            .write(true)
            .open("/dev/tty")
            .map_err(|e| format!("no terminal to show it on (/dev/tty: {e})"))?;
        tty.write_all(text.as_bytes())
            .and_then(|()| tty.flush())
            .map_err(|e| format!("/dev/tty: {e}"))
    }

    fn clear(&mut self) {
        if let Ok(mut tty) = OpenOptions::new().write(true).open("/dev/tty") {
            // Clear the screen and the scrollback, cursor home.
            let _ = tty.write_all(b"\x1b[2J\x1b[3J\x1b[H");
        }
    }
}

/// What a [`Scripted`] terminal was asked and showed; shared, so a test
/// keeps a handle after the terminal moved into a `Ctx`.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct Seen {
    pub asked: Vec<String>,
    pub shown: Vec<String>,
    /// Everything in order: `ask:<prompt>`, `show`, `clear`.
    pub log: Vec<String>,
}

/// Answers from a script, for tests. Records what was asked and shown.
#[cfg(test)]
pub struct Scripted {
    pub answers: std::collections::VecDeque<String>,
    pub seen: std::rc::Rc<std::cell::RefCell<Seen>>,
    pub interactive: bool,
}

#[cfg(test)]
impl Scripted {
    pub fn new(answers: &[&str]) -> Scripted {
        Scripted {
            answers: answers.iter().map(|s| s.to_string()).collect(),
            seen: Default::default(),
            interactive: true,
        }
    }

    /// No terminal: nothing can be asked.
    pub fn none() -> Scripted {
        Scripted {
            interactive: false,
            ..Scripted::new(&[])
        }
    }
}

#[cfg(test)]
impl Term for Scripted {
    fn interactive(&self) -> bool {
        self.interactive
    }

    /// The answer `<word>` stands for the word whose number the prompt asks
    /// ("Word 7: "), taken from the last secret shown (`  7. word`).
    fn ask(&mut self, prompt: &str) -> Option<String> {
        assert!(
            !crate::eravon::writer_held(),
            "asked with the Eravon writer lock held: {prompt}"
        );
        self.seen.borrow_mut().asked.push(prompt.to_string());
        self.seen.borrow_mut().log.push(format!("ask:{prompt}"));
        if !self.interactive {
            return None;
        }
        let a = self.answers.pop_front()?;
        if a != "<word>" {
            return Some(a);
        }
        let n: String = prompt.chars().filter(char::is_ascii_digit).collect();
        let seen = self.seen.borrow();
        let shown = seen.shown.iter().rev().find(|s| *s != "<clear>")?;
        shown
            .split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .find(|w| w[0] == format!("{n}."))
            .map(|w| w[1].to_string())
    }

    fn show_secret(&mut self, text: &str) -> Result<(), String> {
        if !self.interactive {
            return Err("no terminal".into());
        }
        self.seen.borrow_mut().shown.push(text.to_string());
        self.seen.borrow_mut().log.push("show".into());
        Ok(())
    }

    fn clear(&mut self) {
        self.seen.borrow_mut().shown.push("<clear>".into());
        self.seen.borrow_mut().log.push("clear".into());
    }
}
