//! `local_fs` external mount provider — serves a raw host filesystem directory.
//!
//! Bound to one canonicalized `host_path` at construction. `node_id` is the POSIX
//! path relative to that root (so `resolve_path` is identity and ids are NOT
//! stable across renames). Every op funnels through [`LocalFsMountProvider::resolve_existing`]
//! / [`LocalFsMountProvider::resolve_parent`], which reject path traversal and
//! symlink escape by canonicalizing and asserting the result stays under the
//! bound root.

use std::io::{self, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use bytes::Bytes;
use futures::StreamExt;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

use crate::application::ports::blob_storage_ports::BlobStream;
use crate::application::ports::external_mount_ports::{
    ExternalMountProvider, MountByteStream, MountCaps, MountEntry, MountStat,
};
use crate::domain::errors::{DomainError, ErrorKind};
use crate::domain::services::external_mount_id::NodeId;
use crate::domain::services::path_service::validate_storage_name;
use crate::infrastructure::services::local_blob_backend::local_io_error;

/// Read buffer size for streamed file reads (mirrors the blob backend).
const STREAM_CHUNK_SIZE: usize = 256 * 1024;

/// Directories larger than this refuse to list (bounded in-memory sort/cursor).
const MAX_DIR_ENTRIES: usize = 50_000;

/// A mount provider backed by a local filesystem directory.
pub struct LocalFsMountProvider {
    /// Configured path of the mount root; [`Self::root`] resolves it.
    host_path: PathBuf,
    /// Canonical root of the first successful lookup.
    pinned: OnceLock<PathBuf>,
    /// The last lookup of the root failed; keeps the log to one line.
    gone: AtomicBool,
    /// Whether mutations are refused.
    read_only: bool,
}

impl LocalFsMountProvider {
    /// The directory may be missing: a disk that is not mounted yet at boot
    /// must not turn the mount into a plain folder.
    pub fn new(path: impl AsRef<Path>, read_only: bool) -> Self {
        Self {
            host_path: path.as_ref().to_path_buf(),
            pinned: OnceLock::new(),
            gone: AtomicBool::new(false),
            read_only,
        }
    }

    /// Canonical mount root, looked up per operation so that a disk that went
    /// away is a temporary error and works again once it is back. A path that
    /// now leads elsewhere is refused, or a swapped symlink would move the
    /// containment anchor.
    async fn root(&self) -> Result<PathBuf, DomainError> {
        let found = match tokio::fs::canonicalize(&self.host_path).await {
            Ok(root) => tokio::fs::metadata(&root).await.map(|m| (root, m.is_dir())),
            Err(e) => Err(e),
        };
        let reason = match found {
            Ok((root, true)) if *self.pinned.get_or_init(|| root.clone()) == root => {
                if self.gone.swap(false, Ordering::Relaxed) {
                    tracing::info!(
                        target: "oxicloud::external_mounts",
                        "mount host path {} is available again",
                        self.host_path.display()
                    );
                }
                return Ok(root);
            }
            Ok((_, true)) => "it leads to another directory than before".to_string(),
            Ok((_, false)) => "not a directory".to_string(),
            Err(e) => e.to_string(),
        };
        // Once per outage, sync clients keep asking.
        if !self.gone.swap(true, Ordering::Relaxed) {
            tracing::error!(
                target: "oxicloud::external_mounts",
                "mount host path {} is not available, the mount answers 503: {reason}",
                self.host_path.display()
            );
        }
        // The host path stays in the log.
        Err(DomainError::transient_backend(
            "ExternalMount",
            "the mount is not available",
        ))
    }

    /// [`map_io_err`] for lookups: "not found" counts only while the root is
    /// there, the disk may have gone since the last look.
    async fn lookup_err(&self, e: io::Error, relpath: &str) -> DomainError {
        let err = map_io_err(e, relpath);
        if err.kind == ErrorKind::NotFound
            && let Err(gone) = self.root().await
        {
            return gone;
        }
        err
    }

    /// Lexically join a relative node id onto the host root, rejecting any
    /// traversal, absolute, or otherwise unsafe component. Does NOT touch disk.
    fn lexical_path(root: &Path, relpath: &str) -> Result<PathBuf, DomainError> {
        if relpath.is_empty() {
            return Ok(root.to_path_buf());
        }
        if relpath.starts_with('/') || relpath.contains('\0') || relpath.contains('\\') {
            return Err(DomainError::not_found("ExternalMount", relpath));
        }
        let mut out = root.to_path_buf();
        for segment in relpath.split('/') {
            // Reject empty / "." / ".." and re-use the storage-name validator
            // (no slashes, no null, not "."/"..").
            if validate_name(segment).is_err() {
                return Err(DomainError::not_found("ExternalMount", relpath));
            }
            out.push(segment);
        }
        Ok(out)
    }

    /// Assert `candidate` (once canonicalized) stays under the host root.
    /// Returns the canonical path to use for the actual op (so we never follow
    /// an escaping symlink).
    async fn assert_within(
        &self,
        root: &Path,
        candidate: &Path,
        relpath: &str,
    ) -> Result<PathBuf, DomainError> {
        let canonical = match tokio::fs::canonicalize(candidate).await {
            Ok(path) => path,
            Err(e) => return Err(self.lookup_err(e, relpath).await),
        };
        if !canonical.starts_with(root) {
            // Symlink escape or traversal — treat as not found (anti-enumeration).
            return Err(DomainError::not_found("ExternalMount", relpath));
        }
        Ok(canonical)
    }

    /// Resolve an existing entry to its canonical on-disk path.
    async fn resolve_existing(&self, node: &NodeId) -> Result<PathBuf, DomainError> {
        let root = self.root().await?;
        let lexical = Self::lexical_path(&root, node.as_str())?;
        self.assert_within(&root, &lexical, node.as_str()).await
    }

    /// Resolve a parent directory (must exist) to its canonical path, for
    /// create/write ops whose final target does not exist yet.
    async fn resolve_parent(&self, parent: &NodeId) -> Result<PathBuf, DomainError> {
        let root = self.root().await?;
        let lexical = Self::lexical_path(&root, parent.as_str())?;
        let canonical = self.assert_within(&root, &lexical, parent.as_str()).await?;
        if !canonical.is_dir() {
            return Err(DomainError::not_found("ExternalMount", parent.as_str()));
        }
        Ok(canonical)
    }

    /// [`Self::resolve_existing`] for ops that remove or move the entry. The
    /// root is refused by path too: a symlink to `.` has a non-empty id but
    /// resolves to the root, and deleting it would empty the whole mount.
    async fn resolve_mutable(&self, node: &NodeId) -> Result<PathBuf, DomainError> {
        Self::ensure_not_root(node)?;
        let path = self.resolve_existing(node).await?;
        if path == self.root().await? {
            return Err(DomainError::operation_not_supported(
                "ExternalMount",
                "the mount root itself cannot be modified through the provider",
            ));
        }
        Ok(path)
    }

    /// Real path an upload to `target` lands on. A symlink that stays inside
    /// the mount is written through; an escaping or dangling one is refused.
    async fn resolve_write_target(
        &self,
        root: &Path,
        target: PathBuf,
        name: &str,
    ) -> Result<PathBuf, DomainError> {
        let is_link = tokio::fs::symlink_metadata(&target)
            .await
            .is_ok_and(|m| m.file_type().is_symlink());
        if !is_link {
            return Ok(target);
        }
        self.assert_within(root, &target, name)
            .await
            .inspect_err(|_| {
                tracing::info!(
                    target: "audit",
                    event = "external_mount.write_rejected",
                    reason = "symlink_escape",
                    path = %target.display(),
                    "👮🏻‍♂️ Mount upload rejected: the name is a symlink out of the mount",
                );
            })
    }

    /// Refuse mutations on read-only mounts.
    fn ensure_writable(&self) -> Result<(), DomainError> {
        if self.read_only {
            return Err(DomainError::operation_not_supported(
                "ExternalMount",
                "mount is read-only",
            ));
        }
        Ok(())
    }

    /// Refuse operations that target the mount root itself (empty node id).
    ///
    /// Without this, `delete("")` would `remove_dir_all` the entire mount root
    /// and `rename("", …)` would move the root *outside* the containment anchor
    /// (its parent directory lives outside the mount). The mount root is managed
    /// as a `storage.folders` row, never through the provider.
    fn ensure_not_root(node: &NodeId) -> Result<(), DomainError> {
        if node.as_str().is_empty() {
            return Err(DomainError::operation_not_supported(
                "ExternalMount",
                "the mount root itself cannot be modified through the provider",
            ));
        }
        Ok(())
    }

    /// Build a child node id given a parent relpath and child name.
    fn child_node_id(parent_relpath: &str, name: &str) -> NodeId {
        if parent_relpath.is_empty() {
            NodeId(name.to_string())
        } else {
            NodeId(format!("{parent_relpath}/{name}"))
        }
    }

    /// Turn a path + its metadata into a [`MountStat`].
    fn stat_from_meta(node_id: NodeId, name: &str, meta: &std::fs::Metadata) -> MountStat {
        let is_dir = meta.is_dir();
        MountStat {
            node_id,
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            modified_at: system_time_secs(meta.modified().ok()),
            created_at: system_time_secs(meta.created().ok().or_else(|| meta.modified().ok())),
            mime_type: if is_dir {
                "directory".to_string()
            } else {
                mime_guess::from_path(name)
                    .first_or_octet_stream()
                    .to_string()
            },
        }
    }
}

/// Map a `std::io::Error` to a `DomainError`, preserving anti-enumeration for
/// not-found and a stable shape for the rest.
fn map_io_err(e: std::io::Error, relpath: &str) -> DomainError {
    use std::io::ErrorKind as Io;
    match e.kind() {
        // `file.txt/x`: nothing can be there either.
        Io::NotFound | Io::NotADirectory => DomainError::not_found("ExternalMount", relpath),
        Io::PermissionDenied => {
            DomainError::access_denied("ExternalMount", format!("permission denied: {relpath}"))
        }
        Io::AlreadyExists => DomainError::already_exists("ExternalMount", relpath),
        _ => DomainError::internal_error("ExternalMount", format!("io error on {relpath}: {e}")),
    }
}

/// An entry that cannot be read is left out of a listing, or it would make the
/// folder unusable. A temporary error fails the listing: clients take a missing
/// entry as deleted.
fn skip_entry(path: &Path, e: &io::Error) -> Result<(), DomainError> {
    let err = local_io_error("ExternalMount", "cannot read a directory entry".into(), e);
    if err.is_transient() {
        return Err(err);
    }
    // Not found: deleted since the directory was read.
    if err.kind != ErrorKind::NotFound {
        tracing::warn!(
            target: "oxicloud::external_mounts",
            "mount entry {} is left out of the listing: {e}",
            path.display()
        );
    }
    Ok(())
}

/// Convert an optional `SystemTime` to unix seconds (0 when unavailable).
fn system_time_secs(t: Option<SystemTime>) -> u64 {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Final path segment of a node id, for display + mime sniffing.
fn node_name(relpath: &str) -> &str {
    relpath.rsplit('/').next().unwrap_or(relpath)
}

#[async_trait]
impl ExternalMountProvider for LocalFsMountProvider {
    fn kind(&self) -> &'static str {
        "local_fs"
    }

    fn capabilities(&self) -> MountCaps {
        MountCaps {
            supports_range: true,
            read_only: self.read_only,
            stable_ids: false,
        }
    }

    // resolve_path uses the default identity impl (node_id == relpath).

    async fn list_dir(&self, node_id: &NodeId) -> Result<Vec<MountEntry>, DomainError> {
        let root = self.root().await?;
        let dir = self.resolve_existing(node_id).await?;
        let parent_rel = node_id.as_str();

        let mut read_dir = match tokio::fs::read_dir(&dir).await {
            Ok(entries) => entries,
            Err(e) => return Err(self.lookup_err(e, parent_rel).await),
        };

        let mut entries = Vec::new();
        while let Some(dirent) = read_dir
            .next_entry()
            .await
            .map_err(|e| map_io_err(e, parent_rel))?
        {
            // Reject any non-UTF8 / unsafe name (cannot round-trip through ids).
            let os_name = dirent.file_name();
            let Some(name) = os_name.to_str() else {
                continue;
            };
            if validate_storage_name(name).is_err() {
                continue;
            }
            // Skip symlinks that escape the mount root (containment check).
            let meta = match dirent.metadata().await {
                Ok(m) => m,
                Err(e) => {
                    skip_entry(&dir.join(name), &e)?;
                    continue;
                }
            };
            if meta.file_type().is_symlink() {
                let child_lex = dir.join(name);
                if self.assert_within(&root, &child_lex, name).await.is_err() {
                    continue;
                }
            }
            let node_id = Self::child_node_id(parent_rel, name);
            let is_dir = meta.is_dir();
            entries.push(MountEntry {
                name: name.to_string(),
                node_id,
                is_dir,
                size: if is_dir { 0 } else { meta.len() },
                modified_at: system_time_secs(meta.modified().ok()),
                created_at: system_time_secs(meta.created().ok().or_else(|| meta.modified().ok())),
            });

            if entries.len() > MAX_DIR_ENTRIES {
                return Err(DomainError::operation_not_supported(
                    "ExternalMount",
                    format!("directory exceeds {MAX_DIR_ENTRIES} entries"),
                ));
            }
        }
        // A disk that went away while listing must not look like deleted files.
        self.root().await?;
        Ok(entries)
    }

    async fn stat(&self, node_id: &NodeId) -> Result<MountStat, DomainError> {
        let path = self.resolve_existing(node_id).await?;
        let meta = match tokio::fs::metadata(&path).await {
            Ok(meta) => meta,
            Err(e) => return Err(self.lookup_err(e, node_id.as_str()).await),
        };
        Ok(Self::stat_from_meta(
            node_id.clone(),
            node_name(node_id.as_str()),
            &meta,
        ))
    }

    async fn open_read_stream(
        &self,
        node_id: &NodeId,
        range: Option<(u64, Option<u64>)>,
    ) -> Result<BlobStream, DomainError> {
        let path = self.resolve_existing(node_id).await?;
        let mut file = match tokio::fs::File::open(&path).await {
            Ok(file) => file,
            Err(e) => return Err(self.lookup_err(e, node_id.as_str()).await),
        };

        match range {
            Some((start, end_inclusive)) => {
                file.seek(SeekFrom::Start(start))
                    .await
                    .map_err(|e| map_io_err(e, node_id.as_str()))?;
                if let Some(end) = end_inclusive {
                    // HTTP range end is inclusive.
                    let limit = end.saturating_sub(start).saturating_add(1);
                    let limited = file.take(limit);
                    Ok(
                        Box::pin(ReaderStream::with_capacity(limited, STREAM_CHUNK_SIZE))
                            as BlobStream,
                    )
                } else {
                    Ok(
                        Box::pin(ReaderStream::with_capacity(file, STREAM_CHUNK_SIZE))
                            as BlobStream,
                    )
                }
            }
            None => {
                Ok(Box::pin(ReaderStream::with_capacity(file, STREAM_CHUNK_SIZE)) as BlobStream)
            }
        }
    }

    async fn create_dir(&self, parent: &NodeId, name: &str) -> Result<MountStat, DomainError> {
        self.ensure_writable()?;
        validate_name(name)?;
        let parent_path = self.resolve_parent(parent).await?;
        let target = parent_path.join(name);
        tokio::fs::create_dir(&target)
            .await
            .map_err(|e| map_io_err(e, name))?;
        let node_id = Self::child_node_id(parent.as_str(), name);
        self.stat(&node_id).await
    }

    async fn write_stream(
        &self,
        parent: &NodeId,
        name: &str,
        mut body: MountByteStream<'_>,
    ) -> Result<MountStat, DomainError> {
        self.ensure_writable()?;
        validate_name(name)?;
        let parent_path = self.resolve_parent(parent).await?;
        let root = self.root().await?;
        let target = self
            .resolve_write_target(&root, parent_path.join(name), name)
            .await?;

        let created = tokio::task::spawn_blocking(move || {
            let _guard = names_lock();
            let partial = PartialFile::new(create_for_write(&root, &target)?, target);
            Ok((partial.try_clone()?, partial))
        })
        .await
        .map_err(|e| DomainError::internal_error("ExternalMount", format!("open task: {e}")))?
        .map_err(|e: io::Error| map_io_err(e, name));
        if created.is_err() {
            // A browser shows a network error instead of the reason when the
            // answer comes before it has sent the whole body.
            while let Some(Ok(_)) = body.next().await {}
        }
        let (file, partial) = created?;
        let mut file = tokio::fs::File::from_std(file);

        let write_result = async {
            while let Some(chunk) = body.next().await {
                let bytes: Bytes = chunk.map_err(|e| {
                    DomainError::internal_error(
                        "ExternalMount",
                        format!("upload stream error: {e}"),
                    )
                })?;
                file.write_all(&bytes)
                    .await
                    .map_err(|e| map_io_err(e, name))?;
            }
            file.flush().await.map_err(|e| map_io_err(e, name))?;
            Ok::<(), DomainError>(())
        }
        .await;

        // Closed first: Windows keeps the name of a deleted open file around.
        drop(file);
        if let Err(e) = write_result {
            partial.remove().await;
            return Err(e);
        }
        partial.keep();

        let node_id = Self::child_node_id(parent.as_str(), name);
        self.stat(&node_id).await
    }

    async fn rename(&self, node_id: &NodeId, new_name: &str) -> Result<MountStat, DomainError> {
        self.ensure_writable()?;
        validate_name(new_name)?;
        let from = self.resolve_mutable(node_id).await?;
        let parent = from.parent().ok_or_else(|| {
            DomainError::operation_not_supported("ExternalMount", "cannot rename mount root")
        })?;
        let to = parent.join(new_name);
        blocking(new_name, move || rename_entry(&from, &to, false)).await?;
        // Recompute the node id for the new name (same parent).
        let parent_rel = parent_relpath(node_id.as_str());
        let new_node = Self::child_node_id(parent_rel, new_name);
        self.stat(&new_node).await
    }

    async fn delete(&self, node_id: &NodeId) -> Result<(), DomainError> {
        self.ensure_writable()?;
        let path = self.resolve_mutable(node_id).await?;
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|e| map_io_err(e, node_id.as_str()))?;
        if meta.is_dir() {
            tokio::fs::remove_dir_all(&path)
                .await
                .map_err(|e| map_io_err(e, node_id.as_str()))
        } else {
            tokio::fs::remove_file(&path)
                .await
                .map_err(|e| map_io_err(e, node_id.as_str()))
        }
    }

    async fn move_within(
        &self,
        node_id: &NodeId,
        dest_parent: &NodeId,
        new_name: Option<&str>,
        overwrite: bool,
    ) -> Result<MountStat, DomainError> {
        self.ensure_writable()?;
        let from = self.resolve_mutable(node_id).await?;
        let name = new_name.unwrap_or(node_name(node_id.as_str())).to_string();
        validate_name(&name)?;
        let dest_dir = self.resolve_parent(dest_parent).await?;
        let to = dest_dir.join(&name);
        blocking(&name, move || rename_entry(&from, &to, overwrite)).await?;
        let new_node = Self::child_node_id(dest_parent.as_str(), &name);
        self.stat(&new_node).await
    }
}

