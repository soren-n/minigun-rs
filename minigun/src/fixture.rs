//! Filesystem fixtures.
//!
//! Directories under [`.minigun`](ROOT) for tests that need a place on disk.
//! Temporary paths belong to the run (or [`scope`]) that created them and are
//! removed when it ends; permanent paths outlive it, for rendered artifacts
//! such as images of generated structures.
//!
//! Each path is a fresh directory with a random name that never draws from a
//! property's [`Rng`](crate::Rng). Temporary paths created on worker threads
//! of a run (`--jobs`) are handed back to the run's scope and removed when the
//! run ends; [`check`](crate::check) and [`check_with`](crate::check_with)
//! scope their own temporary paths per thread, so parallel `#[test]`s do not
//! disturb each other.

use std::cell::RefCell;
use std::collections::hash_map::RandomState;
use std::fmt::Write as _;
use std::fs;
use std::hash::BuildHasher as _;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// The default root of all fixture directories.
pub const ROOT: &str = ".minigun";

/// Maximum directory nesting copied from a fixture source, guarding against
/// symlink loops.
const MAX_COPY_DEPTH: usize = 200;

/// Monotonic counter mixed into directory names so rapid calls on one thread
/// never collide even if the underlying hasher state repeats.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Process-wide hook notified whenever a temporary fixture directory is
/// created on disk (after `create_dir`, before any source tree copy).
type CreatedHook = Box<dyn Fn(&Path) + Send + Sync>;
static ON_TEMPORARY_CREATED: Mutex<Option<CreatedHook>> = Mutex::new(None);

/// Run `f` with `hook` installed as the process-wide temporary fixture
/// creation hook, restoring any previous hook when `f` returns or unwinds.
///
/// Used by process-mode workers so every temporary directory is reported to
/// the supervisor immediately after `fs::create_dir` succeeds and before
/// `copy_dir_contents` runs (even if called from a background thread).
pub(crate) fn with_temporary_hook<R>(
    hook: impl Fn(&Path) + Send + Sync + 'static,
    f: impl FnOnce() -> R,
) -> R {
    struct Restore(Option<CreatedHook>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let mut slot = ON_TEMPORARY_CREATED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *slot = self.0.take();
        }
    }
    let previous = {
        let mut slot = ON_TEMPORARY_CREATED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.replace(Box::new(hook))
    };
    let _restore = Restore(previous);
    f()
}

thread_local! {
    /// The active fixture root on this thread; `None` means [`ROOT`].
    static ACTIVE_ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    /// Temporary paths created within each active scope, innermost last.
    static SCOPES: RefCell<Vec<Vec<PathBuf>>> = const { RefCell::new(Vec::new()) };
}

/// The active fixture root for the current thread, [`ROOT`] unless
/// [`with_root`] overrides it.
#[must_use]
pub fn root() -> PathBuf {
    ACTIVE_ROOT.with(|cell| {
        cell.borrow().clone().unwrap_or_else(|| PathBuf::from(ROOT))
    })
}

/// Run `f` with the current thread's fixture root set to `root`, restoring
/// the previous root when `f` returns or unwinds.
///
/// The directory itself is not removed when `with_root` returns. Worker
/// threads spawned by a run inside `with_root` inherit the root.
///
/// # Panics
///
/// When `root` is empty.
pub fn with_root<R>(root: impl AsRef<Path>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE_ROOT.with(|cell| {
                *cell.borrow_mut() = self.0.take();
            });
        }
    }
    let root = root.as_ref();
    assert!(
        !root.as_os_str().is_empty(),
        "with_root requires a non-empty root directory"
    );
    let previous =
        ACTIVE_ROOT.with(|cell| cell.borrow_mut().replace(root.to_path_buf()));
    let _restore = Restore(previous);
    f()
}

