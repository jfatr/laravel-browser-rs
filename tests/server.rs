//! The test server that serves the application on a real port.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use tokio::sync::Notify;

use laravel::Application;
use laravel::db;
use laravel::event;
use laravel::http::{IntoResponse, Request, StatusCode};
use laravel::routing::Router;
use laravel::testing::MakesHttpRequests;
use laravel_browser::{BrowserServiceProvider, MarkServedRequests, TestServer};

db::migrations!(fn migrations = "tests/fixtures/migrations");

struct SignedUp;

#[derive(Debug, thiserror::Error)]
#[error("there's no such page")]
struct NoSuchPage;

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
    event::dispatch(SignedUp).await?;
    Ok("signed up")
}

async fn fail() -> laravel::Result<&'static str> {
    Err(laravel::Error::msg("the frontend broke something"))
}

static SLOW_ENTERED: LazyLock<Notify> = LazyLock::new(Notify::new);
static SLOW_RELEASED: LazyLock<Notify> = LazyLock::new(Notify::new);

async fn fail_slowly() -> laravel::Result<&'static str> {
    SLOW_ENTERED.notify_one();
    SLOW_RELEASED.notified().await;
    Err(laravel::Error::msg("the slow request broke something"))
}

async fn report_and_answer() -> &'static str {
    laravel::report(std::io::Error::other(
        "the frontend asked for a missing image",
    ));
    "answered"
}

async fn download_that_fails() -> laravel::http::Download {
    laravel::http::Download::try_stream(
        "export.csv",
        futures_util::stream::iter([
            Ok("id\n"),
            Err(laravel::Error::msg("the export broke partway")),
        ]),
    )
}

async fn stream_that_fails() -> laravel::http::Streamed {
    laravel::http::Streamed::channel(|sender| async move {
        sender.send("first chunk").await?;
        Err(laravel::Error::msg("the stream broke partway"))
    })
}

struct ReplaceServerErrors;

impl laravel::http::Middleware for ReplaceServerErrors {
    async fn handle(
        &self,
        request: Request,
        next: laravel::http::Next,
    ) -> laravel::Result<laravel::http::Response> {
        let response = next.run(request).await;
        if response.status().is_server_error() {
            return Ok(laravel::http::Response::new("Something went wrong")
                .with_status(StatusCode::INTERNAL_SERVER_ERROR));
        }
        Ok(response)
    }
}

struct GlobalGate;

impl laravel::http::Middleware for GlobalGate {
    async fn handle(
        &self,
        mut request: Request,
        next: laravel::http::Next,
    ) -> laravel::Result<laravel::http::Response> {
        match request.uri().path() {
            "/api/gated" => Err(laravel::Error::msg("the tenant could not be resolved")),
            "/api/gated-task" => {
                laravel::task::spawn(async {
                    laravel::report(std::io::Error::other("the gate's task failed"));
                })
                .await?;
                Ok(next.run(request).await)
            }
            "/api/gated-stream" => Ok(laravel::http::Streamed::channel(|sender| async move {
                sender.send("first chunk").await?;
                Err(laravel::Error::msg("the gate's stream broke partway"))
            })
            .into_response()),
            "/api/gated-cleared" => {
                request.extensions_mut().clear();
                Ok(next.run(request).await)
            }
            _ => Ok(next.run(request).await),
        }
    }
}

struct ClearExtensions;

impl laravel::http::Middleware for ClearExtensions {
    async fn handle(
        &self,
        mut request: Request,
        next: laravel::http::Next,
    ) -> laravel::Result<laravel::http::Response> {
        request.extensions_mut().clear();
        Ok(next.run(request).await)
    }
}

