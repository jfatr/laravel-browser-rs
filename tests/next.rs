//! Browser tests against a Next.js app with NextAuth, in `tests/fixtures/next`.

use std::sync::LazyLock;

use laravel::OrAbort;
use laravel::db;
use laravel::event;
use laravel::http::{HeaderMap, Json, StatusCode, header};
use laravel::prelude::Valid;
use laravel::routing::Router;
use laravel::{Application, hash};
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};
use serde_json::{Value, json};

db::migrations!(fn migrations = "tests/fixtures/next-migrations");

static NEXT: LazyLock<Frontend> = LazyLock::new(|| {
    let frontend = match std::env::var("LARAVEL_BROWSER_NEXT_MODE").as_deref() {
        Ok("start") => Frontend::new("tests/fixtures/next", 3210).next_prebuilt(),
        Ok("dev") | Err(std::env::VarError::NotPresent) => {
            Frontend::new("tests/fixtures/next", 3192).command(
                "node",
                [
                    "node_modules/next/dist/bin/next",
                    "dev",
                    "-H",
                    "127.0.0.1",
                    "-p",
                    "{port}",
                ],
            )
        }
        _ => panic!("LARAVEL_BROWSER_NEXT_MODE must be dev or start"),
    };
    frontend
        .backend_url_env("BACKEND_URL")
        .env("NEXTAUTH_SECRET", "laravel-browser-fixture-secret")
        .env("AUTH_TRUST_HOST", "true")
        .env("NEXT_TELEMETRY_DISABLED", "1")
        .ready_path("/health")
        .bridge_port(9892)
});

struct PostPublished {
    title: String,
}

#[laravel::input]
#[validate(anyone)]
struct Credentials {
    email: String,
    password: String,
}

#[laravel::input]
#[validate(anyone)]
struct NewPost {
    title: String,
}

async fn login(credentials: Valid<Credentials>) -> laravel::Result<(StatusCode, Json<Value>)> {
    let email = credentials.email.clone();
    let user = db::query!("SELECT id, password FROM users WHERE email = {email}")
        .select_one()
        .await?;
    let Some(user) = user else {
        return Ok((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "message": "Invalid credentials" })),
        ));
    };
    let password: String = user.try_get("password")?;
    if !hash::check(&credentials.password, &password).await {
        return Ok((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "message": "Invalid credentials" })),
        ));
    }

    let id: i64 = user.try_get("id")?;
    let token = laravel::str::random(40);
    db::query!("INSERT INTO tokens (token, user_id) VALUES ({token}, {id})")
        .insert()
        .await?;
    Ok((
        StatusCode::OK,
        Json(json!({ "id": id, "email": email, "token": token })),
    ))
}

async fn user_of(headers: &HeaderMap) -> laravel::Result<(i64, String)> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_owned();
    let user = db::query!(
        "SELECT users.id, users.email FROM tokens JOIN users ON users.id = tokens.user_id WHERE tokens.token = {token}"
    )
    .select_one()
    .await?
    .or_abort(401)?;
    Ok((user.try_get("id")?, user.try_get("email")?))
}

async fn me(headers: HeaderMap) -> laravel::Result<Json<Value>> {
    let (_, email) = user_of(&headers).await?;
    Ok(Json(json!({ "email": email })))
}

async fn posts(headers: HeaderMap) -> laravel::Result<Json<Value>> {
    let (id, _) = user_of(&headers).await?;
    let rows = db::query!("SELECT title FROM posts WHERE user_id = {id} ORDER BY id")
        .select()
        .await?;
    let titles = rows
        .iter()
        .map(|row| row.try_get::<String>("title"))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!(titles)))
}

async fn publish(headers: HeaderMap, post: Valid<NewPost>) -> laravel::Result<StatusCode> {
    let (id, _) = user_of(&headers).await?;
    let title = post.title.clone();
    db::query!("INSERT INTO posts (user_id, title) VALUES ({id}, {title})")
        .insert()
        .await?;
    event::dispatch(PostPublished { title }).await?;
    Ok(StatusCode::CREATED)
}

fn application() -> Application {
    std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/target")).unwrap();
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
                    "/target/next-tests.sqlite"
                ),
            ),
        ])
        .with_migrations(migrations())
        .refresh_database()
        .with_routing(|routing, _| {
            routing.api(|route: &mut Router| {
                route.post("/login", login);
                route.get("/me", me);
                route.get("/posts", posts);
                route.post("/posts", publish);
            });
        })
        .create()
}

async fn user(email: &str, password: &str) -> i64 {
    let password = hash::make(password).await.unwrap();
    let password = password.as_str();
    db::query!("INSERT INTO users (email, password) VALUES ({email}, {password})")
        .insert()
        .await
        .unwrap();
    db::query!("SELECT id FROM users WHERE email = {email}")
        .scalar::<i64>()
        .await
        .unwrap()
        .unwrap()
}

async fn post(user: i64, title: &str) {
    db::query!("INSERT INTO posts (user_id, title) VALUES ({user}, {title})")
        .insert()
        .await
        .unwrap();
}

async fn log_in(
    browser: &laravel_browser::Browse,
    email: &str,
    password: &str,
) -> laravel_browser::Page {
    let page = browser.visit("/login").await;
    page.fill("#email", email).await;
    page.fill("#password", password).await;
    page.press("Log in").await;
    page
}

#[laravel::test(app = application)]
async fn a_user_logs_in_and_publishes_through_next(app: Application) {
    let events = event::fake();
    let taylor = user("taylor@laravel.com", "secret-password").await;
    post(taylor, "First post").await;

    let browser = app.browse(&NEXT).await;
    let page = log_in(&browser, "taylor@laravel.com", "secret-password").await;

    page.assert_path("/dashboard").await;
    page.assert_see("Hello taylor@laravel.com").await;
    page.assert_see("First post").await;

    page.fill("#title", "Written in the browser").await;
    page.press("Publish").await;
    page.assert_see("Written in the browser").await;

    let titles = db::query!("SELECT title FROM posts WHERE user_id = {taylor} ORDER BY id")
        .select()
        .await
        .unwrap()
        .iter()
        .map(|row| row.try_get::<String>("title").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(titles, ["First post", "Written in the browser"]);
    events
        .assert_dispatched_where::<PostPublished>(|event| event.title == "Written in the browser");
}

#[laravel::test(app = application)]
async fn a_wrong_password_keeps_the_user_on_the_login_page(app: Application) {
    user("taylor@laravel.com", "secret-password").await;

    let browser = app.browse(&NEXT).await;
    let page = log_in(&browser, "taylor@laravel.com", "wrong-password").await;

    page.assert_see("Invalid credentials").await;
    page.assert_path("/login").await;
}

#[laravel::test(app = application)]
async fn guests_are_sent_to_the_login_page(app: Application) {
    let browser = app.browse(&NEXT).await;

    browser
        .visit("/dashboard")
        .await
        .assert_path("/login")
        .await;
}

#[laravel::test(app = application)]
async fn tests_running_at_once_log_in_as_their_own_users(app: Application) {
    let abigail = user("abigail@laravel.com", "another-password").await;
    post(abigail, "Abigail's post").await;

    let browser = app.browse(&NEXT).await;
    let page = log_in(&browser, "abigail@laravel.com", "another-password").await;

    page.assert_see("Hello abigail@laravel.com").await;
    page.assert_see("Abigail's post").await;
    page.assert_dont_see("First post").await;
}