/// Run blocking filesystem work, mapping its error for `name`.
async fn blocking<T: Send + 'static>(
    name: &str,
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, DomainError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| DomainError::internal_error("ExternalMount", format!("fs task: {e}")))?
        .map_err(|e| map_io_err(e, name))
}

/// `symlink_metadata`, with "does not exist" as `None`. Any other error stays
/// an error: a failed lookup is not proof that nothing is there.
fn lookup(path: &Path) -> io::Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Held while an upload or a rename takes a name, so that none of our own
/// requests appears between the check and the rename of another.
// ponytail: one lock for all mounts, per mount if a slow disk blocks the others.
fn names_lock() -> std::sync::MutexGuard<'static, ()> {
    static NAMES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    NAMES.lock().unwrap_or_else(|p| p.into_inner())
}

/// Rename `from` to `to`; an existing `to` is refused, or with `overwrite`
/// replaced in one step if both are regular files.
fn rename_entry(from: &Path, to: &Path, overwrite: bool) -> io::Result<()> {
    let _guard = names_lock();
    if let Some(meta) = lookup(to)? {
        // `a.txt` -> `A.txt` on a case-insensitive filesystem finds itself.
        let same_entry = !meta.is_symlink() && std::fs::canonicalize(to)? == from;
        let replace = overwrite && meta.is_file() && std::fs::metadata(from)?.is_file();
        if same_entry || replace {
            return std::fs::rename(from, to);
        }
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    rename_noreplace(from, to)
}

/// Rename that fails with `AlreadyExists` instead of replacing `to`.
#[cfg(not(windows))]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        use rustix::io::Errno;
        match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
            // Kernel or filesystem (NFS, some FUSE) without the flag.
            Err(e)
                if [Errno::NOSYS, Errno::INVAL, Errno::OPNOTSUPP, Errno::NOTSUP].contains(&e) => {}
            other => return Ok(other?),
        }
    }
    rename_over_placeholder(from, to)
}

