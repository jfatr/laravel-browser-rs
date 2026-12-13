//! The bridge finds a request's lane from the lane host alone.

use std::sync::LazyLock;

use laravel::Application;
use laravel::routing::Router;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};

static WEB: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3187)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9887)
});

async fn greeting() -> &'static str {
    "hello"
}

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.api(|route: &mut Router| {
                route.get("/greeting", greeting);
            });
        })
        .create()
}

#[laravel::test(app = application)]
async fn a_request_carrying_only_the_lane_host_reaches_its_tests_application(app: Application) {
    let web = app.browse(&WEB).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let routed = client
        .get("http://127.0.0.1:9887/api/greeting")
        .header(
            "x-forwarded-host",
            format!("app-w{}.localhost:3187", web.server().port()),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(routed.status(), 200);
    assert_eq!(routed.text().await.unwrap(), "hello");

    let unrouted = client
        .get("http://127.0.0.1:9887/api/greeting")
        .send()
        .await
        .unwrap();
    assert_eq!(unrouted.status(), 502);
    assert!(
        unrouted
            .text()
            .await
            .unwrap()
            .contains("names no test lane")
    );
}
