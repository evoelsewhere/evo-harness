//! Native local snapshot management. No compilation, dlopen, provider or network.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

const JOURNAL: &str = "resource-transaction.json";
const LEASE: &str = ".resource-lease";
const MAX_META: usize = 256 * 1024;
const MAX_FILES: usize = 2048;
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// Static protocol description only: never resolves a root or opens metadata.
pub fn capabilities() -> Value {
    json!({"version":1,"command":"resource","kinds":["package","skill","extension"],
        "scopes":["project","global"],"explicitScopeRequired":true,
        "operations":["list","inspect","install","update","reinstall","remove","recover"],
        "localSnapshotsOnly":true,"build":false,"network":false,"hotApply":false,
        "bounds":{"maxMetadataBytes":MAX_META,"maxResultBytes":MAX_META,"maxResourcesPerScope":128,
            "maxInventoryEntries":MAX_FILES,"maxDepth":32,"maxFileBytes":MAX_FILE,"maxTotalBytes":MAX_BYTES}})
}

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    #[default]
    Project,
    Global,
}
impl Scope {
    pub fn is_project(&self) -> bool {
        *self == Self::Project
    }
    pub fn root(self, cwd: &Path) -> Result<PathBuf> {
        let logical = match self {
            Self::Project => cwd.join(".evo"),
            Self::Global => crate::config::agent_dir().map_err(err)?,
        };
        resolve_scope_root(&logical)
    }
}

/// Resolve only the external prefix of an owned scope root.
///
/// The root itself is deliberately appended after canonicalization so a link
/// at `.evo`/`agent` remains visible to `checked_path`. Missing parents are
/// represented by a tail appended to the nearest existing parent; this is
/// path resolution only and never creates directories or reads metadata files.
fn resolve_scope_root(root: &Path) -> Result<PathBuf> {
    if !root.is_absolute() {
        return Err("resource root must be absolute".into());
    }
    if root.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("resource path traversal".into());
    }
    let Some(name) = root.file_name() else {
        // A filesystem root has no external prefix to resolve.
        checked_path(root)?;
        return Ok(root.to_path_buf());
    };
    #[cfg(windows)]
    checked_scope_tail_component(name)?;
    let mut parent = root.parent().ok_or("resource root has no parent")?;
    let mut missing = Vec::new();
    loop {
        match fs::symlink_metadata(parent) {
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing.push(
                    parent
                        .file_name()
                        .ok_or("resource root has no existing parent")?
                        .to_os_string(),
                );
                parent = parent
                    .parent()
                    .ok_or("resource root has no existing parent")?;
            }
            Err(e) => {
                return Err(format!(
                    "checking resource root parent {}: {e}",
                    parent.display()
                ))
            }
        }
    }
    let mut resolved = fs::canonicalize(parent).map_err(err)?;
    for component in missing.into_iter().rev() {
        #[cfg(windows)]
        checked_scope_tail_component(&component)?;
        resolved.push(component);
    }
    resolved.push(name);
    checked_path(&resolved)?;
    Ok(resolved)
}

#[cfg(windows)]
fn checked_scope_tail_component(component: &std::ffi::OsStr) -> Result<()> {
    let name = component
        .to_str()
        .ok_or("non-UTF-8 resource scope component")?;
    // canonicalize returns an extended-length path. Appending a DOS name
    // with trailing dots/spaces, a device name, or an ADS suffix could then
    // address a different directory than loaders using the original path.
    if name.ends_with(['.', ' ']) || name.contains(':') {
        return Err("ambiguous Windows resource scope component".into());
    }
    reserved_identity(name)
}

/// A DOS device name (`CON`, `NUL`, `COM1`…), which Windows resolves to a device.
#[cfg(windows)]
fn reserved_identity(s: &str) -> Result<()> {
    let stem = s.split('.').next().unwrap().to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
    {
        return Err("reserved resource identity".into());
    }
    Ok(())
}
fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}
/// Validate every existing ancestor too, including Windows junctions.
pub(crate) fn checked_path(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        return Err("resource path must be absolute".into());
    }
    let mut current = PathBuf::new();
    for c in path.components() {
        if matches!(c, Component::ParentDir) {
            return Err("resource path traversal".into());
        }
        current.push(c);
        // Prefix alone is not an addressable ancestor (notably `\\\\?\\C:`).
        // Inspect the filesystem root once RootDir has made it absolute.
        if matches!(c, Component::Prefix(_)) || !current.is_absolute() {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(m) if is_link(&m) => {
                return Err(format!(
                    "links/reparse points are not owned resource paths: {}",
                    current.display()
                ))
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!(
                    "checking resource ancestor {}: {e}",
                    current.display()
                ))
            }
        }
    }
    Ok(())
}
fn read_bytes(path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    checked_path(path)?;
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(err(e)),
    };
    if !file.metadata().map_err(err)?.is_file() {
        return Err("resource metadata is not a regular file".into());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(err)?;
    if bytes.len() > limit {
        return Err(format!("resource metadata exceeds {limit} bytes"));
    }
    Ok(Some(bytes))
}

