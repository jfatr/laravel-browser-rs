use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use laravel::Application;
use laravel::Error;
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::{Middleware, Next, Request, Response};

use crate::fake_disk;

/// The application served on a real port during a test, for the browser and the frontend.
///
/// The application must register [`BrowserServiceProvider`], which hands the server what the
/// application reports while it serves.
///
/// Requests run in the test's application, so they see its fakes, its clock and the rows the test
/// wrote in its transaction, and the test sees what they write. Each request starts like a
/// separate client's: no cookies, session or user from the test.
///
/// The server stops when it's dropped: it accepts no new request, and closes each connection once
/// the request it's serving finishes. An error the application reported while serving fails the
/// test then, unless [`take_reports`](Self::take_reports) took it first. Dropping doesn't wait for
/// the requests still running: [`shutdown`](Self::shutdown) does, and checks their errors too.
/// Neither waits for work a request started with `laravel::task::background`: an error that work
/// reports after the server stopped doesn't fail the test.
#[derive(Debug)]
pub struct TestServer {
    address: SocketAddr,
    id: u64,
    reports: Reports,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    serving: Option<tokio::task::JoinHandle<()>>,
    grace: Duration,
}

impl TestServer {
    /// Serve `app` on a free port of `127.0.0.1` until the returned server is dropped.
    ///
    /// # Panics
    ///
    /// Panics when the application doesn't register [`BrowserServiceProvider`], fails to boot, or
    /// no port can be bound.
    pub async fn start(app: &Application) -> Self {
        assert!(
            app.providers()
                .names()
                .any(|name| name == std::any::type_name::<BrowserServiceProvider>()),
            "serving the application for a browser test needs `laravel_browser::BrowserServiceProvider`: \
             add it with `.with_providers(|providers| {{ providers.add(BrowserServiceProvider); }})`"
        );

        if let Err(error) = app.boot().await {
            panic!("the application failed to boot: {error}");
        }

        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap_or_else(|error| {
                panic!("couldn't bind a port to serve the application: {error}")
            });
        let address = listener
            .local_addr()
            .expect("a bound listener has an address");

        let id = NEXT_SERVER.fetch_add(1, Ordering::Relaxed);
        let reports = Reports::default();
        SERVERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, Arc::clone(&reports));
        let router = recording(app.clone().into_router(), id);

        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let serving = tokio::spawn(async move {
            // With the client's address the application can trust the bridge's forwarded headers
            // (`trust_proxies(["127.0.0.1"])`), as it does behind a proxy in production.
            let server = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = stopped.await;
            });
            if let Err(error) = server.await {
                panic!("the test server stopped: {error}");
            }
        });

        Self {
            address,
            id,
            reports,
            stop: Some(stop),
            serving: Some(serving),
            grace: *app.config().server.shutdown_timeout,
        }
    }

    /// The server's base URL, such as `http://127.0.0.1:52811`.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The address the server listens on.
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// The port the server listens on.
    pub const fn port(&self) -> u16 {
        self.address.port()
    }

    /// The errors the application reported while serving so far, which no longer fail the test.
    pub fn take_reports(&self) -> Vec<Arc<Error>> {
        std::mem::take(&mut *self.reports.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Stop the server and wait, up to the `server.shutdown_timeout` setting, for the requests
    /// still running to finish.
    ///
    /// # Panics
    ///
    /// Panics when the application reported errors while serving, those requests' included, or
    /// when requests are still running after the timeout.
    pub async fn shutdown(mut self) {
        self.signal_stop();
        let grace = self.grace;
        let finished = match self.serving.take() {
            Some(serving) => match tokio::time::timeout(grace, serving).await {
                Ok(Err(error)) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
                Ok(_) => true,
                Err(_) => false,
            },
            None => true,
        };

        let reports = self.take_reports();
        assert!(
            finished,
            "the test server still had requests running after {grace:?}{}",
            describe(&reports)
        );
        fail_on(&reports);
    }

    fn signal_stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.signal_stop();
        SERVERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);

        if !std::thread::panicking() {
            fail_on(&self.take_reports());
        }
    }
}

