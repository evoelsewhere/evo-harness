//! No worktrees, and no folder is ever trusted.

use std::path::Path;

/// Whether the engine must be told that it may not trust `dir`: always.
pub fn of_distrusted(_dir: &Path, _agent_dir: &Path) -> bool {
    true
}
