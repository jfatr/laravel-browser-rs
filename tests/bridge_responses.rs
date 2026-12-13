//! Responses the bridge forwards from the test's application to the frontend.

use std::sync::LazyLock;

use laravel::Application;
use laravel::routing::Router;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};

static FRONTEND: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3196)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9896)
});

async fn report() -> &'static str {
    "a fixed-size report"
}

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.api(|route: &mut Router| {
                route.get("/report", report);
            });
        })
        .create()
}

#[laravel::test(app = application)]
async fn fixed_size_responses_keep_their_content_length(app: Application) {
    let browser = app.browse(&FRONTEND).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let response = client
        .get("http://127.0.0.1:9896/api/report")
        .header("x-laravel-lane", browser.server().port().to_string())
        .send()
        .await
        .unwrap();

    assert_eq!(
        response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok()),
        Some("a fixed-size report".len().to_string().as_str())
    );
    assert_eq!(response.text().await.unwrap(), "a fixed-size report");
}
