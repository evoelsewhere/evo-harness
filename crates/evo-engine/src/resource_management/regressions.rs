use super::*;

#[cfg(any(unix, windows))]
mod linked_scope_roots {
    use super::*;

    // Every target and alias belongs to the same synthetic fixture. In
    // particular, never rely on /home, /var, or the user's actual home layout.
    struct OwnedLink(PathBuf);
    impl OwnedLink {
        fn new(target: &Path, alias: &Path) -> Self {
            #[cfg(unix)]
            std::os::unix::fs::symlink(target, alias).unwrap();
            #[cfg(windows)]
            {
                // Junctions need no administrator/developer-mode privilege.
                let output = std::process::Command::new("cmd")
                    .args(["/D", "/C", "mklink", "/J"])
                    .arg(alias)
                    .arg(target)
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{output:?}");
            }
            Self(alias.to_path_buf())
        }
    }
    impl Drop for OwnedLink {
        fn drop(&mut self) {
            // Unlink the junction itself, never recursively delete its target.
            #[cfg(windows)]
            let result = fs::remove_dir(&self.0);
            #[cfg(unix)]
            let result = fs::remove_file(&self.0);
            if !std::thread::panicking() {
                result.unwrap();
            }
        }
    }

    const STYLES: [&str; 3] = ["project", "global-home", "global-override"];
    fn addressed_root(prefix: &Path, style: &str) -> PathBuf {
        prefix.join(match style {
            "project" => "project/.evo",
            "global-home" => "home/.evo/agent",
            "global-override" => "custom/agent",
            _ => unreachable!(),
        })
    }
    fn selected_root(prefix: &Path, style: &str) -> Result<PathBuf> {
        let logical = addressed_root(prefix, style);
        if style == "project" {
            Scope::Project.root(logical.parent().unwrap())
        } else {
            // Exercise the same resolver as Scope::Global with synthetic home
            // and explicit-agent-dir shapes, without changing process env.
            resolve_scope_root(&logical)
        }
    }

    #[test]
    fn broken_external_prefix_and_traversal_fail_without_creating_state() {
        let d = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(d.path()).unwrap();
        let target = base.join("owned-target");
        fs::create_dir(&target).unwrap();
        let alias = base.join("alias");
        let _link = OwnedLink::new(&target, &alias);
        fs::remove_dir(&target).unwrap();
        for style in STYLES {
            assert!(selected_root(&alias, style).is_err());
        }
        assert!(!target.exists(), "broken link target was recreated");
        assert!(resolve_scope_root(Path::new("relative/.evo")).is_err());
        for suffix in [
            "../outside/.evo",
            "absent/../.evo",
            "absent/.evo/..",
            "alias/../.evo",
        ] {
            // PathBuf::push normalizes '..' for Windows verbatim prefixes.
            // Preserve the addressed traversal so the resolver must reject it.
            let mut traversal = base.as_os_str().to_os_string();
            traversal.push(std::path::MAIN_SEPARATOR_STR);
            traversal.push(suffix.replace('/', std::path::MAIN_SEPARATOR_STR));
            assert_eq!(
                resolve_scope_root(Path::new(&traversal)).unwrap_err(),
                "resource path traversal"
            );
        }
        assert_eq!(
            Scope::Project.root(Path::new("relative")).unwrap_err(),
            "resource root must be absolute"
        );
        assert!(!base.join("absent").exists());
        let filesystem_root = base.ancestors().last().unwrap();
        assert_eq!(
            resolve_scope_root(filesystem_root).unwrap(),
            filesystem_root
        );
    }

    #[cfg(windows)]
    #[test]
    fn canonical_prefix_never_changes_unresolved_dos_component_identity() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("agent")).unwrap();
        for base in [d.path().to_path_buf(), fs::canonicalize(d.path()).unwrap()] {
            for suffix in [
                "agent.",
                "agent ",
                "absent./agent",
                "absent /agent",
                "CON",
                "NUL.log",
                "agent:stream",
            ] {
                let addressed = base.join(suffix.replace('/', std::path::MAIN_SEPARATOR_STR));
                assert!(resolve_scope_root(&addressed).is_err(), "{addressed:?}");
            }
            assert_eq!(
                resolve_scope_root(&base.join("agent")).unwrap(),
                fs::canonicalize(d.path()).unwrap().join("agent")
            );
        }
        assert!(!d.path().join("agent").join(LEASE).exists());
        assert!(!d.path().join("absent").exists());
    }
}
