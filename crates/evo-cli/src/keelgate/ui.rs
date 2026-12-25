//! Messages on standard error, without colours.

use crate::{pane, text};

#[derive(Clone, Copy, PartialEq)]
pub enum Style {
    Dim,
}

pub fn on() -> bool {
    false
}

pub fn paint(_style: Style, text: &str) -> String {
    text.to_string()
}

/// Something to know; the work goes on.
pub fn warn(message: &str) {
    pane::write(&format!("evo-keelgate: {}\n", text::clean(message)));
}

/// What went wrong.
pub fn error(message: &str) {
    warn(message);
}