/// A fresh 30-character lowercase hexadecimal token (15 bytes, matching
/// minigun-py's `secrets.token_hex(15)`).
///
/// Uses `RandomState` (seeded from OS randomness per thread) mixed with a
/// process-wide counter and the process id; fixture directory names are
/// intentionally unseeded and never touch the draws' [`Rng`](crate::Rng).
fn fresh_token() -> String {
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    let part = |tag: u8| RandomState::new().hash_one((pid, count, tag));
    let a = part(0);
    let b = part(1);
    let mut bytes = [0u8; 15];
    bytes[..8].copy_from_slice(&a.to_le_bytes());
    bytes[8..].copy_from_slice(&b.to_le_bytes()[..7]);
    let mut hex = String::with_capacity(30);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Recursively copy the contents of `src` into the already-created directory
/// `dst`, following symlinks as Python's `shutil.copytree` does. `ancestors`
/// holds the canonical paths of active ancestor directories to catch symlink
/// cycles (including branching ones) immediately.
fn copy_dir_contents(
    src: &Path,
    dst: &Path,
    ancestors: &mut Vec<PathBuf>,
    depth: usize,
) -> io::Result<()> {
    if depth >= MAX_COPY_DEPTH {
        return Err(io::Error::other(format!(
            "Fixture source {} nests directories past depth {MAX_COPY_DEPTH}",
            src.display()
        )));
    }
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::metadata(&from)?;
        if meta.is_dir() {
            let canonical = fs::canonicalize(&from)?;
            if ancestors.contains(&canonical) {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    format!(
                        "Fixture source {} contains a directory cycle at {}",
                        src.display(),
                        from.display()
                    ),
                ));
            }
            fs::create_dir(&to)?;
            ancestors.push(canonical);
            let copied = copy_dir_contents(&from, &to, ancestors, depth + 1);
            ancestors.pop();
            copied?;
            // Apply permissions after copying children so a read-only
            // subdirectory in `source` does not block writing into `to`.
            let _ = fs::set_permissions(&to, meta.permissions());
        } else if meta.is_file() {
            fs::copy(&from, &to)?;
        } else {
            return Err(io::Error::other(format!(
                "Fixture source entry {} is neither a file nor a directory",
                from.display()
            )));
        }
    }
    Ok(())
}

/// Create a fresh directory under `<root>/<kind>/<token>`, optionally copying
/// the contents of `source` into it.
fn fresh(kind: &str, source: Option<&Path>) -> io::Result<PathBuf> {
    if let Some(source) = source
        && !source.is_dir()
    {
        return Err(io::Error::new(
            ErrorKind::NotFound,
            format!("Fixture source {} is not a directory", source.display()),
        ));
    }
    let parent = root().join(kind);
    fs::create_dir_all(&parent)?;
    let path = loop {
        let candidate = parent.join(fresh_token());
        match fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };
    if kind == "temporary" {
        let slot = ON_TEMPORARY_CREATED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(hook) = slot.as_ref() {
            hook(&path);
        }
    }
    if let Some(source) = source {
        let copied = (|| -> io::Result<()> {
            let canonical_src = fs::canonicalize(source)?;
            let canonical_dst = fs::canonicalize(&path)?;
            if canonical_dst.starts_with(&canonical_src) {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    format!(
                        "Fixture source {} contains its own destination {}",
                        source.display(),
                        path.display()
                    ),
                ));
            }
            let mut ancestors = vec![canonical_src];
            copy_dir_contents(source, &path, &mut ancestors, 0)
        })();
        if let Err(error) = copied {
            let _ = remove_tree(&path);
            return Err(error);
        }
    }
    Ok(path)
}

/// Record `path` in the innermost active scope of this thread, if any.
fn track(path: PathBuf) -> PathBuf {
    SCOPES.with(|cell| {
        if let Some(scope) = cell.borrow_mut().last_mut() {
            scope.push(path.clone());
        }
    });
    path
}

/// A fresh empty directory removed when the enclosing [`scope`] ends.
///
/// Outside any scope the directory is removed by [`cleanup_temporary`].
///
/// # Errors
///
/// When the directory cannot be created.
pub fn temporary_path() -> io::Result<PathBuf> {
    fresh("temporary", None).map(track)
}

/// A fresh directory populated with a copy of `source`, removed when the
/// enclosing [`scope`] ends.
///
/// Outside any scope the directory is removed by [`cleanup_temporary`].
///
/// # Errors
///
/// Returns [`ErrorKind::NotFound`] when `source` does not exist or is not a
/// directory, or any I/O error from creating or copying the tree.
pub fn temporary_path_from(source: impl AsRef<Path>) -> io::Result<PathBuf> {
    fresh("temporary", Some(source.as_ref())).map(track)
}

