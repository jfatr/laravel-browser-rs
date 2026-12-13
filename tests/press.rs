//! Browser tests for pressing buttons by their text.

use std::sync::LazyLock;

use laravel::Application;
use laravel::db;
use laravel::routing::Router;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};

db::migrations!(fn migrations = "tests/fixtures/migrations");

static FRONTEND: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3195)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9895)
});

async fn count_users() -> laravel::Result<String> {
    let count = db::default_connection()?
        .query("SELECT COUNT(*) FROM users")
        .scalar::<i64>()
        .await?
        .unwrap_or(0);
    Ok(count.to_string())
}

async fn sign_up() -> laravel::Result<&'static str> {
    db::default_connection()?
        .query("INSERT INTO users (email) VALUES ('abigail@laravel.com')")
        .insert()
        .await?;
    Ok("Signed up")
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
                    "/target/press-tests.sqlite"
                ),
            ),
        ])
        .with_migrations(migrations())
        .refresh_database()
        .with_routing(|routing, _| {
            routing.api(|route: &mut Router| {
                route.get("/users/count", count_users);
                route.post("/sign-up", sign_up);
            });
        })
        .create()
}

#[laravel::test(app = application)]
async fn press_clicks_the_button_when_a_heading_shares_its_text(app: Application) {
    let browser = app.browse(&FRONTEND).await;

    let page = browser.visit("/users").await;
    page.press("user").await;
    page.assert_see("Signed up").await;
}