/// Hands a [`TestServer`] the errors the application reports while it serves a request.
///
/// ```no_run
/// use laravel::Application;
/// use laravel_browser::BrowserServiceProvider;
///
/// let app = Application::configure()
///     .with_providers(|providers| {
///         providers.add(BrowserServiceProvider);
///     })
///     .create();
/// ```
#[derive(Debug)]
pub struct BrowserServiceProvider;

impl ServiceProvider for BrowserServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.middleware().prepend(fake_disk::ServeFakeDisks);
        app.middleware().prepend(MarkServedRequests);
        app.errors().report_all(|error| {
            if let Some(reports) = serving_reports() {
                reports
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(Arc::new(error.clone()));
            }
        });
    }
}

type Reports = Arc<Mutex<Vec<Arc<Error>>>>;

const SERVER_KEY: &str = "laravel_browser.test_server";

static SERVERS: LazyLock<Mutex<HashMap<u64, Reports>>> = LazyLock::new(Mutex::default);

static NEXT_SERVER: AtomicU64 = AtomicU64::new(0);

tokio::task_local! {
    static SERVED_BY: u64;
}

/// Marks which [`TestServer`] a request came through, so what the tasks it starts report reaches
/// that server too.
///
/// [`BrowserServiceProvider`] puts it first in the global middleware. An application that
/// prepends its own global middleware puts it back in front of them; otherwise what tasks those
/// middleware start, or streamed responses they return, report isn't checked:
///
/// ```no_run
/// # use laravel::Application;
/// # use laravel_browser::{BrowserServiceProvider, MarkServedRequests};
/// # struct ResolveTenant;
/// # impl laravel::http::Middleware for ResolveTenant {
/// #     async fn handle(&self, request: laravel::http::Request, next: laravel::http::Next) -> laravel::Result<laravel::http::Response> { Ok(next.run(request).await) }
/// # }
/// Application::configure()
///     .with_providers(|providers| {
///         providers.add(BrowserServiceProvider);
///     })
///     .with_middleware(|middleware, _| {
///         middleware
///             .prepend(ResolveTenant)
///             .remove::<MarkServedRequests>()
///             .prepend(MarkServedRequests);
///     });
/// ```
#[derive(Debug)]
pub struct MarkServedRequests;

impl Middleware for MarkServedRequests {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if let Ok(server) = SERVED_BY.try_with(|server| *server) {
            laravel::context::add_hidden(SERVER_KEY, server);
        }
        Ok(next.run(request).await)
    }
}

/// The reports of the server the current request came through, if it came through one.
pub(crate) fn serving_reports() -> Option<Reports> {
    let server = match SERVED_BY.try_with(|server| *server) {
        Ok(server) => server,
        Err(_) => {
            laravel::context::Context::current()?;
            laravel::context::get_hidden::<u64>(SERVER_KEY)?
        }
    };
    SERVERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&server)
        .cloned()
}

/// Wraps `router` so each request it serves runs as coming through `server`.
fn recording(router: axum::Router, server: u64) -> axum::Router {
    axum::Router::new()
        .fallback_service(router)
        .layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| async move {
                // Run every request to the end, even when the browser drops it (a navigation that
                // cuts an in-flight fetch): a query cancelled halfway closes the test's pinned
                // connection, and the next one opens a transaction without the test's rows.
                match tokio::spawn(SERVED_BY.scope(server, next.run(request))).await {
                    Ok(response) => response,
                    Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
                    Err(error) => panic!("the request's task stopped: {error}"),
                }
            },
        ))
}

fn fail_on(reports: &[Arc<Error>]) {
    assert!(
        reports.is_empty(),
        "the application reported errors while serving the test:{}",
        describe(reports)
    );
}

fn describe(reports: &[Arc<Error>]) -> String {
    reports.iter().fold(String::new(), |mut described, error| {
        let _ = write!(described, "\n\n{error} ({})", error.type_name());
        described
    })
}
