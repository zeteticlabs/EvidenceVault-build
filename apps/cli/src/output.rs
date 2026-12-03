//! Small helpers for what the commands print.

use std::cell::Cell;
use std::collections::HashMap;
use std::io::{IsTerminal, Write};

use vault_core::Handle;

/// A status line on stderr (results go to stdout, so they can be piped).
pub fn stage(text: &str) {
    eprintln!("{text}");
}

/// A counter that redraws one line on stderr while work goes on.
pub struct Progress {
    label: &'static str,
    count: Cell<u64>,
    live: bool,
}

impl Progress {
    /// A counter with the given label, e.g. `Copying attachments`.
    pub fn new(label: &'static str) -> Self {
        Progress {
            label,
            count: Cell::new(0),
            live: std::io::stderr().is_terminal(),
        }
    }

    /// Counts one more item.
    pub fn tick(&self) {
        let n = self.count.get() + 1;
        self.count.set(n);
        if self.live {
            let mut err = std::io::stderr();
            let _ = write!(err, "\r  {}: {n}", self.label);
            let _ = err.flush();
        }
    }

    /// Ends the line with the final count.
    pub fn finish(&self) {
        let n = self.count.get();
        if self.live && n > 0 {
            eprintln!();
        } else if n > 0 {
            eprintln!("  {}: {n}", self.label);
        }
    }
}

/// Names people the way exhibits do: `Alex Example (+15550100)`, or the raw id alone.
pub struct People {
    by_key: HashMap<String, Handle>,
}

impl People {
    /// An index over the vault's handles.
    pub fn new(handles: Vec<Handle>) -> Self {
        People {
            by_key: handles.into_iter().map(|h| (h.key.clone(), h)).collect(),
        }
    }

    /// The label of a sender; `None` is the device owner.
    pub fn label(&self, key: Option<&str>) -> String {
        match key {
            None => "Device owner".to_string(),
            Some(key) => match self.by_key.get(key) {
                Some(h) => describe_handle(h),
                None => key.to_string(),
            },
        }
    }
}

/// `Alex Example (+15550100)`, or the raw id when there is no contact name. A handle with no
/// raw id is a sender the source did not record.
pub fn describe_handle(h: &Handle) -> String {
    match (&h.display_name, h.raw.trim().is_empty()) {
        (Some(name), false) => format!("{name} ({})", h.raw),
        (Some(name), true) => name.clone(),
        (None, false) => h.raw.clone(),
        (None, true) => format!("sender not recorded in the source ({})", h.key),
    }
}

/// One line of message text for a terminal: line breaks shown as spaces, long text cut.
pub fn one_line(text: &str, max_chars: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let cut: String = flat.chars().take(max_chars).collect();
        format!("{cut}...")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_flattens_and_cuts() {
        assert_eq!(one_line("a\nb\tc", 10), "a b c");
        assert_eq!(one_line("abcdef", 3), "abc...");
        assert_eq!(one_line("\u{1b}[31mred", 20), " [31mred");
    }
}
