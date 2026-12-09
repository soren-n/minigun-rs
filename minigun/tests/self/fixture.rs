//! Properties of the filesystem fixtures, porting minigun-py's
//! `tests/fixture.py`.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::thread;

use minigun::fixture;
use minigun::generate::{bools, bounded_btree_maps, bounded_strings};
use minigun::{Spec, conj, prop};

use crate::support::{isolated_fixtures, panic_message, seeds};

#[prop("temporary paths are fresh, distinct directories", _seed = seeds())]
fn distinct(_seed: u64) -> bool {
    isolated_fixtures(|_| {
        let first = fixture::temporary_path().expect("first");
        let second = fixture::temporary_path().expect("second");
        first != second && first.is_dir() && second.is_dir()
    })
}

#[prop(
    "fixtures copy their source directory byte for byte",
    files = bounded_btree_maps(
        0,
        5,
        bounded_strings(1, 8, "abcxyz"),
        bounded_strings(0, 12, "abcxyz012")
    )
)]
fn copies(files: BTreeMap<String, String>) -> bool {
    isolated_fixtures(|_| {
        let source = fixture::temporary_path().expect("source");
        for (name, content) in &files {
            fs::write(source.join(name), content).expect("write");
        }
        let copy = fixture::temporary_path_from(&source).expect("copy");
        let mut read = BTreeMap::new();
        for entry in fs::read_dir(&copy).expect("read_dir") {
            let entry = entry.expect("entry");
            let name = entry.file_name().to_string_lossy().into_owned();
            let content = fs::read_to_string(entry.path()).expect("read");
            read.insert(name, content);
        }
        read == files
    })
}

#[prop(
    "a scope removes its own temporary paths and keeps permanent ones",
    _seed = seeds()
)]
fn scope(_seed: u64) -> bool {
    isolated_fixtures(|_| {
        let outer = fixture::temporary_path().expect("outer");
        let (inner, permanent, inner_existed) = fixture::scope(|| {
            let inner = fixture::temporary_path().expect("inner");
            let permanent = fixture::permanent_path().expect("permanent");
            let existed = inner.is_dir();
            (inner, permanent, existed)
        });
        inner_existed && !inner.exists() && outer.is_dir() && permanent.is_dir()
    })
}

#[prop(
    "a scope and cleanup remove read-only files and directories",
    by_cleanup = bools(),
    directory_too = bools()
)]
fn read_only(by_cleanup: bool, directory_too: bool) -> bool {
    isolated_fixtures(|_| {
        let path = fixture::scope(|| {
            let path = fixture::temporary_path().expect("temporary");
            let inner = path.join("objects");
            fs::create_dir(&inner).expect("mkdir");
            let object = inner.join("object");
            fs::write(&object, "object").expect("write");
            set_read_only(&object, false);
            if directory_too {
                set_read_only(&inner, true);
            }
            if by_cleanup {
                fixture::cleanup_temporary().expect("cleanup");
            }
            path
        });
        !path.exists()
    })
}

fn set_read_only(path: &std::path::Path, is_dir: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = if is_dir { 0o500 } else { 0o400 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .expect("chmod");
    }
    #[cfg(not(unix))]
    {
        let _ = is_dir;
        let mut perms = fs::metadata(path).expect("metadata").permissions();
        perms.set_readonly(true);
        fs::set_permissions(path, perms).expect("set_readonly");
    }
}

#[prop("cleanup removes every temporary path", _seed = seeds())]
fn cleanup(_seed: u64) -> bool {
    // Under a root of its own: cleanup removes every temporary path under
    // the root, also those of properties running beside this one.
    isolated_fixtures(|_| {
        let temporary = fixture::temporary_path().expect("temporary");
        fixture::cleanup_temporary().expect("cleanup");
        !temporary.exists()
    })
}

#[prop(
    "an isolated fixture root is removed and the previous one restored",
    _seed = seeds()
)]
fn isolated(_seed: u64) -> bool {
    let previous = fixture::root();
    let (inside, used) = isolated_fixtures(|root| {
        let permanent = fixture::permanent_path().expect("permanent");
        let inside = fixture::root() == root
            && permanent.parent() == Some(&root.join("permanent"));
        (inside, root.to_path_buf())
    });
    inside && fixture::root() == previous && !used.exists()
}

#[prop("a missing source is an error", _seed = seeds())]
fn missing_source(_seed: u64) -> bool {
    isolated_fixtures(|root| {
        let missing = root.join("no-such-directory");
        let temp = fixture::temporary_path_from(&missing)
            .is_err_and(|error| error.kind() == ErrorKind::NotFound);
        let perm = fixture::permanent_path_from(&missing)
            .is_err_and(|error| error.kind() == ErrorKind::NotFound);
        temp && perm
    })
}

#[prop(
    "permanent_path_from copies nested trees, ROOT is .minigun, and errors reject files and cycles",
    name = bounded_strings(1, 6, "abcdef"),
    content = bounded_strings(0, 10, "xyz012"),
    attempts = 80
)]
fn permanent_nested_and_errors(name: String, content: String) -> bool {
    isolated_fixtures(|root| {
        let source = fixture::temporary_path().expect("source");
        let nested = source.join("sub").join(&name);
        fs::create_dir_all(nested.parent().expect("parent")).expect("mkdir");
        fs::write(&nested, &content).expect("write");

        let perm = fixture::permanent_path_from(&source).expect("perm");
        let copied = fs::read_to_string(perm.join("sub").join(&name))
            .is_ok_and(|s| s == content);

        // Source-is-a-file -> NotFound.
        let file_err = fixture::temporary_path_from(&nested)
            .is_err_and(|e| e.kind() == ErrorKind::NotFound);

        // Source-contains-destination -> InvalidInput.
        let contains_err = fixture::temporary_path_from(root)
            .is_err_and(|e| e.kind() == ErrorKind::InvalidInput);

        // Empty root panics.
        let empty_root = panic_message(|| {
            fixture::with_root("", || {});
        })
        .is_some();

        fixture::ROOT == ".minigun"
            && copied
            && file_err
            && contains_err
            && empty_root
    })
}

#[prop(
    "scope and with_root clean up and restore on unwind, and threads have isolated scopes",
    _seed = seeds(),
    attempts = 40
)]
fn unwind_and_thread_isolation(_seed: u64) -> bool {
    isolated_fixtures(|root| {
        let before = fixture::root();
        let leaked = std::cell::RefCell::new(None::<PathBuf>);
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            fixture::scope(|| {
                let p = fixture::temporary_path().expect("temp");
                *leaked.borrow_mut() = Some(p);
                panic!("unwind scope");
            });
        }));
        let cleaned = leaked.into_inner().is_some_and(|p| !p.exists());

        let alt = root.join("alt");
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            fixture::with_root(&alt, || panic!("unwind root"));
        }));
        let restored = fixture::root() == before;

        // Child thread's scope does not remove parent's temporary path.
        let parent_temp = fixture::temporary_path().expect("parent temp");
        let root_for_thread = root.to_path_buf();
        let child_ok = thread::spawn(move || {
            fixture::with_root(&root_for_thread, || {
                let p = fixture::scope(|| {
                    fixture::temporary_path().expect("child temp")
                });
                !p.exists()
            })
        })
        .join()
        .unwrap_or(false);

        cleaned && restored && child_ok && parent_temp.is_dir()
    })
}

pub fn spec() -> Spec {
    conj![
        distinct(),
        copies(),
        scope(),
        read_only(),
        cleanup(),
        isolated(),
        missing_source(),
        permanent_nested_and_errors(),
        unwind_and_thread_isolation(),
    ]
}