fn builder(root: &Path) -> laravel::foundation::ApplicationBuilder {
    let url = format!("sqlite://{}", root.join("database.sqlite").display());
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .with_envs([
            ("DB_CONNECTION", "primary"),
            ("DATABASE_URL", url.as_str()),
            ("APP_DEBUG", "false"),
        ])
        .with_migrations(migrations())
        .refresh_database()
        .with_routing(|routing, _| {
            routing.api(|route: &mut Router| {
                route.get("/users/count", count_users);
                route.get("/gated-cleared", fail);
                route.post("/sign-up", sign_up);
                route.get("/fail", fail);
                route.get("/fail-slowly", fail_slowly);
                route.get("/reported", report_and_answer);
                route.get("/download", download_that_fails);
                route.get("/stream", stream_that_fails);
                route.middleware(ReplaceServerErrors).group(|route| {
                    route.get("/replaced", fail);
                });
                route.middleware(ClearExtensions).group(|route| {
                    route.get("/cleared", fail);
                });
            });
            routing.web(|route: &mut Router| {
                route.get("/missing", || async {
                    Err::<(), _>(laravel::Error::new(404, NoSuchPage))
                });
            });
        })
        .with_errors(|errors, _| {
            errors.render(|_: &NoSuchPage, _request, _status| {
                Some(laravel::view("errors.no-such-view", ()))
            });
        })
}

fn application(root: &Path) -> Application {
    builder(root)
        .with_middleware(|middleware, _| {
            middleware.prepend(GlobalGate);
        })
        .create()
}

fn application_marking_first(root: &Path) -> Application {
    builder(root)
        .with_middleware(|middleware, _| {
            middleware
                .prepend(GlobalGate)
                .remove::<MarkServedRequests>()
                .prepend(MarkServedRequests);
        })
        .create()
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("the client builds")
}

async fn text(response: reqwest::Response) -> String {
    response.text().await.expect("the body reads")
}

fn panic_message(run: impl FnOnce()) -> String {
    let panic = catch_unwind(AssertUnwindSafe(run)).expect_err("the test fails");
    panic.downcast_ref::<String>().cloned().unwrap_or_default()
}

fn on_one_thread(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test);
}

#[tokio::test]
async fn requests_through_the_server_share_the_tests_transaction() {
    let root = tempfile::tempdir().unwrap();
    let app = application(root.path());

    app.scope(async || {
        db::default_connection()
            .unwrap()
            .query("INSERT INTO users (email) VALUES ('taylor@laravel.com')")
            .insert()
            .await
            .unwrap();
        let server = TestServer::start(&app).await;

        let response = client()
            .get(format!("{}/api/users/count", server.url()))
            .send()
            .await
            .unwrap();
        assert_eq!(
            text(response).await,
            "1",
            "the request sees the row the test wrote"
        );

        let response = client()
            .post(format!("{}/api/sign-up", server.url()))
            .send()
            .await
            .unwrap();
        assert_eq!(text(response).await, "signed up");
        assert_eq!(
            count_users().await.unwrap(),
            "2",
            "the test sees the row the request wrote"
        );
    })
    .await;

    let fresh = application(root.path());
    fresh
        .scope(async || {
            assert_eq!(
                count_users().await.unwrap(),
                "0",
                "the rows roll back with the test"
            )
        })
        .await;
}

#[tokio::test]
async fn requests_through_the_server_see_the_tests_fakes() {
    let root = tempfile::tempdir().unwrap();
    let app = application(root.path());

    app.scope(async || {
        let events = event::fake();
        let server = TestServer::start(&app).await;

        client()
            .post(format!("{}/api/sign-up", server.url()))
            .send()
            .await
            .unwrap();

        events.assert_dispatched_times::<SignedUp>(1);
    })
    .await;
}

#[tokio::test]
async fn take_reports_returns_what_the_application_reported_while_serving() {
    let root = tempfile::tempdir().unwrap();
    let app = application(root.path());

    app.scope(async || {
        let server = TestServer::start(&app).await;

        let response = client()
            .get(format!("{}/api/fail", server.url()))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 500);

        let reports = server.take_reports();
        assert_eq!(reports.len(), 1, "{reports:?}");
        assert!(
            reports[0]
                .to_string()
                .contains("the frontend broke something")
        );
        assert!(
            server.take_reports().is_empty(),
            "taking the reports clears them"
        );
    })
    .await;
}

async fn take_each_once(server: &TestServer, cases: &[(&str, Option<u16>, &str)]) {
    for &(path, status, reported) in cases {
        let sent = client()
            .get(format!("{}/api/{path}", server.url()))
            .send()
            .await;
        if let Some(status) = status {
            let response = sent.unwrap();
            assert_eq!(response.status(), status, "/api/{path}");
            text(response).await;
        } else if let Ok(response) = sent {
            let _ = response.bytes().await;
        }

        let reports = server.take_reports();
        assert_eq!(reports.len(), 1, "/api/{path}: {reports:?}");
        assert!(
            reports[0].to_string().contains(reported),
            "/api/{path}: {reports:?}"
        );
    }
}

