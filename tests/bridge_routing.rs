//! Lane routing of frontends that share one bridge port.

use std::sync::LazyLock;

use laravel::Application;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};

static WEB: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3197)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9897)
});

static ADMIN: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3198)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9897)
        .route_by(["x-custom-host"])
});

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .create()
}

#[laravel::test(app = application)]
#[should_panic(expected = "give this frontend its own `bridge_port`")]
async fn a_second_frontend_routing_by_other_headers_on_the_same_bridge_port_fails(
    app: Application,
) {
    let _web = app.browse(&WEB).await;
    let _admin = app.browse(&ADMIN).await;
}
