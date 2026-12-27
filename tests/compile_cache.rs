//! The Playwright driver keeps what Node compiled of it, in a folder of the user.
#![cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use laravel_browser::Browse;

const KEY: &str = "NODE_COMPILE_CACHE";
const CHILD: &str = "LARAVEL_BROWSER_COMPILE_CACHE_CHILD";

/// Run `opens_a_page` in a process of its own.
fn child(cache: &Path, configure: impl FnOnce(&mut Command)) -> Output {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "opens_a_page", "--nocapture"])
        .env(CHILD, "1")
        .env("XDG_CACHE_HOME", cache)
        // The driver and the browsers may be in the cache folder of this process.
        .env("PLAYWRIGHT_DRIVER_PATH", driver_folder())
        .env("PLAYWRIGHT_BROWSERS_PATH", browsers_folder())
        .env_remove(KEY)
        .env_remove("LARAVEL_BROWSER_SHARED_WS");
    configure(&mut command);
    command.output().unwrap()
}

fn driver_folder() -> PathBuf {
    let (_, cli) = laravel_browser::playwright_rs::server::driver::get_driver_executable().unwrap();
    cli.ancestors().nth(2).unwrap().to_owned()
}

/// Where Playwright looks for its browsers on Linux.
fn browsers_folder() -> PathBuf {
    let set = |key| std::env::var_os(key).map(PathBuf::from);
    set("PLAYWRIGHT_BROWSERS_PATH").unwrap_or_else(|| {
        set("XDG_CACHE_HOME")
            .or_else(|| set("HOME").map(|home| home.join(".cache")))
            .expect("a home folder")
            .join("ms-playwright")
    })
}

/// Whether Node leaves something in `folder`, which it does as it ends: after the test process.
fn is_filled(folder: &Path) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if std::fs::read_dir(folder).is_ok_and(|mut files| files.next().is_some()) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn assert_passed(output: &Output) {
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn opens_a_page() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let before = std::env::var_os(KEY);
    let browser = Browse::connect("http://127.0.0.1:1").await;
    browser.close().await;
    // The variable is the driver's: another Node that the test starts doesn't get it.
    assert_eq!(std::env::var_os(KEY), before);
}

#[test]
fn the_driver_fills_the_users_cache() {
    let cache = tempfile::tempdir().unwrap();
    assert_passed(&child(cache.path(), |_| {}));
    assert!(is_filled(
        &cache.path().join("laravel-browser-rs/node-compile-cache")
    ));
}

#[test]
fn a_folder_the_user_chose_stays() {
    let (cache, chosen) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    assert_passed(&child(cache.path(), |command| {
        command.env(KEY, chosen.path());
    }));
    assert!(is_filled(chosen.path()));
    assert!(!cache.path().join("laravel-browser-rs").exists());
}

#[test]
fn the_browser_starts_without_a_folder_for_the_cache() {
    let file = tempfile::NamedTempFile::new().unwrap();
    assert_passed(&child(file.path(), |_| {}));
}

#[test]
fn a_driver_that_ends_at_once_says_why() {
    let cache = tempfile::tempdir().unwrap();
    let broken = cache.path().join("broken.js");
    std::fs::write(&broken, "console.error('no such luck'); process.exit(3)").unwrap();
    let started = Instant::now();
    let output = child(cache.path(), |command| {
        command.env("PLAYWRIGHT_CLI_JS", &broken);
    });
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        log.contains("the Playwright driver didn't start: no such luck"),
        "{log}"
    );
    assert!(started.elapsed() < Duration::from_secs(20));
}