/// `std::fs::rename` always replaces on Windows; without flags the system refuses.
#[cfg(windows)]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both are NUL-terminated and outlive the call.
    match unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Take the free name `to` with an empty entry, atomically, then rename over
/// that. A crash in between leaves an empty `to` and `from` untouched. Another
/// program that writes INTO the file placeholder between the two calls loses
/// those bytes; a directory is only replaced while it is empty.
#[cfg_attr(windows, allow(dead_code))]
fn rename_over_placeholder(from: &Path, to: &Path) -> io::Result<()> {
    let is_dir = std::fs::metadata(from)?.is_dir();
    if is_dir {
        std::fs::create_dir(to)?;
    } else {
        std::fs::File::create_new(to)?;
    }
    std::fs::rename(from, to).inspect_err(|_| {
        if is_dir {
            let _ = std::fs::remove_dir(to);
        } else if std::fs::metadata(to).is_ok_and(|m| m.len() == 0) {
            let _ = std::fs::remove_file(to);
        }
    })
}

/// Create `path` (already resolved, below `root`) for an upload. An existing
/// entry is refused, a link too, also one that appeared after the resolution.
/// Every parent is opened relative to its own parent's descriptor with
/// `NOFOLLOW`.
#[cfg(unix)]
fn create_for_write(root: &Path, path: &Path) -> io::Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags, open, openat};

    let dir_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let rel = path.strip_prefix(root).map_err(io::Error::other)?;
    let name = rel
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?;
    let mut dir = open(root, dir_flags, Mode::empty())?;
    for component in rel.parent().into_iter().flat_map(Path::components) {
        dir = openat(
            &dir,
            component.as_os_str(),
            dir_flags | OFlags::NOFOLLOW,
            Mode::empty(),
        )?;
    }
    let fd = openat(
        &dir,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o666),
    )?;
    Ok(std::fs::File::from(fd))
}

