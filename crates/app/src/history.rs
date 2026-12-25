//! Undo and redo of the code. One history for everything that changes the
//! text: typing, the Customizer and the modeling tools.
//!
//! The text field has its own undo, but it records a step only once the text
//! has been still for a second, so two quick actions of a tool would become
//! one; it also counts cursor movements, and works only with the focus.

use std::time::{Duration, Instant};

/// Oldest steps are forgotten beyond this number.
const MAX_STEPS: usize = 200;
/// A pause this long while typing begins a new step.
const TYPING_PAUSE: Duration = Duration::from_secs(1);
/// Typing without pauses is still divided in steps this long.
const LONGEST_TYPING: Duration = Duration::from_secs(10);

/// When a stretch of typing began, and its last change.
#[derive(Debug, Clone, Copy)]
struct Typing {
    since: Instant,
    last: Instant,
}

#[derive(Debug)]
pub struct History {
    /// The text as last recorded.
    current: String,
    undo: Vec<String>,
    redo: Vec<String>,
    typing: Option<Typing>,
}

impl History {
    pub fn new(text: &str) -> Self {
        Self {
            current: text.to_owned(),
            undo: Vec::new(),
            redo: Vec::new(),
            typing: None,
        }
    }

    /// Records a change made at once by a command: always one step.
    pub fn record(&mut self, text: &str) {
        self.typing = None;
        self.push(text);
    }

    /// Records a change made by typing at `now`: changes close in time are one
    /// step.
    pub fn record_typing(&mut self, text: &str, now: Instant) {
        let since = match self.typing {
            Some(typing)
                if now.duration_since(typing.last) < TYPING_PAUSE
                    && now.duration_since(typing.since) < LONGEST_TYPING =>
            {
                self.current = text.to_owned();
                typing.since
            }
            _ => {
                self.push(text);
                now
            }
        };
        self.typing = Some(Typing { since, last: now });
    }

    fn push(&mut self, text: &str) {
        if self.current == text {
            return;
        }
        let previous = std::mem::replace(&mut self.current, text.to_owned());
        self.undo.push(previous);
        if self.undo.len() > MAX_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The text before the last step.
    pub fn undo(&mut self) -> Option<&str> {
        let previous = self.undo.pop()?;
        self.typing = None;
        self.redo
            .push(std::mem::replace(&mut self.current, previous));
        Some(&self.current)
    }

    /// The text after the step undone last.
    pub fn redo(&mut self) -> Option<&str> {
        let next = self.redo.pop()?;
        self.typing = None;
        self.undo.push(std::mem::replace(&mut self.current, next));
        Some(&self.current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_is_a_step() {
        let mut history = History::new("a");
        assert!(!history.can_undo() && !history.can_redo());
        history.record("b");
        history.record("b");
        history.record("c");
        assert_eq!(history.undo(), Some("b"));
        assert_eq!(history.undo(), Some("a"));
        assert_eq!(history.undo(), None);
        assert_eq!(history.redo(), Some("b"));
        assert_eq!(history.redo(), Some("c"));
        assert_eq!(history.redo(), None);
        // A new change forgets what was undone.
        assert_eq!(history.undo(), Some("b"));
        history.record("d");
        assert!(!history.can_redo());
        assert_eq!(history.undo(), Some("b"));
    }

    #[test]
    fn typing_is_divided_by_pauses_and_commands() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut history = History::new("");
        history.record_typing("c", at(0));
        history.record_typing("cu", at(300));
        history.record_typing("cub", at(1200));
        history.record_typing("cube", at(3000));
        history.record("cube tool");
        history.record_typing("cube tool!", at(3100));
        for expected in ["cube tool", "cube", "cub", ""] {
            assert_eq!(history.undo(), Some(expected));
        }
        assert_eq!(history.undo(), None);
        assert_eq!(history.redo(), Some("cub"));
        // Typing after an undo does not join the step that was undone.
        history.record_typing("cubs", at(3150));
        assert_eq!(history.undo(), Some("cub"));
        // Typing without pauses.
        let mut history = History::new("");
        for i in 1..=25_u64 {
            history.record_typing(&"x".repeat(i as usize), at(i * 500));
        }
        assert_eq!(history.undo().map(str::len), Some(20));
    }

    #[test]
    fn old_steps_are_forgotten() {
        let mut history = History::new("0");
        for i in 1..=MAX_STEPS + 5 {
            history.record(&i.to_string());
        }
        let mut steps = 0;
        while history.undo().is_some() {
            steps += 1;
        }
        assert_eq!(steps, MAX_STEPS);
        assert_eq!(history.current, "5");
    }
}
