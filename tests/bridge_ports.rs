//! Browser tests for two frontends with their own bridge ports in one process.

use std::sync::LazyLock;

use laravel::Application;
use laravel::db;
use laravel::routing::Router;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};

db::migrations!(fn migrations = "tests/fixtures/migrations");

static WEB: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3193)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9893)
});

static ADMIN: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3194)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9894)
});

async fn count_users() -> laravel::Result<String> {
    let count = db::default_connection()?
        .query("SELECT COUNT(*) FROM users")
        .scalar::<i64>()
        .await?
        .unwrap_or(0);
    Ok(count.to_string())
}

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .with_envs([
            ("DB_CONNECTION", "primary"),
            (
                "DATABASE_URL",
                concat!(
                    "sqlite://",
                    env!("CARGO_MANIFEST_DIR"),
                    "/target/bridge-ports-tests.sqlite"
                ),
            ),
        ])
        .with_migrations(migrations())
        .refresh_database()
        .with_routing(|routing, _| {
            routing.api(|route: &mut Router| {
                route.get("/users/count", count_users);
            });
        })
        .create()
}

#[laravel::test(app = application)]
async fn each_frontend_reaches_the_application_through_its_own_bridge_port(app: Application) {
    let web = app.browse(&WEB).await;
    web.visit("/users").await.assert_see("Users: 0").await;

    let admin = app.browse(&ADMIN).await;
    admin.visit("/users").await.assert_see("Users: 0").await;
}