/// Windows has no `openat`: only the final component is protected here. Without
/// the flag a dangling link would be followed and its target created.
/// `DELETE` access is for [`PartialFile`].
#[cfg(windows)]
fn create_for_write(_root: &Path, path: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const DELETE: u32 = 0x0001_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    std::fs::OpenOptions::new()
        .write(true)
        .access_mode(GENERIC_WRITE | DELETE)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| {
            // An existing directory is reported as "access denied".
            if e.kind() == io::ErrorKind::PermissionDenied && path.symlink_metadata().is_ok() {
                return io::ErrorKind::AlreadyExists.into();
            }
            e
        })
}

/// An unfinished upload. Removed when dropped, which is all that happens when
/// the client goes away, and only the file it was made from: the name may lead
/// to another one by then. A partial file stays if the server stops, on Unix
/// also if it was renamed.
struct PartialFile {
    /// `None` once it is finished or being removed.
    created: Option<(std::fs::File, PathBuf)>,
    runtime: tokio::runtime::Handle,
}

impl PartialFile {
    fn new(file: std::fs::File, path: PathBuf) -> Self {
        Self {
            created: Some((file, path)),
            runtime: tokio::runtime::Handle::current(),
        }
    }

    fn try_clone(&self) -> io::Result<std::fs::File> {
        let (file, _) = self.created.as_ref().ok_or(io::ErrorKind::NotFound)?;
        file.try_clone()
    }

    fn keep(mut self) {
        self.created = None;
    }

    async fn remove(mut self) {
        if let Some(task) = self.start_removal() {
            let _ = task.await;
        }
    }

    /// Off the async threads: the lock and the disk can block.
    fn start_removal(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        let (file, path) = self.created.take()?;
        Some(self.runtime.spawn_blocking(move || {
            let _guard = names_lock();
            match remove_created(&file, &path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => tracing::warn!(
                    path = %path.display(),
                    "partial mount upload not removed: {e}"
                ),
                _ => {}
            }
        }))
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        self.start_removal();
    }
}

/// Our own renames cannot get between the check and the removal, the caller
/// holds [`names_lock`].
#[cfg(unix)]
fn remove_created(file: &std::fs::File, path: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let (ours, there) = (file.metadata()?, std::fs::symlink_metadata(path)?);
    if (ours.dev(), ours.ino()) != (there.dev(), there.ino()) {
        return Err(io::Error::other("another file has the name now"));
    }
    std::fs::remove_file(path)
}

/// By handle, so no other file can be hit. It goes with the last open handle.
#[cfg(windows)]
fn remove_created(file: &std::fs::File, _path: &Path) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetFileInformationByHandle(
            file: std::os::windows::io::RawHandle,
            class: i32,
            info: *const u8,
            size: u32,
        ) -> i32;
    }
    const FILE_DISPOSITION_INFO: i32 = 4;
    let delete = 1u8;
    // SAFETY: the handle is open, and the info class is one BOOLEAN.
    match unsafe {
        SetFileInformationByHandle(file.as_raw_handle(), FILE_DISPOSITION_INFO, &delete, 1)
    } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Validate a single new name component (mkdir / upload / rename target).
fn validate_name(name: &str) -> Result<(), DomainError> {
    // `a.txt:x` is a second, hidden stream of the file `a.txt` on NTFS.
    if cfg!(windows) && name.contains(':') {
        return Err(DomainError::validation_error(format!(
            "invalid name '{name}': ':' is not possible on Windows"
        )));
    }
    validate_storage_name(name)
        .map_err(|reason| DomainError::validation_error(format!("invalid name '{name}': {reason}")))
}

