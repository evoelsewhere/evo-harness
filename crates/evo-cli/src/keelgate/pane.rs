//! In `evo` the chat's place in the terminal; here only standard error.

use std::io::Write;

/// A line to standard error.
#[macro_export]
macro_rules! say {
    ($($part:tt)*) => { $crate::pane::write(&format!("{}\n", format_args!($($part)*))) };
}

pub fn write(text: &str) {
    let _ = std::io::stderr().lock().write_all(text.as_bytes());
}

/// Nothing stands above a chat here.
pub fn above(_text: &str) -> bool {
    false
}

/// Until somebody ends this program: Ctrl+C, or SIGTERM from a supervisor.
pub async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