/// Stable lock inode: never removed, no PID heuristics, no blocking wait.
#[derive(Debug)]
pub struct Lease {
    _file: File,
}
#[derive(Debug)]
enum LeaseError {
    Contended,
    Other(String),
}
impl From<String> for LeaseError {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}
impl From<LeaseError> for String {
    fn from(error: LeaseError) -> Self {
        match error {
            LeaseError::Contended => {
                "resource scope is in use (host or mutation lease); retry after owners exit".into()
            }
            LeaseError::Other(e) => format!("resource lease error: {e}"),
        }
    }
}
fn cannot_write(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{PermissionDenied, ReadOnlyFilesystem};
    matches!(error.kind(), PermissionDenied | ReadOnlyFilesystem)
}
fn lock_error(error: std::io::Error) -> LeaseError {
    let busy = fs2::lock_contended_error();
    if error.raw_os_error().is_some() && error.raw_os_error() == busy.raw_os_error() {
        LeaseError::Contended
    } else {
        LeaseError::Other(error.to_string())
    }
}
impl Lease {
    fn acquire(
        root: &Path,
        exclusive: bool,
        create: bool,
    ) -> std::result::Result<Option<Self>, LeaseError> {
        checked_path(root)?;
        if create {
            fs::create_dir_all(root).map_err(err)?;
        }
        let path = root.join(LEASE);
        checked_path(&path)?;
        let file = match OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .open(path)
        {
            Ok(f) => f,
            Err(e) if !create && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if create && !exclusive && cannot_write(&e) => {
                // The person's folder, but read-only here (docs/features/acp/spec.md,
                // FR-16). A lease that is there is still joined; without one
                // there is nothing to join and nothing to create.
                match File::open(root.join(LEASE)) {
                    Ok(f) => f,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(LeaseError::Other(err(e))),
                }
            }
            Err(e) => return Err(LeaseError::Other(err(e))),
        };
        let result = if exclusive {
            fs2::FileExt::try_lock_exclusive(&file)
        } else {
            fs2::FileExt::try_lock_shared(&file)
        };
        result.map_err(lock_error)?;
        Ok(Some(Self { _file: file }))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self._file);
    }
}
fn ensure_complete(root: &Path) -> Result<()> {
    if read_bytes(&root.join(JOURNAL), MAX_META)?.is_some() {
        return Err(
            "incomplete resource transaction; run evo resource recover with this scope".into(),
        );
    }
    Ok(())
}
/// Shared leases a running engine holds so no resource mutation changes its
/// scopes under it. The global scope (the user's agent directory) is created
/// as needed. The project scope is only joined when it already has a lease
/// (a project resource was installed there): starting an engine must not
/// leave `.evo/.resource-lease` in every folder a chat works in. A first
/// project install creates its lease under an exclusive lock, which a host
/// that started earlier simply does not hold. A global folder that cannot be
/// written has no lease to create either.
pub(crate) fn host_leases(cwd: &Path) -> Result<Arc<Vec<Lease>>> {
    // Nothing installs resources beside the keelgate build, its config folder
    // is read-only, and a workspace must not be able to stop the start.
    if cfg!(not(feature = "full")) {
        return Ok(Arc::default());
    }
    let project = Scope::Project.root(cwd)?;
    let global = Scope::Global.root(cwd)?;
    let mut leases = Vec::new();
    if project != global {
        if let Some(lease) = Lease::acquire(&project, false, false)? {
            leases.push(lease);
        }
        ensure_complete(&project)?;
    }
    leases.extend(Lease::acquire(&global, false, true)?);
    ensure_complete(&global)?;
    Ok(Arc::new(leases))
}

#[cfg(test)]
mod regressions;