/// Parent relpath of a node id (`""` when the node is a direct child of root).
fn parent_relpath(relpath: &str) -> &str {
    match relpath.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn provider(dir: &Path) -> LocalFsMountProvider {
        LocalFsMountProvider::new(dir, false)
    }

    fn dir_link(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        // A junction needs no privilege, unlike a directory symlink.
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap()
                .status
                .success()
        );
    }

    #[tokio::test]
    async fn lists_and_stats_real_files() {
        let dir = tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("a.txt"), b"hello").unwrap();
        let p = provider(dir.path());

        let mut entries = p.list_dir(&NodeId("".into())).await.unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "a.txt");
        assert!(!entries[0].is_dir);
        assert_eq!(entries[0].size, 5);
        assert_eq!(entries[1].name, "sub");
        assert!(entries[1].is_dir);

        let stat = p.stat(&NodeId("a.txt".into())).await.unwrap();
        assert_eq!(stat.size, 5);
        assert!(!stat.is_dir);
    }

    #[tokio::test]
    async fn rejects_traversal_and_absolute() {
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        assert!(p.stat(&NodeId("../escape".into())).await.is_err());
        assert!(p.stat(&NodeId("/etc/passwd".into())).await.is_err());
        assert!(p.stat(&NodeId("a/../../b".into())).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rejects_symlink_escape() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), b"top secret").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), dir.path().join("link"))
            .unwrap();
        let p = provider(dir.path());
        // Stat through the escaping symlink must be rejected...
        assert!(p.stat(&NodeId("link".into())).await.is_err());
        // ...and it must not appear in listings.
        let entries = p.list_dir(&NodeId("".into())).await.unwrap();
        assert!(entries.iter().all(|e| e.name != "link"));
    }

    #[tokio::test]
    async fn read_stream_round_trips_and_ranges() {
        use futures::TryStreamExt;
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("f.bin"), b"0123456789").unwrap();
        let p = provider(dir.path());

        let full: Vec<u8> = p
            .open_read_stream(&NodeId("f.bin".into()), None)
            .await
            .unwrap()
            .map_ok(|b| b.to_vec())
            .try_concat()
            .await
            .unwrap();
        assert_eq!(full, b"0123456789");

        // bytes 2..=5 inclusive => "2345"
        let part: Vec<u8> = p
            .open_read_stream(&NodeId("f.bin".into()), Some((2, Some(5))))
            .await
            .unwrap()
            .map_ok(|b| b.to_vec())
            .try_concat()
            .await
            .unwrap();
        assert_eq!(part, b"2345");
    }

    #[tokio::test]
    async fn write_mkdir_rename_delete_round_trip() {
        use futures::stream;
        let dir = tempdir().unwrap();
        let p = provider(dir.path());

        // mkdir
        let d = p.create_dir(&NodeId("".into()), "folder").await.unwrap();
        assert!(d.is_dir);

        // write into it
        let body: MountByteStream<'static> =
            Box::pin(stream::once(async { Ok(Bytes::from_static(b"data")) }));
        let f = p
            .write_stream(&NodeId("folder".into()), "x.txt", body)
            .await
            .unwrap();
        assert_eq!(f.size, 4);
        assert_eq!(f.node_id.as_str(), "folder/x.txt");

        // rename
        let r = p
            .rename(&NodeId("folder/x.txt".into()), "y.txt")
            .await
            .unwrap();
        assert_eq!(r.node_id.as_str(), "folder/y.txt");

        // delete
        p.delete(&NodeId("folder/y.txt".into())).await.unwrap();
        assert!(p.stat(&NodeId("folder/y.txt".into())).await.is_err());
    }

    #[tokio::test]
    async fn read_only_refuses_mutations() {
        let dir = tempdir().unwrap();
        let p = LocalFsMountProvider::new(dir.path(), true);
        assert!(p.create_dir(&NodeId("".into()), "nope").await.is_err());
        assert!(p.capabilities().read_only);
        // Read paths still work on a read-only mount.
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        assert!(p.stat(&NodeId("a.txt".into())).await.is_ok());
    }

    // ── construction ────────────────────────────────────────────────────────

    /// A gone host directory answered NotFound, so clients saw their files as
    /// deleted and an upload was stored natively below the mount folder.
    #[tokio::test]
    async fn a_missing_root_is_temporary_and_a_missing_file_is_not() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("disk");
        let (top, file) = (NodeId::default(), NodeId("a.txt".into()));
        let p = provider(&root);
        let body = || Box::pin(futures::stream::empty()) as MountByteStream<'static>;

        for err in [
            p.stat(&top).await.err(),
            p.stat(&file).await.err(),
            p.list_dir(&top).await.err(),
            p.open_read_stream(&file, None).await.err(),
            p.create_dir(&top, "d").await.err(),
            p.write_stream(&top, "a.txt", body()).await.err(),
            p.rename(&file, "b.txt").await.err(),
            p.move_within(&file, &top, Some("b.txt"), false).await.err(),
            p.delete(&file).await.err(),
        ] {
            assert_eq!(err.unwrap().kind, ErrorKind::TransientBackend);
        }
        assert!(!root.exists(), "nothing may be created in its place");

        std::fs::create_dir(&root).unwrap();
        assert_eq!(p.stat(&file).await.unwrap_err().kind, ErrorKind::NotFound);
        std::fs::write(root.join("a.txt"), b"x").unwrap();
        assert_eq!(p.stat(&file).await.unwrap().size, 1);
    }

    /// The root was fixed at load. Looked up per request it must not follow a
    /// swapped link, or the whole mount leads to somebody else's files.
    #[tokio::test]
    async fn a_root_that_leads_elsewhere_is_refused() {
        let dir = tempdir().unwrap();
        let (a, b, link) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("l"),
        );
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        std::fs::write(b.join("secret"), b"x").unwrap();
        dir_link(&a, &link);
        let p = provider(&link);
        p.stat(&NodeId::default()).await.unwrap();

        #[cfg(unix)]
        std::fs::remove_file(&link).unwrap();
        #[cfg(windows)]
        std::fs::remove_dir(&link).unwrap();
        dir_link(&b, &link);
        let err = p.stat(&NodeId("secret".into())).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::TransientBackend);
    }

    #[test]
    fn only_a_temporary_entry_error_fails_the_listing() {
        use io::ErrorKind as Io;
        for (kind, skipped) in [
            (Io::NotFound, true),
            (Io::PermissionDenied, true),
            (Io::InvalidData, true),
            (Io::StaleNetworkFileHandle, false),
            (Io::TimedOut, false),
        ] {
            let res = skip_entry(Path::new("x"), &kind.into());
            assert_eq!(res.is_ok(), skipped, "{kind:?}");
            assert!(res.err().is_none_or(|e| e.is_transient()), "{kind:?}");
        }
    }

    #[tokio::test]
    async fn a_broken_link_is_left_out_of_the_listing() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::create_dir(&target).unwrap();
        dir_link(&target, &dir.path().join("broken"));
        std::fs::remove_dir(&target).unwrap();
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();

        let entries = provider(dir.path()).list_dir(&NodeId::default()).await;
        let names: Vec<_> = entries.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["a.txt"]);
    }

    #[tokio::test]
    async fn a_file_as_root_is_refused() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, b"x").unwrap();
        let err = provider(&file).stat(&NodeId::default()).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::TransientBackend);
    }

    #[test]
    fn kind_and_capabilities() {
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        assert_eq!(p.kind(), "local_fs");
        let caps = p.capabilities();
        assert!(caps.supports_range);
        assert!(!caps.read_only);
        assert!(!caps.stable_ids);
    }

    // ── nested listing + node ids ───────────────────────────────────────────

    #[tokio::test]
    async fn lists_nested_directory_with_relative_node_ids() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
        std::fs::write(dir.path().join("a/b/c.txt"), b"hi").unwrap();
        let p = provider(dir.path());

        let entries = p.list_dir(&NodeId("a/b".into())).await.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "c.txt");
        // node id is the FULL relative path, not just the name.
        assert_eq!(entries[0].node_id.as_str(), "a/b/c.txt");

        // resolve_path is identity for local_fs.
        assert_eq!(p.resolve_path("a/b/c.txt").as_str(), "a/b/c.txt");
    }

    #[tokio::test]
    async fn list_dir_skips_unsafe_entry_names() {
        // A file literally named ".." can't exist, but a name with a leading
        // dot is fine; verify dotfiles ARE listed (only traversal tokens are
        // rejected, and the fs never yields "."/"..").
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".hidden"), b"x").unwrap();
        let p = provider(dir.path());
        let entries = p.list_dir(&NodeId("".into())).await.unwrap();
        assert!(entries.iter().any(|e| e.name == ".hidden"));
    }

    // ── stat error paths ────────────────────────────────────────────────────

    #[tokio::test]
    async fn stat_directory_reports_dir_and_zero_size() {
        let dir = tempdir().unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        let p = provider(dir.path());
        let s = p.stat(&NodeId("d".into())).await.unwrap();
        assert!(s.is_dir);
        assert_eq!(s.size, 0);
        assert_eq!(s.mime_type, "directory");
        assert_eq!(s.node_id.as_str(), "d");
    }

    #[tokio::test]
    async fn stat_missing_is_not_found() {
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        let err = p.stat(&NodeId("nope.txt".into())).await.unwrap_err();
        assert_eq!(err.kind, crate::domain::errors::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn stat_sniffs_mime_from_extension() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("p.json"), b"{}").unwrap();
        let p = provider(dir.path());
        let s = p.stat(&NodeId("p.json".into())).await.unwrap();
        assert_eq!(s.mime_type, "application/json");
    }

    // ── range edge cases ────────────────────────────────────────────────────

    #[tokio::test]
    async fn range_to_end_when_end_is_none() {
        use futures::TryStreamExt;
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("f"), b"0123456789").unwrap();
        let p = provider(dir.path());
        let out: Vec<u8> = p
            .open_read_stream(&NodeId("f".into()), Some((7, None)))
            .await
            .unwrap()
            .map_ok(|b| b.to_vec())
            .try_concat()
            .await
            .unwrap();
        assert_eq!(out, b"789");
    }

    #[tokio::test]
    async fn range_end_past_eof_is_clamped_by_fs() {
        use futures::TryStreamExt;
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("f"), b"abc").unwrap();
        let p = provider(dir.path());
        // end well past EOF — take() simply yields what exists.
        let out: Vec<u8> = p
            .open_read_stream(&NodeId("f".into()), Some((1, Some(99))))
            .await
            .unwrap()
            .map_ok(|b| b.to_vec())
            .try_concat()
            .await
            .unwrap();
        assert_eq!(out, b"bc");
    }

    #[tokio::test]
    async fn open_missing_file_is_not_found() {
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        // BlobStream is not Debug, so match rather than unwrap_err.
        let err = match p.open_read_stream(&NodeId("ghost".into()), None).await {
            Ok(_) => panic!("expected an error opening a missing file"),
            Err(e) => e,
        };
        assert_eq!(err.kind, crate::domain::errors::ErrorKind::NotFound);
    }

    // ── create / write error paths ──────────────────────────────────────────

    #[tokio::test]
    async fn create_dir_existing_is_already_exists() {
        let dir = tempdir().unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        let p = provider(dir.path());
        let err = p.create_dir(&NodeId("".into()), "d").await.unwrap_err();
        assert_eq!(err.kind, crate::domain::errors::ErrorKind::AlreadyExists);
    }

    #[tokio::test]
    async fn create_dir_rejects_invalid_name() {
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        // names with separators / traversal are validation errors.
        assert!(p.create_dir(&NodeId("".into()), "a/b").await.is_err());
        assert!(p.create_dir(&NodeId("".into()), "..").await.is_err());
        assert!(p.create_dir(&NodeId("".into()), "").await.is_err());
    }

    #[tokio::test]
    async fn create_under_missing_parent_is_not_found() {
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        let err = p
            .create_dir(&NodeId("ghost".into()), "child")
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::domain::errors::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn write_multi_chunk_concatenates() {
        use futures::stream;
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        let body: MountByteStream<'static> = Box::pin(stream::iter(vec![
            Ok(Bytes::from_static(b"foo")),
            Ok(Bytes::from_static(b"bar")),
            Ok(Bytes::from_static(b"baz")),
        ]));
        let s = p
            .write_stream(&NodeId("".into()), "m.txt", body)
            .await
            .unwrap();
        assert_eq!(s.size, 9);
        assert_eq!(
            std::fs::read(dir.path().join("m.txt")).unwrap(),
            b"foobarbaz"
        );
    }

    #[tokio::test]
    async fn write_mid_stream_error_removes_partial_file() {
        use futures::stream;
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        let body: MountByteStream<'static> = Box::pin(stream::iter(vec![
            Ok(Bytes::from_static(b"partial")),
            Err(std::io::Error::other("boom")),
        ]));
        let err = p
            .write_stream(&NodeId("".into()), "broken.txt", body)
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::domain::errors::ErrorKind::InternalError);
        // The partial file must not be left behind.
        assert!(!dir.path().join("broken.txt").exists());
    }

    // ── root-mutation guard (security) ──────────────────────────────────────

    #[tokio::test]
    async fn root_cannot_be_deleted() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("keep.txt"), b"x").unwrap();
        let p = provider(dir.path());
        let err = p.delete(&NodeId("".into())).await.unwrap_err();
        assert_eq!(
            err.kind,
            crate::domain::errors::ErrorKind::UnsupportedOperation
        );
        // The mount root and its contents survive.
        assert!(dir.path().exists());
        assert!(dir.path().join("keep.txt").exists());
    }

    #[tokio::test]
    async fn root_cannot_be_renamed_or_moved() {
        let dir = tempdir().unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        let p = provider(dir.path());
        assert!(p.rename(&NodeId("".into()), "escaped").await.is_err());
        assert!(
            p.move_within(&NodeId("".into()), &NodeId("d".into()), None, false)
                .await
                .is_err()
        );
        assert!(dir.path().exists());
    }

    // ── symlinks on the write path (security) ───────────────────────────────

    fn body(bytes: &'static [u8]) -> MountByteStream<'static> {
        Box::pin(futures::stream::once(async move {
            Ok(Bytes::from_static(bytes))
        }))
    }

    /// `false` when Windows withholds the symlink privilege; Linux CI always
    /// runs the tests that need this.
    fn symlink_file(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).unwrap();
            true
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(target, link).is_ok()
        }
    }

    /// The upload was written through the link first and only then answered
    /// "not found": the file outside the mount already held the new bytes.
    #[tokio::test]
    async fn upload_onto_an_escaping_symlink_writes_and_deletes_nothing() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let secret = outside.path().join("target.txt");
        std::fs::write(&secret, b"outside").unwrap();
        let link = dir.path().join("link.txt");
        if !symlink_file(&secret, &link) {
            eprintln!("skipped: no symlink privilege");
            return;
        }
        let dangling = outside.path().join("not-yet.txt");
        assert!(symlink_file(&dangling, &dir.path().join("dangling.txt")));

        let p = provider(dir.path());
        for name in ["link.txt", "dangling.txt"] {
            let err = p
                .write_stream(&NodeId("".into()), name, body(b"evil"))
                .await
                .unwrap_err();
            assert_eq!(err.kind, crate::domain::errors::ErrorKind::NotFound);
            // The check above resolves the link, this is what stops a late one.
            assert!(create_for_write(dir.path(), &dir.path().join(name)).is_err());
        }
        assert_eq!(std::fs::read(&secret).unwrap(), b"outside");
        assert!(!dangling.exists());
        assert!(link.symlink_metadata().is_ok(), "the link was deleted");
    }

    /// A link inside the mount is an existing name like any other.
    #[tokio::test]
    async fn upload_onto_an_inner_symlink_is_refused() {
        let dir = tempdir().unwrap();
        let real = dir.path().join("real.txt");
        std::fs::write(&real, b"old").unwrap();
        let link = dir.path().join("a.txt");
        if !symlink_file(&real, &link) {
            eprintln!("skipped: no symlink privilege");
            return;
        }
        let err = provider(dir.path())
            .write_stream(&NodeId("".into()), "a.txt", body(b"new"))
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::domain::errors::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&real).unwrap(), b"old");
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    }

    /// An upload replaced a file of the same name, for callers who may only
    /// create (#919). The second upload also breaks off: the cleanup must not
    /// remove the file that was there.
    #[tokio::test]
    async fn upload_onto_an_existing_name_changes_nothing() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"old").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let p = provider(dir.path());
        let broken: MountByteStream<'static> = Box::pin(futures::stream::iter(vec![
            Ok(Bytes::from_static(b"new")),
            Err(io::Error::other("boom")),
        ]));
        let mut uploads = vec![
            ("a.txt", body(b"new")),
            ("a.txt", broken),
            ("sub", body(b"new")),
        ];
        // NTFS finds the same file under another case, ext4 has two files then.
        if cfg!(windows) {
            uploads.push(("A.TXT", body(b"new")));
        }
        for (name, body) in uploads {
            let err = p
                .write_stream(&NodeId("".into()), name, body)
                .await
                .unwrap_err();
            assert_eq!(
                err.kind,
                crate::domain::errors::ErrorKind::AlreadyExists,
                "{name}"
            );
            assert_eq!(std::fs::read(&file).unwrap(), b"old", "{name}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    /// On NTFS an upload to `a.txt:x` wrote a second stream into the existing
    /// `a.txt`, and `a.txt::$DATA` reads it.
    #[cfg(windows)]
    #[tokio::test]
    async fn streams_of_a_file_are_out_of_reach() {
        use crate::domain::errors::ErrorKind;
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"old").unwrap();
        std::fs::write(dir.path().join("b.txt"), b"b").unwrap();
        let p = provider(dir.path());
        let (root, b) = (NodeId("".into()), NodeId("b.txt".into()));
        for name in ["a.txt:x", "a.txt::$DATA"] {
            for refused in [
                p.write_stream(&root, name, body(b"new")).await,
                p.create_dir(&root, name).await,
                p.rename(&b, name).await,
                p.move_within(&b, &root, Some(name), true).await,
            ] {
                assert_eq!(refused.unwrap_err().kind, ErrorKind::InvalidInput, "{name}");
            }
            let read = p.stat(&NodeId(name.into())).await;
            assert_eq!(read.unwrap_err().kind, ErrorKind::NotFound, "{name}");
        }
        assert!(std::fs::read(dir.path().join("a.txt:x")).is_err());
        assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"old");
    }

    /// The browser showed "network error" for a big file, the answer came first.
    #[tokio::test]
    async fn a_refused_upload_reads_the_body_to_its_end() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"old").unwrap();
        let read = std::sync::atomic::AtomicUsize::new(0);
        let body: MountByteStream<'_> = Box::pin(futures::stream::iter(0..3).map(|_| {
            read.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(Bytes::from_static(b"new"))
        }));
        let refused = provider(dir.path())
            .write_stream(&NodeId("".into()), "a.txt", body)
            .await;
        assert!(refused.is_err());
        assert_eq!(read.into_inner(), 3);
    }

    /// A client that goes away drops the whole future, no error comes back.
    #[tokio::test]
    async fn a_dropped_upload_leaves_nothing_behind() {
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        let stalled: MountByteStream<'static> = Box::pin(
            futures::stream::once(async { Ok(Bytes::from_static(b"partial")) })
                .chain(futures::stream::pending()),
        );
        let root = NodeId("".into());
        let mut upload = Box::pin(p.write_stream(&root, "a.txt", stalled));
        let target = dir.path().join("a.txt");
        tokio::select! {
            _ = &mut upload => panic!("the upload cannot finish"),
            _ = async {
                while !target.exists() {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            } => {}
        }
        drop(upload);
        // On Windows the name goes with the last handle, a write may hold one.
        for _ in 0..200 {
            if !target.exists() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the partial file stayed");
    }

    /// Someone else removed the partial file and took its name.
    #[tokio::test]
    async fn cleanup_spares_a_file_it_did_not_create() {
        let dir = tempdir().unwrap();
        let (path, moved) = (dir.path().join("a.txt"), dir.path().join("moved.txt"));
        let file = create_for_write(dir.path(), &path).unwrap();
        let partial = PartialFile::new(file, path.clone());
        std::fs::rename(&path, &moved).unwrap();
        std::fs::write(&path, b"other").unwrap();
        partial.remove().await;
        assert_eq!(std::fs::read(&path).unwrap(), b"other");
    }

    /// The root guard only looked at the node id, so deleting a link to `.`
    /// ran `remove_dir_all` on the mount root.
    #[tokio::test]
    async fn a_link_to_the_root_cannot_be_deleted_or_moved() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("keep.txt"), b"x").unwrap();
        std::fs::create_dir(dir.path().join("dest")).unwrap();
        let link = dir.path().join("self");
        dir_link(dir.path(), &link);

        let p = provider(dir.path());
        let node = NodeId("self".into());
        let unsupported = crate::domain::errors::ErrorKind::UnsupportedOperation;
        assert_eq!(p.delete(&node).await.unwrap_err().kind, unsupported);
        assert_eq!(p.rename(&node, "x").await.unwrap_err().kind, unsupported);
        assert_eq!(
            p.move_within(&node, &NodeId("dest".into()), None, false)
                .await
                .unwrap_err()
                .kind,
            unsupported
        );
        assert!(dir.path().join("keep.txt").exists());
    }

    // ── rename / move semantics ─────────────────────────────────────────────

    #[tokio::test]
    async fn rename_rejects_invalid_new_name() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        let p = provider(dir.path());
        assert!(p.rename(&NodeId("a.txt".into()), "b/c").await.is_err());
        assert!(p.rename(&NodeId("a.txt".into()), "..").await.is_err());
    }

    /// The destination used to be deleted before the rename. Under a second
    /// name (other case, symlink) it was the source itself, gone for good.
    #[tokio::test]
    async fn moving_an_entry_onto_another_name_of_itself_keeps_it() {
        let dir = tempdir().unwrap();
        let read = |name: &str| std::fs::read(dir.path().join(name)).unwrap();
        std::fs::write(dir.path().join("a.txt"), b"DATA").unwrap();
        let p = provider(dir.path());
        let root = NodeId("".into());
        let moved = p
            .move_within(&NodeId("a.txt".into()), &root, Some("A.txt"), true)
            .await
            .unwrap();
        assert_eq!(moved.node_id.as_str(), "A.txt");
        assert_eq!(read("A.txt"), b"DATA");

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("A.txt", dir.path().join("link")).unwrap();
            for (from, to) in [("A.txt", "link"), ("link", "A.txt")] {
                let _ = p
                    .move_within(&NodeId(from.into()), &root, Some(to), true)
                    .await;
                assert_eq!(read("A.txt"), b"DATA", "{from} -> {to}");
            }
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Both ways to rename without replacing, the second one directly: CI's
    /// filesystem has the flag and never gets there.
    #[test]
    fn rename_noreplace_never_touches_an_existing_name() {
        for rename in [rename_noreplace, rename_over_placeholder] {
            let dir = tempdir().unwrap();
            let at = |name: &str| dir.path().join(name);
            std::fs::write(at("a"), b"A").unwrap();
            std::fs::write(at("file"), b"").unwrap();
            std::fs::create_dir(at("empty")).unwrap();
            std::fs::create_dir(at("full")).unwrap();
            std::fs::write(at("full/x"), b"X").unwrap();
            for from in ["a", "full"] {
                for to in ["file", "empty", "full"] {
                    if from != to {
                        assert!(rename(&at(from), &at(to)).is_err(), "{from} -> {to}");
                    }
                }
            }
            assert_eq!(names(dir.path()), ["a", "empty", "file", "full"]);
            assert_eq!(std::fs::read(at("a")).unwrap(), b"A");

            // Fails after the name was taken: nothing may stay behind.
            assert!(rename(&at("full"), &at("full/inner")).is_err());
            assert_eq!(names(&at("full")), ["x"]);
            assert!(rename(&at("gone"), &at("b")).is_err());

            rename(&at("a"), &at("b")).unwrap();
            assert_eq!(std::fs::read(at("b")).unwrap(), b"A");
            assert_eq!(names(dir.path()), ["b", "empty", "file", "full"]);
        }
        let dir = tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir(at("d")).unwrap();
        std::fs::write(at("d/x"), b"X").unwrap();
        rename_noreplace(&at("d"), &at("e")).unwrap();
        // Windows does not rename over a directory, and never needs this way.
        #[cfg(unix)]
        rename_over_placeholder(&at("e"), &at("f")).unwrap();
        let moved = if cfg!(unix) { "f" } else { "e" };
        assert_eq!(names(dir.path()), [moved]);
        assert_eq!(names(&at(moved)), ["x"]);
    }

    #[test]
    fn two_renames_onto_one_name_keep_both_files() {
        for rename in [rename_noreplace, rename_over_placeholder] {
            for _ in 0..50 {
                let dir = tempdir().unwrap();
                let at = |name: &str| dir.path().join(name);
                std::fs::write(at("a"), b"A").unwrap();
                std::fs::write(at("b"), b"B").unwrap();
                let start = std::sync::Barrier::new(2);
                let (start, at) = (&start, &at);
                let won = std::thread::scope(|s| {
                    ["a", "b"]
                        .map(|from| {
                            s.spawn(move || {
                                start.wait();
                                rename(&at(from), &at("c")).is_ok()
                            })
                        })
                        .map(|t| t.join().unwrap())
                });
                assert_ne!(won[0], won[1], "exactly one wins");
                let (winner, loser) = if won[0] { ("a", "b") } else { ("b", "a") };
                assert_eq!(names(dir.path()), [loser, "c"]);
                let content = |name| std::fs::read(at(name)).unwrap();
                assert_eq!(content("c"), winner.to_uppercase().as_bytes());
                assert_eq!(content(loser), loser.to_uppercase().as_bytes());
            }
        }
    }

    /// Move and rename are one step: going through `sub/a.txt` would hit the
    /// unrelated file of that name.
    #[tokio::test]
    async fn move_replaces_only_the_named_file_and_only_with_overwrite() {
        let dir = tempdir().unwrap();
        let read = |name: &str| std::fs::read(dir.path().join(name)).unwrap();
        std::fs::create_dir_all(dir.path().join("sub/dir")).unwrap();
        std::fs::write(dir.path().join("a.txt"), b"AAAA").unwrap();
        std::fs::write(dir.path().join("sub/a.txt"), b"OTHER").unwrap();
        std::fs::write(dir.path().join("sub/b.txt"), b"OLD").unwrap();
        let p = provider(dir.path());
        let (node, sub) = (NodeId("a.txt".into()), NodeId("sub".into()));
        for (name, overwrite) in [("b.txt", false), ("dir", true)] {
            let err = p
                .move_within(&node, &sub, Some(name), overwrite)
                .await
                .unwrap_err();
            assert_eq!(err.kind, crate::domain::errors::ErrorKind::AlreadyExists);
        }
        assert_eq!(read("sub/b.txt"), b"OLD");
        p.move_within(&node, &sub, Some("b.txt"), true)
            .await
            .unwrap();
        assert_eq!(read("sub/b.txt"), b"AAAA");
        assert_eq!(read("sub/a.txt"), b"OTHER");
        assert!(!dir.path().join("a.txt").exists());
    }

    #[tokio::test]
    async fn move_within_relocates_into_subdir() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        std::fs::create_dir(dir.path().join("dest")).unwrap();
        let p = provider(dir.path());
        let s = p
            .move_within(&NodeId("a.txt".into()), &NodeId("dest".into()), None, false)
            .await
            .unwrap();
        assert_eq!(s.node_id.as_str(), "dest/a.txt");
        assert!(!dir.path().join("a.txt").exists());
        assert!(dir.path().join("dest/a.txt").exists());
    }

    #[tokio::test]
    async fn move_into_missing_dest_is_not_found() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        let p = provider(dir.path());
        let err = p
            .move_within(
                &NodeId("a.txt".into()),
                &NodeId("ghost".into()),
                None,
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::domain::errors::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn delete_directory_recursively() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("d/e")).unwrap();
        std::fs::write(dir.path().join("d/e/f.txt"), b"x").unwrap();
        let p = provider(dir.path());
        p.delete(&NodeId("d".into())).await.unwrap();
        assert!(!dir.path().join("d").exists());
    }

    // ── map_io_err mapping table ────────────────────────────────────────────

    #[test]
    fn io_error_mapping() {
        use crate::domain::errors::ErrorKind;
        use std::io::{Error, ErrorKind as Io};
        assert_eq!(
            map_io_err(Error::from(Io::NotFound), "x").kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            map_io_err(Error::from(Io::PermissionDenied), "x").kind,
            ErrorKind::AccessDenied
        );
        assert_eq!(
            map_io_err(Error::from(Io::AlreadyExists), "x").kind,
            ErrorKind::AlreadyExists
        );
        assert_eq!(
            map_io_err(Error::other("weird"), "x").kind,
            ErrorKind::InternalError
        );
    }

    #[test]
    fn parent_relpath_and_node_name_helpers() {
        assert_eq!(parent_relpath("a/b/c"), "a/b");
        assert_eq!(parent_relpath("top"), "");
        assert_eq!(node_name("a/b/c.txt"), "c.txt");
        assert_eq!(node_name("solo"), "solo");
    }
    #[tokio::test]
    async fn lists_empty_directory() {
        let dir = tempdir().unwrap();
        std::fs::create_dir(dir.path().join("empty")).unwrap();
        let p = provider(dir.path());
        let entries = p.list_dir(&NodeId("empty".into())).await.unwrap();
        assert!(entries.is_empty());
    }

    #[tokio::test]
    async fn list_dir_on_a_file_errors() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("f.txt"), b"x").unwrap();
        let p = provider(dir.path());
        assert!(p.list_dir(&NodeId("f.txt".into())).await.is_err());
    }

    #[tokio::test]
    async fn stat_root_reports_directory() {
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        let s = p.stat(&NodeId("".into())).await.unwrap();
        assert!(s.is_dir);
        assert_eq!(s.node_id.as_str(), "");
    }

    #[tokio::test]
    async fn write_empty_file_zero_chunks() {
        use futures::stream;
        let dir = tempdir().unwrap();
        let p = provider(dir.path());
        let body: MountByteStream<'static> = Box::pin(stream::empty());
        let s = p
            .write_stream(&NodeId("".into()), "empty.txt", body)
            .await
            .unwrap();
        assert_eq!(s.size, 0);
        assert!(dir.path().join("empty.txt").exists());
    }

    #[tokio::test]
    async fn rename_onto_existing_sibling_conflicts() {
        // POSIX rename would silently replace the sibling.
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"aaa").unwrap();
        std::fs::write(dir.path().join("b.txt"), b"b").unwrap();
        let p = provider(dir.path());
        let err = p
            .rename(&NodeId("a.txt".into()), "b.txt")
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::domain::errors::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"aaa");
        assert_eq!(std::fs::read(dir.path().join("b.txt")).unwrap(), b"b");
    }

    #[tokio::test]
    async fn move_dir_into_own_subtree_is_rejected_by_os() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("d/inner")).unwrap();
        let p = provider(dir.path());
        // Moving "d" into "d/inner" is a cycle; the OS refuses it.
        assert!(
            p.move_within(&NodeId("d".into()), &NodeId("d/inner".into()), None, false)
                .await
                .is_err()
        );
        assert!(dir.path().join("d/inner").exists());
    }

    #[tokio::test]
    async fn unicode_filenames_round_trip() {
        use futures::TryStreamExt;
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("café.txt"), b"\xc3\xa9").unwrap();
        let p = provider(dir.path());
        let entries = p.list_dir(&NodeId("".into())).await.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "café.txt");
        assert_eq!(entries[0].node_id.as_str(), "café.txt");
        let bytes: Vec<u8> = p
            .open_read_stream(&entries[0].node_id, None)
            .await
            .unwrap()
            .map_ok(|b| b.to_vec())
            .try_concat()
            .await
            .unwrap();
        assert_eq!(bytes, b"\xc3\xa9");
    }

    #[tokio::test]
    async fn read_only_refuses_all_mutators() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        std::fs::create_dir(dir.path().join("dest")).unwrap();
        let p = LocalFsMountProvider::new(dir.path(), true);
        use futures::stream;
        let body: MountByteStream<'static> =
            Box::pin(stream::once(async { Ok(Bytes::from_static(b"x")) }));
        assert!(
            p.write_stream(&NodeId("".into()), "n.txt", body)
                .await
                .is_err()
        );
        assert!(p.rename(&NodeId("a.txt".into()), "b.txt").await.is_err());
        assert!(p.delete(&NodeId("a.txt".into())).await.is_err());
        assert!(
            p.move_within(&NodeId("a.txt".into()), &NodeId("dest".into()), None, false)
                .await
                .is_err()
        );
        // Read paths still work.
        assert!(p.stat(&NodeId("a.txt".into())).await.is_ok());
    }
}
