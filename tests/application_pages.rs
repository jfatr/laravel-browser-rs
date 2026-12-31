//! An application that serves its own pages, such as an Inertia app: the browser opens the lane
//! host on the bridge itself, and the application builds its URLs from that host.

use std::sync::LazyLock;

use laravel::Application;
use laravel::http::{Redirect, Request};
use laravel::routing::Router;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend, LANE_HEADER};

static PAGES: LazyLock<Frontend> = LazyLock::new(|| Frontend::new(".", 9886).bridge_port(9886));

async fn origin(request: Request) -> String {
    request.origin()
}

async fn moved() -> Redirect {
    Redirect::to(laravel::url::to("/landing"))
}

async fn landing() -> &'static str {
    "landed"
}

fn application(trusted: bool) -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .with_middleware(move |middleware, _| {
            if trusted {
                middleware.trust_proxies(["127.0.0.1"]);
            }
        })
        .with_routing(|routing, _| {
            routing.web(|route: &mut Router| {
                route.get("/origin", origin);
                route.get("/moved", moved);
                route.get("/landing", landing);
            });
        })
        .create()
}

fn trusting() -> Application {
    application(true)
}

fn untrusting() -> Application {
    application(false)
}

async fn origin_seen(port: u16) -> String {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    client
        .get("http://127.0.0.1:9886/origin")
        .header("host", format!("app-w{port}.localhost:9886"))
        .header(LANE_HEADER, port.to_string())
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

#[laravel::test(app = trusting)]
async fn an_application_trusting_the_bridge_sees_the_browsers_origin(app: Application) {
    let browser = app.browse(&PAGES).await;
    let port = browser.server().port();

    assert_eq!(
        origin_seen(port).await,
        format!("http://app-w{port}.localhost:9886")
    );
}

#[laravel::test(app = untrusting)]
async fn an_application_that_doesnt_trust_the_bridge_sees_its_own_address(app: Application) {
    let browser = app.browse(&PAGES).await;
    let port = browser.server().port();

    assert_eq!(origin_seen(port).await, format!("http://127.0.0.1:{port}"));
}

#[laravel::test(app = trusting)]
async fn redirects_lead_back_to_the_browsers_origin(app: Application) {
    let browser = app.browse(&PAGES).await;

    let page = browser.visit("/moved").await;
    page.assert_path("/landing").await;
    page.assert_see("landed").await;
    assert_eq!(page.url(), format!("{}/landing", browser.url()));
}

#[laravel::test(app = trusting)]
async fn a_context_can_save_and_discard_a_trace(app: Application) {
    let artifacts = tempfile::tempdir().unwrap();
    let trace = artifacts.path().join("navigation.zip");
    let browser = app.browse(&PAGES).await;
    browser.start_trace().await.unwrap();

    let page = browser.visit("/moved").await;
    page.assert_path("/landing").await;
    browser.stop_trace(trace.to_str()).await.unwrap();

    let archive = std::fs::read(trace).unwrap();
    assert!(archive.starts_with(b"PK\x03\x04"));
    assert!(
        archive
            .windows(b"trace.trace".len())
            .any(|name| name == b"trace.trace")
    );

    browser.start_trace().await.unwrap();
    page.assert_see("landed").await;
    browser.stop_trace(None).await.unwrap();
    browser.close().await;
    assert_eq!(std::fs::read_dir(artifacts.path()).unwrap().count(), 1);
}
