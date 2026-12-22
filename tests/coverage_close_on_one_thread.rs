//! Closing a browser with coverage enabled while its fixture server runs on the test's own thread.
//!
//! Its own test binary on purpose: it also needs a process that never booted Laravel or opened a
//! case connection, since either installs the TLS crypto provider that fetching the map needs.

use std::path::Path;

use axum::{Router, http::header, routing::get};
use laravel_browser::Browse;
use serde_json::Value;

const MAP: &str =
    r#"{"version":3,"file":"app.js","sources":["src/app.ts"],"names":[],"mappings":"AAAA"}"#;

fn json_files(dir: &Path, prefix: &str) -> Vec<Value> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
                .map(|entry| {
                    serde_json::from_str(&std::fs::read_to_string(entry.path()).unwrap()).unwrap()
                })
                .collect()
        })
        .unwrap_or_default()
}

// One thread: the page's server shares it with the test, so `close` must not block it.
#[tokio::test]
async fn records_an_external_source_map_on_one_thread() {
    if std::env::var_os("LARAVEL_TIA_JS_COVERAGE_DIR").is_none() {
        return;
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route(
            "/",
            get(|| async {
                axum::response::Html(r#"<p id="out"></p><script src="/app.js"></script>"#)
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    "function show() { document.getElementById('out').textContent = 'Mapped'; }\nshow();\n//# sourceMappingURL=app.js.map\n",
                )
            }),
        )
        .route(
            "/app.js.map",
            get(|| async { ([(header::CONTENT_TYPE, "application/json")], MAP) }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let browser = Browse::connect(&url).await;
    browser.visit("/").await.assert_see("Mapped").await;
    browser.visit("/").await.assert_see("Mapped").await;
    let closing = std::time::Instant::now();
    browser.close().await;
    // A close that blocks this thread waits for the 30s map fetch timeout.
    assert!(
        closing.elapsed() < std::time::Duration::from_secs(20),
        "close took {:?}",
        closing.elapsed()
    );
    server.abort();
}

#[test]
fn close_lets_a_same_thread_server_answer_the_source_map() {
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "records_an_external_source_map_on_one_thread",
            "--exact",
            "--nocapture",
        ])
        .env("LARAVEL_TIA_JS_COVERAGE_DIR", dir.path())
        .env("LARAVEL_TIA_JS_SOURCES_DIR", dir.path().join("sources"))
        .status()
        .unwrap();
    assert!(status.success());

    assert_eq!(
        json_files(dir.path(), "incomplete-"),
        Vec::<Value>::new(),
        "no coverage was lost"
    );
    assert_eq!(
        json_files(dir.path(), "v8-").len(),
        2,
        "both pages of the test are saved"
    );
    let sources = json_files(&dir.path().join("sources"), "");
    let app_js = sources
        .iter()
        .find(|source| {
            source["url"]
                .as_str()
                .is_some_and(|url| url.ends_with("/app.js"))
        })
        .expect("the source of app.js is saved");
    let map: Value =
        serde_json::from_str(app_js["map"].as_str().expect("its map is saved")).unwrap();
    assert_eq!(map["sources"], serde_json::json!(["src/app.ts"]));
}
