//! Browser tests against the fixture frontend in `tests/fixtures/frontend`.

use std::sync::LazyLock;
use std::time::Instant;

use laravel::Application;
use laravel::db;
use laravel::event;
use laravel::routing::Router;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};

mod database;

db::migrations!(fn migrations = "tests/fixtures/migrations");

static FRONTEND: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3191)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9891)
});

struct SignedUp;

async fn count_users() -> laravel::Result<String> {
    let count = db::default_connection()?
        .query("SELECT COUNT(*) FROM users")
        .scalar::<i64>()
        .await?
        .unwrap_or(0);
    Ok(count.to_string())
}

async fn sign_up() -> laravel::Result<&'static str> {
    insert_user("abigail@laravel.com").await?;
    event::dispatch(SignedUp).await?;
    Ok("Signed up")
}

async fn insert_user(email: &str) -> laravel::Result<()> {
    db::default_connection()?
        .query(db::AssertSqlSafe(format!(
            "INSERT INTO users (email) VALUES ('{email}')"
        )))
        .insert()
        .await?;
    Ok(())
}

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .with_envs([
            ("DB_CONNECTION", "primary".to_owned()),
            ("DATABASE_URL", database::url("target/browser-tests.sqlite")),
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
async fn the_frontend_renders_and_writes_through_the_tests_application(app: Application) {
    let events = event::fake();
    insert_user("taylor@laravel.com").await.unwrap();

    let started = Instant::now();
    let browser = app.browse(&FRONTEND).await;
    let ready = started.elapsed();

    let page = browser.visit("/users").await;
    page.assert_see("Users: 1").await;
    page.press("Add user").await;
    page.assert_see("Signed up")
        .await
        .assert_see("Users: 2")
        .await;
    println!("TIMING ready={ready:?} total={:?}", started.elapsed());

    assert_eq!(
        count_users().await.unwrap(),
        "2",
        "the test sees what the frontend wrote"
    );
    events.assert_dispatched_times::<SignedUp>(1);
}

#[laravel::test(app = application)]
async fn parallel_tests_each_see_their_own_rows(app: Application) {
    for index in 0..5 {
        insert_user(&format!("user{index}@laravel.com"))
            .await
            .unwrap();
    }

    let browser = app.browse(&FRONTEND).await;

    browser.visit("/users").await.assert_see("Users: 5").await;
}

#[laravel::test(app = application)]
async fn a_test_without_rows_sees_none(app: Application) {
    let browser = app.browse(&FRONTEND).await;

    browser.visit("/users").await.assert_see("Users: 0").await;
}

#[laravel::test(app = application)]
async fn simultaneous_browsers_wait_for_the_same_frontend(app: Application) {
    let (a, b) = tokio::join!(app.browse(&FRONTEND), app.browse(&FRONTEND));
    let (lane_a, lane_b) = tokio::join!(a.visit("/lane"), b.visit("/lane"));
    assert_ne!(a.server().port(), b.server().port());
    assert_eq!(lane_a.text("body").await, a.server().port().to_string());
    assert_eq!(lane_b.text("body").await, b.server().port().to_string());
    let (first, second) = tokio::join!(a.visit("/users"), b.visit("/users"));
    first.assert_see("Users: 0").await;
    second.assert_see("Users: 0").await;
}