#[tokio::test]
async fn take_reports_keeps_what_tasks_of_global_middleware_report_once_marking_runs_first() {
    let root = tempfile::tempdir().unwrap();
    let app = application_marking_first(root.path());

    app.scope(async || {
        let server = TestServer::start(&app).await;

        take_each_once(
            &server,
            &[
                ("gated-task", Some(404), "the gate's task failed"),
                ("gated-stream", None, "the gate's stream broke partway"),
            ],
        )
        .await;
    })
    .await;
}

#[tokio::test]
async fn take_reports_keeps_what_middleware_hides_and_what_the_application_reports_itself() {
    let root = tempfile::tempdir().unwrap();
    let app = application(root.path());

    app.scope(async || {
        let server = TestServer::start(&app).await;

        let cases = [
            ("replaced", Some(500), "the frontend broke something"),
            ("cleared", Some(500), "the frontend broke something"),
            ("gated", Some(500), "the tenant could not be resolved"),
            ("gated-cleared", Some(500), "the frontend broke something"),
            (
                "reported",
                Some(200),
                "the frontend asked for a missing image",
            ),
            ("download", None, "the export broke partway"),
            ("stream", None, "the stream broke partway"),
        ];
        take_each_once(&server, &cases).await;
    })
    .await;
}

#[tokio::test]
async fn requests_the_test_makes_itself_are_not_the_servers_reports() {
    let root = tempfile::tempdir().unwrap();
    let app = application(root.path());

    app.scope(async || {
        let server = TestServer::start(&app).await;

        app.get("/api/fail").await.assert_internal_server_error();

        assert!(server.take_reports().is_empty());
    })
    .await;
}

#[tokio::test]
#[should_panic(expected = "needs `laravel_browser::BrowserServiceProvider`")]
async fn serving_without_the_provider_fails_the_test() {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .create();

    TestServer::start(&app).await;
}

#[tokio::test]
async fn take_reports_returns_a_failure_of_an_error_renderer() {
    let root = tempfile::tempdir().unwrap();
    let app = application(root.path());

    app.scope(async || {
        let server = TestServer::start(&app).await;

        let response = client()
            .get(format!("{}/missing", server.url()))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 500);
        text(response).await;

        let reports = server.take_reports();
        assert_eq!(reports.len(), 1, "{reports:?}");
        assert!(
            reports[0].to_string().contains("errors.no-such-view"),
            "{reports:?}"
        );
    })
    .await;
}

#[test]
fn an_error_reported_while_serving_fails_the_test_when_the_server_drops() {
    let root = tempfile::tempdir().unwrap();

    let message = panic_message(|| {
        on_one_thread(async {
            let app = application(root.path());
            app.scope(async || {
                let server = TestServer::start(&app).await;
                client()
                    .get(format!("{}/api/fail", server.url()))
                    .send()
                    .await
                    .unwrap();
            })
            .await;
        });
    });

    assert!(
        message.contains("the application reported errors while serving the test")
            && message.contains("the frontend broke something"),
        "{message}"
    );
}

#[test]
fn shutdown_waits_for_requests_in_flight_and_fails_on_their_errors() {
    let root = tempfile::tempdir().unwrap();

    let message = panic_message(|| {
        on_one_thread(async {
            let app = application(root.path());
            app.scope(async || {
                let server = TestServer::start(&app).await;
                let request = tokio::spawn(
                    client()
                        .get(format!("{}/api/fail-slowly", server.url()))
                        .send(),
                );
                if tokio::time::timeout(Duration::from_secs(10), SLOW_ENTERED.notified())
                    .await
                    .is_err()
                {
                    panic!(
                        "the slow request never reached the route: {:?}",
                        request.await
                    );
                }
                tokio::spawn(async {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    SLOW_RELEASED.notify_one();
                });

                server.shutdown().await;
                drop(request);
            })
            .await;
        });
    });

    assert!(
        message.contains("the application reported errors while serving the test")
            && message.contains("the slow request broke something"),
        "{message}"
    );
}
