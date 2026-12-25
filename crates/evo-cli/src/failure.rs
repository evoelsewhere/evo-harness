//! How a command ends when it does not end well: shared by `evo` and
//! `evo-keelgate`.

/// How a command ends without its result.
#[derive(Debug)]
pub enum Failure {
    /// The command line is wrong: exit code 2.
    Usage(String),
    /// It could not be done: exit code 1.
    Failed(String),
    /// The person stopped it: exit code 130.
    Stopped,
}

impl Failure {
    pub fn message(self) -> String {
        match self {
            Failure::Usage(message) | Failure::Failed(message) => message,
            Failure::Stopped => STOPPED.into(),
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        if message == STOPPED {
            Failure::Stopped
        } else {
            Failure::Failed(message)
        }
    }
}

/// The error of a request that Ctrl+C ended.
pub const STOPPED: &str = "stopped";

pub const EXIT_FAILED: u8 = 1;
pub const EXIT_USAGE: u8 = 2;
/// Done, but something was refused because nobody could be asked.
pub const EXIT_REFUSED: u8 = 3;
pub const EXIT_STOPPED: u8 = 130;
