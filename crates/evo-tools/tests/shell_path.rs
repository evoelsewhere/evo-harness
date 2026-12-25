//! `EVO_SHELL_PATH` (docs/features/acp/spec.md, FR-15). One test: the variable
//! and the switch belong to the whole process.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;

use evo_tools::{
    require_shell_path, OsExecutionEnv, Shell, ShellExecOptions, SHELL_PATH_ENV as NAME,
};

#[tokio::test]
async fn commands_run_in_the_chosen_shell_or_not_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let env = OsExecutionEnv::with_cwd(dir.path().into());
    let run = |command: &'static str| env.exec(command, ShellExecOptions::default());

    std::env::remove_var(NAME);
    assert_eq!(run("echo found").await.unwrap().stdout, "found\n");

    let shell = dir.path().join("shell");
    std::fs::write(&shell, "#!/bin/sh\necho \"mine: $*\"\n").unwrap();
    std::fs::set_permissions(&shell, PermissionsExt::from_mode(0o755)).unwrap();
    std::env::set_var(NAME, &shell);
    let said = run("echo tea").await.unwrap().stdout;
    assert_eq!(said, "mine: -c echo tea\n");

    let made = dir.path().join("made");
    for wrong in ["/none/bash", "bash", dir.path().to_str().unwrap()] {
        std::env::set_var(NAME, wrong);
        let error = run("touch made").await.unwrap_err();
        assert!(error.to_string().contains(NAME), "{error}");
    }

    require_shell_path();
    for unset in [true, false] {
        std::env::set_var(NAME, "");
        if unset {
            std::env::remove_var(NAME);
        }
        let error = run("touch made").await.unwrap_err();
        assert!(error.to_string().contains(NAME), "{error}");
    }
    assert!(!made.exists());

    std::env::set_var(NAME, &shell);
    assert!(run("echo tea").await.is_ok());
}