/// A fresh empty directory that outlives the run.
///
/// # Errors
///
/// When the directory cannot be created.
pub fn permanent_path() -> io::Result<PathBuf> {
    fresh("permanent", None)
}

/// A fresh directory populated with a copy of `source` that outlives the run.
///
/// # Errors
///
/// Returns [`ErrorKind::NotFound`] when `source` does not exist or is not a
/// directory, or any I/O error from creating or copying the tree.
pub fn permanent_path_from(source: impl AsRef<Path>) -> io::Result<PathBuf> {
    fresh("permanent", Some(source.as_ref()))
}

/// Whether `meta` is a symlink or (on Windows) an NTFS reparse point such as
/// a directory junction, which must not be traversed or modified during
/// cleanup.
fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Make `path` and everything beneath it writable by the owner without
/// following symlinks or reparse points, so read-only files (on Windows, e.g.
/// git objects) and read-only directories (on POSIX) can be removed.
fn make_writable(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if is_link_or_reparse(&meta) {
        return;
    }
    let is_dir = meta.file_type().is_dir();
    let mut perms = meta.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let add = if is_dir { 0o700 } else { 0o600 };
        perms.set_mode(perms.mode() | add);
    }
    #[cfg(not(unix))]
    {
        perms.set_readonly(false);
    }
    let _ = fs::set_permissions(path, perms);
    if is_dir && let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            make_writable(&entry.path());
        }
    }
}

/// Remove a directory tree, read-only files and directories included; a
/// missing path succeeds.
pub(crate) fn remove_tree(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            make_writable(path);
            match fs::remove_dir_all(path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}

/// Run `f` inside a scope whose temporary paths are removed when it ends,
/// whether `f` returns normally or unwinds.
///
/// Scopes nest on each thread: a run inside a run removes only its own paths.
///
/// ```
/// use minigun::fixture;
///
/// let created = fixture::scope(|| {
///     let path = fixture::temporary_path().unwrap();
///     assert!(path.is_dir());
///     path
/// });
/// assert!(!created.exists());
/// ```
pub fn scope<R>(f: impl FnOnce() -> R) -> R {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            let created = SCOPES.with(|cell| cell.borrow_mut().pop());
            if let Some(paths) = created {
                for path in paths.into_iter().rev() {
                    let _ = remove_tree(&path);
                }
            }
        }
    }
    SCOPES.with(|cell| cell.borrow_mut().push(Vec::new()));
    let _guard = Guard;
    f()
}

/// Take the temporary paths of the innermost scope on this thread, which then
/// no longer removes them; a worker thread hands them to its run.
pub(crate) fn detach() -> Vec<PathBuf> {
    SCOPES.with(|cell| {
        let mut scopes = cell.borrow_mut();
        scopes.last_mut().map_or_else(Vec::new, std::mem::take)
    })
}

/// Make the innermost scope on this thread remove temporary paths created
/// elsewhere, by a worker thread of the run.
pub(crate) fn adopt(paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    SCOPES.with(|cell| {
        if let Some(scope) = cell.borrow_mut().last_mut() {
            scope.extend(paths);
        }
    });
}

