//! Node's compile cache for the Playwright driver: without it, Node compiles the driver's several
//! megabytes of JavaScript again in every test process.
use std::path::{Path, PathBuf};
use std::process::Command;

/// The variable that names Node's folder. Node before 22.1 ignores it.
const KEY: &str = "NODE_COMPILE_CACHE";

/// Give `node` a cache, unless the user chose a folder. The variable is for this command only.
///
/// Without a folder that is safe to use, Node starts as it always did.
pub(crate) fn enable(node: &mut Command) {
    if std::env::var_os(KEY).is_none()
        && let Some(folder) = user_cache(|key| std::env::var_os(key).map(PathBuf::from))
            .and_then(|cache| folder(&cache))
    {
        node.env(KEY, folder);
    }
}

/// The user's own cache folder, where playwright-rs keeps the driver itself.
fn user_cache(env: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let absolute = |key| env(key).filter(|path| path.is_absolute());
    if cfg!(windows) {
        absolute("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        absolute("HOME").map(|home| home.join("Library/Caches"))
    } else {
        absolute("XDG_CACHE_HOME").or_else(|| absolute("HOME").map(|home| home.join(".cache")))
    }
}

/// The folder for Node inside `cache`, created if needed. `None` when it can't be written, or when
/// someone else could put code there: Node runs what it finds.
fn folder(cache: &Path) -> Option<PathBuf> {
    let folder = cache.join("laravel-browser-rs").join("node-compile-cache");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&folder).ok()?;

    // A file of this process shows that the folder can be written, and who this process is.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let probe = folder.join(format!(".probe-{}-{next}", std::process::id()));
    let file = std::fs::File::create_new(&probe).ok()?;
    let _ = std::fs::remove_file(&probe);
    is_private(&folder, &file).then_some(folder)
}

/// Whether `folder` belongs to the owner of `file`, a new file of this process, and nobody else can
/// write in it.
#[cfg(unix)]
fn is_private(folder: &Path, file: &std::fs::File) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(folder), Ok(file)) = (std::fs::symlink_metadata(folder), file.metadata()) else {
        return false;
    };
    folder.is_dir() && folder.uid() == file.uid() && folder.mode() & 0o022 == 0
}

/// Windows keeps the user's local data from other users.
#[cfg(not(unix))]
fn is_private(_folder: &Path, _file: &std::fs::File) -> bool {
    true
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};

    use super::{folder, user_cache};

    #[test]
    fn the_folder_is_the_users_own() {
        let home = tempfile::tempdir().unwrap();
        // The folder of the user may not exist yet.
        let made = folder(&home.path().join("cache")).unwrap();
        assert_eq!(made.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(made.read_dir().unwrap().count(), 0, "no probe is left");
        assert_eq!(folder(&home.path().join("cache")), Some(made));
    }

    #[test]
    fn a_folder_others_can_write_is_not_used() {
        let home = tempfile::tempdir().unwrap();
        let made = folder(home.path()).unwrap();
        for mode in [0o777, 0o770, 0o702] {
            std::fs::set_permissions(&made, PermissionsExt::from_mode(mode)).unwrap();
            assert_eq!(folder(home.path()), None, "{mode:o}");
        }
    }

    #[test]
    fn a_link_to_another_folder_is_not_used() {
        let home = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("laravel-browser-rs")).unwrap();
        let link = home.path().join("laravel-browser-rs/node-compile-cache");
        std::os::unix::fs::symlink(elsewhere.path(), link).unwrap();
        assert_eq!(folder(home.path()), None);
    }

    #[test]
    fn a_place_that_cannot_hold_a_folder_gives_none() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert_eq!(folder(file.path()), None);
        assert_eq!(folder(Path::new("/proc/nowhere")), None);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_cache_is_where_the_user_says() {
        let env = |values: &'static [(&str, &str)]| {
            move |key: &str| {
                let found = values.iter().find(|(name, _)| *name == key);
                found.map(|(_, value)| PathBuf::from(value))
            }
        };
        let both = env(&[("XDG_CACHE_HOME", "/x"), ("HOME", "/h")]);
        assert_eq!(user_cache(both), Some("/x".into()));
        // The specification asks to ignore a relative path.
        let relative = env(&[("XDG_CACHE_HOME", "x"), ("HOME", "/h")]);
        assert_eq!(user_cache(relative), Some("/h/.cache".into()));
        assert_eq!(user_cache(env(&[])), None);
    }
}
