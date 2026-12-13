//! JavaScript coverage recorded for a test impact analysis.

use std::path::Path;
use std::sync::LazyLock;

use laravel::Application;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};
use serde_json::Value;

static FRONTEND: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3189)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9889)
});

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .create()
}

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

#[laravel::test(app = application)]
async fn records_the_coverage_of_a_visit(app: Application) {
    if std::env::var_os("LARAVEL_TIA_JS_COVERAGE_DIR").is_none() {
        return;
    }
    let browser = app.browse(&FRONTEND).await;
    browser.visit("/coverage").await.assert_see("Covered").await;
}

#[test]
fn a_script_keeps_the_source_map_v8_parsed_even_after_code_on_its_last_line() {
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["records_the_coverage_of_a_visit", "--exact", "--nocapture"])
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