/// Remove every temporary fixture directory under the active [`root()`],
/// whatever created it.
///
/// Parallel `#[test]` threads or properties running with `--jobs` share the
/// default root; isolate with [`with_root`] when calling `cleanup_temporary`
/// concurrently with other tests.
///
/// # Errors
///
/// When a directory or file under `<root>/temporary` cannot be removed.
pub fn cleanup_temporary() -> io::Result<()> {
    remove_tree(&root().join("temporary"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::ErrorKind;
    use std::panic::{self, AssertUnwindSafe};
    use std::path::{Path, PathBuf};

    use super::{
        ROOT, adopt, cleanup_temporary, detach, permanent_path,
        permanent_path_from, remove_tree, root, scope, temporary_path,
        temporary_path_from, with_root,
    };

    /// Run `f` under an isolated fixture root in the system temp directory,
    /// removed afterwards.
    fn isolated<R>(name: &str, f: impl FnOnce(&Path) -> R) -> R {
        let dir =
            std::env::temp_dir()
                .join("minigun-unit-fixture")
                .join(format!(
                    "{name}-{}-{}",
                    std::process::id(),
                    super::fresh_token()
                ));
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            with_root(&dir, || f(&dir))
        }));
        let _ = remove_tree(&dir);
        match result {
            Ok(value) => value,
            Err(payload) => panic::resume_unwind(payload),
        }
    }

    #[test]
    fn default_root_is_dot_minigun() {
        assert_eq!(root(), PathBuf::from(ROOT));
        assert_eq!(ROOT, ".minigun");
    }

    #[test]
    #[should_panic(expected = "with_root requires a non-empty root directory")]
    fn empty_root_panics() {
        with_root("", || {});
    }

    #[test]
    fn with_root_restores_previous_on_panic() {
        let before = root();
        let dir = std::env::temp_dir().join("minigun-unit-fixture-restore");
        let caught = panic::catch_unwind(|| {
            with_root(&dir, || {
                assert_eq!(root(), dir);
                panic!("boom");
            });
        });
        assert!(caught.is_err());
        assert_eq!(root(), before);
    }

    #[test]
    fn scope_cleans_up_on_unwind() {
        isolated("unwind", |_| {
            let mut created = None;
            let caught = panic::catch_unwind(AssertUnwindSafe(|| {
                scope(|| {
                    let path = temporary_path().expect("temporary");
                    assert!(path.is_dir());
                    created = Some(path);
                    panic!("stop");
                });
            }));
            assert!(caught.is_err());
            assert!(!created.expect("created").exists());
        });
    }

    #[test]
    fn detach_and_adopt_hand_paths_to_outer_scope() {
        isolated("handoff", |_| {
            let (made, detached, survived) = scope(|| {
                let (made, detached) = scope(|| {
                    let made = temporary_path().expect("temporary");
                    let detached = detach();
                    (made, detached)
                });
                let survived = made.is_dir();
                adopt(detached.clone());
                (made, detached, survived)
            });
            assert_eq!(detached, vec![made.clone()]);
            assert!(survived);
            assert!(!made.exists());
        });
    }

    #[test]
    fn copies_nested_directories_and_permanent_from_source() {
        isolated("nested-copy", |_| {
            let copy = scope(|| {
                let src = temporary_path().expect("src");
                fs::create_dir_all(src.join("a").join("b")).expect("nested");
                fs::write(src.join("top.txt"), "hello").expect("write");
                fs::write(src.join("a").join("b").join("deep.txt"), "world")
                    .expect("write");
                permanent_path_from(&src).expect("permanent copy")
            });
            assert_eq!(
                fs::read_to_string(copy.join("top.txt")).expect("read"),
                "hello"
            );
            assert_eq!(
                fs::read_to_string(copy.join("a").join("b").join("deep.txt"))
                    .expect("read"),
                "world"
            );
        });
    }

    #[test]
    fn source_file_or_missing_returns_not_found() {
        isolated("missing", |dir| {
            let missing = dir.join("does-not-exist");
            let err = temporary_path_from(&missing).expect_err("missing");
            assert_eq!(err.kind(), ErrorKind::NotFound);
            assert!(err.to_string().contains("is not a directory"));

            fs::create_dir_all(dir).expect("dir");
            let file = dir.join("plain.txt");
            fs::write(&file, "not a dir").expect("write");
            let err = permanent_path_from(&file).expect_err("file");
            assert_eq!(err.kind(), ErrorKind::NotFound);
        });
    }

    #[test]
    fn cleanup_when_missing_is_ok_and_preserves_permanent() {
        isolated("cleanup-missing", |_| {
            cleanup_temporary().expect("missing temporary dir is ok");
            let permanent = permanent_path().expect("permanent");
            let temp = temporary_path().expect("temp");
            cleanup_temporary().expect("cleanup");
            assert!(!temp.exists());
            assert!(permanent.is_dir());
        });
    }

    #[test]
    fn scopes_on_different_threads_are_independent() {
        isolated("threads", |dir| {
            let dir_a = dir.to_path_buf();
            let dir_b = dir.to_path_buf();
            let (tx, rx) = std::sync::mpsc::channel();
            let (tx2, rx2) = std::sync::mpsc::channel();
            let a = std::thread::spawn(move || {
                with_root(&dir_a, || {
                    scope(|| {
                        let p = temporary_path().expect("a");
                        tx.send(p.clone()).expect("send");
                        rx2.recv().expect("wait for b");
                        // Thread B's scope ended; A's path must still exist.
                        assert!(p.is_dir());
                        p
                    })
                })
            });
            let p_a = rx.recv().expect("recv");
            let b = std::thread::spawn(move || {
                with_root(&dir_b, || {
                    scope(|| {
                        let p = temporary_path().expect("b");
                        assert!(p.is_dir());
                        p
                    })
                })
            });
            let p_b = b.join().expect("b joined");
            assert!(!p_b.exists());
            assert!(p_a.is_dir());
            tx2.send(()).expect("release a");
            let p_a_after = a.join().expect("a joined");
            assert!(!p_a_after.exists());
        });
    }

    #[test]
    fn source_containing_destination_is_refused_without_leaving_a_directory() {
        isolated("self-contain", |dir| {
            fs::create_dir_all(dir).expect("root dir");
            let err =
                temporary_path_from(dir).expect_err("ancestor source refused");
            assert_eq!(err.kind(), ErrorKind::InvalidInput);
            assert!(err.to_string().contains("contains its own destination"));
            let remaining: Vec<_> = fs::read_dir(dir.join("temporary"))
                .expect("temporary dir")
                .collect();
            assert!(remaining.is_empty());
        });
    }

    #[test]
    fn copies_read_only_subdirectory_and_file() {
        isolated("copy-ro", |_| {
            let src = temporary_path().expect("src");
            let sub = src.join("sub");
            fs::create_dir(&sub).expect("sub");
            let file = sub.join("data.txt");
            fs::write(&file, "readonly").expect("write");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                fs::set_permissions(&file, fs::Permissions::from_mode(0o400))
                    .expect("chmod file");
                fs::set_permissions(&sub, fs::Permissions::from_mode(0o500))
                    .expect("chmod dir");
            }
            #[cfg(not(unix))]
            {
                let mut perms = fs::metadata(&file).unwrap().permissions();
                perms.set_readonly(true);
                fs::set_permissions(&file, perms).expect("readonly file");
            }
            let copy = scope(|| {
                let copy = temporary_path_from(&src).expect("copy");
                assert_eq!(
                    fs::read_to_string(copy.join("sub").join("data.txt"))
                        .expect("read"),
                    "readonly"
                );
                copy
            });
            assert!(!copy.exists());
            let _ = remove_tree(&src);
        });
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_in_source_are_copied_cycles_and_broken_links_rejected() {
        use std::os::unix::fs::symlink;
        isolated("symlinks", |dir| {
            let src = temporary_path().expect("src");
            let target_dir = dir.join("ext-dir");
            fs::create_dir_all(&target_dir).expect("ext-dir");
            fs::write(target_dir.join("inside.txt"), "ok").expect("write");
            let target_file = dir.join("ext.txt");
            fs::write(&target_file, "file").expect("write");
            symlink(&target_file, src.join("link.txt")).expect("symlink file");
            symlink(&target_dir, src.join("link-dir")).expect("symlink dir");

            let copy = temporary_path_from(&src).expect("copy with symlinks");
            assert_eq!(
                fs::read_to_string(copy.join("link.txt")).expect("read"),
                "file"
            );
            assert_eq!(
                fs::read_to_string(copy.join("link-dir").join("inside.txt"))
                    .expect("read"),
                "ok"
            );

            // A broken symlink fails cleanly and leaves no partial fixture.
            let broken_src = temporary_path().expect("broken src");
            symlink(dir.join("missing-target"), broken_src.join("dangling"))
                .expect("dangling");
            let before = fs::read_dir(dir.join("temporary"))
                .expect("read_dir")
                .count();
            assert!(temporary_path_from(&broken_src).is_err());
            let after = fs::read_dir(dir.join("temporary"))
                .expect("read_dir")
                .count();
            assert_eq!(before, after);

            // A branching symlink cycle fails immediately with InvalidInput.
            let cycle_src = temporary_path().expect("cycle src");
            symlink(&cycle_src, cycle_src.join("a")).expect("cycle a");
            symlink(&cycle_src, cycle_src.join("b")).expect("cycle b");
            let err =
                temporary_path_from(&cycle_src).expect_err("cycle refused");
            assert_eq!(err.kind(), ErrorKind::InvalidInput);
            assert!(err.to_string().contains("cycle"));
        });
    }

    #[cfg(unix)]
    #[test]
    fn remove_tree_does_not_follow_or_chmod_symlinks() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        isolated("symlink-cleanup", |dir| {
            let external_dir = dir.join("external");
            fs::create_dir_all(&external_dir).expect("external");
            let external_file = external_dir.join("keep.txt");
            fs::write(&external_file, "precious").expect("write");
            fs::set_permissions(
                &external_file,
                fs::Permissions::from_mode(0o400),
            )
            .expect("chmod external file");

            let created = scope(|| {
                let path = temporary_path().expect("temp");
                let locked = path.join("locked");
                fs::create_dir(&locked).expect("locked");
                symlink(&external_file, locked.join("file-link"))
                    .expect("file link");
                symlink(&external_dir, locked.join("dir-link"))
                    .expect("dir link");
                fs::set_permissions(&locked, fs::Permissions::from_mode(0o500))
                    .expect("chmod locked");
                path
            });

            assert!(!created.exists());
            assert_eq!(
                fs::read_to_string(&external_file).expect("external kept"),
                "precious"
            );
            // External target's permissions were not altered.
            let mode =
                fs::metadata(&external_file).unwrap().permissions().mode()
                    & 0o777;
            assert_eq!(mode, 0o400);
        });
    }

    #[test]
    fn temporary_hook_reports_temporary_paths_before_copy_and_ignores_permanent()
     {
        use std::sync::{Arc, Mutex};
        isolated("temp-hook", |dir| {
            let seen: Arc<Mutex<Vec<PathBuf>>> =
                Arc::new(Mutex::new(Vec::new()));
            let seen_hook = Arc::clone(&seen);
            let dir_check = dir.to_path_buf();
            let perm = super::with_temporary_hook(
                move |path| {
                    if path.starts_with(&dir_check) {
                        // Directory already exists when the hook runs.
                        assert!(path.is_dir());
                        seen_hook.lock().unwrap().push(path.to_path_buf());
                    }
                },
                || {
                    let temp = temporary_path().expect("temp");
                    // Also fires from another thread in the process.
                    let dir_bg = dir.to_path_buf();
                    let bg = std::thread::spawn(move || {
                        with_root(&dir_bg, || {
                            temporary_path().expect("bg temp")
                        })
                    })
                    .join()
                    .expect("bg joined");
                    // Fires before copy_dir_contents even when copy fails.
                    let _ = temporary_path_from(dir);
                    let perm = permanent_path().expect("perm");
                    let _ = remove_tree(&temp);
                    let _ = remove_tree(&bg);
                    perm
                },
            );
            let recorded = seen.lock().unwrap().clone();
            assert_eq!(recorded.len(), 3);
            assert!(!recorded.contains(&perm));
            // Hook is restored after with_temporary_hook returns.
            let after = temporary_path().expect("after");
            assert_eq!(seen.lock().unwrap().len(), 3);
            let _ = remove_tree(&after);
        });
    }

    #[test]
    fn copy_dir_contents_rejects_nesting_past_max_depth() {
        isolated("max-depth", |dir| {
            let src = dir.join("src");
            let dst = dir.join("dst");
            fs::create_dir_all(src.join("child")).unwrap();
            fs::create_dir_all(&dst).unwrap();
            let mut ancestors = vec![fs::canonicalize(&src).unwrap()];
            let err = super::copy_dir_contents(
                &src,
                &dst,
                &mut ancestors,
                super::MAX_COPY_DEPTH - 1,
            )
            .expect_err("crossing MAX_COPY_DEPTH must fail");
            assert!(err.to_string().contains("nests directories past depth"));
            let err_past = super::copy_dir_contents(
                &src,
                &dst,
                &mut ancestors,
                super::MAX_COPY_DEPTH + 1,
            )
            .expect_err("exceeding MAX_COPY_DEPTH must fail");
            assert!(
                err_past
                    .to_string()
                    .contains("nests directories past depth")
            );
        });
    }
}
