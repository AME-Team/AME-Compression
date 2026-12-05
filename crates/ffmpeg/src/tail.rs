//! Keeps the tail of `FFmpeg`'s stderr for the error dialog.
//!
//! `FFmpeg` writes warnings and the final failure reason to stderr and can emit
//! thousands of lines; the UI only needs the end, so the tail is bounded.

use std::collections::VecDeque;

/// A bounded ring of the last stderr lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogTail {
    /// Maximum number of lines kept.
    capacity: usize,
    /// Oldest line first.
    lines: VecDeque<String>,
}

impl LogTail {
    /// Creates a tail that keeps at most `capacity` lines.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            lines: VecDeque::with_capacity(capacity),
        }
    }

    /// Records one line, dropping the oldest when the tail is full.
    pub fn push(&mut self, line: &str) {
        if self.capacity == 0 {
            return;
        }
        if self.lines.len() == self.capacity {
            drop(self.lines.pop_front());
        }
        self.lines.push_back(sanitize(line));
    }

    /// Number of lines currently kept.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Whether nothing has been recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The kept lines joined with newlines, ready for the error dialog.
    #[must_use]
    pub fn joined(&self) -> String {
        self.lines
            .iter()
            .map(String::as_str)
            .collect::<Vec<&str>>()
            .join("\n")
    }
}

/// Keeps the text after the last carriage return and drops ANSI escapes.
///
/// `FFmpeg` redraws progress with `\r` and colours some warnings; storing those
/// bytes verbatim would put broken text in the error dialog.
fn sanitize(line: &str) -> String {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let visible = trimmed.rsplit('\r').next().unwrap_or(trimmed);
    clamp(strip_ansi(visible).trim_end())
}

/// The longest single line kept; a stream without newlines cannot grow it.
pub const MAX_LINE_BYTES: usize = 4_096;

/// Truncates on a character boundary once the line exceeds [`MAX_LINE_BYTES`].
fn clamp(text: &str) -> String {
    if text.len() <= MAX_LINE_BYTES {
        return text.to_owned();
    }
    let mut kept = String::with_capacity(MAX_LINE_BYTES);
    let mut bytes = 0_usize;
    for character in text.chars() {
        bytes = bytes.saturating_add(character.len_utf8());
        if bytes > MAX_LINE_BYTES {
            break;
        }
        kept.push(character);
    }
    kept
}

/// Removes `ESC [ ... final-byte` sequences.
fn strip_ansi(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character != '\u{1b}' {
            output.push(character);
            continue;
        }
        match chars.next() {
            // CSI: ESC [ parameters final-byte
            Some('[') => {
                for escape in chars.by_ref() {
                    if ('@'..='~').contains(&escape) {
                        break;
                    }
                }
            }
            // OSC: ESC ] ... BEL or ST (ESC \\) (a window title, for instance)
            Some(']') => {
                while let Some(escape) = chars.next() {
                    if escape == '\u{7}' {
                        break;
                    }
                    if escape == '\u{1b}' {
                        // ST is ESC followed by a backslash; drop it when present.
                        let _backslash = chars.next();
                        break;
                    }
                }
            }
            // A lone ESC is dropped, but the character after it must survive.
            Some(visible) => output.push(visible),
            None => {}
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::LogTail;

    #[test]
    fn a_recorded_line_is_reported_as_present() {
        let mut tail = LogTail::new(2);

        assert!(tail.is_empty(), "a fresh tail has nothing");
        tail.push("boom");

        assert!(!tail.is_empty(), "a recorded line makes the tail non-empty");
        assert_eq!(tail.len(), 1);
    }

    #[test]
    fn keeps_only_the_last_lines() {
        let mut tail = LogTail::new(3);

        for line in ["one", "two", "three", "four"] {
            tail.push(line);
        }

        assert_eq!(tail.len(), 3);
        assert_eq!(tail.joined(), "two\nthree\nfour");
    }

    #[test]
    fn strips_trailing_whitespace_and_carriage_returns() {
        let mut tail = LogTail::new(2);

        tail.push("first\r");
        tail.push("second  ");

        assert_eq!(tail.joined(), "first\nsecond");
    }

    #[test]
    fn a_redrawn_line_keeps_only_the_last_frame() {
        let mut tail = LogTail::new(1);

        tail.push("frame=10\rframe=20\rframe=30");

        assert_eq!(tail.joined(), "frame=30");
    }

    #[test]
    fn ansi_escapes_do_not_reach_the_dialog() {
        let mut tail = LogTail::new(1);

        tail.push("\u{1b}[31merror: boom\u{1b}[0m");

        assert_eq!(tail.joined(), "error: boom");
    }

    #[test]
    fn an_osc_sequence_is_removed_with_its_payload() {
        let mut tail = LogTail::new(1);

        tail.push("\u{1b}]0;AME Compression\u{7}done");

        assert_eq!(tail.joined(), "done");
    }

    #[test]
    fn an_osc_sequence_terminated_by_st_is_removed() {
        let mut tail = LogTail::new(1);

        tail.push("\u{1b}]0;title\u{1b}\\done");

        assert_eq!(tail.joined(), "done");
    }

    #[test]
    fn a_lone_escape_does_not_swallow_the_next_character() {
        let mut tail = LogTail::new(1);

        tail.push("\u{1b}error");

        assert_eq!(tail.joined(), "error");
    }

    #[test]
    fn a_very_long_line_is_truncated() {
        let mut tail = LogTail::new(1);
        let long = "x".repeat(10_000);

        tail.push(&long);

        assert_eq!(tail.joined().len(), 4_096);
    }

    #[test]
    fn a_zero_capacity_tail_keeps_nothing() {
        let mut tail = LogTail::new(0);

        tail.push("ignored");

        assert!(tail.is_empty());
        assert_eq!(tail.joined(), "");
    }
}
