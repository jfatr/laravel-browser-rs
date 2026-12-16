//! An explicit close reports a browser that went away.
//!
//! The child runs on the parent's shared Chromium, which the parent stops while the child's
//! contexts are still open.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use axum::{Router, response::Html, routing::get};
use futures_util::FutureExt;
use laravel_browser::{Browse, SharedChromium};

const DIR: &str = "CLOSE_ERRORS_DIR";
const URL: &str = "CLOSE_ERRORS_URL";

fn wait_for(file: &Path) {
    let until = Instant::now() + Duration::from_secs(30);
    while !file.exists() {
        assert!(Instant::now() < until, "{} never appeared", file.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn close_after_the_browser_went_away() {
    let (Some(dir), Some(url)) = (std::env::var_os(DIR), std::env::var(URL).ok()) else {
        return;
    };
    let dir = PathBuf::from(dir);
    let closed = Browse::connect(&url).await;
    closed.visit("/").await.assert_see("Ready").await;
    let dropped = Browse::connect(&url).await;
    dropped.visit("/").await.assert_see("Ready").await;
    std::fs::write(dir.join("ready"), "").unwrap();
    wait_for(&dir.join("gone"));

    // Dropping without close stays silent about it.
    drop(dropped);
    let outcome = std::panic::AssertUnwindSafe(closed.close())
        .catch_unwind()
        .await;
    assert!(
        outcome.is_err(),
        "close reported success on a browser that went away"
    );
}

#[test]
fn an_explicit_close_reports_a_browser_that_went_away() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route("/", get(|| async { Html("<p>Ready</p>") }));
    runtime.spawn(async move { axum::serve(listener, app).await.unwrap() });

    let mut chromium = SharedChromium::launch().unwrap();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "close_after_the_browser_went_away",
            "--exact",
            "--nocapture",
        ])
        .env(DIR, dir.path())
        .env(URL, &url);
    chromium.attach(&mut command).unwrap();
    let mut child = command.spawn().unwrap();

    wait_for(&dir.path().join("ready"));
    drop(chromium);
    std::fs::write(dir.path().join("gone"), "").unwrap();
    assert!(child.wait().unwrap().success());
}
